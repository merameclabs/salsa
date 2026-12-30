//! `salsa-dev testenv sshd`: a throwaway, unprivileged OpenSSH `sshd` on 127.0.0.1 that logs in
//! as the current user, and gives every session a clean, predictable shell.
//!
//! **Certificates only**. It has no `authorized_keys`: it trusts the user
//! CAs in `user_ca_keys` (`TrustedUserCAKeys`) for the principals in `principals`
//! (`AuthorizedPrincipalsFile`), both of which sshd reads at each login, so tests append to them
//! while it runs. Its host key has a host certificate from its own host CA (`host_ca`), for
//! `127.0.0.1` and `localhost` unless told otherwise. `session.sh`, the `ForceCommand`, appends
//! each session's certificate (`ExposeAuthInfo`) to `auth.log`, for `ssh-keygen -L`.
//!
//! **PTYs in a user namespace.** When sshd allocates a PTY it chowns it to the user and the `tty`
//! group, and a failed chown is fatal. Where the `tty` group's gid isn't mapped into our user
//! namespace (as where only the user's own uid and gid are mapped), that chown fails
//! with EINVAL. sshd then runs through [`USERNS_HELPER`]: a nested user and mount namespace whose
//! `/etc/group` has no `tty` group, so sshd falls back to the user's own gid, which works. Only
//! unprivileged namespaces are involved, and the network and pid namespaces stay shared.

use std::convert::Infallible;
use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

pub use crate::authsshd::{
    Account, AuthConfig, AuthMethod, AuthSshd, AuthSshdInfo, Round, RoundPrompt,
};

/// The test shell's prompt as a screen shows it: its `PS1` without the trailing space.
pub const PROMPT: &str = "salsa-test$";

/// The hidden `salsa-dev` subcommand that runs sshd in the namespace described above.
pub const USERNS_HELPER: &str = "__sshd-userns";

/// How long sshd may take to start listening.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// The host certificate's principals when none are given.
pub const HOST_CERT_PRINCIPALS: [&str; 2] = ["127.0.0.1", "localhost"];

/// How to start a test sshd: `testenv sshd`'s flags, whose help these comments are.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct SshdOptions {
    /// The port of 127.0.0.1 it listens on [default: a free one]. Where the network is its own
    /// (`tools/harness/own-machine`), whoever starts it can so say beforehand which port to carry.
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
    /// Write `MaxSessions N` into sshd's config: the sessions (channels) one connection may
    /// open [default: no such line, so OpenSSH's 10].
    #[arg(long, value_name = "N")]
    pub max_sessions: Option<u16>,
    /// A file of user CA public keys to trust (TrustedUserCAKeys); repeat it for more.
    #[arg(long = "user-ca", value_name = "FILE")]
    pub user_ca: Vec<PathBuf>,
    /// A target whose principal, NAME/USER, may log in (AuthorizedPrincipalsFile); repeat it
    /// for more.
    #[arg(long = "target", value_name = "NAME")]
    pub targets: Vec<String>,
    /// A principal of the host certificate, instead of 127.0.0.1 and localhost; repeat it for
    /// more.
    #[arg(long = "host-cert-principal", value_name = "P")]
    pub host_cert_principals: Vec<String>,
    /// The host certificate is valid from 2 hours ago to 1 hour ago.
    #[arg(long)]
    pub host_cert_expired: bool,
    /// No host certificate: sshd presents its bare host key.
    #[arg(long)]
    pub no_host_cert: bool,
    /// AllowTcpForwarding yes [default: no].
    #[arg(long)]
    pub allow_tcp_forwarding: bool,
    /// The `sftp` subsystem's program, by absolute path [default: OpenSSH's sftp-server]. A
    /// stand-in that never answers holds file requests open, as a slow target would.
    #[arg(long, value_name = "PROGRAM")]
    pub sftp_server: Option<PathBuf>,
    /// The sessions' HOME and working directory, an existing directory (`just demo-local`'s
    /// home of its own) [default: HOME is a new directory beside sshd's files, and the working
    /// directory is the one sshd gives, the user's own home].
    #[arg(long, value_name = "DIR")]
    pub home: Option<PathBuf>,
    /// A variable every session's shell starts with, beside the few it always has; repeat it for
    /// more. `just demo-local` marks its sessions SALSA_DEMO_LOCAL=DIR, by which it finds at its
    /// stop what an agent left running there.
    #[arg(long = "session-env", value_name = "NAME=VALUE")]
    pub session_env: Vec<String>,
}

