//! `salsa`: the Salsa command line.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::net::SocketAddr;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use salsa_control::instance::ServeLock;
use salsa_edge::config::{Config, Mode};
use salsa_edge::{Edge, EdgeConfig};

mod admin;
mod admin_http;
mod agent;
mod anchors;
mod backup;
mod cli;
mod fs;
mod gpu;
mod health;
mod import;
mod kills;
mod link;
mod mcp;
mod needs;
mod node;
mod opened;
mod provider;
mod rdp;
mod recording;
mod sandbox;
mod store;

/// How long a thread of the edge's blocking pool waits for its next call before it ends.
const BLOCKING_KEEP_ALIVE: std::time::Duration = std::time::Duration::from_secs(600);

/// The version this binary says it is: a published build's own (`SALSA_VERSION`, which
/// `tools/container/publish version` gives image.yml's), else the workspace's.
const VERSION: &str = match option_env!("SALSA_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// The commit this binary was built from, when its build was given one (`SALSA_COMMIT`, as
/// a deployment's build is): `salsa version`'s third line, and the edge's `/version`.
const COMMIT: Option<&str> = option_env!("SALSA_COMMIT");

/// `salsa agent-guide`'s output: `docs/agent-guide.md`, byte for byte.
const AGENT_GUIDE: &str = include_str!("../../../docs/agent-guide.md");

/// `salsa window-reader`'s output: the window reader an admin installs on a Windows desktop,
/// whose titles `[x_displays]`'s
/// `"SSH_TARGET:windows"` reads. ASCII alone: Windows PowerShell reads a file with no BOM in the
/// system's code page.
const WINDOW_READER: &str = include_str!("window-reader.ps1");

/// `salsa seccomp-profile`'s output: the container's seccomp profile, Docker's default and
/// `unshare` for the sandbox's own user and network namespaces (tools/container/seccomp.py says
/// how it is made, and from which Docker).
const SECCOMP_PROFILE: &str = include_str!("../../../tools/container/seccomp.json");

#[derive(Parser)]
#[command(
    name = "salsa",
    version = VERSION,
    about = "AI agents that use computers as people do, with a person in charge: a browser-native \
             gateway to RDP, VNC and SSH"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the gateway.
    Serve(ServeArgs),
    /// Run a command on a target, through salsa serve's agent API, and exit with its status.
    Exec(cli::ExecArgs),
    /// Wait for a job salsa exec started, read its output by offset, write to its stdin, or
    /// signal it.
    Job(cli::JobArgs),
    /// Print the headers that sign one request of Salsa's API as an agent file's principal.
    ///
    /// For curl, or a program in a language with no SDK.
    Headers(cli::HeadersArgs),
    /// Read, write and edit files on a target, through salsa serve's agent API.
    Fs(fs::FsArgs),
    /// Serve Salsa's MCP tools on stdin and stdout, for MCP hosts such as Claude Code.
    ///
    /// It acts through salsa serve's agent API.
    Mcp(mcp::McpArgs),
    /// Register and remove your own sandbox targets, as an agent file's principal.
    ///
    /// Through salsa serve's agent API. Header values and the VNC password come from stdin, never
    /// the command line.
    Sandbox(sandbox::SandboxArgs),
    /// Manage the target inventory: add, remove and list targets, with their roles.
    Target(admin::TargetArgs),
    /// Grant and revoke roles by email, and list users and grants.
    User(admin::UserArgs),
    /// Move to Salsa from another gateway, such as Apache Guacamole.
    ///
    /// Apache Guacamole's connections, users and groups, as targets, vault secrets and role
    /// grants, with a report of what Salsa does otherwise.
    Import(import::ImportArgs),
    /// Manage the LLM providers Salsa starts agents on (Agents in the app).
    ///
    /// Set one up with its kind, model and base URL, list and remove them. The API key is read
    /// from stdin and never printed.
    Provider(provider::ProviderArgs),
    /// Manage service principals, the agents that use the agent API.
    ///
    /// Make keys, add, remove and list principals, change their roles, and check what one still
    /// needs to work on a target.
    Principal(admin::PrincipalArgs),
    /// Manage hosted MCP clients, the apps that sign in to /mcp with OAuth.
    ///
    /// Each acts as the user who consents. Pre-register one, remove one (revoking its grants),
    /// and list them.
    Client(admin::ClientArgs),
    /// Make a TLS certificate for a server's name, for a network no public authority sees.
    ///
    /// It writes [tls]'s cert.pem and key.pem, and ca.pem, the authority your phones and
    /// computers trust. Its key is thrown away once it has signed, so nobody can sign another
    /// certificate with it.
    Cert(admin::CertArgs),
    /// Salsa's SSH user CA, which signs every session's certificate.
    Ca(admin::CaArgs),
    /// Manage the vault: the secrets sessions use, such as sudo and login passwords.
    ///
    /// A secret is sent only to the targets it is bound to. Values are read from stdin and never
    /// printed.
    Secret(admin::SecretArgs),
    /// List and remove a target's field templates, for an agent's type_secret.
    ///
    /// A field template is a field an agent's type_secret may type into without a person, where
    /// the policy allows it. One is registered in the app from a confirmed type_secret (or the
    /// admin API), from the confirmation salsa serve keeps.
    Template(admin::TemplateArgs),
    /// The agent policy: print its schema, show it, check a file, and set a new version.
    ///
    /// A Cedar policy decides each agent action on a target: allow, deny, or hold it for the
    /// confirmation of the user the agent acts for.
    Policy(admin::PolicyArgs),
    /// Stop agents at once: kill one, lift a kill, and list the kills in force.
    ///
    /// A killed agent's sessions close, its jobs on targets stop, and its calls are refused with
    /// agent_killed.
    Agent(kills::AgentArgs),
    /// The instance's nodes: each salsa serve on its store.
    ///
    /// With its address and version, and whether it is up or gone.
    Node(node::NodeArgs),
    /// The store itself: back it up, restore it, and copy it from SQLite to Postgres.
    ///
    /// salsa store copy copies an instance's store from SQLite into an empty Postgres, to go
    /// from one machine to several.
    Store(store::StoreArgs),
    /// RDP hosts: probe an rdp target before users meet it.
    ///
    /// The probe reports its GFX version, the codecs and commands it sends, its frame rate, and
    /// a PNG of its desktop.
    Rdp(rdp::RdpArgs),
    /// Check an NVIDIA GPU for the GPU encode broker, and measure how many streams it encodes.
    Gpu(gpu::GpuArgs),
    /// Recorded sessions: list them, verify them, and export them.
    ///
    /// Terminal, agent and desktop recordings in the spool (STATE/spool), exported as asciicast
    /// v2, JSONL, an agent session's trajectory or a desktop's MP4.
    Recording(recording::RecordingArgs),
    /// Anchors: the signed Merkle roots that bind recordings and the audit log.
    ///
    /// In STATE/anchors: their state, each witness's lag, and a check of everything they hold.
    Anchor(anchors::AnchorArgs),
    /// The audit log: list it, and check its hash chain against the anchors.
    ///
    /// In the store: sessions opened and closed, recordings played and exported, and changes made
    /// through these CLIs and the app.
    Audit(anchors::AuditArgs),
    /// Print the CLAUDE.md / AGENTS.md snippet that tells coding agents how to use salsa.
    AgentGuide,
    /// Print the window reader to install on a Windows desktop.
    ///
    /// With it, a policy can hold an agent's act there by its window's title. It is a PowerShell
    /// script, which says how to install it.
    WindowReader,
    /// Print the seccomp profile that keeps all of Salsa's sandbox in a container.
    ///
    /// It gives the sandbox its user and network namespaces: Docker's default profile, with
    /// unshare allowed for those two namespaces alone. Give it to docker run as --security-opt
    /// seccomp=FILE.
    SeccompProfile,
    /// Print the version.
    Version,
    /// Print Salsa's licence and the notices that go with every copy of it.
    ///
    /// Whose work it carries, and the copyright notices and licence texts of every work it is
    /// built from. With a NAME (LICENSE, NOTICE or THIRD-PARTY-NOTICES), that file alone.
    #[command(alias = "licenses")]
    Licences {
        /// One file: LICENSE, NOTICE or THIRD-PARTY-NOTICES.
        name: Option<String>,
    },
    /// Whether salsa serve answers on this machine: exits 0 when it answers 200.
    ///
    /// It asks GET /healthz, over HTTP or TLS. The container image's health check.
    Healthcheck(health::HealthcheckArgs),
    /// One session's adapter process. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Adapter(AdapterArgs),
    /// One desktop session's picture process. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Frame(DisplayArgs),
    /// A desktop recording's video, decoded again from its records in salsa frame's sandbox.
    /// salsa serve and salsa recording export start it; never run it by hand.
    #[command(hide = true)]
    Replay(ReplayArgs),
    /// One desktop session's video encoder. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Encode(DisplayArgs),
    /// The GPU encode broker, which encodes people's desktops on the GPU. salsa serve starts it
    /// when the config has [gpu]; never run it by hand.
    #[command(hide = true)]
    Broker(BrokerArgs),
    /// The edge: HTTPS, SWP, the API and MCP. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Edge(EdgeArgs),
    /// The dialer, the only process that connects to targets. salsa serve starts it; never run
    /// it by hand.
    #[command(hide = true)]
    Dialer(DialerArgs),
    /// An agent run's runner, which talks to the run's model through the edge. salsa serve
    /// starts it; never run it by hand.
    #[command(name = "agent-run", hide = true)]
    AgentRun(AgentRunArgs),
    /// The keys process, the only one that holds the SSH user CA. salsa serve starts it; never
    /// run it by hand.
    #[command(hide = true)]
    Keys(KeysArgs),
    /// Print the route table the server's router is built from.
    #[command(hide = true)]
    Routes(admin::RoutesArgs),
}

/// `salsa serve` and the processes it starts parse their own arguments alone: a parser of the
/// whole command line builds every subcommand's arguments first, which kept about 1 MB more of
/// each one's code and heap resident for as long as the server runs (`00.perf`'s `idle_pss`).
/// Each is [`Command`]'s subcommand of the same name, with the same arguments and help
/// (`the_server_s_processes_parse_as_the_whole_command_line_does`).
#[derive(Parser)]
#[command(name = "salsa")]
struct ProcessCli {
    #[command(subcommand)]
    command: Process,
}

