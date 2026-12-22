//! `salsa-dev testenv authsshd`: an SSH server on russh, on 127.0.0.1 and
//! a free port, for what an unprivileged OpenSSH can't do: password and keyboard-interactive
//! authentication. It runs as the current user, with scripted accounts ([`AuthConfig`]).
//!
//! - **Authentication,** per connection and account, with a cursor on the account's `methods`,
//!   all of which must pass in order (OpenSSH's `AuthenticationMethods` with one list). An
//!   attempt with the method at the cursor that passes moves the cursor: past the end the server
//!   accepts, otherwise it asks for the next method with partial success. Any other attempt is
//!   refused, naming the method at the cursor, and the account's `offers` after it: upstream
//!   OpenSSH's default lists every method it allows (`publickey,password,keyboard-interactive`)
//!   after each answer, which `offers` stands in for. An offered method out of turn is refused.
//!   - `publickey`: a user certificate valid now, signed by a CA in `user_ca_keys`, with the
//!     principal `TARGET/USER` for a line of `principals` (both read at each attempt). Plain
//!     keys are refused. Offers are always accepted, so the decision is on the signed request.
//!     A certificate whose key ID starts with one of the account's `alone` passes the account
//!     on its own, as a target that asks people questions and lets agents in on their
//!     certificate does.
//!   - `password`: the account's.
//!   - `keyboard-interactive`: the account's rounds in order, each passing when its answers equal
//!     its prompts' `answer`s; a mismatch ends the attempt.
//! - **Sessions** run `DIR/session.sh` (`testenv`'s clean bash), on a PTY of the asked size
//!   through `setsid --ctty` when the channel asked for one, else on pipes with stderr as extended
//!   data; `SSH_ORIGINAL_COMMAND` for exec. Exit statuses, EOF and close are sent as OpenSSH does.
//!   `window-change`, `env` and signals are ignored, and subsystems refused.
//! - **`auth.log`:** one JSON line per event, never a password or an answer: `connect`, `auth`
//!   (`user`, `method`, `result`: `accepted`, `partial`, `refused` or `prompted`, with `round` and
//!   `prompts`, or a certificate's `key_id`) and `disconnect`. `server.log` holds diagnostics.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use russh::keys::ssh_key::{self, HashAlg};
use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Response, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Pty};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::testenv::{keygen, session_script, which};

/// How long the server may take to start.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// An authentication method an account needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    Publickey,
    Password,
    KeyboardInteractive,
}

impl AuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Publickey => "publickey",
            Self::Password => "password",
            Self::KeyboardInteractive => "keyboard-interactive",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Publickey, Self::Password, Self::KeyboardInteractive]
            .into_iter()
            .find(|m| m.as_str() == name)
    }

    fn kind(self) -> MethodKind {
        match self {
            Self::Publickey => MethodKind::PublicKey,
            Self::Password => MethodKind::Password,
            Self::KeyboardInteractive => MethodKind::KeyboardInteractive,
        }
    }
}

/// One prompt of a round, with the answer that passes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundPrompt {
    pub prompt: String,
    pub echo: bool,
    pub answer: String,
}

/// A keyboard-interactive round. It may have no prompts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Round {
    pub name: String,
    pub instruction: String,
    pub prompts: Vec<RoundPrompt>,
}

/// A scripted account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub user: String,
    /// 1–3 distinct methods, all of which must pass, in this order.
    pub methods: Vec<AuthMethod>,
    /// Exactly when `methods` has `password`.
    pub password: Option<String>,
    /// One or more exactly when `methods` has `keyboard-interactive`.
    pub rounds: Vec<Round>,
    /// What each refusal or partial success also lists as allowed, after the method at the
    /// cursor (upstream OpenSSH lists all it allows). Empty: only the method at the cursor.
    pub offers: Vec<AuthMethod>,
    /// Key ID prefixes (`agent:`) whose certificate passes the account on its own: its later
    /// methods are skipped. Only with `publickey` first in `methods`.
    pub alone: Vec<String>,
}

/// `--config`'s accounts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthConfig {
    pub accounts: Vec<Account>,
}