/// How a target table trusts the sshd's host key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// `host_key_sha256`, a pin.
    Pin(String),
    /// `host_ca`, a host CA's public key line.
    Ca(String),
}

/// What a running test sshd reports, as `testenv sshd --json` prints it.
#[derive(Debug, Clone)]
pub struct SshdInfo {
    pub port: u16,
    pub user: String,
    /// `SHA256:<base64>`, as `ssh-keygen -lf` prints it.
    pub host_key_sha256: String,
    /// The host CA's public key line (`host_ca.pub`), or `None` with no host certificate.
    pub host_ca: Option<String>,
    /// `TrustedUserCAKeys`.
    pub user_ca_keys: PathBuf,
    /// `AuthorizedPrincipalsFile`.
    pub principals: PathBuf,
    /// Each session's certificate, as `session.sh` appends it.
    pub auth_log: PathBuf,
    pub log_file: PathBuf,
    pub pid: u32,
    pub dir: PathBuf,
}

impl SshdInfo {
    /// `{"port","user","host_key_sha256","host_ca","user_ca_keys","principals","auth_log",
    /// "log_file","pid","dir"}`
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "port": self.port,
            "user": self.user,
            "host_key_sha256": self.host_key_sha256,
            "host_ca": self.host_ca,
            "user_ca_keys": self.user_ca_keys,
            "principals": self.principals,
            "auth_log": self.auth_log,
            "log_file": self.log_file,
            "pid": self.pid,
            "dir": self.dir,
        })
    }

    /// The pin of the sshd's host key.
    pub fn pin(&self) -> Trust {
        Trust::Pin(self.host_key_sha256.clone())
    }

    /// A `salsa serve --config` target table for this sshd, with no key: its sessions log in
    /// with certificates, for the principal `NAME/USER`.
    pub fn target_toml(&self, name: &str, trust: &Trust) -> String {
        let trust = match trust {
            Trust::Pin(pin) => format!("host_key_sha256 = {pin:?}"),
            Trust::Ca(ca) => format!("host_ca = {ca:?}"),
        };
        format!(
            "[[target]]\nname = {name:?}\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = {}\n\
             user = {:?}\n{trust}\n",
            self.port, self.user,
        )
    }

    /// Lists the target `name`'s principal, `NAME/USER`: its sessions may log in. sshd reads
    /// the file at each login.
    pub fn allow(&self, name: &str) -> Result<()> {
        append_line(&self.principals, &format!("{name}/{}", self.user))
    }

    /// Trusts the user CA whose public key is `line`. sshd reads the file at each login.
    pub fn trust_user_ca(&self, line: &str) -> Result<()> {
        append_line(&self.user_ca_keys, line.trim())
    }

    /// Trusts the user CA of the server whose state directory is `state`
    /// (`STATE/keys/ssh-user-ca.pub`).
    pub fn trust_state(&self, state: &Path) -> Result<()> {
        self.trust_user_ca(&state_user_ca(state)?)
    }
}

/// The user CA of the server whose state directory is `state`: `STATE/keys/ssh-user-ca.pub`.
pub(crate) fn state_user_ca(state: &Path) -> Result<String> {
    let path = state.join("keys/ssh-user-ca.pub");
    std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
}

/// Appends `line` to `path` unless it holds it already.
pub(crate) fn append_line(path: &Path, line: &str) -> Result<()> {
    use std::io::Write;
    let text = std::fs::read_to_string(path).unwrap_or_default();
    if text.lines().any(|l| l == line) {
        return Ok(());
    }
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    writeln!(file, "{line}").with_context(|| format!("writing {}", path.display()))
}

/// A running test sshd. Dropping it stops sshd and deletes its directory.
pub struct Sshd {
    child: Child,
    info: SshdInfo,
    _dir: tempfile::TempDir,
}

impl Sshd {
    /// Generates the keys and config in a fresh temporary directory, starts sshd on a free port,
    /// and waits until it listens.
    pub fn start() -> Result<Self> {
        Self::start_with(&SshdOptions::default())
    }

