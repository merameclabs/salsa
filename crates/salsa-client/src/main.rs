//! `salsa-client`: lets a Salsa server reach this computer's desktop, with no
//! inbound port open. It dials out.
//!
//! - **`salsa-client enrol URL CODE [--pin SHA256] [--vnc HOST:PORT]`** sends the one-time code an
//!   admin got from Salsa (Connections, a Salsa client target) with this computer's host name to
//!   `URL/client/enrol`, keeps the token it gets in its config file (0600), then runs.
//! - **`salsa-client enrol URL --key KEY`** enrols with an enrolment key, the
//!   same command on every computer: the computer becomes a target named from its host name, with
//!   its shell when the key offers it (its desktop alone with `--ssh off`). No prompt, and an exit
//!   code for each refusal ([`key`]). Run again on a computer enrolled with that server, it sends
//!   nothing and keeps the enrolment it holds: no second target.
//! - **`salsa-client run [--vnc HOST:PORT]`** connects with the saved enrolment (a `--vnc` given
//!   there replaces the saved one, and is saved, for a VNC server that moved): a WebSocket to
//!   `URL/client/link` with the token, which stays open. For each `{"open": ID}` the server sends,
//!   it connects to the computer's own VNC server (`--vnc`, `127.0.0.1:5900` by default) and to
//!   `URL/client/stream/ID`, and copies bytes both ways until either ends. If the VNC server
//!   can't be reached it says so on the link (`{"failed": ID, "message": M}`), and the person
//!   who opened the target reads it.
//! - **TLS:** the server's certificate is trusted when its SHA-256 is the `--pin` given at
//!   enrolment (what the app shows beside the code, for a server with a certificate of its own),
//!   or else by the web PKI's roots, compiled in, and the URL's host name. The server names the
//!   certificate that replaces it over the link, and the pin moves to it ([`trust`]).
//! - **Its own screen**: `--vnc builtin`, the default on Windows, where a
//!   computer has no VNC server, serves the computer's own screen, keyboard and mouse over each
//!   stream with an RFB server in the process ([`rfb`], [`desktop`], [`windows`]): nothing listens
//!   on a port. `--vnc test-pattern` serves a picture of its own, on any system, for checks. On
//!   Windows `enrol` also starts the client at each logon of the account, and a removed computer's
//!   client stops that. While a session is open, the computer's idle lock doesn't come
//!   ([`awake`]).
//! - **As a Windows service**: `enrol --service`, run as
//!   an administrator, installs the client as the service `SalsaClient`, which serves the console
//!   from the computer's start, its sign-in and lock screens too, and sends Ctrl+Alt+Del as the
//!   secure attention sequence ([`service`], [`winservice`]).
//! - **Its shell**: for `{"open": ID, "stream": "ssh"}` it connects to the
//!   computer's own sshd instead (`--ssh`, `127.0.0.1:22` by default; `off` offers none), for an
//!   ssh target that Salsa reaches through this computer's target. Salsa logs in to that sshd as
//!   to any ssh target's, with its user CA's certificates, which the sshd must trust.
//! - **Its files**: for `{"open": ID, "stream": "files"}` it serves the signed-in person's files
//!   over the stream itself, as an SFTP server in the process ([`files`]), beside its desktop;
//!   `--files off` offers none. It says which as it links (`salsa-client-files: on` or `off`): a
//!   server offers the files of a client that says `on` alone, since an older one would open its
//!   desktop for that ask.
//! - **Its updates**: it says its version and build as it links, and takes
//!   the build its server offers once that build's SHA-256 and the server's signature hold and no
//!   session is open, after a trial that links (`--trial`); one that doesn't is deleted, and the
//!   server told ([`update`]). On Windows the service's parts don't.
//! - **As a systemd service** on Linux: `--service`, with `enrol` or `run` ([`systemd`]).
//! - **Ends:** a link that drops is dialed again, after about 1 s, then up to 30 s apart, each
//!   wait drawn at random from its upper half ([`backoff`]), so that the clients of a server that
//!   restarted don't all come back at once. A server that stops asks its links to move (4003): the
//!   client dials again within a second, and says so as news, not as an error; through a load
//!   balancer it reaches another node. When the server says the computer was removed (close code
//!   4001, or the token refused), the client deletes its token and exits 3; when another client
//!   took the enrolment's link (4002), on any node, it exits 4, as it does when the computer was
//!   enrolled again in the same file, whose new enrolment it keeps ([`forget`]).

mod awake;
mod backoff;
mod desktop;
mod files;
mod input;
mod key;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
mod remote;
mod rfb;
mod service;
mod stream;
#[cfg(not(windows))]
mod systemd;
mod trust;
mod update;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod winservice;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

/// How often a client told of the server's next certificate looks whether it has it.
const FOLLOW_EVERY: Duration = Duration::from_secs(600);
/// The server's close code: this computer was removed, or enrolled again elsewhere.
const CLOSE_REMOVED: u16 = 4001;
/// The server's close code: another client took this enrolment's link.
const CLOSE_REPLACED: u16 = 4002;
/// The server's close code: it is stopping, and the link is to move to another node.
const CLOSE_MOVED: u16 = 4003;
/// The exit status when the computer was removed.
const EXIT_REMOVED: u8 = 3;
/// The exit status when another client took the link.
const EXIT_REPLACED: u8 = 4;
/// The VNC server it offers unless `--vnc` says otherwise: on Windows, which has none, the
/// computer's own screen.
#[cfg(not(windows))]
const DEFAULT_VNC: &str = "127.0.0.1:5900";
#[cfg(windows)]
const DEFAULT_VNC: &str = desktop::BUILTIN;
/// The sshd it relays for a shell unless `--ssh` says otherwise.
const DEFAULT_SSH: &str = "127.0.0.1:22";
/// `--ssh off`: no shell is offered.
const SSH_OFF: &str = "off";
/// The link's header that says whether this computer's files are offered: `on` or `off`.
const FILES_HEADER: &str = "salsa-client-files";
/// No desktop is offered: what a key's enrolment saves when the key offers the computer's shell
/// alone. No `--vnc` gives it: a `run --vnc` replaces it.
const VNC_OFF: &str = "off";
/// How long a connection, TLS and the upgrade may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The most bytes of one binary message it sends.
const MAX_WRITE: usize = 64 * 1024;

const USAGE: &str = "\
salsa-client: lets a Salsa server reach this computer's desktop, with no inbound port open.

Usage:
  salsa-client enrol URL CODE [--pin SHA256] [--vnc HOST:PORT] [--ssh HOST:PORT]
      [--files on|off] [--config FILE] [--no-run] [--service]
      Enrol this computer with the one-time code an admin got from Salsa, then connect.
  salsa-client enrol URL --key KEY [--name NAME] [--host-key PIN|FILE] [--principals FILE]
      [--wait SECONDS] [--pin SHA256] [--vnc HOST:PORT] [--ssh HOST:PORT] [--files on|off]
      [--config FILE] [--no-run] [--service]
      Enrol this computer with an enrolment key, the same on every computer, then connect. It
      becomes a target named from its host name, in the key's folder. Run again on a computer
      enrolled with that server, it sends nothing and keeps that enrolment.
  salsa-client run [--vnc HOST:PORT] [--ssh HOST:PORT] [--files on|off] [--config FILE]
      [--service]
      Connect with the enrolment saved by `enrol`; a --vnc, --ssh or --files given here replaces
      the saved one and is saved.
  salsa-client licences
      Print the client's licence and the notices that go with every copy of it: whose work it
      carries, and the copyright notices and licence texts of every work it is built from.

  URL        the Salsa server, as https://HOST[:PORT]
  CODE       the enrolment code Salsa showed (20 letters and digits, dashes optional)
  --pin      the SHA-256 of the server's certificate (64 hex digits), which the app shows
             beside the code (as does `salsa target code` for a self-signed certificate);
             without it the web's certificate authorities are trusted
  --vnc      this computer's VNC server, which Salsa reaches through the client
             (default 127.0.0.1:5900 at enrolment, then the saved one); `builtin` is the
             client's own view of this computer's screen, keyboard and mouse, on Windows alone
             (its default there); `test-pattern` a picture of its own, for checks
  --ssh      this computer's sshd, which an ssh target in Salsa reaches through the client
             (default 127.0.0.1:22 at enrolment, then the saved one); `off` offers no shell
             (with a key that offers both, the computer's desktop alone). Salsa logs in with
             certificates from its user CA, which the sshd must trust
  --files    whether people in a session of this computer's desktop may move files to and from
             it (default on at enrolment, then the saved one), with the rights of the person
             signed in here, as the connection in Salsa allows; `off` offers none. For a client
             that is a service, `run --service --files off`: on Windows as an administrator, on
             Linux as who installed it (root, for a service of the computer's)
  --config   where the enrolment is kept (default $XDG_CONFIG_HOME/salsa-client/client.json,
             or ~/.config/salsa-client/client.json; on Windows %APPDATA%\\Salsa\\client.json)
  --no-run   exit once enrolled (0), for `salsa-client run` to connect later
  --service  on Linux: run as a systemd service, which outlives this window and starts again if
             it fails; with `run` too, on a computer enrolled already. As root, a service of the
             computer's, from its start; else one of yours, from its start once your user
             lingers (it prints the command).
             On Windows, as an administrator: run as the Windows service \"Salsa client\"
             (SalsaClient) from the computer's start, before anyone logs on. It serves whoever
             is at the console, the sign-in and lock screens too, where a session's Send
             Ctrl+Alt+Del unlocks it. The enrolment is kept in %ProgramData%\\Salsa\\client.json,
             which administrators alone may read, with the service's log, client.log; `run
             --service` changes what that one offers, and starts the service again
  --key      an enrolment key (sek_…) an admin made for a folder
  --name     the name to give this computer in place of its host name's first part
  --host-key this computer's sshd's host key, for a key that offers its shell: its pin
             (SHA256:…) or its .pub file (default /etc/ssh/ssh_host_ed25519_key.pub; on Windows
             %ProgramData%\\ssh\\ssh_host_ed25519_key.pub)
  --principals  the sshd's AuthorizedPrincipalsFile: the shell target's principal is added to it
  --wait     how long to wait out the key's rate, in seconds (default 300)

Exit status: 0 enrolled (with --no-run), 1 another error, 2 a usage error, 3 removed from Salsa,
4 another client took this enrolment; with a key, 10 no such key, 11 revoked, 12 ended,
13 at its cap, 14 its rate (after --wait), 15 a host name that can't name a target, 16 no host
key for a key that offers the shell (or --ssh off for a key that offers only the shell).

On Windows, opening the program with no command asks for the one Salsa shows. There enrol also
starts the client at each logon of this account, minimized (it keeps a
copy in %LOCALAPPDATA%\\Salsa); with --service, the service runs it instead (from a copy in
%ProgramFiles%\\Salsa). Removing the computer from Salsa stops either: the service deletes itself.
";

/// The enrolment, as the config file keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Enrolment {
    /// `https://HOST[:PORT]`, with no path.
    url: String,
    /// The server certificate's SHA-256, 64 lowercase hex digits, if pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin: Option<String>,
    /// The target this computer is in Salsa.
    target: String,
    token: String,
    /// The VNC server it offers: `HOST:PORT`.
    vnc: String,
    /// The sshd it offers for a shell: `HOST:PORT`, or `off`. An enrolment
    /// saved before it offers the default.
    #[serde(default = "default_ssh")]
    ssh: String,
    /// Whether it offers the signed-in person's files. An enrolment saved before it doesn't:
    /// nobody at this computer agreed to it, and an update must not widen what the server reaches.
    #[serde(default)]
    files: bool,
    /// What its updates keep: the server's build key. An enrolment saved
    /// before it keeps none.
    #[serde(default, skip_serializing_if = "Kept::is_empty")]
    updates: Kept,
}

/// What a client's updates keep in its enrolment's file ([`update`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct Kept {
    /// The server's build key, from its first offer whose signature held under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

impl Kept {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn default_ssh() -> String {
    DEFAULT_SSH.to_owned()
}

/// What an enrolment sends: a one-time code, or a key.
enum Credential {
    Code(String),
    Key(KeyArgs),
}

/// `enrol --key`'s options.
struct KeyArgs {
    key: String,
    /// `--name`: in place of the host name.
    name: Option<String>,
    /// `--host-key`: a pin or a `.pub` file.
    host_key: Option<String>,
    /// `--principals`: the sshd's `AuthorizedPrincipalsFile`.
    principals: Option<PathBuf>,
    /// `--wait`, in seconds.
    wait_s: u64,
}

/// What an enrolment offers of this computer.
struct Offers {
    vnc: String,
    ssh: String,
    files: bool,
}

enum Command {
    Enrol {
        url: String,
        with: Credential,
        /// `--no-run`: exit once enrolled.
        no_run: bool,
        /// `--service`: installed as a service, which runs it: Windows', or systemd's.
        service: bool,
        pin: Option<String>,
        offers: Offers,
        config: PathBuf,
    },
    Run {
        /// A VNC server in place of the saved one, saved from then on.
        vnc: Option<String>,
        /// An sshd in place of the saved one, saved from then on.
        ssh: Option<String>,
        /// Whether its files are offered, in place of what is saved, saved from then on.
        files: Option<bool>,
        config: PathBuf,
        mode: Mode,
        /// `--service`: installed as systemd's service, which runs it.
        service: bool,
        /// `--trial`: a new build's trial: link, say so, and exit.
        trial: bool,
        /// `--screen`: the pipe between the service's `link` and its helper ([`remote`]).
        #[cfg_attr(not(windows), allow(dead_code))]
        screen: Option<String>,
    },
    Help,
    /// `licences`: print the licence and the notices built in.
    Licences,
}

/// How a run runs: in a person's account, or as the Windows service's parts ([`service`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// `run`.
    Alone,
    /// `service`: what the service manager runs, which starts the helper.
    Service,
    /// `link`: the service's client, which holds the link and the sessions.
    Link,
    /// `session`: the service's helper in the console's session, which starts `console`.
    Session,
    /// `console`: the console's screen and input for `link`, following the input desktop.
    Console,
    /// `files`: a file server as the person signed in, for a client that isn't theirs
    /// ([`files::person`]).
    Files,
}

impl Mode {
    fn of(command: &str) -> Option<Self> {
        Some(match command {
            "run" => Self::Alone,
            "service" => Self::Service,
            "link" => Self::Link,
            "session" => Self::Session,
            "console" => Self::Console,
            "files" => Self::Files,
            _ => return None,
        })
    }
}

/// Where the enrolment is kept unless `--config` says: the service's own place for the service
/// (`service`).
#[cfg(windows)]
fn default_config(service: bool) -> Result<PathBuf> {
    if service {
        return Ok(winservice::default_config());
    }
    windows::default_config()
}

#[cfg(not(windows))]
fn default_config(_service: bool) -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(
            std::env::var_os("HOME").context("neither XDG_CONFIG_HOME nor HOME is set")?,
        )
        .join(".config"),
    };
    Ok(base.join("salsa-client").join("client.json"))
}