impl AuthConfig {
    /// Parses and checks `--config`'s JSON. Unknown keys are errors.
    pub fn parse(text: &str) -> Result<Self> {
        let top: Value = serde_json::from_str(text).context("the config isn't JSON")?;
        let top = object(&top, "the config", &["accounts"])?;
        let Some(Value::Array(list)) = top.get("accounts") else {
            bail!("the config needs \"accounts\": an array");
        };
        let mut accounts: Vec<Account> = Vec::with_capacity(list.len());
        for (i, a) in list.iter().enumerate() {
            let what = format!("accounts[{i}]");
            let a = object(
                a,
                &what,
                &["user", "methods", "password", "rounds", "offers", "alone"],
            )?;
            let user = match a.get("user") {
                Some(Value::String(u)) if !u.is_empty() => u.clone(),
                _ => bail!("{what}: \"user\" must be a non-empty string"),
            };
            if accounts.iter().any(|seen| seen.user == user) {
                bail!("two accounts are for the user {user:?}");
            }
            let Some(Value::Array(names)) = a.get("methods") else {
                bail!("{what}: \"methods\" must be an array");
            };
            let mut methods = Vec::new();
            for name in names {
                let method = name.as_str().and_then(AuthMethod::parse).with_context(|| {
                    format!("{what}: {name} isn't publickey, password or keyboard-interactive")
                })?;
                if methods.contains(&method) {
                    bail!("{what}: {} is listed twice", method.as_str());
                }
                methods.push(method);
            }
            if methods.is_empty() {
                bail!("{what}: \"methods\" lists no method");
            }
            let password = match (a.get("password"), methods.contains(&AuthMethod::Password)) {
                (Some(Value::String(p)), true) => Some(p.clone()),
                (None, false) => None,
                (_, true) => bail!("{what}: password is in methods, so \"password\" is a string"),
                (Some(_), false) => bail!("{what}: \"password\" needs password in methods"),
            };
            let mut offers = Vec::new();
            match a.get("offers") {
                None => {}
                Some(Value::Array(names)) => {
                    for name in names {
                        let method =
                            name.as_str().and_then(AuthMethod::parse).with_context(|| {
                                format!(
                                    "{what}.offers: {name} isn't publickey, password or \
                                     keyboard-interactive"
                                )
                            })?;
                        if offers.contains(&method) {
                            bail!("{what}.offers: {} is listed twice", method.as_str());
                        }
                        offers.push(method);
                    }
                }
                Some(_) => bail!("{what}: \"offers\" must be an array"),
            }
            let interactive = methods.contains(&AuthMethod::KeyboardInteractive);
            let rounds = match (a.get("rounds"), interactive) {
                (Some(Value::Array(rounds)), true) if !rounds.is_empty() => rounds
                    .iter()
                    .enumerate()
                    .map(|(j, r)| round(r, &format!("{what}.rounds[{j}]")))
                    .collect::<Result<Vec<_>>>()?,
                (None, false) => Vec::new(),
                (_, true) => {
                    bail!(
                        "{what}: keyboard-interactive is in methods, so \"rounds\" is a non-empty array"
                    )
                }
                (Some(_), false) => {
                    bail!("{what}: \"rounds\" needs keyboard-interactive in methods")
                }
            };
            let alone = match a.get("alone") {
                None => Vec::new(),
                Some(Value::Array(prefixes)) => prefixes
                    .iter()
                    .map(|p| match p {
                        Value::String(p) if !p.is_empty() => Ok(p.clone()),
                        _ => bail!("{what}.alone: {p} isn't a non-empty string"),
                    })
                    .collect::<Result<Vec<_>>>()?,
                Some(_) => bail!("{what}: \"alone\" must be an array"),
            };
            if !alone.is_empty() && methods.first() != Some(&AuthMethod::Publickey) {
                bail!("{what}: \"alone\" needs publickey first in methods");
            }
            accounts.push(Account {
                user,
                methods,
                password,
                rounds,
                offers,
                alone,
            });
        }
        Ok(Self { accounts })
    }

    /// The JSON [`AuthConfig::parse`] reads.
    pub fn to_json(&self) -> Value {
        let accounts: Vec<Value> = self
            .accounts
            .iter()
            .map(|a| {
                let mut account = json!({
                    "user": a.user,
                    "methods": a.methods.iter().map(|m| m.as_str()).collect::<Vec<_>>(),
                });
                if let Some(p) = &a.password {
                    account["password"] = json!(p);
                }
                if !a.alone.is_empty() {
                    account["alone"] = json!(a.alone);
                }
                if !a.offers.is_empty() {
                    account["offers"] =
                        json!(a.offers.iter().map(|m| m.as_str()).collect::<Vec<_>>());
                }
                if !a.rounds.is_empty() {
                    account["rounds"] = a
                        .rounds
                        .iter()
                        .map(|r| {
                            json!({
                                "name": r.name,
                                "instruction": r.instruction,
                                "prompts": r.prompts.iter().map(|p| json!({
                                    "prompt": p.prompt, "echo": p.echo, "answer": p.answer,
                                })).collect::<Vec<_>>(),
                            })
                        })
                        .collect();
                }
                account
            })
            .collect();
        json!({ "accounts": accounts })
    }