    /// [`Sshd::start`], with `options`.
    pub fn start_with(options: &SshdOptions) -> Result<Self> {
        let sshd = which("sshd")?;
        let bash = which("bash")?;
        let env = which("env")?;
        let path = std::env::var("PATH").unwrap_or_default();
        let user = nix::unistd::User::from_uid(nix::unistd::getuid())
            .context("looking up the current user")?
            .context("the current user has no passwd entry")?
            .name;

        let tmp = tempfile::Builder::new().prefix("salsa-sshd-").tempdir()?;
        let dir = tmp.path().to_path_buf();
        let home = match &options.home {
            Some(home) => {
                std::path::absolute(home).with_context(|| format!("--home {}", home.display()))?
            }
            None => {
                let home = dir.join("home");
                std::fs::create_dir(&home)?;
                home
            }
        };
        if !home.is_dir() {
            bail!("--home {} isn't a directory", home.display());
        }
        for var in &options.session_env {
            if !is_env_assignment(var) {
                bail!("--session-env {var:?} isn't NAME=VALUE (NAME letters, digits and _)");
            }
        }
        let host_key = dir.join("ssh_host_ed25519_key");
        let host_ca = dir.join("host_ca");
        keygen(&host_key, "salsa-testenv-host")?;
        keygen(&host_ca, "salsa-testenv-host-ca")?;
        let host_key_sha256 = fingerprint(&host_key.with_extension("pub"))?;
        let host_cert = if options.no_host_cert {
            None
        } else {
            let principals = if options.host_cert_principals.is_empty() {
                HOST_CERT_PRINCIPALS.join(",")
            } else {
                options.host_cert_principals.join(",")
            };
            let validity = if options.host_cert_expired {
                "-2h:-1h"
            } else {
                "-5m:+1d"
            };
            certify_host_key(&host_ca, &host_key, &principals, validity)?;
            Some(dir.join("ssh_host_ed25519_key-cert.pub"))
        };
        let host_ca_line = std::fs::read_to_string(host_ca.with_extension("pub"))?
            .trim()
            .to_owned();

        // The trust files: the user CAs and the principals sshd accepts.
        let user_ca_keys = dir.join("user_ca_keys");
        let mut cas = String::new();
        for file in &options.user_ca {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("reading --user-ca {}", file.display()))?;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                cas.push_str(line.trim());
                cas.push('\n');
            }
        }
        std::fs::write(&user_ca_keys, cas)?;
        let principals = dir.join("principals");
        let listed: String = options
            .targets
            .iter()
            .map(|t| format!("{t}/{user}\n"))
            .collect();
        std::fs::write(&principals, listed)?;
        let auth_log = dir.join("auth.log");
        std::fs::write(&auth_log, "")?;

        let session = dir.join("session.sh");
        std::fs::write(
            &session,
            session_script(
                &bash,
                &env,
                &home,
                options.home.is_some(),
                &path,
                &options.session_env,
                &auth_log,
            ),
        )?;
        std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o755))?;

        let config = dir.join("sshd_config");
        let log_file = dir.join("sshd.log");
        let sftp = match &options.sftp_server {
            Some(program) => program.clone(),
            None => sftp_server()?,
        };
        // sshd is told its port by number: on one another process took after the pick, it exits
        // and is started again on another (or, of a port asked for, on that one).
        let pick = || options.port.map_or_else(free_port, Ok);
        let ((child, port), _) = on_picked_port(pick, |port| {
            std::fs::write(
                &config,
                sshd_config(&Config {
                    dir: &dir,
                    host_key: &host_key,
                    host_cert: host_cert.as_deref(),
                    port,
                    user: &user,
                    max_sessions: options.max_sessions,
                    allow_tcp_forwarding: options.allow_tcp_forwarding,
                    sftp: &sftp,
                }),
            )?;
            std::fs::write(&log_file, "")?;
            let sshd_args: Vec<OsString> = vec![
                "-D".into(),
                "-E".into(),
                log_file.clone().into(),
                "-f".into(),
                config.clone().into(),
            ];
            let mut command = if tty_gid_unmapped()? {
                let group_file = dir.join("group");
                std::fs::write(&group_file, group_without_tty()?)?;
                let mut c = Command::new(helper_binary()?);
                c.arg(USERNS_HELPER)
                    .arg(&group_file)
                    .arg(&sshd)
                    .args(&sshd_args);
                c
            } else {
                let mut c = Command::new(&sshd);
                c.args(&sshd_args);
                c
            };
            let mut child = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
                .with_context(|| format!("starting {}", sshd.display()))?;
            wait_sshd_listening(&mut child, port, &log_file)?;
            Ok((child, port))
        })?;
        let pid = child.id();
        Ok(Self {
            child,
            info: SshdInfo {
                port,
                user,
                host_key_sha256,
                host_ca: host_cert.is_some().then_some(host_ca_line),
                user_ca_keys,
                principals,
                auth_log,
                log_file,
                pid,
                dir,
            },
            _dir: tmp,
        })
    }

    pub fn info(&self) -> &SshdInfo {
        &self.info
    }

    /// Whether sshd has exited, and how.
    pub fn try_wait(&mut self) -> Result<Option<std::process::ExitStatus>> {
        Ok(self.child.try_wait()?)
    }

    /// Stops sshd (SIGTERM, then SIGKILL after 2 s) and deletes the directory.
    pub fn stop(mut self) {
        self.terminate();
    }

    fn terminate(&mut self) {
        terminate_child(&mut self.child);
    }
}