fn parse(args: &[String]) -> Result<Command> {
    let mut words = Vec::new();
    let (mut pin, mut vnc, mut ssh, mut files, mut config) = (None, None, None, None, None);
    let (mut key, mut name, mut host_key, mut principals, mut wait, mut no_run) =
        (None, None, None, None, None, false);
    let (mut service, mut trial, mut screen) = (false, false, None);
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut value = |name: &str| -> Result<String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| anyhow!("{name} takes a value"))
        };
        match arg.as_str() {
            "-h" | "--help" | "help" => return Ok(Command::Help),
            "--pin" => pin = Some(value("--pin")?),
            "--vnc" => vnc = Some(value("--vnc")?),
            "--ssh" => ssh = Some(value("--ssh")?),
            "--files" => {
                files = Some(match value("--files")?.as_str() {
                    "on" => true,
                    "off" => false,
                    other => bail!("--files {other:?}: on or off"),
                });
            }
            "--config" => config = Some(PathBuf::from(value("--config")?)),
            "--key" => key = Some(value("--key")?),
            "--name" => name = Some(value("--name")?),
            "--host-key" => host_key = Some(value("--host-key")?),
            "--principals" => principals = Some(PathBuf::from(value("--principals")?)),
            "--wait" => {
                let given = value("--wait")?;
                wait = Some(
                    given
                        .parse::<u64>()
                        .map_err(|_| anyhow!("--wait {given:?}: a number of seconds"))?,
                );
            }
            "--no-run" => no_run = true,
            "--service" => service = true,
            "--trial" => trial = true,
            "--screen" => screen = Some(value("--screen")?),
            flag if flag.starts_with("--") => bail!("no option {flag}"),
            _ => words.push(arg.clone()),
        }
        i += 1;
    }
    // Absolute: on Windows it is written into the Run key, and a logon's start isn't in the
    // directory where `enrol` ran.
    let mode = words.first().and_then(|w| Mode::of(w));
    let config = match config {
        Some(path) => path,
        None => default_config(
            service || mode.is_some_and(|m| !matches!(m, Mode::Alone | Mode::Files)),
        )?,
    };
    let config = std::path::absolute(&config)
        .with_context(|| format!("--config {}: making it absolute", config.display()))?;
    let keyed = key.is_some()
        || name.is_some()
        || host_key.is_some()
        || principals.is_some()
        || wait.is_some();
    let enrol = |command: &String| command == "enrol" || command == "enroll";
    let with = match (words.as_slice(), key) {
        ([command, _, code], None) if enrol(command) => {
            if keyed {
                bail!("--name, --host-key, --principals and --wait go with --key");
            }
            Some(Credential::Code(code.clone()))
        }
        ([command, _], Some(key)) if enrol(command) => Some(Credential::Key(KeyArgs {
            key,
            name,
            host_key,
            principals,
            wait_s: wait.unwrap_or(key::DEFAULT_WAIT_S),
        })),
        ([command, _, _], Some(_)) if enrol(command) => {
            bail!("give a code or --key, not both")
        }
        _ => None,
    };
    match (words.as_slice(), with) {
        ([_, url, ..], Some(with)) => {
            let url = check_url(url)?;
            let pin = pin.map(|p| check_pin(&p)).transpose()?;
            let vnc = vnc.unwrap_or_else(|| DEFAULT_VNC.to_owned());
            check_vnc(&vnc)?;
            let ssh = ssh.unwrap_or_else(default_ssh);
            check_ssh(&ssh)?;
            if service && no_run {
                bail!("--service starts the service: it takes no --no-run");
            }
            if trial {
                bail!("--trial goes with run");
            }
            Ok(Command::Enrol {
                url,
                with,
                no_run,
                service,
                pin,
                offers: Offers {
                    vnc,
                    ssh,
                    files: files.unwrap_or(true),
                },
                config,
            })
        }
        ([_], None) if mode.is_some() => {
            let mode = mode.unwrap_or(Mode::Alone);
            if no_run || keyed {
                bail!("--no-run, --key and its options go with enrol");
            }
            if service && (trial || mode != Mode::Alone) {
                bail!("--service goes with enrol and run alone");
            }
            if trial && mode != Mode::Alone {
                bail!("--trial goes with run");
            }
            let piped = matches!(mode, Mode::Link | Mode::Session | Mode::Console)
                || mode == Mode::Files && cfg!(windows);
            // Linux's `files` is told the session it serves when root's client starts it.
            let told = mode == Mode::Files && cfg!(not(windows));
            if screen.is_some() != piped && !told {
                bail!("--screen is between the service's own parts");
            }
            if mode != Mode::Alone && (vnc.is_some() || ssh.is_some() || files.is_some()) {
                bail!(
                    "the service's run takes the enrolment as it is saved: no --vnc, --ssh or \
                     --files"
                );
            }
            if pin.is_some() {
                bail!("--pin is given at enrolment: enrol again to change it");
            }
            if let Some(vnc) = &vnc {
                check_vnc(vnc)?;
            }
            if let Some(ssh) = &ssh {
                check_ssh(ssh)?;
            }
            Ok(Command::Run {
                vnc,
                ssh,
                files,
                config,
                mode,
                service,
                trial,
                screen,
            })
        }
        ([], None) => Ok(Command::Help),
        ([command], None) if command == "licences" || command == "licenses" => {
            Ok(Command::Licences)
        }
        _ => bail!("expected `enrol URL CODE`, `enrol URL --key KEY`, `run` or `licences`"),
    }
}

/// `https://HOST[:PORT]`, a trailing `/` dropped; any path, query or user info refused.
fn check_url(url: &str) -> Result<String> {
    let parsed = url::Url::parse(url).with_context(|| format!("{url:?} isn't a URL"))?;
    if parsed.scheme() != "https" {
        bail!("{url:?}: the server's URL starts https://");
    }
    if parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        bail!("{url:?}: give the server's URL alone, as https://HOST[:PORT]");
    }
    Ok(url.trim_end_matches('/').to_owned())
}

/// 64 hex digits, lowercased; `:` between bytes is allowed, as browsers show a fingerprint.
fn check_pin(pin: &str) -> Result<String> {
    let hex: String = pin
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("--pin {pin:?}: the certificate's SHA-256 is 64 hex digits");
    }
    Ok(hex)
}

fn check_vnc(vnc: &str) -> Result<()> {
    if desktop::is_own(vnc) {
        return desktop::available(vnc).map_err(|why| anyhow!("--vnc {vnc}: {why}"));
    }
    let (host, port) = vnc
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("--vnc {vnc:?}: {}", desktop::VNC_HINT))?;
    if host.is_empty() || port.parse::<u16>().map_or(true, |p| p == 0) {
        bail!("--vnc {vnc:?}: {}", desktop::VNC_HINT);
    }
    Ok(())
}

/// `--ssh`: `HOST:PORT`, or `off`.
fn check_ssh(ssh: &str) -> Result<()> {
    if ssh == SSH_OFF {
        return Ok(());
    }
    let hint = "give this computer's sshd as HOST:PORT (127.0.0.1:22), or off";
    let (host, port) = ssh
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("--ssh {ssh:?}: {hint}"))?;
    if host.is_empty() || port.parse::<u16>().map_or(true, |p| p == 0) {
        bail!("--ssh {ssh:?}: {hint}");
    }
    Ok(())
}

/// This computer's host name, as Salsa takes it: letters, digits, `.`, `-` and `_`.
fn hostname() -> String {
    let clean: String = raw_hostname()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(253)
        .collect();
    if clean.is_empty() {
        "computer".to_owned()
    } else {
        clean
    }
}

fn load(path: &Path) -> Result<Enrolment> {
    let text = std::fs::read_to_string(path).with_context(|| {
        format!(
            "reading {}: enrol this computer first (salsa-client enrol URL CODE)",
            path.display()
        )
    })?;
    serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))
}