#[derive(Subcommand)]
enum Process {
    /// Run the gateway.
    Serve(ServeArgs),
    /// One session's adapter process. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Adapter(AdapterArgs),
    /// One desktop session's picture process. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Frame(DisplayArgs),
    /// A desktop recording's video, decoded again from its records in salsa frame's sandbox.
    /// salsa serve and salsa recording export start it; never run it by hand.
    #[command(hide = true)]
    Replay(ReplayArgs),
    /// One desktop session's video encoder. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Encode(DisplayArgs),
    /// The GPU encode broker, which encodes people's desktops on the GPU. salsa serve starts it
    /// when the config has [gpu]; never run it by hand.
    #[command(hide = true)]
    Broker(BrokerArgs),
    /// The edge: HTTPS, SWP, the API and MCP. salsa serve starts it; never run it by hand.
    #[command(hide = true)]
    Edge(EdgeArgs),
    /// The dialer, the only process that connects to targets. salsa serve starts it; never run
    /// it by hand.
    #[command(hide = true)]
    Dialer(DialerArgs),
    /// An agent run's runner, which talks to the run's model through the edge. salsa serve
    /// starts it; never run it by hand.
    #[command(name = "agent-run", hide = true)]
    AgentRun(AgentRunArgs),
    /// The keys process, the only one that holds the SSH user CA. salsa serve starts it; never
    /// run it by hand.
    #[command(hide = true)]
    Keys(KeysArgs),
}

/// The names of [`Process`]'s subcommands.
const PROCESSES: [&str; 10] = [
    "serve",
    "adapter",
    "frame",
    "replay",
    "encode",
    "broker",
    "edge",
    "dialer",
    "agent-run",
    "keys",
];

impl From<Process> for Command {
    fn from(process: Process) -> Self {
        match process {
            Process::Serve(a) => Self::Serve(a),
            Process::Adapter(a) => Self::Adapter(a),
            Process::Frame(a) => Self::Frame(a),
            Process::Replay(a) => Self::Replay(a),
            Process::Encode(a) => Self::Encode(a),
            Process::Broker(a) => Self::Broker(a),
            Process::Edge(a) => Self::Edge(a),
            Process::Dialer(a) => Self::Dialer(a),
            Process::AgentRun(a) => Self::AgentRun(a),
            Process::Keys(a) => Self::Keys(a),
        }
    }
}

/// `salsa keys`: fd 3 is its channel to the edge.
#[derive(clap::Args)]
struct KeysArgs {
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
    /// salsa serve's state directory: the CA is in its keys/.
    #[arg(long, value_name = "DIR")]
    state_dir: PathBuf,
}

#[derive(clap::Args)]
struct AdapterArgs {
    /// The session id, for logs.
    #[arg(long)]
    session: String,
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
    /// The session is recorded: fd 5 is its recording file, open for appending.
    #[arg(long)]
    recording: bool,
}

/// `salsa frame` and `salsa encode`: fd 3 is the channel to the edge, fd 4 the picture
/// socket between them.
#[derive(clap::Args)]
struct DisplayArgs {
    /// The session id, for logs.
    #[arg(long)]
    session: String,
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
}

/// `salsa replay`: fd 3 is a stream socket to its parent, the records in and the
/// video's samples out.
#[derive(clap::Args)]
struct ReplayArgs {
    /// The recording's id, for logs.
    #[arg(long)]
    recording: String,
    /// The parent's pid: the supervisor's, or salsa recording's.
    #[arg(long)]
    parent: u32,
}

/// `salsa agent-run`: fd 3 is its channel to the edge (Agents in the app).
#[derive(clap::Args)]
struct AgentRunArgs {
    /// The run's id, for logs.
    #[arg(long)]
    run: String,
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
}

/// `salsa broker`: fd 3 is its channel to the supervisor.
#[derive(clap::Args)]
struct BrokerArgs {
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
    /// nvenc or software.
    #[arg(long, value_parser = ["nvenc", "software"])]
    backend: String,
    /// The CUDA device.
    #[arg(long, default_value_t = 0)]
    device: u32,
    /// The NVIDIA driver's libraries ([gpu] driver_dir), for the sandbox's rules.
    #[arg(long)]
    driver_dir: Option<std::path::PathBuf>,
    /// NVENC's preset, p1 to p7.
    #[arg(long)]
    preset: Option<String>,
}

/// `salsa dialer`: fd 3 is its channel to the supervisor.
#[derive(clap::Args)]
struct DialerArgs {
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
    /// salsa serve's listening address: the dialer never connects to it.
    #[arg(long, value_name = "ADDR")]
    own: SocketAddr,
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// salsa serve's state directory: the inventory's salsa.db, read-only.
    #[arg(long, value_name = "DIR")]
    state_dir: PathBuf,
    /// Allows loopback destinations.
    #[arg(long)]
    dev: bool,
}

/// `salsa edge`: fd 3 is the listener, fd 4 the control channel to the supervisor, and fd 5 the
/// channel to the keys process.
#[derive(clap::Args)]
struct EdgeArgs {
    /// The supervisor's pid.
    #[arg(long)]
    parent: u32,
    #[arg(long, value_name = "DIR")]
    state_dir: PathBuf,
    /// Serve the web client from DIR instead of the one built in.
    #[arg(long, value_name = "DIR")]
    web_root: Option<PathBuf>,
    #[arg(long, value_name = "MS")]
    first_frame_timeout: u64,
    #[arg(long, value_name = "MS")]
    session_linger: u64,
    #[arg(long, value_name = "MS")]
    lease_idle: u64,
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Login mode's public URL.
    #[arg(long, value_name = "URL")]
    public_url: Option<String>,
    #[arg(long)]
    dev: bool,
    /// Whether fd 7 is the UDP socket, and whether to serve QUIC on it.
    #[arg(long, value_enum, value_name = "MODE")]
    webtransport: WebTransportMode,
    /// Set by salsa serve on an edge it starts in a dead one's place: it is offered the sessions
    /// that one kept before it is ready.
    #[arg(long, hide = true)]
    restarted: bool,
    /// salsa serve --container: plain HTTP beyond loopback, to the container's host alone.
    #[arg(long)]
    container: bool,
    /// salsa serve --acme: the ACME directory's URL, which gives the public URL's certificate.
    #[arg(long, value_name = "URL")]
    acme: Option<String>,
    #[arg(long, value_name = "EMAIL", requires = "acme")]
    acme_email: Option<String>,
    #[arg(long, value_name = "FILE", requires = "acme")]
    acme_ca_file: Option<PathBuf>,
}

/// `--webtransport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum WebTransportMode {
    On,
    Off,
    Blackhole,
}

#[derive(clap::Args)]
struct ServeArgs {
    /// Development mode: no sign-in (the browser is the dev user), the dev API and endpoints,
    /// loopback addresses only.
    #[arg(long)]
    dev: bool,
    /// The URL browsers use, such as https://salsa.example.com, or http://localhost:8443 with a
    /// loopback --listen, for this machine alone. The OIDC redirect URI is
    /// URL/auth/oidc/callback, and its host, a domain name, is the passkeys' relying party ID.
    /// Required without --dev.
    #[arg(long, value_name = "URL", env = "SALSA_PUBLIC_URL")]
    public_url: Option<String>,
    /// The address to listen on. Port 0 picks a free port. --dev listens on loopback addresses
    /// only.
    #[arg(long, value_name = "ADDR", default_value = "127.0.0.1:8443")]
    listen: SocketAddr,
    /// Where state lives: salsa.db (the inventory, users and sessions) and the TLS certificate
    /// [default: $XDG_STATE_HOME/salsa, else ~/.local/state/salsa].
    #[arg(long, value_name = "DIR")]
    state_dir: Option<PathBuf>,
    /// Serve the web client from DIR, a Vite build (app/index.html and app/assets/), instead of
    /// the one built into this binary: for developing the web client.
    #[arg(long, value_name = "DIR")]
    web_root: Option<PathBuf>,
    /// How long a session's new connection from the browser may take to send its first message,
    /// in milliseconds.
    #[arg(long, value_name = "MS", default_value_t = 5000)]
    first_frame_timeout: u64,
    /// The config file (TOML). With --dev, its [[target]] tables provision the inventory;
    /// without --dev: the identity provider ([oidc]) and the rest; without it, people sign in
    /// with passkeys.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// How long a session with no connected viewers lives before it ends, in milliseconds.
    /// A dropped connection leaves its viewer slot open for resume meanwhile.
    #[arg(long, value_name = "MS", default_value_t = 60_000)]
    session_linger: u64,
    /// How long a person who took an agent's session over may send it no input before it goes
    /// back to the agent, in milliseconds; 0 never hands it back on its own.
    #[arg(long, value_name = "MS", default_value_t = 600_000)]
    lease_idle: u64,
    /// WebTransport, over QUIC on the UDP port of --listen's number: on, or off for a front end
    /// that passes only TCP. blackhole, with --dev only, binds the socket and never reads it, as
    /// behind a firewall that drops UDP.
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        default_value = "on",
        env = "SALSA_WEBTRANSPORT"
    )]
    webtransport: WebTransportMode,
    /// Join an instance as a new node, with a token from `salsa node token` on one of its nodes
    /// (good once, for an hour): the instance's keys go into the state directory, which must be a
    /// new one, before the node starts. --config is the instance's config file, whose [store]
    /// path or url names its store.
    #[arg(long, value_name = "TOKEN", conflicts_with = "instance_file")]
    join: Option<String>,
    /// Start from the instance's file (salsa node file): a new state directory becomes a node of
    /// the instance with nothing typed, its keys from the store sealed under the file, or, on a
    /// store with no instance yet, made by this node for the others. A state directory that holds
    /// the instance's keys already starts as before. --config is the instance's config file,
    /// whose [store] names its store. The file is as good as the instance's keys: give it as a
    /// secret (a Docker secret, a mounted file).
    #[arg(long, value_name = "FILE", env = "SALSA_INSTANCE_FILE")]
    instance_file: Option<PathBuf>,
    /// Salsa runs in a container, whose runtime publishes its port (the image's command): an
    /// http://localhost public URL is served on any --listen, to the container's host alone
    /// (connections from loopback, the container's gateway, as Docker forwards the host's, or the
    /// container's own address, as rootless Podman does); an https one needs [tls].
    #[arg(long)]
    container: bool,
    /// Get the public URL's certificate from an ACME server, and renew it while serving, in place
    /// of [tls]'s files: letsencrypt, letsencrypt-staging (certificates no browser trusts, for
    /// trying things), or a directory's https URL. The server checks the name on its port 443
    /// (the tls-alpn-01 challenge), which must reach this listener. Not for a node of a cluster.
    #[arg(long, value_name = "DIRECTORY", env = "SALSA_ACME")]
    acme: Option<String>,
    /// The ACME account's contact, for the ACME server's mail about it (optional).
    #[arg(long, value_name = "EMAIL", env = "SALSA_ACME_EMAIL")]
    acme_email: Option<String>,
    /// The certificates to trust for a private ACME server's own TLS (step-ca's), beside the web
    /// PKI's.
    #[arg(long, value_name = "FILE", env = "SALSA_ACME_CA_FILE")]
    acme_ca_file: Option<PathBuf>,
    /// Keep the log, which goes to standard error, from growing without end: once its file is over
    /// N megabytes, what it holds moves to FILE.1, in place of the one there. For a log that nothing
    /// else rotates: standard error must be a file opened to append (2>>FILE).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=100_000))]
    log_max_mb: Option<u64>,
    /// The settings the environment gave, where no flag did: the log names
    /// them at the start, and an error names the variable of a wrong one.
    #[arg(skip)]
    from_env: Vec<FromEnv>,
}

