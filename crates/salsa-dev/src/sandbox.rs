//! `salsa-dev sandbox`: a probe that applies a real profile to itself, then
//! tries one thing. It builds the profile with the process's own builder, from the inputs
//! `salsa serve` would give that process, so it probes exactly what runs: the gate compares its
//! digest with the live `sandbox applied` line's. It is the gate's evidence for Landlock, which
//! `/proc` can't show.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use nix::errno::Errno;
use salsa_sandbox::Profile;
use serde_json::json;

/// The processes a probe can stand in for.
pub const PROCESSES: [&str; 8] = [
    "supervisor",
    "keys",
    "edge",
    "dialer",
    "frame",
    "encode",
    "broker",
    "agent-run",
];

/// What the profile is built from: `salsa-dev sandbox`'s arguments. Inputs a process doesn't use
/// are ignored.
#[derive(Debug, Clone, clap::Args)]
pub struct Inputs {
    /// supervisor, keys, edge, dialer, frame, encode, broker or agent-run.
    #[arg(value_parser = PROCESSES)]
    pub process: String,
    /// The keys process's, the edge's and the dialer's state directory.
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
    /// The edge's config file: its file witnesses; the broker's `[gpu]`.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// The edge's config (and `[gpu]`) is read as --dev reads it.
    #[arg(long)]
    pub dev: bool,
    /// The edge's web root (`salsa serve --web-root`). Without it, the edge serves its built-in
    /// web client, and its profile names no web directory.
    #[arg(long, value_name = "DIR")]
    pub web_root: Option<PathBuf>,
    /// The supervisor's salsa binary.
    #[arg(long, value_name = "PATH")]
    pub program: Option<PathBuf>,
}

/// The process's profile, from its own builder.
pub fn profile(inputs: &Inputs) -> Result<Profile> {
    let state_dir = || {
        inputs
            .state_dir
            .as_deref()
            .with_context(|| format!("the {} profile needs --state-dir", inputs.process))
    };
    let built = match inputs.process.as_str() {
        "supervisor" => {
            let program = inputs
                .program
                .as_deref()
                .context("the supervisor profile needs --program, the salsa binary")?;
            salsa_supervisor::sandbox::profile(program, false)
        }
        "keys" => salsa_keys::sandbox::profile(state_dir()?),
        "dialer" => salsa_edge::dialer::sandbox::profile(
            salsa_edge::cluster::store_location(state_dir()?, None)?.file(),
        ),
        // A desktop session's display processes: no inputs.
        "frame" => salsa_frame::sandbox::profile(),
        "encode" => salsa_encode::sandbox::profile(),
        // Agents in the app: an agent run's runner, which reaches nothing but the edge.
        "agent-run" => salsa_edge::runner::profile(),
        // The GPU broker's, from --config's [gpu], as salsa serve would start it.
        "broker" => {
            let path = inputs
                .config
                .as_deref()
                .context("the broker profile needs --config, with [gpu]")?;
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let gpu = salsa_edge::config::serve::gpu_table(&text, inputs.dev)
                .map_err(|e| anyhow!(e))?
                .with_context(|| format!("{} has no [gpu]", path.display()))?;
            salsa_broker::sandbox::profile(gpu.backend, gpu.device, gpu.driver_dir.as_deref())
        }
        "edge" => {
            use salsa_edge::config::{Config, Mode};
            let config = match &inputs.config {
                Some(path) => {
                    let mode = if inputs.dev { Mode::Dev } else { Mode::Login };
                    Config::load_mode(path, mode)?
                }
                None => Config::default(),
            };
            let store =
                salsa_edge::cluster::store_location(state_dir()?, config.store.location.as_ref())?;
            salsa_edge::sandbox::edge_profile(
                state_dir()?,
                store.file(),
                inputs.web_root.as_deref(),
                &salsa_edge::sandbox::file_witnesses(&config),
                config.client_downloads.as_deref(),
            )
        }
        other => bail!("no process {other}: {}", PROCESSES.join(", ")),
    };
    built.map_err(|e| anyhow!(e))
}

/// `--describe`: the profile's description and digest, applying nothing.
pub fn describe(inputs: &Inputs) -> Result<String> {
    let profile = profile(inputs)?;
    Ok(json!({
        "process": inputs.process,
        "profile": profile.digest(),
        "description": profile.description(),
    })
    .to_string())
}

/// Applies the profile to this process, which must still be one thread, then runs `op` on `arg`
/// once: the line to print. An op the profile's seccomp kills ends the process with SIGSYS.
pub fn probe(inputs: &Inputs, op: &str, arg: &str) -> Result<String> {
    if !OPS.contains(&op) {
        bail!("no op {op}: {}", OPS.join(", "));
    }
    let profile = profile(inputs)?;
    let digest = profile.digest();
    profile.apply().map_err(|e| anyhow!("the sandbox: {e}"))?;
    let (ok, errno, status) = match run(op, arg) {
        Ok(status) => (true, None, status),
        Err(e) => (false, Some(e), None),
    };
    Ok(json!({
        "process": inputs.process,
        "profile": digest,
        "op": op,
        "arg": arg,
        "ok": ok,
        "errno": errno.map(|e: Errno| format!("{e:?}")),
        "status": status,
    })
    .to_string())
}