/// sshd logs `Server listening on 127.0.0.1 port N.` once it accepts connections. Watching the
/// log, rather than connecting, keeps readiness checks out of the log's connection list, and the
/// line is sshd's own: another process's listener on the port isn't taken for it. Stops sshd when
/// it doesn't listen; a [`PortInUse`] when it exited for the port being taken.
fn wait_sshd_listening(child: &mut Child, port: u16, log_file: &Path) -> Result<()> {
    let want = format!("Server listening on 127.0.0.1 port {port}");
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        let log = std::fs::read_to_string(log_file).unwrap_or_default();
        if log.contains(&want) {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            if let Some(taken) = in_use_after_exit("sshd", port, &log) {
                return Err(taken.into());
            }
            bail!("sshd exited ({status}) before listening. Its log:\n{log}");
        }
        if Instant::now() > deadline {
            terminate_child(child);
            bail!("sshd didn't listen within {START_TIMEOUT:?}. Its log:\n{log}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Whether the `tty` group exists but its gid isn't mapped into this user namespace.
fn tty_gid_unmapped() -> Result<bool> {
    let Some(tty) = nix::unistd::Group::from_name("tty")? else {
        return Ok(false);
    };
    let gid = tty.gid.as_raw();
    let map = std::fs::read_to_string("/proc/self/gid_map")?;
    let mapped = map.lines().any(|line| {
        let f: Vec<u64> = line
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        f.len() == 3 && (f[0]..f[0] + f[2]).contains(&u64::from(gid))
    });
    Ok(!mapped)
}

/// `/etc/group` without the `tty` group.
fn group_without_tty() -> Result<String> {
    let group = std::fs::read_to_string("/etc/group").context("reading /etc/group")?;
    Ok(group
        .lines()
        .filter(|line| !line.starts_with("tty:"))
        .map(|line| format!("{line}\n"))
        .collect())
}

/// The `salsa-dev` binary, which runs [`USERNS_HELPER`]: this process if it is `salsa-dev`,
/// `$SALSA_DEV_BIN`, or a `salsa-dev` next to this executable or its parent directory (where
/// test binaries live).
fn helper_binary() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if exe.file_name().is_some_and(|n| n == "salsa-dev") {
        return Ok(exe);
    }
    if let Some(bin) = std::env::var_os("SALSA_DEV_BIN") {
        return Ok(bin.into());
    }
    exe.ancestors()
        .skip(1)
        .take(2)
        .map(|dir| dir.join("salsa-dev"))
        .find(|p| p.is_file())
        .with_context(|| {
            format!(
                "sshd needs the salsa-dev binary for its user namespace, and none is next to {} \
                 (build it with `cargo build -p salsa-dev`, or set SALSA_DEV_BIN)",
                exe.display()
            )
        })
}

/// [`USERNS_HELPER`]: enters a user and mount namespace (mapped to root, to bind-mount
/// `group_file` over `/etc/group`), then a nested user namespace that maps the original uid and
/// gid back, and execs `program`. The process must still be single-threaded.
pub fn userns_exec(group_file: &Path, program: &Path, args: &[OsString]) -> Result<Infallible> {
    use nix::mount::{MsFlags, mount};
    use nix::sched::{CloneFlags, unshare};

    let (uid, gid) = (
        nix::unistd::getuid().as_raw(),
        nix::unistd::getgid().as_raw(),
    );
    // Maps one uid and one gid, inside → outside.
    let map = |(uid_in, uid_out): (u32, u32), (gid_in, gid_out): (u32, u32)| -> Result<()> {
        std::fs::write("/proc/self/setgroups", "deny")?;
        std::fs::write("/proc/self/uid_map", format!("{uid_in} {uid_out} 1"))?;
        std::fs::write("/proc/self/gid_map", format!("{gid_in} {gid_out} 1"))?;
        Ok(())
    };
    unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNS)
        .context("unsharing the user and mount namespaces")?;
    map((0, uid), (0, gid))?;
    mount(
        None::<&str>,
        "/",
        None::<&str>,
        MsFlags::MS_REC | MsFlags::MS_PRIVATE,
        None::<&str>,
    )
    .context("making the mounts private")?;
    mount(
        Some(group_file),
        "/etc/group",
        None::<&str>,
        MsFlags::MS_BIND,
        None::<&str>,
    )
    .context("bind-mounting /etc/group")?;
    unshare(CloneFlags::CLONE_NEWUSER).context("unsharing the nested user namespace")?;
    map((uid, 0), (gid, 0))?;
    let cstr = |s: &std::ffi::OsStr| CString::new(s.as_bytes()).context("a NUL in an argument");
    let mut argv = vec![cstr(program.as_os_str())?];
    for arg in args {
        argv.push(cstr(arg)?);
    }
    nix::unistd::execv(&argv[0], &argv).with_context(|| format!("executing {}", program.display()))
}

/// What `sshd_config` holds.
struct Config<'a> {
    dir: &'a Path,
    host_key: &'a Path,
    host_cert: Option<&'a Path>,
    port: u16,
    user: &'a str,
    max_sessions: Option<u16>,
    allow_tcp_forwarding: bool,
    sftp: &'a Path,
}