    fn account(&self, user: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.user == user)
    }
}

/// `value` as an object with only `keys`.
fn object<'a>(
    value: &'a Value,
    what: &str,
    keys: &[&str],
) -> Result<&'a serde_json::Map<String, Value>> {
    let Value::Object(map) = value else {
        bail!("{what} must be an object");
    };
    if let Some(unknown) = map.keys().find(|k| !keys.contains(&k.as_str())) {
        bail!("{what}: unknown key {unknown:?}");
    }
    Ok(map)
}

fn round(value: &Value, what: &str) -> Result<Round> {
    let r = object(value, what, &["name", "instruction", "prompts"])?;
    let text = |key: &str| -> Result<String> {
        match r.get(key) {
            None => Ok(String::new()),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(_) => bail!("{what}: \"{key}\" must be a string"),
        }
    };
    let Some(Value::Array(list)) = r.get("prompts") else {
        bail!("{what}: \"prompts\" must be an array");
    };
    let mut prompts = Vec::with_capacity(list.len());
    for (k, p) in list.iter().enumerate() {
        let w = format!("{what}.prompts[{k}]");
        let p = object(p, &w, &["prompt", "echo", "answer"])?;
        match (p.get("prompt"), p.get("echo"), p.get("answer")) {
            (Some(Value::String(prompt)), Some(Value::Bool(echo)), Some(Value::String(answer))) => {
                prompts.push(RoundPrompt {
                    prompt: prompt.clone(),
                    echo: *echo,
                    answer: answer.clone(),
                })
            }
            _ => bail!(
                "{w} needs \"prompt\" (a string), \"echo\" (a boolean) and \"answer\" (a string)"
            ),
        }
    }
    Ok(Round {
        name: text("name")?,
        instruction: text("instruction")?,
        prompts,
    })
}

/// What a running authsshd reports, as `testenv authsshd --json` prints it.
#[derive(Debug, Clone)]
pub struct AuthSshdInfo {
    pub port: u16,
    /// `SHA256:<base64>`: its host key's pin. It has no host certificate.
    pub host_key_sha256: String,
    /// The user CAs it trusts, one public key per line.
    pub user_ca_keys: PathBuf,
    /// The principals it accepts, `TARGET/USER`, one per line.
    pub principals: PathBuf,
    /// Its JSON lines of connections and attempts.
    pub auth_log: PathBuf,
    /// Its diagnostics.
    pub log_file: PathBuf,
    pub pid: u32,
    pub dir: PathBuf,
}

impl AuthSshdInfo {
    /// `{"port","host_key_sha256","user_ca_keys","principals","auth_log","log_file","pid","dir"}`
    pub fn to_json(&self) -> Value {
        json!({
            "port": self.port,
            "host_key_sha256": self.host_key_sha256,
            "user_ca_keys": self.user_ca_keys,
            "principals": self.principals,
            "auth_log": self.auth_log,
            "log_file": self.log_file,
            "pid": self.pid,
            "dir": self.dir,
        })
    }

    /// Trusts the user CA of the server whose state directory is `state`
    /// (`STATE/keys/ssh-user-ca.pub`). The server reads the file at each attempt.
    pub fn trust_state(&self, state: &Path) -> Result<()> {
        let line = crate::testenv::state_user_ca(state)?;
        crate::testenv::append_line(&self.user_ca_keys, line.trim())
    }

    /// Lists the principal `TARGET/USER`.
    pub fn allow(&self, principal: &str) -> Result<()> {
        crate::testenv::append_line(&self.principals, principal)
    }

    /// A `salsa serve --config` target table for account `user`, pinned to the host key, with
    /// `extra` lines after it.
    pub fn target_toml(&self, name: &str, user: &str, extra: &str) -> String {
        format!(
            "[[target]]\nname = {name:?}\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = {}\n\
             user = {user:?}\nhost_key_sha256 = {:?}\n{extra}\n",
            self.port, self.host_key_sha256,
        )
    }