/// Writes the enrolment for its owner alone: 0600 in a 0700 directory, or on Windows in the
/// account's own `%APPDATA%`.
fn save(path: &Path, enrolment: &Enrolment) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if let Some(dir) = path.parent() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder
            .create(dir)
            .with_context(|| format!("making {}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    // Made afresh, with the folder's permissions: a file left there before (by another account,
    // in a folder that was once its own) keeps its own, which the token would then have.
    if let Err(e) = std::fs::remove_file(&tmp)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e).with_context(|| format!("removing {}", tmp.display()));
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(&tmp)
        .with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    std::io::Write::write_all(
        &mut file,
        serde_json::to_string_pretty(enrolment)?.as_bytes(),
    )?;
    file.sync_all()?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// How the client reaches its server: the URL's host and port, and its TLS.
#[derive(Clone)]
struct Server {
    host: String,
    port: u16,
    name: ServerName<'static>,
    trust: trust::Trust,
}

impl Server {
    fn new(url: &str, pin: Option<&str>) -> Result<Self> {
        let parsed = url::Url::parse(url)?;
        let host = parsed
            .host_str()
            .context("the URL has no host")?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let port = parsed.port_or_known_default().unwrap_or(443);
        let name = ServerName::try_from(host.clone())
            .map_err(|e| anyhow!("{host}: {e}"))?
            .to_owned();
        Ok(Self {
            host,
            port,
            name,
            trust: trust::Trust::new(pin)?,
        })
    }

    async fn connect(&self) -> Result<TlsStream<TcpStream>> {
        let host = self.host.clone();
        let tcp = TcpStream::connect((host.as_str(), self.port))
            .await
            .with_context(|| format!("connecting to {}:{}", self.host, self.port))?;
        let _ = tcp.set_nodelay(true);
        let (tls, refused) = self.trust.tls();
        tls.connect(self.name.clone(), tcp).await.map_err(|e| {
            match refused.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(why) => anyhow!(why),
                None => anyhow!(e).context(format!("TLS with {}", self.host)),
            }
        })
    }

    /// This server, trusted by the certificate `pin` alone rather than by the pin it has: for a
    /// connection that shows whether it has that certificate.
    fn pinned(&self, pin: &str) -> Result<Self> {
        Ok(Self {
            trust: trust::Trust::new(Some(pin))?,
            ..self.clone()
        })
    }

    fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == 443 {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    /// Opens the WebSocket at `path` with the token.
    async fn websocket(
        &self,
        path: &str,
        token: &str,
        said: &[(&'static str, String)],
    ) -> Result<WebSocketStream<TlsStream<TcpStream>>, LinkError> {
        let opened = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let tls = self.connect().await.map_err(LinkError::Other)?;
            let mut request = format!("wss://{}{path}", self.authority())
                .into_client_request()
                .map_err(|e| LinkError::Other(e.into()))?;
            request.headers_mut().insert(
                "authorization",
                HeaderValue::from_str(&format!("Bearer {token}"))
                    .map_err(|e| LinkError::Other(e.into()))?,
            );
            for (name, value) in said {
                request.headers_mut().insert(
                    *name,
                    HeaderValue::from_str(value).map_err(|e| LinkError::Other(e.into()))?,
                );
            }
            match tokio_tungstenite::client_async(request, tls).await {
                Ok((ws, _)) => Ok(ws),
                Err(tokio_tungstenite::tungstenite::Error::Http(response))
                    if response.status() == 401 =>
                {
                    Err(LinkError::Refused)
                }
                Err(e) => Err(LinkError::Other(e.into())),
            }
        })
        .await;
        opened.unwrap_or_else(|_| Err(LinkError::Other(anyhow!("timed out"))))
    }
}

enum LinkError {
    /// The server refused the token: the computer was removed.
    Refused,
    Other(anyhow::Error),
}

/// A request and its whole answer, over a connection of its own: `Connection: close`.
async fn post_json(server: &Server, path: &str, body: &str) -> Result<(u16, String)> {
    let mut tls = tokio::time::timeout(CONNECT_TIMEOUT, server.connect())
        .await
        .map_err(|_| anyhow!("connecting timed out"))??;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\nUser-Agent: salsa-client/{}\r\n\r\n{body}",
        server.authority(),
        body.len(),
        env!("CARGO_PKG_VERSION"),
    );
    tls.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    tokio::time::timeout(CONNECT_TIMEOUT, read_answer(&mut tls, &mut answer))
        .await
        .map_err(|_| anyhow!("the server's answer timed out"))??;
    let text = String::from_utf8_lossy(&answer);
    let (head, rest) = text
        .split_once("\r\n\r\n")
        .context("the server's answer has no head")?;
    let status: u16 = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("the server's answer has no status")?;
    Ok((status, rest.to_owned()))
}

/// Reads to the end; a TLS close without `close_notify` after the body is an end too.
async fn read_answer<S: AsyncRead + Unpin>(stream: &mut S, out: &mut Vec<u8>) -> Result<()> {
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) => return Ok(()),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !out.is_empty() => {
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// The saved enrolment, its VNC server and sshd replaced (and saved) when `vnc` or `ssh` names
/// another, and so whether its files are offered.
fn load_for_run(
    config: &Path,
    vnc: Option<String>,
    ssh: Option<String>,
    files: Option<bool>,
) -> Result<Enrolment> {
    let mut enrolment = load(config)?;
    if vnc.is_none() && enrolment.vnc != VNC_OFF {
        // Saved by a client that took what this system can't offer (`builtin` off Windows).
        check_vnc(&enrolment.vnc)
            .with_context(|| format!("the enrolment in {}", config.display()))?;
    }
    if let Some(vnc) = vnc.filter(|v| *v != enrolment.vnc) {
        let old = std::mem::replace(&mut enrolment.vnc, vnc);
        save(config, &enrolment)?;
        println!(
            "salsa-client: this computer's VNC server is {} now (was {old}); saved in {}",
            enrolment.vnc,
            config.display()
        );
    }
    if let Some(ssh) = ssh.filter(|s| *s != enrolment.ssh) {
        let old = std::mem::replace(&mut enrolment.ssh, ssh);
        save(config, &enrolment)?;
        println!(
            "salsa-client: this computer's sshd is {} now (was {old}); saved in {}",
            enrolment.ssh,
            config.display()
        );
    }
    if let Some(files) = files.filter(|f| *f != enrolment.files) {
        enrolment.files = files;
        save(config, &enrolment)?;
        println!(
            "salsa-client: this computer's files are {} now; saved in {}",
            if files { "offered" } else { "not offered" },
            config.display()
        );
    }
    Ok(enrolment)
}

/// This computer's host name as the system gives it, untouched but for the space around it: a key's
/// enrolment names the computer from it, and refuses one that can't name a target.
fn raw_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|_| cfg!(windows))
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// What the server answered an enrolment: the target, the token, and with a key, the shell's
/// target and user, whether the key offers the desktop, and whether it waits for an admin.
struct Answered {
    target: String,
    token: String,
    shell: Option<(String, String)>,
    desktop: bool,
    waiting: bool,
}

/// A key's enrolment's body: with its sshd's host key pin, or `"shell": false` for a computer
/// that offers no shell (`--ssh off`), which a key that offers both enrols for its desktop alone.
fn key_body(key: &str, hostname: &str, ssh: &str, host_key: Option<String>) -> String {
    let mut body = serde_json::json!({ "key": key, "hostname": hostname });
    if ssh == SSH_OFF {
        body["shell"] = false.into();
    } else if let Some(pin) = host_key {
        body["host_key"] = pin.into();
    }
    body.to_string()
}

/// Sends a key's enrolment, waiting out its rate for up to the key's `--wait`.
async fn post_key(
    server: &Server,
    url: &str,
    args: &KeyArgs,
    ssh: &str,
) -> Result<(String, Answered)> {
    let hostname = args.name.clone().unwrap_or_else(raw_hostname);
    key::computer_name(&hostname)?;
    let host_key = match (&args.host_key, ssh) {
        (_, SSH_OFF) => None,
        (Some(given), _) => Some(key::host_key_of(given)?),
        (None, _) => key::default_host_key(),
    };
    let body = key_body(&args.key, &hostname, ssh, host_key);
    let mut waited = 0;
    loop {
        let (status, answer) = post_json(server, "/client/enrol", &body)
            .await
            .with_context(|| format!("enrolling with {url}"))?;
        let json: serde_json::Value = serde_json::from_str(answer.trim()).unwrap_or_default();
        if status == 200 {
            let (Some(target), Some(token)) = (json["target"].as_str(), json["token"].as_str())
            else {
                bail!("{url}'s answer has no target and token");
            };
            let shell = match (json["shell"].as_str(), json["shell_user"].as_str()) {
                (Some(shell), Some(user)) => Some((shell.to_owned(), user.to_owned())),
                _ => None,
            };
            return Ok((
                hostname,
                Answered {
                    target: target.to_owned(),
                    token: token.to_owned(),
                    shell,
                    // An older server offers the desktop always.
                    desktop: json["desktop"].as_bool().unwrap_or(true),
                    waiting: json["waiting"].as_bool().unwrap_or(false),
                },
            ));
        }
        let why = json["error"].as_str().unwrap_or(answer.trim()).to_owned();
        let reason = json["reason"].as_str().unwrap_or_default();
        if key::passes(reason) {
            let after = json["retry_after"].as_u64().unwrap_or(1);
            let jitter = (backoff::Random::seed() % 1000) as f64 / 1000.0;
            if let Some(wait) = key::retry_wait(after, waited, args.wait_s, jitter) {
                eprintln!("salsa-client: {url}: {why}; trying again in {wait} s");
                tokio::time::sleep(Duration::from_secs(wait)).await;
                waited += wait;
                continue;
            }
        }
        let message = format!("{url} refused the enrolment ({status}): {why}");
        return Err(match key::exit_code(reason) {
            Some(code) => key::Refused { code, message }.into(),
            None => anyhow!(message),
        });
    }
}

async fn enrol(
    url: String,
    with: Credential,
    pin: Option<String>,
    Offers { vnc, ssh, files }: Offers,
    config: &Path,
    service: bool,
) -> Result<Enrolment> {
    if let (Credential::Key(_), Some(saved)) = (&with, enrolled_already(config, &url)) {
        println!(
            "salsa-client: this computer is enrolled already, as the target {} on {}: nothing \
             was sent (saved in {}; to enrol it again, remove that file first)",
            saved.target,
            saved.url,
            config.display()
        );
        #[cfg(windows)]
        if !service {
            start_at_logon(config);
        }
        return Ok(saved);
    }
    let server = Server::new(&url, pin.as_deref())?;
    let (name, answered, principals) = match &with {
        Credential::Code(code) => {
            let name = hostname();
            let body = serde_json::json!({ "code": code, "hostname": name }).to_string();
            let (status, answer) = post_json(&server, "/client/enrol", &body)
                .await
                .with_context(|| format!("enrolling with {url}"))?;
            let json: serde_json::Value = serde_json::from_str(answer.trim()).unwrap_or_default();
            if status != 200 {
                let why = json["error"].as_str().unwrap_or(answer.trim());
                bail!("{url} refused the enrolment ({status}): {why}");
            }
            let (Some(target), Some(token)) = (json["target"].as_str(), json["token"].as_str())
            else {
                bail!("{url}'s answer has no target and token");
            };
            let answered = Answered {
                target: target.to_owned(),
                token: token.to_owned(),
                shell: None,
                desktop: true,
                waiting: false,
            };
            (name, answered, None)
        }
        Credential::Key(args) => {
            let (name, answered) = post_key(&server, &url, args, &ssh).await?;
            (name, answered, args.principals.as_deref())
        }
    };
    // A key's computer offers only what its key does, and its client says only that.
    let keyed = matches!(with, Credential::Key(_));
    let enrolment = Enrolment {
        url,
        pin,
        target: answered.target,
        token: answered.token,
        vnc: if answered.desktop {
            vnc
        } else {
            VNC_OFF.to_owned()
        },
        ssh: if keyed && answered.shell.is_none() {
            SSH_OFF.to_owned()
        } else {
            ssh
        },
        files,
        updates: Kept::default(),
    };
    save(config, &enrolment)?;
    let target = &enrolment.target;
    println!(
        "salsa-client: enrolled {name} as the target {target} on {}; saved in {}",
        enrolment.url,
        config.display()
    );
    if offers_files(&enrolment) {
        println!(
            "salsa-client: people who open this computer in Salsa may move files to and from it, \
             as the person signed in here; `--files off` offers none"
        );
    }
    if let Some((shell, user)) = &answered.shell {
        let principal = format!("{shell}/{user}");
        match principals {
            Some(file) => {
                let added = key::add_principal(file, &principal)?;
                println!(
                    "salsa-client: its shell is the target {shell}; {} {principal} in {}",
                    if added { "added" } else { "found" },
                    file.display()
                );
            }
            None => println!(
                "salsa-client: its shell is the target {shell}: add the line {principal} to \
                 the sshd's AuthorizedPrincipalsFile (or enrol with --principals FILE)"
            ),
        }
    }
    if answered.waiting {
        println!(
            "salsa-client: it waits for an admin to admit it in Salsa (salsa target admit \
             {target}); nobody may open it until then"
        );
    }
    #[cfg(windows)]
    if !service {
        start_at_logon(config);
    }
    #[cfg(not(windows))]
    let _ = service;
    Ok(enrolment)
}