fn sshd_config(c: &Config<'_>) -> String {
    let mut config = format!(
        "# Written by salsa-dev testenv sshd.\n\
         Port {port}\n\
         ListenAddress 127.0.0.1\n\
         HostKey {host_key}\n\
         PidFile none\n\
         UsePAM no\n\
         StrictModes no\n\
         LogLevel VERBOSE\n\
         PubkeyAuthentication yes\n\
         # Certificates only: no authorized_keys, the user CAs in user_ca_keys, and the\n\
         # principals in principals. sshd reads both at each login.\n\
         AuthorizedKeysFile none\n\
         TrustedUserCAKeys {dir}/user_ca_keys\n\
         AuthorizedPrincipalsFile {dir}/principals\n\
         ForceCommand {dir}/session.sh\n\
         ExposeAuthInfo yes\n\
         PasswordAuthentication no\n\
         KbdInteractiveAuthentication no\n\
         AllowUsers {user}\n\
         AllowTcpForwarding {forwarding}\n\
         X11Forwarding no\n\
         Subsystem sftp {sftp}\n\
         # Tests open many sessions, some of which never authenticate (a wrong host-key pin);\n\
         # that must not get 127.0.0.1 penalized or throttled.\n\
         PerSourcePenalties no\n\
         MaxStartups 100\n",
        port = c.port,
        user = c.user,
        dir = c.dir.display(),
        host_key = c.host_key.display(),
        forwarding = if c.allow_tcp_forwarding { "yes" } else { "no" },
        sftp = c.sftp.display(),
    );
    if let Some(cert) = c.host_cert {
        config.push_str(&format!("HostCertificate {}\n", cert.display()));
    }
    if let Some(n) = c.max_sessions {
        config.push_str(&format!("MaxSessions {n}\n"));
    }
    config
}

/// The forced command. It first appends the session's certificate (`$SSH_USER_AUTH`, from
/// `ExposeAuthInfo`) to `auth_log`, once per channel, with builtins: no process on the path of
/// every open. Then `env -i` and `bash --noprofile --norc`, so sessions never load the
/// developer's login shell, dotfiles or history. With `cd`, the session starts in `home`.
pub(crate) fn session_script(
    bash: &Path,
    env: &Path,
    home: &Path,
    cd: bool,
    path: &str,
    session_env: &[String],
    auth_log: &Path,
) -> String {
    let (bash, env) = (
        sh_quote(&bash.display().to_string()),
        sh_quote(&env.display().to_string()),
    );
    let mut common = format!(
        "{env} -i HOME={home} PATH={path} TERM=\"${{TERM:-xterm-256color}}\" LANG=C.UTF-8 \
         HISTFILE=/dev/null",
        home = sh_quote(&home.display().to_string()),
        path = sh_quote(path),
    );
    for var in session_env {
        common.push(' ');
        common.push_str(&sh_quote(var));
    }
    let cd = if cd {
        format!("cd {} || exit 1\n", sh_quote(&home.display().to_string()))
    } else {
        String::new()
    };
    format!(
        "#!{bash_path}\n\
         # Written by salsa-dev testenv sshd: a clean, predictable shell for every session.\n\
         if [ -n \"${{SSH_USER_AUTH:-}}\" ] && [ -r \"$SSH_USER_AUTH\" ]; then\n\
         \x20 while IFS= read -r l || [ -n \"$l\" ]; do printf '%s\\n' \"$l\"; done \
         <\"$SSH_USER_AUTH\" >>{auth_log}\n\
         fi\n\
         {cd}\
         if [ -n \"${{SSH_ORIGINAL_COMMAND:-}}\" ]; then\n\
         \x20 exec {common} {bash} --noprofile --norc -c \"$SSH_ORIGINAL_COMMAND\"\n\
         fi\n\
         exec {common} PS1='{PROMPT} ' {bash} --noprofile --norc -i\n",
        bash_path = bash.trim_matches('\''),
        auth_log = sh_quote(&auth_log.display().to_string()),
    )
}