    /// The auth log's lines, as JSON.
    pub fn auth_lines(&self) -> Result<Vec<Value>> {
        std::fs::read_to_string(&self.auth_log)?
            .lines()
            .map(|l| serde_json::from_str(l).with_context(|| format!("auth.log: {l}")))
            .collect()
    }
}

/// A running authsshd, in a thread of this process with its own runtime. Dropping it stops the
/// server, kills its sessions' process groups and deletes its directory.
pub struct AuthSshd {
    info: AuthSshdInfo,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl AuthSshd {
    /// Makes its directory and host key, then serves `config`'s accounts on a free port.
    pub fn start(config: &AuthConfig) -> Result<Self> {
        let tmp = tempfile::Builder::new()
            .prefix("salsa-authsshd-")
            .tempdir()?;
        let dir = tmp.path().to_path_buf();
        let home = dir.join("home");
        std::fs::create_dir(&home)?;
        let host_key = dir.join("ssh_host_ed25519_key");
        keygen(&host_key, "salsa-testenv-authsshd")?;
        let key = russh::keys::load_secret_key(&host_key, None)
            .with_context(|| format!("loading {}", host_key.display()))?;
        let host_key_sha256 = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let user_ca_keys = dir.join("user_ca_keys");
        let principals = dir.join("principals");
        let auth_log = dir.join("auth.log");
        let log_file = dir.join("server.log");
        for file in [&user_ca_keys, &principals, &auth_log, &log_file] {
            std::fs::write(file, "")?;
        }
        let session = dir.join("session.sh");
        let path = std::env::var("PATH").unwrap_or_default();
        std::fs::write(
            &session,
            session_script(
                &which("bash")?,
                &which("env")?,
                &home,
                false,
                &path,
                &[],
                &dir.join("certificates.log"),
            ),
        )?;
        std::fs::set_permissions(
            &session,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let open_append = |path: &Path| {
            std::fs::OpenOptions::new()
                .append(true)
                .open(path)
                .with_context(|| format!("opening {}", path.display()))
        };
        let shared = Arc::new(Shared {
            config: config.clone(),
            user_ca_keys: user_ca_keys.clone(),
            principals: principals.clone(),
            session,
            setsid: which("setsid")?,
            auth_log: Mutex::new(open_append(&auth_log)?),
            server_log: Mutex::new(open_append(&log_file)?),
            groups: Mutex::default(),
            conns: AtomicU64::new(0),
        });
        let server_config = Arc::new(russh::server::Config {
            methods: MethodSet::from(
                &[
                    MethodKind::PublicKey,
                    MethodKind::Password,
                    MethodKind::KeyboardInteractive,
                ][..],
            ),
            auth_rejection_time: Duration::ZERO,
            auth_rejection_time_initial: Some(Duration::ZERO),
            nodelay: true,
            keys: vec![key],
            ..russh::server::Config::default()
        });
        let (stop, stopped) = oneshot::channel();
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("authsshd".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(e) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!("a runtime: {e}")));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(listener) => listener,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.into()));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    serve(listener, server_config, shared, stopped).await;
                });
                runtime.shutdown_timeout(Duration::from_millis(200));
            })?;
        ready
            .recv_timeout(START_TIMEOUT)
            .context("the authsshd didn't start")??;
        Ok(Self {
            info: AuthSshdInfo {
                port,
                host_key_sha256,
                user_ca_keys,
                principals,
                auth_log,
                log_file,
                pid: std::process::id(),
                dir,
            },
            stop: Some(stop),
            thread: Some(thread),
            _dir: tmp,
        })
    }

    pub fn info(&self) -> &AuthSshdInfo {
        &self.info
    }

    /// Stops listening, kills the sessions' process groups, and deletes the directory.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for AuthSshd {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What every connection shares.
struct Shared {
    config: AuthConfig,
    user_ca_keys: PathBuf,
    principals: PathBuf,
    session: PathBuf,
    setsid: PathBuf,
    auth_log: Mutex<std::fs::File>,
    server_log: Mutex<std::fs::File>,
    /// The process groups of running sessions, killed at shutdown.
    groups: Mutex<HashSet<i32>>,
    /// Connections so far.
    conns: AtomicU64,
}