/// The ops.
pub const OPS: [&str; 13] = [
    "read", "append", "create", "list", "exec", "connect", "bind", "socket", "mkfifo", "symlink",
    "ptrace", "signal", "resolve",
];

fn errno(e: std::io::Error) -> Errno {
    Errno::from_raw(e.raw_os_error().unwrap_or(Errno::EIO as i32))
}

/// Runs one op: `exec`'s exit status, if it ran.
fn run(op: &str, arg: &str) -> Result<Option<i32>, Errno> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    let path = Path::new(arg);
    match op {
        "read" => {
            let mut data = Vec::new();
            std::fs::File::open(path)
                .and_then(|mut f| f.read_to_end(&mut data))
                .map_err(errno)?;
        }
        "append" => {
            OpenOptions::new().append(true).open(path).map_err(errno)?;
        }
        "create" => {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .and_then(|mut f| f.write_all(b"x"))
                .map_err(errno)?;
        }
        "list" => {
            for entry in std::fs::read_dir(path).map_err(errno)? {
                entry.map_err(errno)?;
            }
        }
        "exec" => {
            // Its output goes to stderr, apart from the line: nothing to open, which the profile
            // may refuse (as it refuses /dev/null), before the start the probe is about.
            let status = std::process::Command::new(path)
                .stdout(std::io::stderr())
                .status()
                .map_err(errno)?;
            return Ok(Some(status.code().unwrap_or(-1)));
        }
        "connect" => {
            std::net::TcpStream::connect(arg).map_err(errno)?;
        }
        "bind" => {
            std::net::TcpListener::bind(arg).map_err(errno)?;
        }
        "socket" => {
            socket(arg)?;
        }
        "mkfifo" => {
            nix::unistd::mkfifo(path, nix::sys::stat::Mode::from_bits_truncate(0o600))?;
        }
        "symlink" => {
            std::os::unix::fs::symlink("/", path).map_err(errno)?;
        }
        "ptrace" => {
            let pid = pid(arg)?;
            nix::sys::ptrace::attach(pid)?;
            let _ = nix::sys::wait::waitpid(pid, None);
            let _ = nix::sys::ptrace::detach(pid, None);
        }
        "signal" => {
            nix::sys::signal::kill(pid(arg)?, None)?;
        }
        "resolve" => return resolve(arg).map(Some),
        _ => return Err(Errno::EINVAL),
    }
    Ok(None)
}

/// `resolve`: looks `name` up through the system resolver (glibc's `getaddrinfo`, as the edge and
/// the dialer do), then once more for each line read on stdin, as it arrives, until stdin ends: a
/// check changes the resolver's files between two lookups of one process, which caches them. Each
/// lookup that answers writes `resolve: lookup N answered ADDRESSES` to stderr. The first that
/// fails ends the op, with EIO (and its message on stderr). The status is the number of lookups
/// that answered.
fn resolve(name: &str) -> Result<i32, Errno> {
    use std::io::BufRead;
    use std::net::ToSocketAddrs;
    let mut answered = 0;
    let mut lines = std::io::stdin().lock().lines();
    loop {
        match (name, 0).to_socket_addrs() {
            Ok(addrs) => {
                answered += 1;
                let addrs: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
                eprintln!("resolve: lookup {answered} answered {}", addrs.join(" "));
            }
            Err(e) => {
                eprintln!("resolve: lookup {} failed: {e}", answered + 1);
                return Err(Errno::EIO);
            }
        }
        match lines.next() {
            Some(Ok(_)) => {}
            _ => return Ok(answered),
        }
    }
}

fn pid(arg: &str) -> Result<nix::unistd::Pid, Errno> {
    arg.parse()
        .map(nix::unistd::Pid::from_raw)
        .map_err(|_| Errno::EINVAL)
}

/// `socket(2)` of a kind: `unix`, `inet`, `udp`, `raw`, `netlink-route`, `netlink-audit` or
/// `packet`.
fn socket(kind: &str) -> Result<(), Errno> {
    use nix::sys::socket::{
        AddressFamily as F, SockFlag, SockProtocol as P, SockType as T, socket,
    };
    let (family, kind, protocol) = match kind {
        "unix" => (F::Unix, T::Stream, None),
        "inet" => (F::Inet, T::Stream, None),
        "udp" => (F::Inet, T::Datagram, None),
        "raw" => (F::Inet, T::Raw, Some(P::Icmp)),
        "netlink-route" => (F::Netlink, T::Raw, Some(P::NetlinkRoute)),
        "netlink-audit" => (F::Netlink, T::Raw, Some(P::NetlinkAudit)),
        "packet" => (F::Packet, T::Raw, Some(P::EthAll)),
        _ => return Err(Errno::EINVAL),
    };
    socket(family, kind, SockFlag::SOCK_CLOEXEC, protocol).map(drop)
}