/// A setting of `salsa serve` that its environment gave: a container's `-e`, or
/// Compose's `environment:`, in place of a command retyped. No variable takes a secret, since
/// `docker inspect` shows a container's environment to anyone who may run it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FromEnv {
    /// The flag's long name, without its dashes.
    flag: String,
    var: String,
    value: String,
}

impl ServeArgs {
    /// Parses `matches`, noting which settings the environment gave.
    fn from_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let mut args = Self::from_arg_matches(matches)?;
        let command = <Self as clap::Args>::augment_args(clap::Command::new("serve"));
        args.from_env = command
            .get_arguments()
            .filter(|arg| {
                matches.value_source(arg.get_id().as_str())
                    == Some(clap::parser::ValueSource::EnvVariable)
            })
            .filter_map(|arg| {
                let var = arg.get_env()?.to_string_lossy().into_owned();
                let value = std::env::var_os(&var)?.to_string_lossy().into_owned();
                Some(FromEnv {
                    flag: arg.get_long()?.to_owned(),
                    var,
                    value,
                })
            })
            .collect();
        Ok(args)
    }

    /// clap's error for a value it refuses names the flag, though the environment gave the value:
    /// this names the variable instead (`invalid value 'x' for 'SALSA_WEBTRANSPORT'`), when
    /// `argv` is salsa serve's and doesn't give the flag.
    fn name_env(mut e: clap::Error, argv: impl IntoIterator<Item = OsString>) -> clap::Error {
        use clap::error::{ContextKind, ContextValue};
        let argv: Vec<OsString> = argv.into_iter().collect();
        let Some(ContextValue::String(refused)) = e.get(ContextKind::InvalidArg) else {
            return e;
        };
        if argv.get(1).is_none_or(|a| a != "serve") {
            return e;
        }
        let command = <Self as clap::Args>::augment_args(clap::Command::new("serve"));
        let var = command.get_arguments().find_map(|arg| {
            let flag = format!("--{}", arg.get_long()?);
            let ours = refused == &flag || refused.starts_with(&format!("{flag} "));
            let given = argv.iter().any(|a| {
                a.to_str()
                    .is_some_and(|a| a == flag || a.starts_with(&format!("{flag}=")))
            });
            (ours && !given).then(|| arg.get_env().map(|v| v.to_string_lossy().into_owned()))?
        });
        if let Some(var) = var {
            e.insert(ContextKind::InvalidArg, ContextValue::String(var));
        }
        e
    }

    /// What gave the setting of `flag`, as a person would give it again: `--public-url VALUE`,
    /// or `SALSA_PUBLIC_URL=VALUE` when the environment gave it.
    fn given(&self, flag: &str, value: &str) -> String {
        let name = self.named(flag);
        if name.starts_with("--") {
            format!("{name} {value}")
        } else {
            format!("{name}={value}")
        }
    }

    /// The name of what gave the setting of `flag`: `--public-url`, or `SALSA_PUBLIC_URL`.
    fn named(&self, flag: &str) -> String {
        match self.from_env.iter().find(|s| s.flag == flag) {
            Some(s) => s.var.clone(),
            None => format!("--{flag}"),
        }
    }
}

/// `salsa licences [NAME]`: the texts built into this binary, to stdout. A pipe that closes early
/// (`| head`) ends it quietly.
fn licences(name: Option<&str>) -> ExitCode {
    use std::io::Write;
    let text = match name {
        None => salsa_notices::all(),
        Some(name) => match salsa_notices::text(name) {
            Some(text) => text,
            None => {
                eprintln!(
                    "salsa licences: no {name}: it prints {}",
                    salsa_notices::NAMES.join(", ")
                );
                return ExitCode::FAILURE;
            }
        },
    };
    match std::io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("salsa licences: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    // salsa serve and its processes parse their own arguments alone (ProcessCli says why).
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| PROCESSES.iter().any(|c| a == *c))
    {
        let parsed = ProcessCli::command().try_get_matches().and_then(|matches| {
            match matches.subcommand() {
                Some(("serve", serve)) => ServeArgs::from_matches(serve).map(Process::Serve),
                _ => ProcessCli::from_arg_matches(&matches).map(|cli| cli.command),
            }
        });
        return match parsed {
            Ok(process) => run(process.into(), None),
            Err(e) => usage_error(ServeArgs::name_env(e, std::env::args_os())),
        };
    }
    // The matches stay for `salsa gpu`, which refuses an nvenc-only option given with software.
    let matches = match Cli::command().try_get_matches() {
        Ok(m) => m,
        Err(e) => return usage_error(e),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => return usage_error(e),
    };
    run(cli.command, Some(&matches))
}