/// Whether `s` is `NAME=VALUE`, NAME a shell variable's name (what `env` takes as an assignment).
fn is_env_assignment(s: &str) -> bool {
    s.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Quotes `s` for a POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub(crate) fn keygen(path: &Path, comment: &str) -> Result<()> {
    let status = Command::new(which("ssh-keygen")?)
        .args(["-q", "-t", "ed25519", "-N", "", "-C", comment, "-f"])
        .arg(path)
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        bail!("ssh-keygen failed ({status}) for {}", path.display());
    }
    Ok(())
}

/// Certifies `host_key`'s public key with `host_ca`: `ssh-keygen -s host_ca -h -I
/// salsa-testenv-host -n PRINCIPALS -V VALIDITY`, which writes `host_key-cert.pub`.
fn certify_host_key(
    host_ca: &Path,
    host_key: &Path,
    principals: &str,
    validity: &str,
) -> Result<()> {
    let status = Command::new(which("ssh-keygen")?)
        .args(["-q", "-s"])
        .arg(host_ca)
        .args([
            "-h",
            "-I",
            "salsa-testenv-host",
            "-n",
            principals,
            "-V",
            validity,
        ])
        .arg(host_key.with_extension("pub"))
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        bail!("ssh-keygen -s failed ({status}) for {}", host_key.display());
    }
    Ok(())
}

/// `SHA256:<base64>`, from `ssh-keygen -lf`.
pub(crate) fn fingerprint(public_key: &Path) -> Result<String> {
    let out = Command::new(which("ssh-keygen")?)
        .arg("-lf")
        .arg(public_key)
        .stderr(Stdio::inherit())
        .output()?;
    if !out.status.success() {
        bail!("ssh-keygen -lf failed ({})", out.status);
    }
    let text = String::from_utf8(out.stdout)?;
    text.split_whitespace()
        .nth(1)
        .filter(|f| f.starts_with("SHA256:"))
        .map(str::to_owned)
        .with_context(|| format!("unexpected ssh-keygen -lf output: {text:?}"))
}