/// The enrolment this computer holds already for `url`, which a key's enrolment keeps rather than
/// make the computer a second target: a script or a software-distribution tool runs the same
/// `enrol --key` again, at each boot or each deployment. None when it holds none, or another
/// server's (which a new enrolment replaces, as a code's does).
fn enrolled_already(config: &Path, url: &str) -> Option<Enrolment> {
    load(config).ok().filter(|saved| saved.url == url)
}

/// Starts the client at each logon of this account, and says so.
#[cfg(windows)]
fn start_at_logon(config: &Path) {
    match windows::start_at_logon(config) {
        Ok(program) => println!(
            "salsa-client: it starts at each logon of this account ({}, named in HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run as \"{}\")",
            program.display(),
            windows::RUN_VALUE
        ),
        Err(e) => eprintln!("salsa-client: {e:#}: it doesn't start at logon"),
    }
}

/// Deletes the enrolment this client ran with, once the server says it was removed: unless the
/// file holds another one now, saved by an enrolment of this computer since (with a new code, on
/// this computer, which is what shut this client's link out). False when it was kept.
fn forget(config: &Path, enrolment: &Enrolment) -> bool {
    if load(config).is_ok_and(|saved| saved.token != enrolment.token) {
        return false;
    }
    if let Err(e) = std::fs::remove_file(config)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("salsa-client: removing {}: {e}", config.display());
    }
    true
}

/// How a run of the link ended.
enum Outcome {
    /// The server said this computer was removed.
    Removed,
    /// Another client took the link.
    Replaced,
    /// The link dropped: dial again.
    Dropped(String),
    /// The server asked the link to move (it is stopping): dial again at once.
    Moved,
    /// A build the server offered is fetched and checked, and no session is open: try it.
    Update(Ready),
    /// A build the server offered was refused (its SHA-256 or its signature): the build, and why.
    Refused(String, String),
}

/// This program, for its updates: where it is, and what it says of itself.
struct Me {
    exe: PathBuf,
    build: String,
}

impl Me {
    /// This program, when it can replace itself: on Linux the process runs the new program in
    /// its place; on Windows, run by `run` or `enrol` (at logon), a new process runs it and this
    /// one exits. None for the Windows service's parts (`own` false), which say nothing of their
    /// build and are offered none, or when its file can't be read.
    fn find(own: bool) -> Option<Self> {
        if !own {
            return None;
        }
        let exe = std::env::current_exe().ok()?;
        match update::own_build(&exe) {
            Ok(build) => Some(Self { exe, build }),
            Err(e) => {
                eprintln!(
                    "salsa-client: reading {}: {e}; it doesn't update itself",
                    exe.display()
                );
                None
            }
        }
    }