impl Shared {
    /// Appends one `auth.log` line, with `t_ms` and `conn`.
    fn log(&self, conn: u64, mut event: Value) {
        event["t_ms"] = json!(now_ms());
        event["conn"] = json!(conn);
        let line = format!("{event}\n");
        let mut file = self.auth_log.lock().unwrap_or_else(|e| e.into_inner());
        let _ = file.write_all(line.as_bytes());
    }

    fn diag(&self, message: &str) {
        let mut file = self.server_log.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(file, "{} {message}", now_ms());
    }

    fn groups(&self) -> std::sync::MutexGuard<'_, HashSet<i32>> {
        self.groups.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn kill_groups(&self) {
        let groups: Vec<i32> = self.groups().drain().collect();
        for pgid in groups {
            signal_group(pgid, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

/// Sends `signal` to the process group `pgid`.
fn signal_group(pgid: i32, signal: nix::sys::signal::Signal) {
    let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pgid), signal);
}

/// Not logged in yet: try `next`, or one of `offers`.
fn proceed(next: AuthMethod, offers: &[AuthMethod], partial_success: bool) -> Auth {
    let mut kinds = vec![next.kind()];
    kinds.extend(offers.iter().filter(|&&m| m != next).map(|m| m.kind()));
    Auth::Reject {
        proceed_with_methods: Some(MethodSet::from(&kinds[..])),
        partial_success,
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Accepts connections until `stop`, each served by a task of its own.
async fn serve(
    listener: tokio::net::TcpListener,
    config: Arc<russh::server::Config>,
    shared: Arc<Shared>,
    mut stop: oneshot::Receiver<()>,
) {
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        let (stream, _) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(e) => {
                    shared.diag(&format!("accept: {e}"));
                    continue;
                }
            },
            _ = &mut stop => break,
        };
        let _ = stream.set_nodelay(true);
        let conn = shared.conns.fetch_add(1, Ordering::Relaxed) + 1;
        shared.log(conn, json!({"event": "connect"}));
        let handler = Conn {
            shared: shared.clone(),
            conn,
            cursors: HashMap::new(),
            interactive: None,
            channels: HashMap::new(),
        };
        let (config, shared) = (config.clone(), shared.clone());
        tasks.spawn(async move {
            match russh::server::run_stream(config, stream, handler).await {
                Ok(running) => {
                    if let Err(e) = running.await {
                        shared.diag(&format!("connection {conn}: {e}"));
                    }
                }
                Err(e) => shared.diag(&format!("connection {conn}: {e}")),
            }
            shared.log(conn, json!({"event": "disconnect"}));
        });
    }
    shared.kill_groups();
    tasks.shutdown().await;
}

/// The keyboard-interactive attempt in progress: the user, and the round sent last.
struct Interactive {
    user: String,
    round: usize,
}

/// One connection's handler.
struct Conn {
    shared: Arc<Shared>,
    conn: u64,
    /// Each user's cursor on its account's methods.
    cursors: HashMap<String, usize>,
    interactive: Option<Interactive>,
    channels: HashMap<ChannelId, ChannelState>,
}

/// A session channel: its PTY request, and its program's stdin once it runs.
#[derive(Default)]
struct ChannelState {
    pty: Option<(u16, u16, String)>,
    input: Option<mpsc::UnboundedSender<Vec<u8>>>,
    pgid: Option<i32>,
}

impl Conn {
    fn log_auth(&self, user: &str, method: AuthMethod, result: &str, extra: Value) {
        let mut event =
            json!({"event": "auth", "user": user, "method": method.as_str(), "result": result});
        if let Value::Object(extra) = extra {
            for (k, v) in extra {
                event[k] = v;
            }
        }
        self.shared.log(self.conn, event);
    }

    /// The method at `user`'s cursor, if the user has an account and methods left.
    fn at_cursor(&self, user: &str) -> Option<(AuthMethod, usize)> {
        let account = self.shared.config.account(user)?;
        let cursor = self.cursors.get(user).copied().unwrap_or(0);
        account.methods.get(cursor).map(|m| (*m, cursor))
    }

    /// Not logged in yet: the method at the cursor is what to try next.
    fn toward_cursor(&self, user: &str) -> Auth {
        match self.at_cursor(user) {
            Some((next, cursor)) => proceed(next, self.offers(user), cursor > 0),
            None => Auth::reject(),
        }
    }

    /// The account's `offers`.
    fn offers(&self, user: &str) -> &[AuthMethod] {
        self.shared
            .config
            .account(user)
            .map_or(&[], |a| a.offers.as_slice())
    }