/// SIGTERM to `child`, then SIGKILL if it hasn't exited after 2 s.
pub fn terminate_child(child: &mut std::process::Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A TCP port on 127.0.0.1 that was free when picked, for a child told its port by number: below
/// the kernel's ephemeral range (`ip_local_port_range`), so that no connection's source port and
/// no bind to port 0 takes it before the child binds it (the checks' `free_port` in lib.sh picks
/// the same way); any free port where there is no such range. Another process may still bind it
/// first: start the child with [`on_picked_port`], which starts it again on another port then.
pub fn free_port() -> Result<u16> {
    let low = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|range| range.split_whitespace().next()?.parse::<u16>().ok())
        .unwrap_or(0);
    if low > PICK_FROM + 1000 {
        for _ in 0..100 {
            let mut bytes = [0u8; 2];
            getrandom::fill(&mut bytes)?;
            let port = PICK_FROM + u16::from_le_bytes(bytes) % (low - PICK_FROM);
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                return Ok(port);
            }
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

/// The lowest port [`free_port`] picks: above the ports the docs and the dev recipes name.
const PICK_FROM: u16 = 20000;

/// How many ports [`on_picked_port`] tries before it gives up.
pub const PICKS: usize = 5;

/// A child told to listen on a picked port found it in use: another process bound it between the
/// pick and the child's bind. The port was never the caller's to rely on, so the child is started
/// again on another one ([`on_picked_port`]).
#[derive(Debug, thiserror::Error)]
#[error("{what} couldn't listen on 127.0.0.1:{port}: the address is in use")]
pub struct PortInUse {
    pub what: String,
    pub port: u16,
}

impl PortInUse {
    /// What a testenv says on stderr when it starts its child again on another port.
    pub fn again(&self) -> String {
        format!(
            "salsa-dev: {}: 127.0.0.1:{} was taken by another process after it was picked; \
             starting it again on another port",
            self.what, self.port
        )
    }
}

/// Whether a child's log says its bind failed for the address being in use: Go's (Dex),
/// OpenSSH's and MIT krb5's words hold `address already in use` (the C library's), FreeRDP's
/// shadow server's `Port already used`.
pub fn says_in_use(log: &str) -> bool {
    let log = log.to_ascii_lowercase();
    log.contains("address already in use") || log.contains("port already used")
}

/// A child that exited before it listened on `port`: a [`PortInUse`] when its log says so or
/// another process listens there now, else `None` (the caller reports its own failure).
pub fn in_use_after_exit(what: &str, port: u16, log: &str) -> Option<PortInUse> {
    (says_in_use(log) || listening_tcp(port).is_some()).then(|| PortInUse {
        what: what.to_owned(),
        port,
    })
}

/// Starts what `start` starts on a port from `pick`, and again on a new pick while it fails with
/// [`PortInUse`] (up to [`PICKS`] ports), saying so on stderr each time. Returns what started
/// and the ports that were found in use.
pub fn on_picked_port<T>(
    mut pick: impl FnMut() -> Result<u16>,
    mut start: impl FnMut(u16) -> Result<T>,
) -> Result<(T, Vec<u16>)> {
    let mut in_use = Vec::new();
    loop {
        let port = pick()?;
        match start(port) {
            Ok(started) => return Ok((started, in_use)),
            Err(e) if start_again(&e, port, &mut in_use) => {}
            Err(e) => return Err(e),
        }
    }
}

/// Whether a start on `port` that failed with `e` is made again on another pick: when `e` is a
/// [`PortInUse`] and fewer than [`PICKS`] ports have been tried. Then it says so on stderr and adds
/// `port` to `in_use`. [`on_picked_port`]'s step, for a start that is async.
pub fn start_again(e: &anyhow::Error, port: u16, in_use: &mut Vec<u16>) -> bool {
    match e.downcast_ref::<PortInUse>() {
        Some(taken) if in_use.len() + 1 < PICKS => {
            eprintln!("{}", taken.again());
            in_use.push(port);
            true
        }
        _ => false,
    }
}

/// The inode of the socket that listens on 127.0.0.1:`port` over TCP, from `/proc/net/tcp`: no
/// connection is made, so the server sees none.
pub fn listening_tcp(port: u16) -> Option<u64> {
    let want = format!("0100007F:{port:04X}");
    let table = std::fs::read_to_string("/proc/net/tcp").ok()?;
    table.lines().skip(1).find_map(|line| {
        // sl, local_address, rem_address, st (0A is LISTEN), …, inode (the tenth).
        let fields: Vec<&str> = line.split_whitespace().collect();
        (fields.get(1) == Some(&want.as_str()) && fields.get(3) == Some(&"0A"))
            .then(|| fields.get(9)?.parse().ok())
            .flatten()
    })
}

/// Whether process `pid` itself holds the socket that listens on 127.0.0.1:`port`: a listener
/// of another process's on that port (one that took it after it was picked) doesn't count.
pub fn listening_by(pid: u32, port: u16) -> bool {
    let Some(inode) = listening_tcp(port) else {
        return false;
    };
    let want = format!("socket:[{inode}]");
    std::fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|fds| {
        fds.flatten().any(|fd| {
            std::fs::read_link(fd.path()).is_ok_and(|link| link.as_os_str() == want.as_str())
        })
    })
}

/// OpenSSH's `sftp-server`: `../libexec/sftp-server` from the directory of `sshd`, with symlinks
/// resolved, as nixpkgs lays it out. The test sshd's `Subsystem sftp` runs it by this absolute
/// path, because `internal-sftp` isn't a program the forced command can run.
pub fn sftp_server() -> Result<PathBuf> {
    let sshd = std::fs::canonicalize(which("sshd")?)?;
    let dir = sshd.parent().context("sshd has no directory")?;
    let server = dir.join("../libexec/sftp-server");
    let server = std::fs::canonicalize(&server)
        .with_context(|| format!("OpenSSH's sftp-server isn't at {}", server.display()))?;
    if !is_executable(&server) {
        bail!("{} isn't an executable file", server.display());
    }
    Ok(server)
}

/// The absolute path of `name` on `PATH`. sshd must be started by absolute path.
pub fn which(name: &str) -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| is_executable(p))
        .with_context(|| format!("{name} isn't on PATH"))
}