    /// The link's headers: its version, build and system, and the build it couldn't take.
    fn said(&self, failed: Option<&(String, String)>) -> Vec<(&'static str, String)> {
        let version = option_env!("SALSA_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
        let mut said = vec![
            ("salsa-client-version", update::header_text(version)),
            ("salsa-client-build", self.build.clone()),
            ("salsa-client-platform", update::platform()),
        ];
        if let Some((build, why)) = failed {
            said.push((
                "salsa-client-failed",
                update::header_text(&format!("{build} {why}")),
            ));
        }
        said
    }

    /// Where a new build is written: beside this program, so that it replaces it by a rename (on
    /// Windows a program's name ends `.exe`).
    fn next(&self) -> PathBuf {
        let name = self.exe.file_stem().map_or_else(
            || "salsa-client".into(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.exe
            .with_file_name(format!(".{name}.new{}", std::env::consts::EXE_SUFFIX))
    }
}

/// Where Windows' update puts the program it replaces, which runs until it exits: a running
/// program's file can be renamed there, not written over.
#[cfg(windows)]
fn windows_old(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// A build fetched and checked, ready for its trial.
struct Ready {
    offer: update::Offer,
    path: PathBuf,
    /// The build key its signature held under.
    key: String,
}

impl Ready {
    /// Drops a build that won't be tried: the offer was taken back, or another build offered.
    fn drop_file(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What fetching an offered build came to. Its link writes a checked build to its file only if
/// the build is still the one offered: a build taken back meanwhile is dropped.
enum Fetched {
    /// Its SHA-256 and its signature held, under the build key `key`.
    Checked {
        offer: update::Offer,
        bytes: Vec<u8>,
        key: String,
    },
    /// Its SHA-256 or its signature didn't hold: the build, and why.
    Refused(String, String),
    /// It couldn't be fetched (the link): the build, and why. Tried again at the next offer.
    Failed(String, String),
}

/// Fetches the build `offer` names and checks it, with `kept` the build key this client keeps.
/// Tries three times, half a minute apart, when it can't fetch it.
async fn fetch(server: &Server, offer: update::Offer, kept: Option<String>) -> Fetched {
    let mut tries = 0;
    let bytes = loop {
        tries += 1;
        match get_file(server, &format!("/download/{}", offer.file)).await {
            Ok(bytes) => break bytes,
            Err(e) if tries < 3 => {
                eprintln!(
                    "salsa-client: fetching {}: {e:#}; trying again in 30 s",
                    offer.file
                );
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            Err(e) => {
                let why = format!("fetching {}: {e:#}", offer.file);
                return Fetched::Failed(offer.build, why);
            }
        }
    };
    match update::check(&offer, kept.as_deref(), &bytes) {
        Ok(key) => Fetched::Checked { offer, bytes, key },
        Err(why) => Fetched::Refused(offer.build, why),
    }
}

/// Writes the build `bytes`, checked, to `me`'s [`Me::next`], ready for its trial.
fn write_next(me: &Me, offer: update::Offer, bytes: &[u8], key: String) -> Result<Ready, String> {
    let path = me.next();
    let written = (|| -> std::io::Result<()> {
        std::fs::write(&path, bytes)?;
        std::fs::set_permissions(&path, std::fs::metadata(&me.exe)?.permissions())
    })();
    match written {
        Ok(()) => Ok(Ready { offer, path, key }),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(format!(
                "writing {}: {e} (the client replaces its own file, in its folder)",
                path.display()
            ))
        }
    }
}

/// `GET path`'s body, over a connection of its own; anything but 200 is an error.
async fn get_file(server: &Server, path: &str) -> Result<Vec<u8>> {
    let mut tls = tokio::time::timeout(CONNECT_TIMEOUT, server.connect())
        .await
        .map_err(|_| anyhow!("connecting timed out"))??;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: salsa-client/{}\r\n\r\n",
        server.authority(),
        env!("CARGO_PKG_VERSION"),
    );
    tls.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(300),
        read_answer(
            &mut (&mut tls).take(update::MAX_BUILD as u64 + 64 * 1024),
            &mut answer,
        ),
    )
    .await
    .map_err(|_| anyhow!("the download timed out"))??;
    let head_end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("the server's answer has no head")?;
    let head = String::from_utf8_lossy(&answer[..head_end]);
    let status = head.split(' ').nth(1).unwrap_or_default();
    if status != "200" {
        bail!("the server answered {status}");
    }
    if head.lines().any(|l| {
        l.to_ascii_lowercase()
            .starts_with("transfer-encoding: chunked")
    }) {
        bail!("the server sent the build in chunks, which the client doesn't read");
    }
    Ok(answer.split_off(head_end + 4))
}

/// Runs the build `ready` on trial, and once it linked, puts it in this program's place and runs
/// it, as `run` with `config`: this returns only why it didn't.
async fn take(ready: &Ready, me: &Me, config: &Path) -> String {
    use tokio::io::AsyncBufReadExt;
    let child = tokio::process::Command::new(&ready.path)
        .arg("run")
        .arg("--config")
        .arg(config)
        .arg("--trial")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => return format!("it didn't start: {e}"),
    };
    let mut lines = tokio::io::BufReader::new(child.stdout.take().expect("piped")).lines();
    let linked = tokio::time::timeout(update::TRIAL_WAIT, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if line == update::TRIAL_LINKED {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    if !linked {
        let _ = child.kill().await;
        return match status {
            Ok(Ok(status)) => format!("it didn't link: it exited ({status})"),
            _ => format!("it didn't link within {} s", update::TRIAL_WAIT.as_secs()),
        };
    }
    let mut next = std::process::Command::new(&me.exe);
    next.arg("run").arg("--config").arg(config);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Err(e) = std::fs::rename(&ready.path, &me.exe) {
            return format!("putting it in place of {}: {e}", me.exe.display());
        }
        println!(
            "salsa-client: the build {} linked; it runs in this one's place",
            ready.offer.build
        );
        let e = next.exec();
        format!("running {}: {e}", me.exe.display())
    }
    // Windows: this program's file renamed aside (a running program's can't be written over), the
    // new one put in its place and started, and this process ends; the new one deletes the old
    // once it linked (this process is gone by then).
    #[cfg(windows)]
    {
        let old = windows_old(&me.exe);
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(&me.exe, &old) {
            return format!("moving {} aside: {e}", me.exe.display());
        }
        let started = std::fs::rename(&ready.path, &me.exe)
            .map_err(|e| format!("putting it in place of {}: {e}", me.exe.display()))
            .and_then(|()| {
                next.spawn()
                    .map_err(|e| format!("starting {}: {e}", me.exe.display()))
            });
        match started {
            Ok(_) => {
                println!(
                    "salsa-client: the build {} linked; it runs in this one's place",
                    ready.offer.build
                );
                std::process::exit(0);
            }
            Err(why) => {
                let _ = std::fs::remove_file(&me.exe);
                let _ = std::fs::rename(&old, &me.exe);
                why
            }
        }
    }
}

/// Changes the enrolment whose token is `token` in its file, unless that holds another now.
fn amend(config: &Path, token: &str, change: impl FnOnce(&mut Enrolment)) {
    if let Ok(mut saved) = load(config)
        && saved.token == token
    {
        change(&mut saved);
        if let Err(e) = save(config, &saved) {
            eprintln!("salsa-client: {e:#}");
        }
    }
}

/// The SHA-256 of the certificate the server showed on `tls`.
fn shown(tls: &TlsStream<TcpStream>) -> Option<String> {
    let certs = tls.get_ref().1.peer_certificates()?;
    certs.first().map(|leaf| update::sha256_hex(leaf.as_ref()))
}

/// Moves this client's trust to the certificate `next`, which the server named over the link,
/// once the server shows it: then the one before is trusted no longer. Until then (behind a load
/// balancer, another of its nodes may still have the old one) it looks again every
/// [`FOLLOW_EVERY`].
async fn follow(server: Server, config: PathBuf, token: String, next: String) {
    let old = server.trust.pin().unwrap_or_default();
    loop {
        let looked = async {
            let tls = server.pinned(&next)?.connect().await?;
            anyhow::ensure!(
                shown(&tls).as_deref() == Some(&*next),
                "it shows another certificate"
            );
            server.trust.set(Some(&next))
        };
        let why = match tokio::time::timeout(CONNECT_TIMEOUT, looked).await {
            Ok(Ok(())) => {
                amend(&config, &token, |saved| saved.pin = Some(next.clone()));
                println!(
                    "salsa-client: the server replaced its certificate: this client trusts \
                     {next} from now on, and no longer {old}"
                );
                return;
            }
            Ok(Err(e)) => format!("{e:#}"),
            Err(_) => "timed out".to_owned(),
        };
        eprintln!(
            "salsa-client: the server named its next certificate, {next}, and doesn't show it yet \
             ({why}); looking again in {} min",
            FOLLOW_EVERY.as_secs() / 60
        );
        tokio::time::sleep(FOLLOW_EVERY).await;
    }
}

/// Whether the client offers the signed-in person's files: they come with the desktop.
fn offers_files(enrolment: &Enrolment) -> bool {
    enrolment.files && enrolment.vnc != VNC_OFF
}

/// What the client's link offers, in its words: the desktop, the shell, then the files.
fn offered(enrolment: &Enrolment) -> String {
    let shell = match enrolment.ssh.as_str() {
        SSH_OFF => None,
        ssh => Some(format!("the sshd at {ssh}")),
    };
    let desktop = match enrolment.vnc.as_str() {
        VNC_OFF => None,
        desktop::BUILTIN => Some("this computer's screen".to_owned()),
        desktop::TEST_PATTERN => Some("a test pattern".to_owned()),
        vnc => Some(format!("the VNC server at {vnc}")),
    };
    let screens = match (desktop, shell) {
        (Some(desktop), Some(shell)) => format!("{desktop}, and {shell}"),
        (Some(desktop), None) => format!("{desktop}, and no shell"),
        (None, Some(shell)) => format!("{shell}, and no desktop"),
        (None, None) => "nothing".to_owned(),
    };
    if offers_files(enrolment) {
        format!("{screens}; its files too")
    } else {
        screens
    }
}

/// Runs the link with `enrolment` from `config` until it ends for good; `trial` a new build's
/// trial ([`update::TRIAL_LINKED`]); `own` whether this process may replace its own program
/// ([`Me::find`]).
async fn run(mut enrolment: Enrolment, config: &Path, trial: bool, own: bool) -> ExitCode {
    let server = match Server::new(&enrolment.url, enrolment.pin.as_deref()) {
        Ok(server) => server,
        Err(e) => {
            eprintln!("salsa-client: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    let mut backoff = backoff::Backoff::new(backoff::Random::seed());
    let me = Me::find(own && !trial);
    // A build this client couldn't take, which its next link says.
    let mut failed: Option<(String, String)> = None;
    loop {
        let mut said = me
            .as_ref()
            .map(|me| me.said(failed.as_ref()))
            .unwrap_or_default();
        let files = if offers_files(&enrolment) {
            "on"
        } else {
            "off"
        };
        said.push((FILES_HEADER, files.to_owned()));
        let outcome = match server
            .websocket("/client/link", &enrolment.token, &said)
            .await
        {
            Err(LinkError::Refused) => Outcome::Removed,
            Err(LinkError::Other(e)) => Outcome::Dropped(format!("{e:#}")),
            Ok(mut ws) if trial => {
                println!("{}", update::TRIAL_LINKED);
                let _ = ws.close(None).await;
                return ExitCode::SUCCESS;
            }
            Ok(ws) => {
                failed = None;
                // The program a Windows update replaced, which its process kept until it exited.
                #[cfg(windows)]
                if let Some(me) = &me {
                    let _ = std::fs::remove_file(windows_old(&me.exe));
                }
                let offered = offered(&enrolment);
                println!(
                    "salsa-client: connected to {} as the target {}; offering {offered}",
                    enrolment.url, enrolment.target
                );
                backoff.reset();
                // Trusted by a public authority's word, not by the pin: as in a browser from now on.
                if let Some(pin) = server.trust.pin()
                    && shown(ws.get_ref()).is_some_and(|shown| shown != pin)
                    && server.trust.set(None).is_ok()
                {
                    amend(config, &enrolment.token, |saved| saved.pin = None);
                    println!(
                        "salsa-client: a public authority vouches for the server's certificate \
                         now: this client trusts that, and no longer the certificate {pin}"
                    );
                }
                serve_link(ws, &server, &mut enrolment, config, me.as_ref()).await
            }
        };
        match outcome {
            Outcome::Removed => {
                if !forget(config, &enrolment) {
                    eprintln!(
                        "salsa-client: {} shut out this client's link: this computer was \
                         enrolled again, and {} holds the new enrolment, which a new client runs; \
                         this one stops",
                        enrolment.url,
                        config.display()
                    );
                    return ExitCode::from(EXIT_REPLACED);
                }
                eprintln!(
                    "salsa-client: {} says this computer was removed from it, or enrolled again \
                     elsewhere; its token is deleted",
                    enrolment.url
                );
                #[cfg(windows)]
                windows::stop_at_logon();
                #[cfg(not(windows))]
                systemd::gone(config);
                return ExitCode::from(EXIT_REMOVED);
            }
            Outcome::Replaced => {
                eprintln!(
                    "salsa-client: another salsa-client connected with this computer's \
                     enrolment; this one stops"
                );
                return ExitCode::from(EXIT_REPLACED);
            }
            Outcome::Dropped(why) => {
                let wait = backoff.dropped();
                eprintln!(
                    "salsa-client: no link to {} ({why}); trying again in {:.1} s",
                    enrolment.url,
                    wait.as_secs_f64()
                );
                tokio::time::sleep(wait).await;
            }
            Outcome::Refused(build, why) => {
                eprintln!(
                    "salsa-client: refused the build {build} {} offered: {why}; this client \
                     stays as it is, and tells the server",
                    enrolment.url
                );
                failed = Some((build, why));
            }
            Outcome::Update(ready) => {
                let me = me
                    .as_ref()
                    .expect("an update is fetched for a client that can take it");
                if enrolment.updates.key.as_deref() != Some(&ready.key) {
                    enrolment.updates.key = Some(ready.key.clone());
                    amend(config, &enrolment.token, |saved| {
                        saved.updates.key = Some(ready.key.clone());
                    });
                }
                println!(
                    "salsa-client: trying the build {} {} offered, with no session open",
                    ready.offer.build, enrolment.url
                );
                let why = take(&ready, me, config).await;
                let _ = std::fs::remove_file(&ready.path);
                eprintln!(
                    "salsa-client: the build {} didn't take: {why}; this client stays as it is, \
                     and tells the server",
                    ready.offer.build
                );
                failed = Some((ready.offer.build.clone(), why));
            }
            Outcome::Moved => {
                let wait = backoff.moved();
                println!(
                    "salsa-client: {} asked this link to move (the server is stopping or drained); \
                     linking again in {:.1} s",
                    enrolment.url,
                    wait.as_secs_f64()
                );
                tokio::time::sleep(wait).await;
            }
        }
    }
}

/// Serves the link until it ends: each `open` starts a stream.
async fn serve_link(
    ws: WebSocketStream<TlsStream<TcpStream>>,
    server: &Server,
    enrolment: &mut Enrolment,
    config: &Path,
    me: Option<&Me>,
) -> Outcome {
    let (mut tx, mut rx) = ws.split();
    let (failed_tx, mut failed_rx) = tokio::sync::mpsc::channel::<(String, String)>(16);
    // The sessions open, the build offered (being fetched, or fetched), and
    // one fetched and written, held until no session is open.
    let (open, mut idle) = tokio::sync::watch::channel(0usize);
    let open = Arc::new(open);
    let (fetched_tx, mut fetched_rx) = tokio::sync::mpsc::channel::<Fetched>(1);
    let mut fetching: Option<String> = None;
    let mut ready: Option<Ready> = None;
    // The move to the certificate the server named last; it ends with the link.
    let mut following = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(fetched) = fetched_rx.recv() => {
                let build = match &fetched {
                    Fetched::Checked { offer, .. } => &offer.build,
                    Fetched::Refused(build, _) | Fetched::Failed(build, _) => build,
                };
                // Taken back, or another build offered, while it was fetched.
                if fetching.as_ref() != Some(build) {
                    continue;
                }
                match fetched {
                    Fetched::Checked { offer, bytes, key } => {
                        let me = me.expect("a build is fetched for a client that can take it");
                        match write_next(me, offer, &bytes, key) {
                            Ok(fetched) if *idle.borrow() == 0 => return Outcome::Update(fetched),
                            Ok(fetched) => {
                                println!(
                                    "salsa-client: the build {} is fetched; it is tried once no \
                                     session is open",
                                    fetched.offer.build
                                );
                                ready = Some(fetched);
                            }
                            Err(why) => {
                                eprintln!(
                                    "salsa-client: {why}; it is fetched again when the server \
                                     offers it"
                                );
                                fetching = None;
                            }
                        }
                    }
                    Fetched::Refused(build, why) => return Outcome::Refused(build, why),
                    Fetched::Failed(_, why) => {
                        eprintln!("salsa-client: {why}; it is fetched again when the server offers it");
                        fetching = None;
                    }
                }
            }
            Ok(()) = idle.changed(), if ready.is_some() => {
                if *idle.borrow_and_update() == 0
                    && let Some(fetched) = ready.take()
                {
                    return Outcome::Update(fetched);
                }
            }
            failed = failed_rx.recv() => {
                if let Some((id, message)) = failed {
                    let text = serde_json::json!({ "failed": id, "message": message }).to_string();
                    if let Err(e) = tx.send(Message::Text(text.into())).await {
                        return Outcome::Dropped(e.to_string());
                    }
                }
            }
            message = rx.next() => match message {
                None => return Outcome::Dropped("the server closed the link".into()),
                Some(Err(e)) => return Outcome::Dropped(e.to_string()),
                Some(Ok(Message::Close(frame))) => {
                    return match frame.map(|f| u16::from(f.code)) {
                        Some(CLOSE_REMOVED) => Outcome::Removed,
                        Some(CLOSE_REPLACED) => Outcome::Replaced,
                        Some(CLOSE_MOVED) => Outcome::Moved,
                        Some(code) => Outcome::Dropped(format!("closed ({code})")),
                        None => Outcome::Dropped("closed".into()),
                    };
                }
                Some(Ok(Message::Text(text))) => {
                    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                    // `{"update": null}`: the offer is taken back (updates off, the build halted,
                    // a smaller share), and a build held for a session's end isn't taken.
                    if json.get("update").is_some_and(serde_json::Value::is_null)
                        && let Some(build) = fetching.take()
                    {
                        println!(
                            "salsa-client: {} took back its offer of the build {build}; this \
                             client stays on its own",
                            enrolment.url
                        );
                        if let Some(held) = ready.take() {
                            held.drop_file();
                        }
                    }
                    if let (Some(offer), Some(_)) = (update::Offer::of(&json), me)
                        && fetching.as_ref() != Some(&offer.build)
                    {
                        // Another build offered: the one held, if any, is dropped.
                        if let Some(held) = ready.take() {
                            held.drop_file();
                        }
                        println!(
                            "salsa-client: {} offers the build {}: fetching it",
                            enrolment.url, offer.build
                        );
                        fetching = Some(offer.build.clone());
                        let (server, tx, kept) =
                            (server.clone(), fetched_tx.clone(), enrolment.updates.key.clone());
                        tokio::spawn(async move {
                            let _ = tx.send(fetch(&server, offer, kept).await).await;
                        });
                    }
                    if let (Some(named), Some(pin)) = (trust::Named::of(&json), server.trust.pin()) {
                        following.abort_all();
                        match named.check(enrolment.updates.key.as_deref()) {
                            Ok(()) => {
                                if enrolment.updates.key.is_none() {
                                    enrolment.updates.key = Some(named.key.clone());
                                    amend(config, &enrolment.token, |saved| {
                                        saved.updates.key = Some(named.key);
                                    });
                                }
                                if named.sha256 != pin {
                                    following.spawn(follow(
                                        server.clone(),
                                        config.to_owned(),
                                        enrolment.token.clone(),
                                        named.sha256,
                                    ));
                                }
                            }
                            Err(why) => eprintln!(
                                "salsa-client: {} named its certificate {}, and this client \
                                 doesn't follow it: {why}. Once the server has that certificate \
                                 alone, enrol this computer again",
                                enrolment.url, named.sha256
                            ),
                        }
                    }
                    if let Some(id) = json["open"].as_str() {
                        let (server, enrolment, failed) =
                            (server.clone(), enrolment.clone(), failed_tx.clone());
                        let open = open.clone();
                        open.send_modify(|n| *n += 1);
                        let id = id.to_owned();
                        let kind = json["stream"].as_str().map(str::to_owned);
                        tokio::spawn(async move {
                            let opened = match kind.as_deref() {
                                // An ssh target's stream, to the sshd.
                                Some("ssh") => shell_stream(&server, &enrolment, &id).await,
                                Some("files") => file_stream(&server, &enrolment, &id).await,
                                _ => stream(&server, &enrolment, &id).await,
                            };
                            if let Err(message) = opened {
                                eprintln!("salsa-client: stream {id}: {message}");
                                let _ = failed.send((id, message)).await;
                            }
                            open.send_modify(|n| *n -= 1);
                        });
                    }
                }
                // Pings are answered as they are read.
                Some(Ok(_)) => {}
            },
        }
    }
}

/// One stream: the computer's VNC server, and the server's stream `id`, copied both ways. An
/// `Err` is what the server should say: the stream never opened.
async fn stream(server: &Server, enrolment: &Enrolment, id: &str) -> Result<(), String> {
    if enrolment.vnc == VNC_OFF {
        return Err(
            "this computer's Salsa client offers no desktop (its enrolment key offers the shell \
             alone)"
                .into(),
        );
    }
    if desktop::is_own(&enrolment.vnc) {
        return own_stream(server, enrolment, id).await;
    }
    let vnc = connect_local("VNC server", &enrolment.vnc).await?;
    relay_stream(server, enrolment, id, vnc).await
}

/// One shell's stream: the computer's sshd, and the server's stream `id`,
/// copied both ways. An `Err` is what the server should say.
async fn shell_stream(server: &Server, enrolment: &Enrolment, id: &str) -> Result<(), String> {
    if enrolment.ssh == SSH_OFF {
        return Err("this computer's Salsa client offers no shell (it runs with --ssh off)".into());
    }
    let sshd = connect_local("sshd", &enrolment.ssh).await?;
    relay_stream(server, enrolment, id, sshd).await
}

/// One stream of files: a file server with the signed-in person's rights, and the server's stream
/// `id`, copied both ways. An `Err` is what the server should say.
async fn file_stream(server: &Server, enrolment: &Enrolment, id: &str) -> Result<(), String> {
    if !offers_files(enrolment) {
        return Err("this computer's Salsa client offers no files: `salsa-client run --files on`, there, offers them; where it is a service, `salsa-client run --service --files on`, as who installed it (on Windows, an administrator)".into());
    }
    let served = files::person::open().await?;
    relay_stream(server, enrolment, id, served).await
}

/// A connection to this computer's `what` at `address`, or what the server should say.
async fn connect_local(what: &str, address: &str) -> Result<TcpStream, String> {
    let local = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
        .await
        .map_err(|_| format!("this computer's {what} at {address} didn't answer"))?
        .map_err(|e| format!("this computer's {what} at {address} isn't reachable: {e}"))?;
    let _ = local.set_nodelay(true);
    Ok(local)
}

/// The server's stream `id`, opened and relayed to `local` until either ends.
async fn relay_stream(
    server: &Server,
    enrolment: &Enrolment,
    id: &str,
    local: impl files::person::Stream,
) -> Result<(), String> {
    let ws = match server
        .websocket(&format!("/client/stream/{id}"), &enrolment.token, &[])
        .await
    {
        Ok(ws) => ws,
        // Nobody waits for an answer the stream itself couldn't carry.
        Err(LinkError::Refused) => return Ok(()),
        Err(LinkError::Other(e)) => {
            eprintln!("salsa-client: stream {id}: {e:#}");
            return Ok(());
        }
    };
    println!("salsa-client: a session opened (stream {id})");
    stream::relay(ws.split(), local, redial(server, enrolment, id), MAX_WRITE).await;
    println!("salsa-client: a session ended (stream {id})");
    Ok(())
}

/// One stream of the client's own screen: its RFB server on one end of a pipe in the process,
/// the server's stream relayed to the other.
async fn own_stream(server: &Server, enrolment: &Enrolment, id: &str) -> Result<(), String> {
    let screen = desktop::open(&enrolment.vnc)?;
    let ws = match server
        .websocket(&format!("/client/stream/{id}"), &enrolment.token, &[])
        .await
    {
        Ok(ws) => ws,
        Err(LinkError::Refused) => return Ok(()),
        Err(LinkError::Other(e)) => {
            eprintln!("salsa-client: stream {id}: {e:#}");
            return Ok(());
        }
    };
    println!("salsa-client: a session opened (stream {id})");
    let (near, far) = tokio::io::duplex(MAX_WRITE * 4);
    let name = hostname();
    let rfb = tokio::spawn(async move { rfb::serve(far, screen, &name).await });
    stream::relay(ws.split(), near, redial(server, enrolment, id), MAX_WRITE).await;
    match rfb.await {
        Ok(Err(e)) => println!("salsa-client: a session ended (stream {id}): {e:#}"),
        _ => println!("salsa-client: a session ended (stream {id})"),
    }
    Ok(())
}

/// The server's stream `id`, split, and the dial that opens it again when a drained node that
/// carries it asks it to move ([`stream`]).
type Split = (
    futures_util::stream::SplitSink<WebSocketStream<TlsStream<TcpStream>>, Message>,
    futures_util::stream::SplitStream<WebSocketStream<TlsStream<TcpStream>>>,
);

/// Dials the stream `id` again, for its move ([`stream::relay`]): `None` when it can't.
fn redial<'a>(
    server: &'a Server,
    enrolment: &'a Enrolment,
    id: &'a str,
) -> impl FnMut() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<Split>> + Send + 'a>>
{
    move || {
        Box::pin(async move {
            match server
                .websocket(
                    &format!("/client/stream/{id}?moved=1"),
                    &enrolment.token,
                    &[],
                )
                .await
            {
                Ok(ws) => Some(ws.split()),
                Err(LinkError::Refused) => None,
                Err(LinkError::Other(e)) => {
                    eprintln!("salsa-client: stream {id}: dialing it again to move it: {e:#}");
                    None
                }
            }
        })
    }
}

/// Refuses what this system can't do: the service's parts are Windows' alone.
fn check_system(command: &Command) -> Result<()> {
    if let Command::Run { mode, .. } = command
        && !matches!(mode, Mode::Alone | Mode::Files)
        && !cfg!(windows)
    {
        bail!("the service's parts are Windows' alone: on this system, `run` the client");
    }
    Ok(())
}

/// Before `enrol --service` sends anything, or `run --service` changes what is saved: on Linux, a
/// systemd that answers. On Windows, an administrator's run, the enrolment's folder for the system
/// and administrators alone, and the service stopped while its enrolment is replaced or changed.
/// Whether it stopped the service.
fn before_enrol(service: bool, config: &Path) -> Result<bool> {
    #[cfg(windows)]
    if service {
        return winservice::prepare(config);
    }
    #[cfg(not(windows))]
    if service {
        systemd::prepare(config)?;
    }
    let _ = (service, config);
    Ok(false)
}

/// After an `enrol --service` or a `run --service` that failed: the service it stopped runs again.
fn after_failed_enrol(stopped: bool) {
    #[cfg(windows)]
    if stopped {
        winservice::resume();
    }
    let _ = stopped;
}

/// After `enrol --service`, and for `run --service`: the service installed and started, which runs
/// the client.
fn install_service(config: &Path) -> ExitCode {
    #[cfg(windows)]
    match winservice::install(config) {
        Ok((program, log)) => {
            println!(
                "salsa-client: it runs as the Windows service \"{}\" ({}) from each start of \
                 the computer, before anyone logs on ({}); its log is {}",
                service::DISPLAY,
                service::NAME,
                program.display(),
                log.display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "salsa-client: {e:#}: the enrolment is saved in {}, but no service runs it; \
                 run the command again (with a new code, if it took one)",
                config.display()
            );
            ExitCode::FAILURE
        }
    }
    #[cfg(not(windows))]
    match systemd::install(config) {
        Ok(said) => {
            println!("salsa-client: {said}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "salsa-client: {e:#}: the enrolment is saved in {}, but no service runs it; try \
                 `salsa-client run --service`, or `salsa-client run` for one without",
                config.display()
            );
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if cfg!(windows) && args.is_empty() && std::io::stdin().is_terminal() {
        return opened();
    }
    start(&args)
}

/// Opened with no command, as from Windows' Explorer or a browser's downloads, where the window
/// closes as the program ends: asks for the command Salsa shows, and keeps what came of it in
/// view until Enter.
fn opened() -> ExitCode {
    let mut line = String::new();
    println!(
        "Salsa client: lets people and agents reach this computer through Salsa.\n\n\
         In Salsa, make an enrolment code for this computer (Connections, its connection, Make an\n\
         enrolment code). Copy the command it shows for Windows, paste it here and press Enter:\n"
    );
    let args = loop {
        line.clear();
        if !std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            return ExitCode::from(2);
        }
        let args = pasted(&line);
        match parse(&args) {
            Ok(Command::Enrol { .. }) => break args,
            Ok(_) => println!("\nThat isn't the command. It has the word enrol in it. Again:\n"),
            Err(e) => println!("\nThat command can't be used: {e:#}. Again:\n"),
        }
    };
    let code = start(&args);
    println!("\nPress Enter to close this window.");
    let _ = std::io::stdin().read_line(&mut line);
    code
}

/// The arguments in a pasted command: from `enrol` on, whatever names the program before it.
/// Nothing with `enrol` in it asks for help, which isn't an enrolment.
fn pasted(line: &str) -> Vec<String> {
    let words = line
        .split_whitespace()
        .map(|w| w.trim_matches('"').to_owned());
    let args: Vec<String> = words
        .skip_while(|w| w != "enrol" && w != "enroll")
        .collect();
    if args.is_empty() {
        vec!["help".to_owned()]
    } else {
        args
    }
}

fn start(args: &[String]) -> ExitCode {
    let command = match parse(args) {
        Ok(command) => command,
        Err(e) => {
            eprintln!("salsa-client: {e:#}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = check_system(&command) {
        eprintln!("salsa-client: {e:#}");
        return ExitCode::from(2);
    }
    // The service's parts that run no client themselves.
    #[cfg(windows)]
    if let Command::Run {
        config,
        mode,
        screen,
        ..
    } = &command
    {
        let screen = screen.as_deref().unwrap_or_default();
        match mode {
            Mode::Service => return winservice::dispatch(config.clone()),
            Mode::Session => return winservice::session(config, screen),
            Mode::Console => return winservice::console(screen),
            Mode::Files => return winservice::serve_files(screen),
            Mode::Link => {
                if let Err(e) = winservice::reach_console(screen) {
                    eprintln!("salsa-client: {e:#}");
                    return ExitCode::FAILURE;
                }
            }
            Mode::Alone => {}
        }
    }
    #[cfg(not(windows))]
    if let Command::Run {
        mode: Mode::Files,
        screen,
        ..
    } = &command
    {
        return files::person::on_stdio(screen.clone());
    }
    // Before anything reads the screen: its pixels are the monitor's.
    #[cfg(windows)]
    windows::dpi_aware();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("salsa-client: {e}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        match command {
            Command::Help => {
                print!("{USAGE}");
                ExitCode::SUCCESS
            }
            Command::Licences => {
                use std::io::Write;
                // A pipe that closes early (`| more`, quit) ends it quietly.
                match std::io::stdout()
                    .lock()
                    .write_all(salsa_notices::all().as_bytes())
                {
                    Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
                        eprintln!("salsa-client licences: {e}");
                        ExitCode::FAILURE
                    }
                    _ => ExitCode::SUCCESS,
                }
            }
            Command::Enrol {
                url,
                with,
                no_run,
                service,
                pin,
                offers,
                config,
            } => match before_enrol(service, &config) {
                Err(e) => {
                    eprintln!("salsa-client: {e:#}");
                    ExitCode::FAILURE
                }
                Ok(stopped) => match enrol(url, with, pin, offers, &config, service).await {
                    Ok(_) if service => install_service(&config),
                    Ok(_) if no_run => ExitCode::SUCCESS,
                    Ok(enrolment) => {
                        #[cfg(not(windows))]
                        println!(
                            "salsa-client: it runs until this window closes; to keep it running \
                             without it, stop it (Ctrl-C) and run it again with `run --service`"
                        );
                        run(enrolment, &config, false, true).await
                    }
                    Err(e) => {
                        eprintln!("salsa-client: {e:#}");
                        after_failed_enrol(stopped);
                        match e.downcast_ref::<key::Refused>() {
                            Some(refused) => ExitCode::from(refused.code),
                            None => ExitCode::FAILURE,
                        }
                    }
                },
            },
            Command::Run {
                vnc,
                ssh,
                files,
                config,
                mode,
                service,
                trial,
                screen: _,
            } => {
                let mut stopped = false;
                let ready = before_enrol(service, &config).and_then(|was| {
                    stopped = was;
                    load_for_run(&config, vnc, ssh, files)
                });
                match ready {
                    Ok(_) if service => install_service(&config),
                    Ok(enrolment) => run(enrolment, &config, trial, mode == Mode::Alone).await,
                    Err(e) => {
                        eprintln!("salsa-client: {e:#}");
                        after_failed_enrol(stopped);
                        ExitCode::FAILURE
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command as the app shows it, pasted into the window a double click opens.
    #[test]
    fn a_pasted_command_enrols() {
        let code = "K691-SGJ5-GCXD-0DCW-Q9D3";
        for line in [
            format!(
                ".\\salsa-client-windows-x86_64.exe enrol https://salsa.example.com {code}\r\n"
            ),
            format!("\"C:\\My files\\salsa-client.exe\" enrol https://salsa.example.com {code}"),
        ] {
            let given = pasted(&line);
            assert_eq!(given, ["enrol", "https://salsa.example.com", code]);
            assert!(matches!(parse(&given), Ok(Command::Enrol { .. })));
        }
        for line in ["", "https://salsa.example.com"] {
            assert!(matches!(parse(&pasted(line)), Ok(Command::Help)));
        }
    }

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    /// `enrol` and `run` make the client a service on both systems; the parts of one are Windows'
    /// alone.
    #[test]
    fn the_service_is_asked_for_with_enrol_or_run_and_its_parts_are_windows_alone() {
        let Command::Enrol { service, .. } = parse(&args(
            "enrol https://salsa.example CODE --service --config /c.json",
        ))
        .unwrap() else {
            panic!("not enrol");
        };
        assert!(service);
        let Command::Enrol { service, .. } = parse(&args(
            "enrol https://salsa.example --key sek_x --service --config /c.json",
        ))
        .unwrap() else {
            panic!("not enrol");
        };
        assert!(service);
        for (line, mode) in [
            ("run", Mode::Alone),
            ("service", Mode::Service),
            ("link --screen p", Mode::Link),
            ("session --screen p", Mode::Session),
            ("console --screen p", Mode::Console),
        ] {
            let Command::Run { mode: got, .. } =
                parse(&args(&format!("{line} --config /c.json"))).unwrap()
            else {
                panic!("not a run");
            };
            assert_eq!(got, mode, "{line}");
        }
        for bad in [
            // The service runs it: nothing to run later.
            "enrol https://salsa.example CODE --service --no-run",
            "run --service --trial",
            "service --service",
            // The service's parts take the enrolment as it is saved.
            "link --screen p --vnc test-pattern",
            // Each part is told the pipe between them, and nothing else is.
            "console",
            "run --screen p",
            "service --ssh off",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        // `run --service --files off` is what the help and the guides name for a service: taken on
        // every system, for the enrolment kept.
        let Command::Run { service, files, .. } =
            parse(&args("run --service --files off --config /c.json")).unwrap()
        else {
            panic!("not a run");
        };
        assert!(service && files == Some(false));
        // Off Windows its parts are refused.
        let run = "run --config /c.json";
        for (line, refused) in [
            (
                "enrol https://salsa.example CODE --service --config /c.json",
                false,
            ),
            ("console --screen p --config /c.json", !cfg!(windows)),
            (run, false),
            (&format!("{run} --service --files off"), false),
        ] {
            let refusal = check_system(&parse(&args(line)).unwrap());
            assert_eq!(refusal.is_err(), refused, "{line}: {refusal:?}");
        }
    }

    #[test]
    fn the_token_is_written_to_a_file_made_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("client.json");
        // A file left where the enrolment is written first, linked to one its maker reads.
        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, "mine").unwrap();
        std::fs::hard_link(&elsewhere, config.with_extension("json.tmp")).unwrap();
        let enrolment = Enrolment {
            url: "https://salsa.example".into(),
            pin: None,
            target: "pc".into(),
            token: "sct_secret".into(),
            vnc: "test-pattern".into(),
            ssh: SSH_OFF.into(),
            files: true,
            updates: Kept::default(),
        };
        save(&config, &enrolment).unwrap();
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "mine");
        assert_eq!(load(&config).unwrap(), enrolment);
    }

    #[test]
    fn a_removed_client_keeps_an_enrolment_made_since() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("client.json");
        let mine = Enrolment {
            url: "https://salsa.example".into(),
            pin: None,
            target: "pc".into(),
            token: "sct_old".into(),
            vnc: "test-pattern".into(),
            ssh: SSH_OFF.into(),
            files: true,
            updates: Kept::default(),
        };
        // Its own: deleted.
        save(&config, &mine).unwrap();
        assert!(forget(&config, &mine));
        assert!(!config.exists());
        // Gone already: as good.
        assert!(forget(&config, &mine));
        // Enrolled again on this computer since, which shut its link out: the new one is kept.
        let new = Enrolment {
            token: "sct_new".into(),
            ..mine.clone()
        };
        save(&config, &new).unwrap();
        assert!(!forget(&config, &mine));
        assert_eq!(load(&config).unwrap(), new);
    }

    #[test]
    fn the_command_line_is_checked() {
        let config = PathBuf::from("/tmp/c.json");
        match parse(&args(
            "enrol https://salsa.example:8443/ ABCD-EFGH --pin AA:bb --vnc 127.0.0.1:5901 --config /tmp/c.json",
        )) {
            Err(e) => assert!(e.to_string().contains("64 hex digits"), "{e}"),
            Ok(_) => panic!("a short pin was taken"),
        }
        let pin = "AB".repeat(32);
        let Command::Enrol {
            url,
            pin: got,
            offers: Offers { vnc, .. },
            config: c,
            ..
        } = parse(&args(&format!(
            "enrol https://salsa.example:8443/ ABCD --pin {pin} --vnc 127.0.0.1:5901 --config /tmp/c.json"
        )))
        .unwrap()
        else {
            panic!("not enrol");
        };
        assert_eq!(url, "https://salsa.example:8443");
        assert_eq!(got.unwrap(), "ab".repeat(32));
        assert_eq!(vnc, "127.0.0.1:5901");
        assert_eq!(c, config);
        for bad in [
            "enrol http://salsa.example CODE",
            "enrol https://salsa.example/app CODE",
            "enrol https://salsa.example CODE --vnc 5900",
            "run --pin x",
            "run extra",
            "--nope",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        assert!(matches!(
            parse(&args("run --config /x")).unwrap(),
            Command::Run { vnc: None, .. }
        ));
        // A VNC server that moved is given to run, checked as enrol's.
        let Command::Run { vnc, .. } = parse(&args("run --vnc 127.0.0.1:5901")).unwrap() else {
            panic!("not run");
        };
        assert_eq!(vnc.as_deref(), Some("127.0.0.1:5901"));
        assert!(parse(&args("run --vnc 5901")).is_err());
        assert!(matches!(parse(&[]).unwrap(), Command::Help));
        for word in ["licences", "licenses"] {
            assert!(matches!(
                parse(&[word.to_owned()]).unwrap(),
                Command::Licences
            ));
        }
    }

    /// `enrol URL --key KEY`, with its own options, which a code refuses; and
    /// `--no-run` for either.
    #[test]
    fn a_key_s_enrolment_takes_its_options() {
        let Command::Enrol {
            with: Credential::Key(key),
            no_run,
            ..
        } = parse(&args(
            "enrol https://salsa.example --key sek_x --name pc-7 --host-key /k.pub \
             --principals /p --wait 30 --no-run",
        ))
        .unwrap()
        else {
            panic!("not a key's enrolment");
        };
        assert!(no_run);
        assert_eq!(
            (
                key.key.as_str(),
                key.name.as_deref(),
                key.host_key.as_deref(),
                key.wait_s
            ),
            ("sek_x", Some("pc-7"), Some("/k.pub"), 30)
        );
        assert_eq!(key.principals.as_deref(), Some(Path::new("/p")));
        let Command::Enrol {
            with: Credential::Key(key),
            no_run,
            ..
        } = parse(&args("enrol https://salsa.example --key sek_x")).unwrap()
        else {
            panic!("not a key's enrolment");
        };
        assert!(!no_run);
        assert_eq!(key.wait_s, key::DEFAULT_WAIT_S);
        assert!(matches!(
            parse(&args("enrol https://salsa.example CODE --no-run")).unwrap(),
            Command::Enrol {
                with: Credential::Code(_),
                no_run: true,
                ..
            }
        ));
        for bad in [
            "enrol https://salsa.example CODE --key sek_x",
            "enrol https://salsa.example CODE --name pc",
            "enrol https://salsa.example --key sek_x --wait soon",
            "enrol https://salsa.example",
            "run --key sek_x",
            "run --no-run",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
    }

    /// `--ssh` is the computer's sshd, 127.0.0.1:22 unless given, or off.
    #[test]
    fn the_sshd_is_given_or_off() {
        let Command::Enrol {
            offers: Offers { ssh, .. },
            ..
        } = parse(&args("enrol https://salsa.example CODE")).unwrap()
        else {
            panic!("not enrol");
        };
        assert_eq!(ssh, "127.0.0.1:22");
        let Command::Enrol {
            offers: Offers { ssh, .. },
            ..
        } = parse(&args("enrol https://salsa.example CODE --ssh off")).unwrap()
        else {
            panic!("not enrol");
        };
        assert_eq!(ssh, "off");
        let Command::Run { ssh, .. } = parse(&args("run --ssh [::1]:2222")).unwrap() else {
            panic!("not run");
        };
        assert_eq!(ssh.as_deref(), Some("[::1]:2222"));
        for bad in [
            "run --ssh 22",
            "run --ssh :22",
            "run --ssh h:0",
            "run --ssh",
        ] {
            let e = parse(&args(bad)).err().unwrap().to_string();
            assert!(e.contains("--ssh"), "{bad}: {e}");
        }
        // An enrolment saved before --ssh existed offers the default.
        let old: Enrolment = serde_json::from_str(
            r#"{"url": "https://s.example", "target": "box", "token": "t", "vnc": "127.0.0.1:5900"}"#,
        )
        .unwrap();
        assert_eq!(old.ssh, DEFAULT_SSH);
    }

    #[test]
    fn a_relative_config_is_made_absolute() {
        // On Windows it goes into the Run key, which a logon runs from another directory.
        let here = std::env::current_dir().unwrap();
        for line in [
            "enrol https://salsa.example CODE --vnc test-pattern --config client.json",
            "run --config client.json",
        ] {
            let (Command::Enrol { config, .. } | Command::Run { config, .. }) =
                parse(&args(line)).unwrap()
            else {
                panic!("{line}: not enrol or run");
            };
            assert_eq!(config, here.join("client.json"), "{line}");
        }
        let Command::Run { config, .. } = parse(&args("run")).unwrap() else {
            panic!("not run");
        };
        assert!(config.is_absolute(), "{}", config.display());
    }

    #[test]
    fn a_screen_of_its_own_is_taken_where_it_can_be_offered() {
        assert!(parse(&args("enrol https://salsa.example CODE --vnc test-pattern")).is_ok());
        assert!(parse(&args("run --vnc test-pattern")).is_ok());
        for line in [
            "enrol https://salsa.example CODE --vnc builtin",
            "run --vnc builtin",
        ] {
            let got = parse(&args(line));
            if cfg!(windows) {
                assert!(got.is_ok(), "{line}");
            } else {
                let e = got.err().unwrap().to_string();
                assert!(e.contains("on Windows alone"), "{line}: {e}");
            }
        }
        // What --vnc may be is said as this system has it: builtin on Windows alone.
        let e = parse(&args("run --vnc nonsense"))
            .err()
            .unwrap()
            .to_string();
        assert_eq!(e.contains("builtin"), cfg!(windows), "{e}");
        assert!(e.contains("HOST:PORT"), "{e}");
    }

    #[cfg(not(windows))]
    #[test]
    fn run_refuses_a_saved_screen_this_system_cannot_offer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.json");
        let enrolment = Enrolment {
            url: "https://salsa.example".into(),
            pin: None,
            target: "box".into(),
            token: "sct_x".into(),
            vnc: desktop::BUILTIN.into(),
            ssh: DEFAULT_SSH.into(),
            files: true,
            updates: Kept::default(),
        };
        save(&path, &enrolment).unwrap();
        let e = format!("{:#}", load_for_run(&path, None, None, None).unwrap_err());
        assert!(e.contains("on Windows alone"), "{e}");
        // Given a VNC server of this computer, it runs on it, saved.
        let moved = load_for_run(&path, Some(DEFAULT_VNC.into()), None, None).unwrap();
        assert_eq!(moved.vnc, DEFAULT_VNC);
    }

    #[test]
    fn a_keys_computer_says_only_what_it_offers() {
        let mut enrolment = Enrolment {
            url: "https://salsa.example".into(),
            pin: None,
            target: "box".into(),
            token: "sct_x".into(),
            vnc: desktop::TEST_PATTERN.into(),
            ssh: DEFAULT_SSH.into(),
            files: true,
            updates: Kept::default(),
        };
        assert_eq!(
            offered(&enrolment),
            "a test pattern, and the sshd at 127.0.0.1:22; its files too"
        );
        // A key that offers the desktop alone: no sshd named.
        enrolment.ssh = SSH_OFF.into();
        assert_eq!(
            offered(&enrolment),
            "a test pattern, and no shell; its files too"
        );
        enrolment.files = false;
        assert_eq!(offered(&enrolment), "a test pattern, and no shell");
        // A key that offers the shell alone: no desktop named, and none served, nor any files.
        enrolment.files = true;
        enrolment.ssh = DEFAULT_SSH.into();
        enrolment.vnc = VNC_OFF.into();
        assert_eq!(
            offered(&enrolment),
            "the sshd at 127.0.0.1:22, and no desktop"
        );
        // Saved so, it runs; `--vnc off` is no VNC server a person gives.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.json");
        save(&path, &enrolment).unwrap();
        assert_eq!(load_for_run(&path, None, None, None).unwrap().vnc, VNC_OFF);
        assert!(check_vnc(VNC_OFF).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_enrolment_is_saved_for_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/client.json");
        let enrolment = Enrolment {
            url: "https://salsa.example".into(),
            pin: None,
            target: "box".into(),
            token: "sct_x".into(),
            vnc: DEFAULT_VNC.into(),
            ssh: DEFAULT_SSH.into(),
            files: true,
            updates: Kept::default(),
        };
        save(&path, &enrolment).unwrap();
        assert_eq!(load(&path).unwrap(), enrolment);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    /// The same `enrol --key` run again (a boot script, a
    /// software-distribution tool) keeps the enrolment the computer holds for that server and
    /// sends nothing, so it never becomes a second target; another server's is replaced.
    #[tokio::test]
    async fn a_key_s_enrolment_run_again_sends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("client.json");
        // Nothing listens on port 1: an enrolment that sends anything fails.
        let url = "https://127.0.0.1:1".to_owned();
        let with = || {
            Credential::Key(KeyArgs {
                key: "sek_x".into(),
                name: Some("pc-7".into()),
                host_key: None,
                principals: None,
                wait_s: 0,
            })
        };
        let enrol_here = |url: String| {
            let config = config.clone();
            async move {
                enrol(
                    url,
                    with(),
                    None,
                    Offers {
                        vnc: "test-pattern".into(),
                        ssh: SSH_OFF.into(),
                        files: true,
                    },
                    &config,
                    false,
                )
                .await
            }
        };
        // None saved: it is sent (and fails to connect).
        assert!(enrol_here(url.clone()).await.is_err());
        let saved = Enrolment {
            url: url.clone(),
            pin: None,
            target: "pc-7".into(),
            token: "sct_x".into(),
            vnc: "test-pattern".into(),
            ssh: SSH_OFF.into(),
            files: true,
            updates: Kept::default(),
        };
        save(&config, &saved).unwrap();
        assert_eq!(enrol_here(url.clone()).await.unwrap(), saved);
        assert_eq!(load(&config).unwrap(), saved, "kept as it was");
        // Another server's enrolment is no reason to send nothing.
        assert!(enrol_here("https://127.0.0.1:2".into()).await.is_err());
        // A code is sent whatever is saved: an admin's code enrols the computer again.
        let code = enrol(
            url,
            Credential::Code("ABCD".into()),
            None,
            Offers {
                vnc: "test-pattern".into(),
                ssh: SSH_OFF.into(),
                files: true,
            },
            &config,
            false,
        )
        .await;
        assert!(code.is_err());
    }

    /// `--ssh off` says the computer offers no shell, in place of
    /// a host key, so that a key that offers both enrols its desktop alone.
    #[test]
    fn a_computer_with_no_shell_says_so() {
        let body = |ssh: &str, pin: Option<&str>| -> serde_json::Value {
            serde_json::from_str(&key_body("sek_x", "pc", ssh, pin.map(str::to_owned))).unwrap()
        };
        assert_eq!(
            body(SSH_OFF, None),
            serde_json::json!({"key": "sek_x", "hostname": "pc", "shell": false})
        );
        assert_eq!(
            body(DEFAULT_SSH, Some("SHA256:x")),
            serde_json::json!({"key": "sek_x", "hostname": "pc", "host_key": "SHA256:x"})
        );
        assert_eq!(
            body(DEFAULT_SSH, None),
            serde_json::json!({"key": "sek_x", "hostname": "pc"})
        );
    }

    #[test]
    fn run_saves_a_vnc_server_that_moved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.json");
        let enrolment = Enrolment {
            url: "https://salsa.example".into(),
            pin: Some("ab".repeat(32)),
            target: "box".into(),
            token: "sct_x".into(),
            vnc: DEFAULT_VNC.into(),
            ssh: DEFAULT_SSH.into(),
            files: true,
            updates: Kept::default(),
        };
        save(&path, &enrolment).unwrap();
        // None, or the same one, leaves it as it was.
        assert_eq!(load_for_run(&path, None, None, None).unwrap(), enrolment);
        assert_eq!(
            load_for_run(&path, Some(DEFAULT_VNC.into()), None, None).unwrap(),
            enrolment
        );
        let moved = load_for_run(&path, Some("127.0.0.1:5901".into()), None, None).unwrap();
        let want = Enrolment {
            vnc: "127.0.0.1:5901".into(),
            ..enrolment
        };
        assert_eq!(moved, want);
        // Saved: the next run without --vnc keeps it, and the rest of the enrolment is unchanged.
        assert_eq!(load(&path).unwrap(), want);
        // So is an sshd that moved, or turned off.
        let off = load_for_run(&path, None, Some("off".into()), None).unwrap();
        let want = Enrolment {
            ssh: "off".into(),
            ..want
        };
        assert_eq!(off, want);
        assert_eq!(load(&path).unwrap(), want);
        // And whether its files are offered.
        let none = load_for_run(&path, None, None, Some(false)).unwrap();
        let want = Enrolment {
            files: false,
            ..want
        };
        assert_eq!(none, want);
        assert_eq!(load(&path).unwrap(), want);
    }

    /// A new enrolment offers files unless told not to; one saved before a client knew of them
    /// doesn't, until somebody at the computer says so.
    #[test]
    fn files_are_offered_unless_turned_off() {
        let old = r#"{"url":"https://salsa.example","target":"box","token":"t","vnc":"off"}"#;
        let mut enrolment: Enrolment = serde_json::from_str(old).unwrap();
        assert!(!enrolment.files);
        enrolment.files = true;
        // They come with the desktop.
        assert!(!offers_files(&enrolment));
        enrolment.vnc = desktop::TEST_PATTERN.into();
        assert!(offers_files(&enrolment));
        let files = |line: &str| match parse(&args(line)).unwrap() {
            Command::Enrol { offers, .. } => Some(offers.files),
            Command::Run { files, .. } => files,
            _ => panic!("{line}"),
        };
        assert_eq!(files("enrol https://salsa.example CODE"), Some(true));
        assert_eq!(
            files("enrol https://salsa.example CODE --files off"),
            Some(false)
        );
        assert_eq!(files("run"), None);
        assert_eq!(files("run --files on"), Some(true));
        assert!(parse(&args("run --files maybe")).is_err());
    }

    #[test]
    fn a_host_name_is_cleaned() {
        let name = hostname();
        assert!(!name.is_empty());
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        );
    }
}