/// Runs `command`, given the whole command line's `matches` (none for salsa serve's processes).
fn run(command: Command, matches: Option<&clap::ArgMatches>) -> ExitCode {
    match command {
        Command::Exec(args) => cli::exec(&args, default_state_dir).emit(),
        Command::Job(args) => cli::job(&args, default_state_dir).emit(),
        Command::Headers(args) => cli::headers(&args, default_state_dir).emit(),
        Command::Fs(args) => fs::fs(&args, default_state_dir).emit(),
        Command::Sandbox(args) => {
            let stdin = std::io::stdin();
            let tty = std::io::IsTerminal::is_terminal(&stdin);
            sandbox::sandbox(&args, stdin.lock(), tty, default_state_dir).emit()
        }
        Command::Target(args) => admin::target(args, default_state_dir),
        Command::User(args) => admin::user(args, default_state_dir),
        Command::Import(args) => import::import(args, default_state_dir),
        Command::Provider(args) => provider::provider(args, default_state_dir),
        Command::Principal(args) => admin::principal(args, default_state_dir),
        Command::Client(args) => admin::client(args, default_state_dir),
        Command::Cert(args) => admin::cert(&args),
        Command::Ca(args) => admin::ca(args, default_state_dir),
        Command::Secret(args) => admin::secret(args, default_state_dir),
        Command::Template(args) => admin::template(args, default_state_dir),
        Command::Policy(args) => admin::policy(args, default_state_dir),
        Command::Agent(args) => kills::agent(args, default_state_dir),
        Command::Node(args) => node::node(args, default_state_dir),
        Command::Rdp(args) => rdp::rdp(args, default_state_dir),
        Command::Store(args) => store::store(args, default_state_dir),
        Command::Gpu(args) => match matches {
            Some(matches) => gpu::gpu(args, matches),
            None => unreachable!("salsa gpu is parsed with the whole command line"),
        },
        Command::Recording(args) => {
            // An export starts `salsa replay`, which refuses to run with fds it wasn't given, and
            // a parent (a terminal, an IDE, a CI runner) can leave fds open without close-on-exec.
            // Nothing owns an fd above stdio yet, so they are dropped first, as `salsa serve` does.
            if let Err(e) = salsa_edge::session::close_inherited_fds(&[]) {
                eprintln!("salsa recording: closing inherited fds: {e}");
                return ExitCode::FAILURE;
            }
            recording::recording(args, default_state_dir)
        }
        Command::Anchor(args) => anchors::anchor(args, default_state_dir),
        Command::Audit(args) => anchors::audit(args, default_state_dir),
        Command::Keys(args) => salsa_keys::main(
            salsa_keys::Options {
                parent: args.parent,
                state_dir: args.state_dir,
                shipped_clients: std::env::current_exe()
                    .ok()
                    .and_then(|exe| salsa_edge::config::shipped_clients(&exe)),
            },
            init_logging,
        ),
        Command::Routes(args) => admin::routes(args),
        Command::Mcp(args) => {
            init_logging();
            mcp::mcp(args, default_state_dir)
        }
        Command::AgentGuide => {
            print!("{AGENT_GUIDE}");
            ExitCode::SUCCESS
        }
        Command::WindowReader => {
            print!("{WINDOW_READER}");
            ExitCode::SUCCESS
        }
        Command::SeccompProfile => {
            print!("{SECCOMP_PROFILE}");
            ExitCode::SUCCESS
        }
        Command::Healthcheck(args) => health::healthcheck(&args),
        Command::Licences { name } => licences(name.as_deref()),
        Command::Version => {
            println!("salsa {VERSION}");
            println!("{}", web_client_line(salsa_web::totals()));
            if let Some(commit) = COMMIT {
                println!("commit: {commit}");
            }
            ExitCode::SUCCESS
        }
        Command::Adapter(args) => salsa_adapter::main(salsa_adapter::Args {
            session: args.session,
            parent: args.parent,
            recording: args.recording,
        }),
        Command::Frame(args) => salsa_frame::main(salsa_frame::Args {
            session: args.session,
            parent: args.parent,
        }),
        Command::Replay(args) => salsa_frame::replay::main(salsa_frame::replay::Args {
            recording: args.recording,
            parent: args.parent,
        }),
        Command::Encode(args) => salsa_encode::main(salsa_encode::Args {
            session: args.session,
            parent: args.parent,
        }),
        Command::Broker(args) => salsa_broker::main(salsa_broker::Args {
            parent: args.parent,
            backend: salsa_ipc::control::GpuBackend::parse(&args.backend)
                .expect("clap checks the backend"),
            device: args.device,
            driver_dir: args.driver_dir,
            preset: args.preset,
        }),
        Command::Edge(args) => edge(args),
        Command::AgentRun(args) => salsa_edge::runner::main(
            salsa_edge::runner::Options {
                parent: args.parent,
                run: args.run,
            },
            init_logging,
        ),
        Command::Dialer(args) => salsa_edge::dialer::main(
            salsa_edge::dialer::Options {
                parent: args.parent,
                own: args.own,
                config: args.config,
                state_dir: args.state_dir,
                dev: args.dev,
            },
            init_logging,
        ),
        Command::Serve(args) => {
            // First: run again with malloc's heap kept off huge pages, which glibc reads only as a
            // process starts (serve_tunables says why). The same pid and fds, and its own path,
            // which names the process (`/proc/self/exe` would name it `exe`); an exec that fails
            // returns, and serve goes on as it is.
            let reexec =
                salsa_supervisor::serve_tunables(std::env::var_os("GLIBC_TUNABLES").as_deref())
                    .map(|tunables| {
                        let mut argv = std::env::args_os();
                        match std::env::current_exe() {
                            Ok(exe) => std::process::Command::new(exe)
                                .arg0(argv.next().unwrap_or_else(|| "salsa".into()))
                                .args(argv)
                                .env("GLIBC_TUNABLES", tunables)
                                .exec(),
                            Err(e) => e,
                        }
                    });
            // Before anything else: no thread exists yet, and nothing owns an fd above stdio. The
            // sockets a service manager passed (socket activation) are kept, and owned at once.
            let activated = salsa_supervisor::activation::fds(
                std::env::var_os("LISTEN_PID").as_deref(),
                std::env::var_os("LISTEN_FDS").as_deref(),
                std::process::id(),
            );
            let inherited =
                salsa_edge::session::close_inherited_fds(activated.as_deref().unwrap_or_default());
            let activated = activated.and_then(|fds| {
                salsa_ipc::inherit::claim(&fds)
                    .map_err(|e| format!("taking the sockets passed in LISTEN_FDS: {e}"))
                    .and_then(salsa_supervisor::activation::Inherited::sort)
            });
            if let Err(e) = check_serve_flags(&args) {
                eprintln!("salsa serve: {e}");
                return ExitCode::from(2);
            }
            // What would otherwise fail later, deep in a child's log, or serve what nobody can
            // reach: said at once, with the reason and what to change.
            if let Err(e) = check_container_tls(&args).and_then(|()| check_acme(&args)) {
                eprintln!("salsa serve: {e}");
                return ExitCode::from(2);
            }
            let writable = state_dir(&args)
                .map_err(|e| format!("{e:#}"))
                .and_then(|dir| check_state_dir_writable(&dir, args.container));
            if let Err(e) = writable {
                eprintln!("salsa serve: {e}");
                return ExitCode::FAILURE;
            }
            // The instance's keys first, from the token, before anything reads the
            // state directory.
            if let Some(token) = &args.join {
                let joined = state_dir(&args)
                    .and_then(|dir| node::join(&dir, args.config.as_deref(), token));
                match joined {
                    Ok(files) => eprintln!(
                        "salsa serve: joined the instance: {} written; the vault comes from the \
                         store",
                        files.join(", ")
                    ),
                    Err(e) => {
                        eprintln!("salsa serve: --join: {e:#}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            // The same, from the instance's file.
            if let Some(file) = &args.instance_file {
                let started = state_dir(&args)
                    .and_then(|dir| node::from_file(&dir, args.config.as_deref(), file));
                match started {
                    Ok(node::FromFile::Made(_)) => eprintln!(
                        "salsa serve: made a new instance from {}: its keys are in the state \
                         directory, and in the store sealed under the file, for the nodes \
                         started from it",
                        file.display()
                    ),
                    Ok(node::FromFile::Joined(files)) => eprintln!(
                        "salsa serve: joined the instance from {}: {} written; the vault comes \
                         from the store",
                        file.display(),
                        files.join(", ")
                    ),
                    Ok(node::FromFile::Kept { replaced_at: None }) => {}
                    Ok(node::FromFile::Kept {
                        replaced_at: Some(at),
                    }) => eprintln!(
                        "salsa serve: {} was replaced at {} by a newer instance file: this node \
                         holds the keys and starts, but a new node given it is refused. Give the \
                         nodes the file as it is now",
                        file.display(),
                        salsa_control::store::rfc3339(at)
                    ),
                    Err(e) => {
                        eprintln!("salsa serve: {}: {e:#}", args.named("instance-file"));
                        return ExitCode::FAILURE;
                    }
                }
            }
            // [cgroups], [gpu] and [compartments], which salsa serve reads itself, before it
            // binds or starts anything.
            let checked = state_dir(&args)
                .map_err(|e| format!("{e:#}"))
                .and_then(|dir| {
                    let text = args
                        .config
                        .as_deref()
                        .and_then(|path| std::fs::read_to_string(path).ok());
                    salsa_edge::config::serve::check(
                        text.as_deref(),
                        &dir,
                        &salsa_edge::config::serve::System,
                        args.dev,
                    )
                });
            let checked = match checked {
                Ok(checked) => checked,
                Err(e) => {
                    eprintln!("salsa serve: {e}");
                    return ExitCode::FAILURE;
                }
            };
            // Before anything binds, starts or appends to the state directory, and after every
            // refusal above, which leaves the directory as it was. Held until this process ends.
            let lock = match state_dir(&args)
                .map_err(|e| format!("{e:#}"))
                .and_then(|dir| lock_state_dir(&dir, args.container))
            {
                Ok(lock) => lock,
                Err(e) => {
                    eprintln!("salsa serve: {e}");
                    return ExitCode::FAILURE;
                }
            };
            init_logging();
            if let Ok(dir) = state_dir(&args) {
                let removed = lock.as_ref().map(|_| backup::remove_left(&dir));
                for left in removed.unwrap_or_default() {
                    tracing::info!(
                        "removed {}, the copy of the store that a backup cut short left",
                        left.display()
                    );
                }
                for left in backup::older_left(&dir) {
                    tracing::warn!("{left}");
                }
            }
            // What a container's -e set, where its log shows it.
            if !args.from_env.is_empty() {
                let given: Vec<String> = args
                    .from_env
                    .iter()
                    .map(|s| format!("{}={} (--{})", s.var, s.value, s.flag))
                    .collect();
                tracing::info!("settings from the environment: {}", given.join(", "));
            }
            if let Some(e) = reexec {
                tracing::warn!(
                    "running again with {}: {e}",
                    salsa_supervisor::MALLOC_TUNABLES
                );
            }
            match inherited {
                Ok(fds) if fds.is_empty() => {}
                Ok(fds) => tracing::info!(?fds, "closed fds inherited from the parent"),
                Err(e) => {
                    tracing::error!("closing inherited fds: {e}");
                    eprintln!("salsa serve: closing inherited fds: {e}");
                    return ExitCode::FAILURE;
                }
            }
            let activated = match activated {
                Ok(activated) => activated,
                Err(e) => {
                    tracing::error!("{e}");
                    eprintln!("salsa serve: {e}");
                    return ExitCode::FAILURE;
                }
            };
            // The store as it was, before the edge moves an older one to this schema: with no backup
            // of it, it isn't moved.
            let kept = state_dir(&args).and_then(|dir| {
                admin::use_serve_store(&dir, args.config.as_deref());
                opened::keep_before_move(&dir, |said| tracing::info!("{said}"))
            });
            if let Err(e) = kept {
                tracing::error!("{e:#}");
                eprintln!("salsa serve: {e:#}");
                return ExitCode::FAILURE;
            }
            match serve_options(args, checked) {
                Ok(options) => salsa_supervisor::serve(options, activated),
                Err(e) => {
                    tracing::error!("{e:#}");
                    eprintln!("salsa serve: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

/// A command-line error. `exec`, `job` and `fs` report theirs as `salsa: MESSAGE` with status 125, so a
/// usage error is never mistaken for the remote command's status; the rest keep clap's.
fn usage_error(e: clap::Error) -> ExitCode {
    use clap::error::ErrorKind;
    let ours = std::env::args()
        .nth(1)
        .is_some_and(|a| a == "exec" || a == "job" || a == "fs");
    if !ours || matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        e.exit();
    }
    let text = e.render().to_string();
    let message = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("invalid arguments")
        .trim_start_matches("error: ");
    cli::Rendered::failed(&format!(
        "{message} (see salsa {} --help)",
        std::env::args().nth(1).unwrap_or_default()
    ))
    .emit()
}

/// Logs go to stderr. stdout carries only the startup line.
fn init_logging() {
    init_logging_with(false);
}

/// [`init_logging`], and with `flight` the edge's flight recorder beside the log:
/// each session's events at debug and above from Salsa's own code, whatever the log's level.
fn init_logging_with(flight: bool) {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;
    let mut filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    // webauthn-rs logs challenges, credentials and public keys at debug and trace, and a normal
    // registration at error: the edge logs each ceremony's outcome itself.
    for quiet in [
        "webauthn_rs=off",
        "webauthn_rs_core=off",
        "webauthn_rs_proto=off",
        // A browser that goes away without closing its session (a tab closed, a page reloaded)
        // is a warning to web-transport-quinn, and to Salsa a connection that dropped, which
        // the edge logs itself at debug.
        "web_transport_quinn=error",
    ] {
        filter = filter.add_directive(quiet.parse().expect("a valid directive"));
    }
    let log = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_filter(filter);
    let flight = flight.then(|| {
        salsa_edge::flight::FlightLayer.with_filter(
            tracing_subscriber::filter::Targets::new().with_target("salsa", tracing::Level::DEBUG),
        )
    });
    tracing_subscriber::registry().with(log).with(flight).init();
}

fn default_state_dir() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(
            std::env::var_os("HOME").context("neither XDG_STATE_HOME nor HOME is set")?,
        )
        .join(".local/state"),
    };
    Ok(base.join("salsa"))
}

/// `salsa serve`'s flag rules: `--public-url`
/// is required without `--dev` and refused with it, and its host is a domain name. Login mode
/// listens on any address; `--dev` on loopback addresses only.
fn check_serve_flags(args: &ServeArgs) -> Result<(), String> {
    // Before the mode's own rules: without --dev this flag is wrong whatever else is given.
    if args.webtransport == WebTransportMode::Blackhole && !args.dev {
        return Err(format!(
            "{} needs --dev",
            args.given("webtransport", "blackhole")
        ));
    }
    match (&args.public_url, args.dev) {
        (None, false) => {
            return Err(
                "salsa serve needs --public-url (or SALSA_PUBLIC_URL), the URL browsers use: \
                 --public-url http://localhost:8443 for this machine alone, or a name of this \
                 host's, such as --public-url https://salsa.example.com"
                    .into(),
            );
        }
        (Some(_), true) => {
            return Err(format!(
                "{} is for login mode: --dev serves without sign-in",
                args.named("public-url")
            ));
        }
        (Some(url), false) => {
            // Plain HTTP only where nothing but this machine reaches it: a
            // browser counts http://localhost as a secure context, so passkeys work there. In a
            // container the listener can't be loopback for the published port to reach it: the
            // edge then serves the host alone.
            if public_url(url)
                .map_err(|why| format!("{} {why}", args.named("public-url")))?
                .starts_with("http:")
                && !args.listen.ip().is_loopback()
                && !args.container
            {
                return Err(format!(
                    "{} {url:?} is plain HTTP, which salsa serve allows only on a loopback \
                     --listen, and {} isn't one: serve https beyond this machine",
                    args.named("public-url"),
                    args.listen
                ));
            }
        }
        (None, true) => {}
    }
    if args.dev && args.container {
        return Err(
            "--container is for login mode: --dev serves this machine's loopback alone".into(),
        );
    }
    if args.dev && !args.listen.ip().is_loopback() {
        return Err(format!(
            "salsa serve --dev refuses to listen on {}, which isn't a loopback address: only \
             login mode (without --dev) listens beyond loopback",
            args.listen
        ));
    }
    Ok(())
}

/// `--container` with an https public URL needs `[tls]`: without it, the edge serves its own
/// certificate, self-signed for localhost alone, which a browser refuses (passkeys with it).
fn check_container_tls(args: &ServeArgs) -> Result<(), String> {
    // --acme gets it instead ([`check_acme`]).
    let Some(url) = args
        .public_url
        .as_deref()
        .filter(|_| args.container && args.acme.is_none())
    else {
        return Ok(());
    };
    if !public_url(url)
        .map_err(|why| format!("{} {why}", args.named("public-url")))?
        .starts_with("https:")
    {
        return Ok(());
    }
    let tls = match &args.config {
        Some(path) => {
            Config::load_mode(path, Mode::Login)
                .map_err(|e| format!("{e:#}"))?
                .tls
        }
        None => None,
    };
    if tls.is_some() {
        return Ok(());
    }
    let config = args.config.as_deref().map_or_else(
        || "a config file (--config)".to_owned(),
        |path| path.display().to_string(),
    );
    Err(format!(
        "{} {url:?} is https, which in a container needs [tls] (a certificate for its name) in \
         {config}: without it, Salsa's certificate is a self-signed one for localhost, which \
         browsers refuse, and passkeys with it. Give [tls], or {} for a certificate from \
         Let's Encrypt, or use {}, for a browser on the container's host alone",
        args.named("public-url"),
        args.given("acme", "letsencrypt"),
        args.given("public-url", "http://localhost:PORT")
    ))
}

/// `--acme`: login mode's https public URL, whose name an ACME server can
/// reach, in place of `[tls]`. A node of a cluster keeps its certificate from `[tls]`'s files:
/// each node would order its own, and the ACME server's check reaches whichever node the front
/// sends it to.
fn check_acme(args: &ServeArgs) -> Result<(), String> {
    let Some(value) = &args.acme else {
        return match (&args.acme_email, &args.acme_ca_file) {
            (None, None) => Ok(()),
            (Some(_), _) => Err(format!(
                "{} goes with --acme (SALSA_ACME)",
                args.named("acme-email")
            )),
            (_, Some(_)) => Err(format!(
                "{} goes with --acme (SALSA_ACME)",
                args.named("acme-ca-file")
            )),
        };
    };
    let acme = args.named("acme");
    salsa_edge::acme::directory(value).map_err(|why| format!("{acme} {why}"))?;
    if let Some(email) = &args.acme_email {
        salsa_edge::acme::email(email)
            .map_err(|why| format!("{} {why}", args.named("acme-email")))?;
    }
    let Some(url) = args.public_url.as_deref().filter(|_| !args.dev) else {
        return Err(format!(
            "{acme} is for login mode's https public URL, not --dev"
        ));
    };
    let url = public_url(url).map_err(|why| format!("{} {why}", args.named("public-url")))?;
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    if url.starts_with("http:") {
        return Err(format!(
            "{acme} gets a certificate for an https public URL, and {} {url:?} is plain HTTP",
            args.named("public-url")
        ));
    }
    if host == "localhost" || host.ends_with(".localhost") || !host.contains('.') {
        return Err(format!(
            "{acme} needs a public URL whose name an ACME server reaches, and {host} isn't one: \
             give a DNS name of this host's, such as {}",
            args.given("public-url", "https://salsa.example.com")
        ));
    }
    let cluster = |what: &str| {
        format!(
            "{acme} is for one server, and {what} makes this a node of a cluster, which serves \
             the certificate in [tls]'s files, the same on every node: each node would order \
             its own, and the ACME server's check reaches whichever node the front sends it to"
        )
    };
    if args.join.is_some() {
        return Err(cluster("--join"));
    }
    if args.instance_file.is_some() {
        return Err(cluster(&args.named("instance-file")));
    }
    if let Some(path) = &args.config {
        let config = Config::load_mode(path, Mode::Login).map_err(|e| format!("{e:#}"))?;
        if config.tls.is_some() {
            return Err(format!(
                "{acme} and [tls] in {} each give the certificate: remove one of them",
                path.display()
            ));
        }
        if matches!(
            config.store.location,
            Some(salsa_control::store::Location::Postgres(_))
        ) {
            return Err(cluster("[store] url"));
        }
    }
    Ok(())
}

/// Takes the state directory for this server ([`ServeLock`]), making it if it isn't there: refused
/// while another runs on it. A file system without locks (some network ones) is said, and served
/// on, as nothing there can tell.
fn lock_state_dir(dir: &Path, container: bool) -> Result<Option<ServeLock>, String> {
    node::make_dir(dir).map_err(|e| format!("{e:#}"))?;
    match ServeLock::take(dir) {
        Ok(Some(lock)) => Ok(Some(lock)),
        Ok(None) => Err(format!(
            "a salsa serve already runs on the state directory {}, and two at once would damage \
             its anchor log: {}",
            dir.display(),
            if container {
                "stop it first (docker ps shows the containers that run), or give this one a \
                 volume of its own"
            } else {
                "stop it first (ps -C salsa shows it), or give this one a directory of its own \
                 (--state-dir)"
            }
        )),
        Err(e) => {
            eprintln!(
                "salsa serve: {e:#}: nothing keeps a second salsa serve off this state directory, \
                 so run only one"
            );
            Ok(None)
        }
    }
}

/// A state directory that exists must be one this user can write: otherwise the keys process and
/// the edge fail as they start, each with a line of its own.
fn check_state_dir_writable(dir: &std::path::Path, container: bool) -> Result<(), String> {
    use nix::unistd::{AccessFlags, Gid, Uid, access};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = match std::fs::metadata(dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("the state directory {}: {e}", dir.display())),
    };
    if !meta.is_dir() {
        return Err(format!(
            "the state directory {} isn't a directory",
            dir.display()
        ));
    }
    let why = match access(dir, AccessFlags::W_OK | AccessFlags::X_OK) {
        Ok(()) => return Ok(()),
        Err(nix::errno::Errno::EROFS) => "is on a read-only file system".to_owned(),
        Err(e) => format!(
            "belongs to uid {} (gid {}, mode {:04o}), and salsa serve runs as uid {} (gid {}): \
             {}",
            meta.uid(),
            meta.gid(),
            meta.permissions().mode() & 0o7777,
            Uid::current(),
            Gid::current(),
            e.desc()
        ),
    };
    let fix = if container {
        format!(
            "use a volume Docker makes (-v salsa:/var/lib/salsa), which the image gives its user, \
             or a host directory that uid {} owns (sudo chown {}:{} DIR)",
            Uid::current(),
            Uid::current(),
            Gid::current()
        )
    } else {
        "give it to this user (chown), or run salsa serve as its owner".to_owned()
    };
    Err(format!(
        "the state directory {} isn't writable: it {why}; {fix}",
        dir.display()
    ))
}

/// `--public-url`: `https`, with a host that is a domain name (the passkeys' relying party ID,
/// which can't be an IP address), no userinfo, query or fragment, and no path but `/`; or
/// `http://localhost[:PORT]`, plain HTTP on this machine alone, which [`check_serve_flags`] allows
/// only on a loopback `--listen`. It is kept without a trailing slash.
///
/// Its error is the value and what is wrong with it: the caller names what gave it.
pub(crate) fn public_url(url: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("{url:?} {why}"));
    let Ok(parsed) = url::Url::parse(url) else {
        return bad("isn't a URL");
    };
    match parsed.scheme() {
        "https" => {}
        "http" if parsed.host() == Some(url::Host::Domain("localhost")) => {}
        _ => {
            return bad("must be an https URL, or http://localhost[:PORT] for this machine alone");
        }
    }
    match parsed.host() {
        None | Some(url::Host::Domain("")) => return bad("has no host"),
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => {
            return bad(
                "must name a host, not an IP address: the host is the passkeys' relying party ID",
            );
        }
        Some(url::Host::Domain(_)) => {}
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return bad("may not have userinfo");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return bad("may not have a query or a fragment");
    }
    if parsed.path() != "/" {
        return bad("may not have a path");
    }
    Ok(parsed.origin().ascii_serialization())
}

/// `salsa version`'s second line: the built-in web client's count of files
/// and bytes, or that there is none.
fn web_client_line((files, bytes): (usize, u64)) -> String {
    if files == 0 {
        "web client: none (build it with just release)".to_owned()
    } else {
        format!("web client: built in ({files} files, {bytes} bytes)")
    }
}

/// `salsa serve`'s state directory: `--state-dir`, or the default.
fn state_dir(args: &ServeArgs) -> Result<PathBuf> {
    match &args.state_dir {
        Some(dir) => Ok(dir.clone()),
        None => default_state_dir(),
    }
}

/// What the supervisor needs: `salsa serve`'s flags, passed on to the edge and the dialer, which
/// parse the config themselves; and the session classes' limits and privileged mode, from the
/// tables `salsa serve` checked.
fn serve_options(
    args: ServeArgs,
    checked: salsa_edge::config::serve::Serve,
) -> Result<salsa_supervisor::ServeOptions> {
    let salsa_edge::config::serve::Serve {
        classes,
        compartments,
        gpu,
    } = checked;
    let state_dir = state_dir(&args)?;
    let mut edge_args: Vec<OsString> = vec![
        "--state-dir".into(),
        state_dir.clone().into(),
        "--first-frame-timeout".into(),
        args.first_frame_timeout.to_string().into(),
        "--session-linger".into(),
        args.session_linger.to_string().into(),
        "--lease-idle".into(),
        args.lease_idle.to_string().into(),
    ];
    // Only when given: without it, the edge serves the web client built into this binary.
    if let Some(web_root) = args.web_root {
        edge_args.extend(["--web-root".into(), web_root.into()]);
    }
    let keys_args: Vec<OsString> = vec!["--state-dir".into(), state_dir.clone().into()];
    let mut dialer_args: Vec<OsString> = vec!["--state-dir".into(), state_dir.clone().into()];
    if let Some(config) = args.config.clone() {
        // The children run in this directory, so a relative path still names the file.
        edge_args.extend(["--config".into(), config.clone().into()]);
        dialer_args.extend(["--config".into(), config.into()]);
    }
    if args.dev {
        edge_args.push("--dev".into());
        dialer_args.push("--dev".into());
    }
    if args.container {
        edge_args.push("--container".into());
    }
    if let Some(acme) = &args.acme {
        let directory = salsa_edge::acme::directory(acme).map_err(|why| anyhow::anyhow!(why))?;
        edge_args.extend(["--acme".into(), directory.as_str().into()]);
        if let Some(email) = &args.acme_email {
            edge_args.extend(["--acme-email".into(), email.into()]);
        }
        if let Some(ca_file) = &args.acme_ca_file {
            edge_args.extend(["--acme-ca-file".into(), ca_file.into()]);
        }
    }
    let mut plain_http = false;
    let mut host = None;
    if let Some(url) = &args.public_url {
        let url = public_url(url).map_err(|why| anyhow::anyhow!("the public URL {why}"))?;
        plain_http = url.starts_with("http:");
        host = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        edge_args.extend(["--public-url".into(), url.into()]);
    }
    Ok(salsa_supervisor::ServeOptions {
        program: std::env::current_exe().context("finding this executable")?,
        listen: args.listen,
        plain_http,
        webtransport: match args.webtransport {
            WebTransportMode::On => salsa_supervisor::WebTransport::On,
            WebTransportMode::Off => salsa_supervisor::WebTransport::Off,
            WebTransportMode::Blackhole => salsa_supervisor::WebTransport::Blackhole,
        },
        edge_args,
        dialer_args,
        keys_args,
        version: VERSION.to_owned(),
        classes,
        compartments,
        gpu,
        certificates: Some(salsa_supervisor::Certificates {
            state_dir,
            config: args.config,
            host,
            renew: renew_certificate,
        }),
        log: args
            .log_max_mb
            .map(salsa_supervisor::log_file::limit)
            .transpose()?,
    })
}

/// The supervisor's renewal of the edge's certificate ([`salsa_supervisor::Certificates`]): `[tls]`'s
/// as its files are now, else Salsa's own.
fn renew_certificate(
    from: &salsa_supervisor::Certificates,
    sha256: &str,
) -> Result<salsa_ipc::control::CertificateFiles, String> {
    let renew = || {
        let tls = match &from.config {
            Some(config) => salsa_edge::config::load_tls(config)?,
            None => None,
        };
        match tls {
            Some(files) => salsa_edge::tls::renew_configured(
                &from.state_dir,
                &files,
                from.host.as_deref(),
                sha256,
            ),
            None => salsa_edge::tls::renew_dev_cert(&from.state_dir, sha256),
        }
    };
    let (cert, key) = renew().map_err(|e: anyhow::Error| format!("{e:#}"))?;
    // The CLI's hint alone: the renewal goes on without it.
    if let Err(e) = salsa_edge::tls::ServedAt::renewed(&from.state_dir, &cert) {
        tracing::warn!(error = %format!("{e:#}"), "the renewed certificate isn't written down for the CLI");
    }
    Ok(salsa_ipc::control::CertificateFiles {
        cert,
        key: salsa_ipc::Secret::new(key.to_vec()),
    })
}

/// `salsa edge`: the supervisor's child that serves everything on the listener it inherits.
fn edge(args: EdgeArgs) -> ExitCode {
    use salsa_ipc::inherit;
    // fd 7 is the UDP socket for WebTransport, unless it is off.
    let inherited: &[i32] = match args.webtransport {
        WebTransportMode::Off => &[3, 4, 5, 6],
        WebTransportMode::On | WebTransportMode::Blackhole => &[3, 4, 5, 6, 7],
    };
    if let Err(e) = inherit::start(args.parent, inherited) {
        eprintln!("salsa edge: {e}");
        return ExitCode::FAILURE;
    }
    let fds = match inherit::claim(inherited) {
        Ok(fds) => fds,
        Err(e) => {
            eprintln!("salsa edge: taking the inherited fds: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging_with(true);
    raise_open_files();
    // `run_edge` works on copies, and these stay open until its error is logged: the supervisor
    // kills the edge once the control channel closes, which would lose the reason it failed.
    match run_edge(args, &fds) {
        Ok(()) => ExitCode::SUCCESS,
        // An admin removed this node: it said why as it found out.
        Err(e) if e.downcast_ref::<salsa_edge::cluster::Removed>().is_some() => {
            tracing::error!("{e:#}");
            ExitCode::from(salsa_ipc::EXIT_REMOVED)
        }
        Err(e) => {
            tracing::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

/// The edge holds a socket for each person's connection and each Salsa client's link: thousands,
/// where a service manager's default soft limit is 1,024 open files
/// (systemd's). It raises its own soft limit to the hard one, which the service manager sets.
fn raise_open_files() {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    match getrlimit(Resource::RLIMIT_NOFILE) {
        Ok((soft, hard)) if soft < hard => match setrlimit(Resource::RLIMIT_NOFILE, hard, hard) {
            Ok(()) => tracing::info!(from = soft, to = hard, "the edge's open files limit raised"),
            Err(e) => {
                tracing::warn!(soft, hard, error = %e, "the edge's open files limit not raised")
            }
        },
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "the edge's open files limit not read"),
    }
}

fn run_edge(args: EdgeArgs, fds: &[std::os::fd::OwnedFd]) -> Result<()> {
    let (listener, control, keys, egress, udp) = match fds {
        [listener, control, keys, egress] => (listener, control, keys, egress, None),
        [listener, control, keys, egress, udp] => (listener, control, keys, egress, Some(udp)),
        _ => anyhow::bail!("four fds, or five with the UDP socket"),
    };
    let listener = std::net::TcpListener::from(listener.try_clone()?);
    let udp = udp
        .map(|udp| udp.try_clone().map(std::net::UdpSocket::from))
        .transpose()?;
    let control = control.try_clone()?;
    let keys = keys.try_clone()?;
    let egress = egress.try_clone()?;
    let config = EdgeConfig {
        listen: listener.local_addr()?,
        state_dir: args.state_dir,
        web_files: salsa_edge::WebFiles(salsa_web::FILES),
        web_root: args.web_root,
        first_frame_timeout: Duration::from_millis(args.first_frame_timeout),
        session_linger: Duration::from_millis(args.session_linger),
        lease_idle: Duration::from_millis(args.lease_idle),
        dev: args.dev,
        server_version: VERSION.to_owned(),
        commit: COMMIT.map(str::to_owned),
        targets: match (&args.config, args.dev) {
            (Some(path), true) => Config::load_mode(path, Mode::Dev)?,
            (Some(path), false) => Config::load_mode(path, Mode::Login)?,
            // As with a file that says nothing: the client's builds that came with this binary.
            (None, true) => Config {
                client_downloads: std::env::current_exe()
                    .ok()
                    .and_then(|exe| salsa_edge::config::shipped_clients(&exe)),
                ..Config::default()
            },
            (None, false) => Config::login_without_file(),
        },
        public_url: args.public_url,
        webtransport: match args.webtransport {
            WebTransportMode::On => salsa_edge::WebTransport::On,
            WebTransportMode::Off => salsa_edge::WebTransport::Off,
            WebTransportMode::Blackhole => salsa_edge::WebTransport::Blackhole,
        },
        restarted: args.restarted,
        container: args.container,
        acme: match args.acme {
            Some(directory) => Some(salsa_edge::acme::Settings {
                directory: salsa_edge::acme::directory(&directory).map_err(anyhow::Error::msg)?,
                email: args.acme_email,
                ca_file: args.acme_ca_file,
            }),
            None => None,
        },
        ..EdgeConfig::default()
    };
    // Every file of the start, made and read while this is the only thread; then the sandbox,
    // before the runtime starts its workers and before anything a peer sends is read.
    let prepared = Edge::prepare(config, listener, udp)?;
    // tokio's worker count reads cgroup files, which the sandbox then refuses.
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let edge_config = prepared.config();
    let profile = salsa_edge::sandbox::edge_profile(
        &edge_config.state_dir,
        prepared.store_file().as_deref(),
        edge_config.web_root.as_deref(),
        &salsa_edge::sandbox::file_witnesses(&edge_config.targets),
        edge_config.targets.client_downloads.as_deref(),
    );
    match profile.and_then(|p| p.apply()) {
        Ok(applied) => applied.log(None),
        Err(e) => anyhow::bail!("the sandbox: {e}"),
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        // The store's calls run on the blocking pool, a few a second on an idle server and
        // now and then two at once: with tokio's ten seconds, the pool's second and third
        // threads ended and were started again a few times a minute for as long as the server
        // ran.
        .thread_keep_alive(BLOCKING_KEEP_ALIVE)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let control = salsa_ipc::IpcSocket::from_owned(control)?;
        let supervisor = salsa_edge::Supervisor::connect(control)
            .await
            .context("the control channel")?;
        // Before Ready: the keys process answers, and has the user CA.
        let keys_error = |e: String| anyhow::anyhow!("the keys process: {e}");
        let keys = salsa_ipc::IpcSocket::from_owned(keys).map_err(|e| keys_error(e.to_string()))?;
        let keys = salsa_edge::Keys::connect(keys).await.map_err(keys_error)?;
        // The dialer's egress: its hello waits for the first CIMD fetch.
        let egress = salsa_ipc::IpcSocket::from_owned(egress)?;
        // Before `Ready`, which the startup line waits for: from that line on, the supervisor's
        // SIGTERM stops the edge gracefully rather than killing it.
        let shutdown = shutdown_signal();
        let edge = Edge::start(prepared, supervisor, keys, Some(egress)).await?;
        match edge.serve(shutdown).await {
            // Planned maintenance: another edge adopts what this one kept. It leaves as a dead
            // edge does, with nothing of a shutdown to end what it handed over.
            Err(e) if e.is::<salsa_edge::HandedOver>() => std::process::exit(0),
            served => served,
        }
    })?;
    // Don't wait for stray tasks: shutdown has already given connections their grace period.
    runtime.shutdown_timeout(Duration::from_millis(100));
    Ok(())
}

/// Installs SIGTERM's and SIGINT's handlers now, not once it is first polled, so that neither
/// kills the process from this call on; completes on either.
fn shutdown_signal() -> impl std::future::Future<Output = ()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("installing a SIGTERM handler");
    let mut int = signal(SignalKind::interrupt()).expect("installing a SIGINT handler");
    async move {
        tokio::select! {
            _ = term.recv() => tracing::info!("SIGTERM received"),
            _ = int.recv() => tracing::info!("SIGINT received"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn startup_line(addr: SocketAddr) -> String {
        salsa_supervisor::startup_line(addr, true, false, VERSION)
    }

    /// The edge's handlers are installed when its shutdown signal is made, before it sends
    /// `Ready`, and not when `serve` first polls it: a SIGTERM in between (the supervisor stopped
    /// as soon as its startup line was out) stops the edge gracefully instead of killing it.
    #[tokio::test]
    async fn the_shutdown_signal_takes_a_sigterm_that_comes_before_it_is_polled() {
        let shutdown = shutdown_signal();
        nix::sys::signal::raise(nix::sys::signal::Signal::SIGTERM).unwrap();
        shutdown.await;
    }

    /// The policy's schema, which `salsa policy schema` prints for a policy's author, names only
    /// commands and flags this CLI has. A command is `salsa` and the words
    /// after it (`(salsa target add --tag)`), its subcommands' names and its flags, up to the
    /// first other word or a mark.
    #[test]
    fn the_policy_schema_names_only_commands_the_cli_has() {
        let comments: String = salsa_control::policy::SCHEMA
            .lines()
            .filter_map(|l| l.trim().strip_prefix("//"))
            .collect::<Vec<_>>()
            .join(" ");
        let words: Vec<&str> = comments.split_whitespace().collect();
        let mut named = 0;
        for (at, _) in words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.trim_start_matches('(') == "salsa")
        {
            named += 1;
            let mut command = Cli::command();
            let mut said = String::from("salsa");
            for word in &words[at + 1..] {
                let bare = word.trim_end_matches(|c: char| ",.;:)".contains(c));
                let flag = bare.strip_prefix("--");
                let name = flag.unwrap_or(bare);
                if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                    break;
                }
                said = format!("{said} {bare}");
                if let Some(flag) = flag {
                    assert!(
                        command.get_arguments().any(|a| a.get_long() == Some(flag)),
                        "the policy schema names `{said}`, a flag `salsa` doesn't have"
                    );
                } else if command.has_subcommands() {
                    command = command.find_subcommand(name).cloned().unwrap_or_else(|| {
                        panic!("the policy schema names `{said}`, a command `salsa` doesn't have")
                    });
                } else {
                    break;
                }
                if bare.len() < word.len() {
                    break;
                }
            }
        }
        assert!(
            named > 0,
            "the policy schema names no command: is this test still reading it?"
        );
    }

    /// The window reader is ASCII (Windows PowerShell
    /// reads a file with no BOM in the system's code page), and serves the pipe the adapter's
    /// relay opens (`winrelay.rs`): `salsa-window-` and the account's SID.
    #[test]
    fn the_window_reader_is_ascii_and_serves_the_relay_s_pipe() {
        assert!(WINDOW_READER.is_ascii());
        assert!(WINDOW_READER.contains(
            "$pipe = 'salsa-window-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value"
        ));
        assert!(WINDOW_READER.ends_with("[SalsaWindowReader]::Run($pipe)\n"));
    }

    /// salsa serve's and each of its processes' own parser takes the arguments
    /// the whole command line's subcommand of that name takes, with the same help and errors.
    #[test]
    fn the_server_s_processes_parse_as_the_whole_command_line_does() {
        fn args(command: &clap::Command) -> Vec<String> {
            command
                .get_arguments()
                .map(|a| {
                    format!(
                        "{} {:?} {:?} {} {} {:?} {:?} {:?}",
                        a.get_id(),
                        a.get_long(),
                        a.get_short(),
                        a.is_required_set(),
                        a.is_hide_set(),
                        a.get_num_args(),
                        a.get_default_values(),
                        a.get_possible_values()
                            .iter()
                            .map(|v| v.get_name().to_owned())
                            .collect::<Vec<_>>(),
                    )
                })
                .collect()
        }
        /// What `salsa ARGS` says, parsed by `command`: its help, or its error.
        fn says(command: clap::Command, args: &[&str]) -> String {
            match command.try_get_matches_from(std::iter::once("salsa").chain(args.iter().copied()))
            {
                Ok(_) => "parsed".into(),
                Err(e) => e.render().to_string(),
            }
        }
        let whole = Cli::command();
        let processes = ProcessCli::command();
        let names: Vec<_> = processes.get_subcommands().map(|c| c.get_name()).collect();
        assert_eq!(names, PROCESSES);
        for process in processes.get_subcommands() {
            let name = process.get_name();
            let same = whole
                .find_subcommand(name)
                .unwrap_or_else(|| panic!("salsa has no subcommand {name}"));
            assert_eq!(process.is_hide_set(), name != "serve", "salsa {name}");
            assert_eq!(args(process), args(same), "salsa {name}");
            for asked in [
                &[name, "--help"][..],
                &[name, "--version"],
                &[name, "--no-such-flag"],
            ] {
                assert_eq!(
                    says(ProcessCli::command(), asked),
                    says(Cli::command(), asked),
                    "salsa {asked:?}"
                );
            }
        }
        let parsed =
            ProcessCli::try_parse_from(["salsa", "keys", "--parent", "7", "--state-dir", "/s"])
                .map(|c| Command::from(c.command));
        assert!(
            matches!(parsed, Ok(Command::Keys(KeysArgs { parent: 7, ref state_dir })) if state_dir == std::path::Path::new("/s"))
        );
    }

    #[test]
    fn version_counts_the_built_in_web_client() {
        assert_eq!(
            web_client_line((7, 1_226_804)),
            "web client: built in (7 files, 1226804 bytes)"
        );
        assert_eq!(
            web_client_line((0, 0)),
            "web client: none (build it with just release)"
        );
    }

    #[test]
    fn startup_line_has_the_documented_shape() {
        let line = startup_line("127.0.0.1:8443".parse().unwrap());
        let pid = std::process::id();
        assert_eq!(
            line,
            format!(
                r#"{{"event":"listening","url":"https://127.0.0.1:8443","swp":"wss://127.0.0.1:8443/swp","webtransport":"https://127.0.0.1:8443/swp","pid":{pid},"version":"{VERSION}"}}"#
            )
        );
        // Without WebTransport (`--webtransport off`, or a UDP port that is taken) it is null.
        let off = salsa_supervisor::startup_line(
            "127.0.0.1:8443".parse().unwrap(),
            false,
            false,
            VERSION,
        );
        assert_eq!(
            off,
            format!(
                r#"{{"event":"listening","url":"https://127.0.0.1:8443","swp":"wss://127.0.0.1:8443/swp","webtransport":null,"pid":{pid},"version":"{VERSION}"}}"#
            )
        );
        // Plain HTTP (--public-url http://localhost…): HTTP and WS, and WebTransport still https.
        let plain =
            salsa_supervisor::startup_line("127.0.0.1:8443".parse().unwrap(), true, true, VERSION);
        assert_eq!(
            plain,
            format!(
                r#"{{"event":"listening","url":"http://127.0.0.1:8443","swp":"ws://127.0.0.1:8443/swp","webtransport":"https://127.0.0.1:8443/swp","pid":{pid},"version":"{VERSION}"}}"#
            )
        );
        let v6 = startup_line("[::1]:9".parse().unwrap());
        assert!(v6.contains(r#""url":"https://[::1]:9""#), "{v6}");
    }

    fn serve(args: &[&str]) -> ServeArgs {
        #[derive(Parser)]
        struct Wrap {
            #[command(flatten)]
            serve: ServeArgs,
        }
        Wrap::try_parse_from(std::iter::once("serve").chain(args.iter().copied()))
            .unwrap()
            .serve
    }

    /// `--container` serves http://localhost beyond loopback, refuses --dev,
    /// and needs [tls] for an https public URL.
    #[test]
    fn container_flags() {
        for addr in ["0.0.0.0:8443", "[::]:8443", "127.0.0.1:8443"] {
            assert_eq!(
                check_serve_flags(&serve(&[
                    "--container",
                    "--public-url",
                    "http://localhost:8443",
                    "--listen",
                    addr
                ])),
                Ok(()),
                "{addr}"
            );
        }
        assert_eq!(
            check_serve_flags(&serve(&["--container", "--dev"])),
            Err("--container is for login mode: --dev serves this machine's loopback alone".into())
        );
        let https = serve(&[
            "--container",
            "--public-url",
            "https://salsa.example:8443",
            "--listen",
            "0.0.0.0:8443",
        ]);
        assert_eq!(check_serve_flags(&https), Ok(()));
        assert_eq!(
            check_container_tls(&https),
            Err(
                "--public-url \"https://salsa.example:8443\" is https, which in a container needs \
                 [tls] (a certificate for its name) in a config file (--config): without it, \
                 Salsa's certificate is a self-signed one for localhost, which browsers refuse, \
                 and passkeys with it. Give [tls], or --acme letsencrypt for a certificate from \
                 Let's Encrypt, or use --public-url http://localhost:PORT, for a browser on the \
                 container's host alone"
                    .into()
            )
        );
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("salsa.toml");
        std::fs::write(&config, "# nothing\n").unwrap();
        let mut with_config = https;
        with_config.config = Some(config.clone());
        assert!(
            check_container_tls(&with_config)
                .unwrap_err()
                .contains(&format!("in {}:", config.display()))
        );
        std::fs::write(
            &config,
            "[tls]\ncert_file = \"salsa.crt\"\nkey_file = \"salsa.key\"\n",
        )
        .unwrap();
        assert_eq!(check_container_tls(&with_config), Ok(()));
        // http://localhost, and https outside a container, aren't its business.
        for args in [
            &["--container", "--public-url", "http://localhost:8443"][..],
            &["--public-url", "https://salsa.example:8443"][..],
        ] {
            assert_eq!(check_container_tls(&serve(args)), Ok(()), "{args:?}");
        }
    }

    /// `--acme` takes Let's Encrypt's names or a directory's https URL, for
    /// login mode's https public URL with a public name, in place of `[tls]`, and not on a node of
    /// a cluster. In a container it stands for `[tls]`.
    #[test]
    fn acme_flags() {
        let public = [
            "--public-url",
            "https://salsa.example.com",
            "--listen",
            "0.0.0.0:443",
        ];
        let with = |more: &[&str]| serve(&[&public[..], more].concat());
        for ok in [
            &["--acme", "letsencrypt"][..],
            &[
                "--acme",
                "letsencrypt-staging",
                "--acme-email",
                "ops@example.com",
            ],
            &[
                "--acme",
                "https://ca.internal:9000/acme/acme/directory",
                "--acme-ca-file",
                "ca.pem",
            ],
            &["--container", "--acme", "letsencrypt"],
        ] {
            let args = with(ok);
            assert_eq!(check_serve_flags(&args), Ok(()), "{ok:?}");
            assert_eq!(
                check_container_tls(&args).and_then(|()| check_acme(&args)),
                Ok(()),
                "{ok:?}"
            );
        }
        let refused = |args: &[&str]| check_acme(&serve(args)).unwrap_err();
        let acme = |more: &[&str]| check_acme(&with(more)).unwrap_err();
        assert_eq!(
            acme(&["--acme", "zerossl"]),
            "--acme \"zerossl\" isn't letsencrypt, letsencrypt-staging or an ACME directory's \
             https URL"
        );
        assert_eq!(
            acme(&["--acme", "http://ca.internal/directory"]),
            "--acme \"http://ca.internal/directory\" isn't letsencrypt, letsencrypt-staging or \
             an ACME directory's https URL"
        );
        assert_eq!(
            acme(&["--acme", "letsencrypt", "--acme-email", "ops"]),
            "--acme-email \"ops\" isn't an email address"
        );
        assert_eq!(
            acme(&["--acme-email", "ops@example.com"]),
            "--acme-email goes with --acme (SALSA_ACME)"
        );
        assert_eq!(
            refused(&["--dev", "--acme", "letsencrypt"]),
            "--acme is for login mode's https public URL, not --dev"
        );
        assert_eq!(
            refused(&[
                "--public-url",
                "http://localhost:8443",
                "--acme",
                "letsencrypt"
            ]),
            "--acme gets a certificate for an https public URL, and --public-url \
             \"http://localhost:8443\" is plain HTTP"
        );
        for name in ["localhost", "salsa.localhost", "salsa"] {
            assert_eq!(
                refused(&[
                    "--public-url",
                    &format!("https://{name}:8443"),
                    "--acme",
                    "letsencrypt"
                ]),
                format!(
                    "--acme needs a public URL whose name an ACME server reaches, and {name} \
                     isn't one: give a DNS name of this host's, such as --public-url \
                     https://salsa.example.com"
                )
            );
        }
        let cluster = |what: &str| {
            format!(
                "--acme is for one server, and {what} makes this a node of a cluster, which \
                 serves the certificate in [tls]'s files, the same on every node: each node \
                 would order its own, and the ACME server's check reaches whichever node the \
                 front sends it to"
            )
        };
        assert_eq!(
            acme(&["--acme", "letsencrypt", "--instance-file", "instance"]),
            cluster("--instance-file")
        );
        assert_eq!(
            acme(&["--acme", "letsencrypt", "--join", "TOKEN"]),
            cluster("--join")
        );
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("salsa.toml");
        let config_arg = config.to_str().unwrap();
        std::fs::write(
            &config,
            "[store]\nurl = \"postgres://salsa@db.example/salsa\"\n",
        )
        .unwrap();
        assert_eq!(
            acme(&["--acme", "letsencrypt", "--config", config_arg]),
            cluster("[store] url")
        );
        std::fs::write(
            &config,
            "[tls]\ncert_file = \"salsa.crt\"\nkey_file = \"salsa.key\"\n",
        )
        .unwrap();
        assert_eq!(
            acme(&["--acme", "letsencrypt", "--config", config_arg]),
            format!(
                "--acme and [tls] in {} each give the certificate: remove one of them",
                config.display()
            )
        );
    }

    /// A state directory this user can't write is refused before anything
    /// starts, with its owner and what to change; a missing one is made later.
    #[test]
    fn state_dir_must_be_writable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            check_state_dir_writable(&dir.path().join("missing"), true),
            Ok(())
        );
        assert_eq!(check_state_dir_writable(dir.path(), true), Ok(()));
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(
            check_state_dir_writable(&file, false),
            Err(format!(
                "the state directory {} isn't a directory",
                file.display()
            ))
        );
        if nix::unistd::Uid::effective().is_root() {
            return; // root writes anything: the refusal is for everyone else
        }
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let err = check_state_dir_writable(&locked, true).unwrap_err();
        let me = nix::unistd::Uid::current();
        assert!(
            err.starts_with(&format!(
                "the state directory {} isn't writable: it belongs to uid {me} (gid ",
                locked.display()
            )),
            "{err}"
        );
        assert!(err.contains("mode 0500"), "{err}");
        assert!(
            err.ends_with(&format!(
                "use a volume Docker makes (-v salsa:/var/lib/salsa), which the image gives its \
                 user, or a host directory that uid {me} owns (sudo chown {me}:{} DIR)",
                nix::unistd::Gid::current()
            )),
            "{err}"
        );
        let err = check_state_dir_writable(&locked, false).unwrap_err();
        assert!(
            err.ends_with("give it to this user (chown), or run salsa serve as its owner"),
            "{err}"
        );
    }

    #[test]
    fn webtransport_blackhole_needs_dev() {
        let blackhole = ["--webtransport", "blackhole"];
        let public = ["--public-url", "https://salsa.test:8445"];
        for login in [&blackhole[..], &[blackhole, public].concat()] {
            assert_eq!(
                check_serve_flags(&serve(login)).unwrap_err(),
                "--webtransport blackhole needs --dev"
            );
        }
        assert_eq!(
            check_serve_flags(&serve(&["--dev", "--webtransport", "blackhole"])),
            Ok(())
        );
        for mode in ["on", "off"] {
            let login = [&["--webtransport", mode][..], &public].concat();
            assert_eq!(check_serve_flags(&serve(&login)), Ok(()));
        }
        // on is the default.
        assert_eq!(serve(&["--dev"]).webtransport, WebTransportMode::On);
    }

    #[test]
    fn serve_flags_follow_the_mode() {
        let public = ["--public-url", "https://salsa.test:8445"];
        // --dev listens on loopback addresses only.
        for addr in ["127.0.0.1:0", "127.0.0.2:8443", "[::1]:8443"] {
            assert_eq!(
                check_serve_flags(&serve(&["--dev", "--listen", addr])),
                Ok(()),
                "{addr}"
            );
        }
        for addr in ["0.0.0.0:0", "[::]:0", "10.200.0.1:8445", "[fd00::5]:8445"] {
            let err = check_serve_flags(&serve(&["--dev", "--listen", addr])).unwrap_err();
            assert_eq!(
                err,
                format!(
                    "salsa serve --dev refuses to listen on {addr}, which isn't a loopback \
                     address: only login mode (without --dev) listens beyond loopback"
                )
            );
        }
        // Login mode takes any address.
        for addr in [
            "127.0.0.1:0",
            "0.0.0.0:8445",
            "[::]:0",
            "10.200.0.1:8445",
            "[fd00::5]:1",
        ] {
            let mut args = vec!["--listen", addr];
            args.extend(public);
            assert_eq!(check_serve_flags(&serve(&args)), Ok(()), "{addr}");
        }
        // --public-url's host is a domain name: localhost or any other, not an IP address.
        for url in [
            "https://localhost:8444",
            "https://salsa.test:8445",
            "https://Box.Example",
        ] {
            assert!(public_url(url).is_ok(), "{url}");
            assert_eq!(
                check_serve_flags(&serve(&["--public-url", url])),
                Ok(()),
                "{url}"
            );
        }
        assert_eq!(
            public_url("https://Box.Example/").unwrap(),
            "https://box.example"
        );
        for url in [
            "https://10.0.0.5:1",
            "https://127.0.0.1:1",
            "https://[::1]:1",
            "https://[fd00::5]:8443",
            "https://[::ffff:10.0.0.5]",
        ] {
            let err = check_serve_flags(&serve(&["--public-url", url])).unwrap_err();
            assert_eq!(
                err,
                format!(
                    "--public-url {url:?} must name a host, not an IP address: the host is the \
                     passkeys' relying party ID"
                )
            );
        }
        // The rules on --dev and --public-url hold.
        assert!(
            check_serve_flags(&serve(&[]))
                .unwrap_err()
                .contains("needs --public-url")
        );
        let mut both = vec!["--dev"];
        both.extend(public);
        assert!(
            check_serve_flags(&serve(&both))
                .unwrap_err()
                .contains("is for login mode")
        );
        // Plain HTTP: http://localhost alone, and only on a loopback --listen.
        for url in [
            "http://localhost:8443",
            "http://LocalHost",
            "http://localhost:80/",
        ] {
            for addr in ["127.0.0.1:8443", "[::1]:8443"] {
                assert_eq!(
                    check_serve_flags(&serve(&["--public-url", url, "--listen", addr])),
                    Ok(()),
                    "{url} {addr}"
                );
            }
            for addr in ["0.0.0.0:8443", "10.200.0.1:8443", "[::]:8443"] {
                assert_eq!(
                    check_serve_flags(&serve(&["--public-url", url, "--listen", addr])),
                    Err(format!(
                        "--public-url {url:?} is plain HTTP, which salsa serve allows only on a \
                         loopback --listen, and {addr} isn't one: serve https beyond this machine"
                    )),
                );
            }
        }
        assert_eq!(
            public_url("http://localhost:8443/").unwrap(),
            "http://localhost:8443"
        );
        assert_eq!(
            public_url("http://localhost:80").unwrap(),
            "http://localhost"
        );
        for url in [
            "http://salsa.test",
            "http://localhost.salsa.test",
            "http://app.localhost",
            "http://127.0.0.1:8443",
            "http://localhost:8443/x",
            "ws://localhost",
            "https://salsa.test/x",
            "https://u@salsa.test",
            "https://salsa.test/?q",
        ] {
            assert!(public_url(url).is_err(), "{url}");
        }
    }
}