fn is_executable(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start that finds its port in use is made again on the next pick, up to PICKS ports;
    /// any other failure ends it at once.
    #[test]
    fn on_picked_port_starts_again_only_for_a_port_in_use() {
        let mut next = 30000;
        let mut pick = || {
            next += 1;
            Ok(next)
        };
        let (port, in_use) = on_picked_port(&mut pick, |port| {
            if port < 30003 {
                Err(PortInUse {
                    what: "x".into(),
                    port,
                }
                .into())
            } else {
                Ok(port)
            }
        })
        .unwrap();
        assert_eq!((port, in_use), (30003, vec![30001, 30002]));

        let mut tries = 0;
        let e = on_picked_port(&mut pick, |_| -> Result<()> {
            tries += 1;
            bail!("no such program")
        })
        .unwrap_err();
        assert_eq!((tries, e.to_string()), (1, "no such program".to_owned()));

        let mut tries = 0;
        let e = on_picked_port(&mut pick, |port| -> Result<()> {
            tries += 1;
            Err(PortInUse {
                what: "x".into(),
                port,
            }
            .into())
        })
        .unwrap_err();
        assert_eq!(tries, PICKS);
        assert!(e.is::<PortInUse>(), "{e:#}");
    }

    /// The words each child says when its bind finds the port in use, as each one logs them.
    #[test]
    fn says_in_use_reads_each_child() {
        for log in [
            "failed to initialize server: server: listening (https) on 127.0.0.1:36865: listen tcp 127.0.0.1:36865: bind: address already in use",
            "error: Bind to port 22 on 127.0.0.1 failed: Address already in use.\nfatal: Cannot bind any address.",
            "krb5kdc: Address already in use - Cannot bind server socket on 127.0.0.1.88",
            "[ERROR][com.freerdp.server.shadow] - [open_port]: Problem creating TCP listener. (Port already used or insufficient permissions?)",
        ] {
            assert!(says_in_use(log), "{log}");
        }
        assert!(!says_in_use("fatal: no hostkeys available -- exiting."));
    }

    /// A pick is free when made, and below the ephemeral range where there is one.
    #[test]
    fn free_port_is_free_and_below_the_ephemeral_range() {
        let port = free_port().unwrap();
        std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let low: Option<u16> = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
            .ok()
            .and_then(|r| r.split_whitespace().next()?.parse().ok());
        if let Some(low) = low.filter(|low| *low > PICK_FROM + 1000) {
            assert!(
                (PICK_FROM..low).contains(&port),
                "{port} (range from {low})"
            );
        }
    }

    /// Whose listener a port has: this process's own, not another's.
    #[test]
    fn listening_by_tells_whose_listener() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        assert!(listening_tcp(port).is_some());
        assert!(listening_by(std::process::id(), port));
        assert!(!listening_by(1, port));
        drop(held);
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    /// `--home` (just demo-local): the session starts in its home, before either exec; without
    /// it, in the directory sshd gives.
    #[test]
    fn session_script_cd_home() {
        let script = |cd| {
            session_script(
                Path::new("/bin/bash"),
                Path::new("/bin/env"),
                Path::new("/demo/my home"),
                cd,
                "/bin",
                &[],
                Path::new("/demo/auth.log"),
            )
        };
        let with = script(true);
        let cd = with.find("cd '/demo/my home' || exit 1\n").expect("cd");
        assert!(cd < with.find("exec ").unwrap(), "{with}");
        assert!(with.contains("HOME='/demo/my home'"), "{with}");
        assert!(!script(false).contains("cd "), "{}", script(false));
    }

    /// `--session-env` (just demo-local's mark): each variable is in both execs' environment,
    /// quoted; a name that isn't one is refused.
    #[test]
    fn session_script_env() {
        let script = session_script(
            Path::new("/bin/bash"),
            Path::new("/bin/env"),
            Path::new("/demo/home"),
            false,
            "/bin",
            &["SALSA_DEMO_LOCAL=/demo/my dir".to_string()],
            Path::new("/demo/auth.log"),
        );
        assert_eq!(
            script
                .matches("HISTFILE=/dev/null 'SALSA_DEMO_LOCAL=/demo/my dir' ")
                .count(),
            2,
            "{script}"
        );
        assert!(is_env_assignment("SALSA_DEMO_LOCAL=/x"));
        assert!(is_env_assignment("_A1="));
        for bad in ["NOEQUALS", "=v", "1A=v", "A-B=v", "A B=v"] {
            assert!(!is_env_assignment(bad), "{bad}");
        }
    }
}