    /// A refused attempt: the method at the cursor is what to try next.
    fn refuse(&self, user: &str, method: AuthMethod, extra: Value) -> Auth {
        self.log_auth(user, method, "refused", extra);
        self.toward_cursor(user)
    }

    /// The method at the cursor passed: accept, or ask for the next one.
    fn pass(&mut self, user: &str, method: AuthMethod, extra: Value) -> Auth {
        let cursor = self.cursors.entry(user.to_owned()).or_insert(0);
        *cursor += 1;
        let cursor = *cursor;
        match self
            .shared
            .config
            .account(user)
            .and_then(|a| a.methods.get(cursor))
        {
            None => {
                self.log_auth(user, method, "accepted", extra);
                Auth::Accept
            }
            Some(&next) => {
                self.log_auth(user, method, "partial", extra);
                proceed(next, self.offers(user), true)
            }
        }
    }

    /// Whether `certificate` passes for `user`: valid now, signed by a trusted CA, with the
    /// principal `TARGET/USER` for a listed line.
    fn certificate_passes(&self, user: &str, certificate: &ssh_key::Certificate) -> bool {
        if certificate.cert_type() != ssh_key::certificate::CertType::User {
            return false;
        }
        let cas: Vec<ssh_key::Fingerprint> = std::fs::read_to_string(&self.shared.user_ca_keys)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| ssh_key::PublicKey::from_openssh(l.trim()).ok())
            .map(|k| k.fingerprint(HashAlg::Sha256))
            .collect();
        let now = now_ms() / 1000;
        if certificate.validate_at(now, &cas).is_err() {
            return false;
        }
        let listed = std::fs::read_to_string(&self.shared.principals).unwrap_or_default();
        let suffix = format!("/{user}");
        certificate
            .valid_principals()
            .iter()
            .any(|p| p.ends_with(&suffix) && listed.lines().any(|l| l.trim() == p))
    }

    /// Starts the channel's program: `session.sh`, with `command` for exec.
    async fn start(
        &mut self,
        channel: ChannelId,
        command: Option<String>,
        session: &mut Session,
    ) -> Result<()> {
        let handle = session.handle();
        let state = self.channels.entry(channel).or_default();
        let (input_tx, input_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let shared = self.shared.clone();
        let pgid = match state.pty.clone() {
            Some((cols, rows, term)) => {
                let size = nix::pty::Winsize {
                    ws_row: rows,
                    ws_col: cols,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                let pty = nix::pty::openpty(Some(&size), None).context("openpty")?;
                let slave = std::fs::File::from(pty.slave);
                let mut cmd = tokio::process::Command::new(&shared.setsid);
                cmd.args(["--ctty", "--wait"])
                    .arg(&shared.session)
                    .env("TERM", term)
                    .stdin(Stdio::from(slave.try_clone()?))
                    .stdout(Stdio::from(slave.try_clone()?))
                    .stderr(Stdio::from(slave));
                if let Some(c) = &command {
                    cmd.env("SSH_ORIGINAL_COMMAND", c);
                }
                let child = cmd.spawn().context("starting the session on a PTY")?;
                // The command is dropped: our copies of the slave close, so reading the master
                // fails with EIO once the session's side closes.
                drop(cmd);
                let master = std::fs::File::from(pty.master);
                let pgid = child.id().map(|p| p as i32);
                write_pty(master.try_clone()?, input_rx);
                let output = read_pty(master);
                tokio::spawn(run_pty(
                    handle,
                    channel,
                    child,
                    output,
                    shared.clone(),
                    pgid,
                ));
                pgid
            }
            None => {
                let mut cmd = tokio::process::Command::new(&shared.session);
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .process_group(0);
                if let Some(c) = &command {
                    cmd.env("SSH_ORIGINAL_COMMAND", c);
                }
                let mut child = cmd.spawn().context("starting the session")?;
                let stdin = child.stdin.take().context("no stdin")?;
                let pgid = child.id().map(|p| p as i32);
                tokio::spawn(write_input(stdin, input_rx));
                tokio::spawn(run_pipes(handle, channel, child, shared.clone(), pgid));
                pgid
            }
        };
        if let Some(pgid) = pgid {
            shared.groups().insert(pgid);
        }
        let state = self.channels.entry(channel).or_default();
        state.input = Some(input_tx);
        state.pgid = pgid;
        Ok(())
    }
}

/// Writes what the client sends to the program, until the client's EOF or close.
async fn write_input(
    mut to: impl tokio::io::AsyncWrite + Unpin,
    mut input: mpsc::UnboundedReceiver<Vec<u8>>,
) {
    while let Some(data) = input.recv().await {
        if to.write_all(&data).await.is_err() || to.flush().await.is_err() {
            break;
        }
    }
}

/// Reads a PTY's master side in a thread of its own: its output, until EIO (the session's side
/// closed) or until nothing takes it.
fn read_pty(mut master: std::fs::File) -> mpsc::UnboundedReceiver<Vec<u8>> {
    use std::io::Read;
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        while let Ok(n) = master.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    rx
}

/// Writes what the client sends to a PTY's master side, in a thread of its own, until the
/// client's EOF or close.
fn write_pty(mut master: std::fs::File, mut input: mpsc::UnboundedReceiver<Vec<u8>>) {
    std::thread::spawn(move || {
        while let Some(data) = input.blocking_recv() {
            if master.write_all(&data).is_err() {
                break;
            }
        }
    });
}

/// Sends the end of a channel as OpenSSH does: EOF, the exit status, close.
async fn finish(
    handle: &russh::server::Handle,
    channel: ChannelId,
    status: std::io::Result<std::process::ExitStatus>,
    shared: &Shared,
    pgid: Option<i32>,
) {
    if let Some(pgid) = pgid {
        shared.groups().remove(&pgid);
    }
    let code = match status {
        Ok(status) => status.code().unwrap_or_else(|| {
            128 + std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0)
        }),
        Err(e) => {
            shared.diag(&format!("waiting for a session: {e}"));
            255
        }
    };
    let _ = handle.eof(channel).await;
    let _ = handle.exit_status_request(channel, code as u32).await;
    let _ = handle.close(channel).await;
}

/// A PTY session: its output until the session's side closes, then the exit status.
async fn run_pty(
    handle: russh::server::Handle,
    channel: ChannelId,
    mut child: tokio::process::Child,
    mut output: mpsc::UnboundedReceiver<Vec<u8>>,
    shared: Arc<Shared>,
    pgid: Option<i32>,
) {
    while let Some(data) = output.recv().await {
        if handle.data(channel, data).await.is_err() {
            break;
        }
    }
    let status = child.wait().await;
    finish(&handle, channel, status, &shared, pgid).await;
}

/// A session on pipes: stdout as data and stderr as extended data, then the exit status.
async fn run_pipes(
    handle: russh::server::Handle,
    channel: ChannelId,
    mut child: tokio::process::Child,
    shared: Arc<Shared>,
    pgid: Option<i32>,
) {
    tokio::join!(
        pump(handle.clone(), channel, child.stdout.take(), None),
        pump(handle.clone(), channel, child.stderr.take(), Some(1)),
    );
    let status = child.wait().await;
    finish(&handle, channel, status, &shared, pgid).await;
}

/// Copies `reader` to the channel until either ends: as data, or as extended data of type `ext`.
async fn pump(
    handle: russh::server::Handle,
    channel: ChannelId,
    reader: Option<impl tokio::io::AsyncRead + Unpin>,
    ext: Option<u32>,
) {
    let Some(mut reader) = reader else { return };
    let mut buf = vec![0u8; 32 * 1024];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let data = buf[..n].to_vec();
        let sent = match ext {
            None => handle.data(channel, data).await.is_ok(),
            Some(ext) => handle.extended_data(channel, ext, data).await.is_ok(),
        };
        if !sent {
            break;
        }
    }
}

impl Handler for Conn {
    type Error = russh::Error;

    async fn auth_none(&mut self, user: &str) -> Result<Auth, Self::Error> {
        Ok(self.toward_cursor(user))
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let passes = matches!(self.at_cursor(user), Some((AuthMethod::Password, _)))
            && self
                .shared
                .config
                .account(user)
                .and_then(|a| a.password.as_deref())
                == Some(password);
        Ok(if passes {
            self.pass(user, AuthMethod::Password, json!({}))
        } else {
            self.refuse(user, AuthMethod::Password, json!({}))
        })
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        _offer: russh::server::PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        // The decision is on the signed request: russh ignores what a refused offer proposes.
        Ok(Auth::Accept)
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        _key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        // A plain key: only certificates pass.
        Ok(self.refuse(user, AuthMethod::Publickey, json!({})))
    }

    async fn auth_openssh_certificate(
        &mut self,
        user: &str,
        certificate: &ssh_key::Certificate,
    ) -> Result<Auth, Self::Error> {
        let extra = json!({"key_id": certificate.key_id()});
        let passes = matches!(self.at_cursor(user), Some((AuthMethod::Publickey, _)))
            && self.certificate_passes(user, certificate);
        // A key ID the account lets in on its certificate alone skips its later methods.
        let alone = passes
            && self.shared.config.account(user).is_some_and(|a| {
                a.alone
                    .iter()
                    .any(|prefix| certificate.key_id().starts_with(prefix.as_str()))
            });
        if alone {
            let last = self
                .shared
                .config
                .account(user)
                .map_or(0, |a| a.methods.len() - 1);
            self.cursors.insert(user.to_owned(), last);
        }
        Ok(if passes {
            self.pass(user, AuthMethod::Publickey, extra)
        } else {
            self.refuse(user, AuthMethod::Publickey, extra)
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        const KI: AuthMethod = AuthMethod::KeyboardInteractive;
        let shared = Arc::clone(&self.shared);
        let Some(account) = shared.config.account(user) else {
            return Ok(self.refuse(user, KI, json!({})));
        };
        let next = match response {
            None => {
                self.interactive = None;
                if !matches!(self.at_cursor(user), Some((KI, _))) {
                    return Ok(self.refuse(user, KI, json!({})));
                }
                0
            }
            Some(response) => {
                let Some(attempt) = self.interactive.take().filter(|a| a.user == user) else {
                    return Ok(self.refuse(user, KI, json!({})));
                };
                let answers: Vec<Vec<u8>> = response.map(|b| b.to_vec()).collect();
                let expected = &account.rounds[attempt.round].prompts;
                let right = answers.len() == expected.len()
                    && answers
                        .iter()
                        .zip(expected)
                        .all(|(got, want)| got.as_slice() == want.answer.as_bytes());
                if !right {
                    return Ok(self.refuse(user, KI, json!({})));
                }
                attempt.round + 1
            }
        };
        let Some(round) = account.rounds.get(next) else {
            return Ok(self.pass(user, KI, json!({})));
        };
        self.interactive = Some(Interactive {
            user: user.to_owned(),
            round: next,
        });
        self.log_auth(
            user,
            KI,
            "prompted",
            json!({"round": next + 1, "prompts": round.prompts.len()}),
        );
        let prompts: Vec<(std::borrow::Cow<'static, str>, bool)> = round
            .prompts
            .iter()
            .map(|p| (p.prompt.clone().into(), p.echo))
            .collect();
        Ok(Auth::Partial {
            name: round.name.clone().into(),
            instructions: round.instruction.clone().into(),
            prompts: prompts.into(),
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Its messages come to the handler: the channel object itself is never read.
        self.channels.insert(channel.id(), ChannelState::default());
        drop(channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let size = |n: u32| u16::try_from(n).unwrap_or(u16::MAX).max(1);
        self.channels.entry(channel).or_default().pty =
            Some((size(col_width), size(row_height), term.to_owned()));
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match self.start(channel, None, session).await {
            Ok(()) => session.channel_success(channel)?,
            Err(e) => {
                self.shared.diag(&format!("a shell: {e:#}"));
                session.channel_failure(channel)?;
            }
        }
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data).into_owned();
        match self.start(channel, Some(command), session).await {
            Ok(()) => session.channel_success(channel)?,
            Err(e) => {
                self.shared.diag(&format!("an exec: {e:#}"));
                session.channel_failure(channel)?;
            }
        }
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(input) = self.channels.get(&channel).and_then(|c| c.input.as_ref()) {
            let _ = input.send(data.to_vec());
        }
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(state) = self.channels.get_mut(&channel) {
            state.input = None;
        }
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // As a closed PTY does: the session's processes hear SIGHUP.
        if let Some(pgid) = self.channels.remove(&channel).and_then(|c| c.pgid) {
            signal_group(pgid, nix::sys::signal::Signal::SIGHUP);
        }
        Ok(())
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // The connection ended: its sessions' processes hear SIGHUP, as sshd's do.
        for pgid in self.channels.values().filter_map(|c| c.pgid) {
            signal_group(pgid, nix::sys::signal::Signal::SIGHUP);
        }
    }
}
