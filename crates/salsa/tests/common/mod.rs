//! The integration tests' environment: a test sshd and a `salsa serve --dev` configured for it
//! (`salsa_dev::testenv`), and helpers for the server's adapter processes.
#![allow(dead_code, reason = "each test binary uses a different subset")]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use command_fds::{CommandFdExt, FdMapping};
use salsa_dev::client::Client;
use salsa_dev::term::{OpenError, Term};
use salsa_dev::testenv::Sshd;
pub use salsa_dev::ticket::Launch;

pub const STEP: Duration = Duration::from_secs(10);
pub use salsa_dev::testenv::PROMPT;
/// A pin that matches no host key.
pub const WRONG_PIN: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
/// The fd number a stray inherited fd gets in `salsa serve`.
pub const STRAY_FD: i32 = 47;

/// A test sshd and a `salsa serve --dev` with a config for it.
pub struct Env {
    pub sshd: Sshd,
    pub server: Child,
    pub swp: String,
    /// `https://127.0.0.1:PORT/`.
    pub url: String,
    /// `salsa serve`'s state directory.
    pub state: std::path::PathBuf,
    _stdout: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Env {
    /// Targets: `dev-ssh` with the right pin, `dev-ssh-badpin` with a wrong one,
    /// `dev-ssh-wrongkey` whose principal the sshd doesn't list (its certificates are refused),
    /// and `closed-port` where nothing listens. The sshd trusts the server's user CA.
    pub fn start() -> Self {
        Self::start_with(false, None)
    }

    /// Like [`Env::start`], but `salsa serve` inherits an extra fd without close-on-exec, as
    /// it may from a terminal or an IDE.
    /// `linger` sets `--session-linger` (milliseconds).
    pub fn start_with(stray_fd: bool, linger: Option<u64>) -> Self {
        Self::start_full(stray_fd, linger, None)
    }

    /// Like [`Env::start`], with this `[target.terminal]` table body for `dev-ssh` (the
    /// side-effect policy).
    pub fn start_with_terminal(terminal: &str) -> Self {
        Self::start_full(false, None, Some(terminal))
    }

    /// Like [`Env::start`], with `extra` before the config's targets (`[outage]`, `[recording]`).
    pub fn start_with_config(extra: &str) -> Self {
        Self::start_extra(false, None, None, extra)
    }

    fn start_full(stray_fd: bool, linger: Option<u64>, terminal: Option<&str>) -> Self {
        Self::start_extra(stray_fd, linger, terminal, "")
    }

    fn start_extra(
        stray_fd: bool,
        linger: Option<u64>,
        terminal: Option<&str>,
        extra: &str,
    ) -> Self {
        let sshd = Sshd::start().expect("starting the test sshd");
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("salsa.toml");
        let info = sshd.info();
        // A certificate the sshd refuses: it doesn't list dev-ssh-wrongkey's principal.
        let wrong_key = info.target_toml("dev-ssh-wrongkey", &info.pin());
        for allowed in ["dev-ssh", "dev-ssh-badpin"] {
            info.allow(allowed).unwrap();
        }
        let closed_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let closed = info.target_toml("closed-port", &info.pin()).replace(
            &format!("port = {}", info.port),
            &format!("port = {closed_port}"),
        );
        let policy = terminal
            .map(|t| format!("[target.terminal]\n{t}\n"))
            .unwrap_or_default();
        std::fs::write(
            &config,
            format!(
                "{extra}\n{}{policy}{}{wrong_key}{closed}",
                info.target_toml("dev-ssh", &info.pin()),
                info.target_toml(
                    "dev-ssh-badpin",
                    &salsa_dev::testenv::Trust::Pin(WRONG_PIN.into())
                )
            ),
        )
        .unwrap();
        let (server, stdout, startup) = serve_dev(dir.path(), &config, |command| {
            if let Some(ms) = linger {
                command.args(["--session-linger", &ms.to_string()]);
            }
            if stray_fd {
                command
                    .fd_mappings(vec![FdMapping {
                        parent_fd: std::fs::File::open("/dev/null").unwrap().into(),
                        child_fd: STRAY_FD,
                    }])
                    .unwrap();
            }
        });
        // The server made its user CA before it listened.
        sshd.info().trust_state(&dir.path().join("state")).unwrap();
        Self {
            sshd,
            swp: startup["swp"].as_str().unwrap().to_owned(),
            url: startup["url"].as_str().unwrap().to_owned(),
            state: dir.path().join("state"),
            server,
            _stdout: stdout,
            _dir: dir,
        }
    }

    /// A connection with a ticket for `what`, after the handshake.
    pub async fn client(&self, what: Launch) -> Client {
        Client::attach(&self.swp, true, &what).await.unwrap()
    }

    /// Opens `dev-ssh` and waits for the prompt.
    pub async fn shell(&self) -> Term {
        let (mut term, _) = Term::open(&self.swp, true, "dev-ssh", 80, 24)
            .await
            .expect("opening dev-ssh");
        term.wait_text(PROMPT, STEP).await.unwrap();
        term
    }

    /// The server's adapter processes (its children running `adapter`).
    pub fn adapters(&self) -> Vec<u32> {
        salsa_dev::bench::adapters_of(self.server.id())
    }

    /// Kills the server's edge with SIGKILL (edge-restart survival): its pid.
    pub fn kill_edge(&self) -> u32 {
        let edges = salsa_dev::bench::children_of(self.server.id(), "edge");
        let [edge] = edges[..] else {
            panic!("expected one edge, found {edges:?}")
        };
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(edge as i32),
            nix::sys::signal::Signal::SIGKILL,
        )
        .unwrap();
        edge
    }

    /// The one adapter, once it has appeared.
    pub fn adapter(&self) -> u32 {
        let start = Instant::now();
        loop {
            let adapters = self.adapters();
            match adapters.as_slice() {
                [pid] => return *pid,
                [] if start.elapsed() < STEP => std::thread::sleep(Duration::from_millis(10)),
                other => panic!("expected one adapter, found {other:?}"),
            }
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

pub fn cmdline(pid: u32) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .unwrap_or_default()
        .split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

/// Starts `salsa serve --dev` with `config`, its state in `dir/state` and a stub web root in
/// `dir/web`; `configure` adds to its command line. Returns the server, its stdout (kept open)
/// and its startup line.
pub fn serve_dev(
    dir: &Path,
    config: &Path,
    configure: impl FnOnce(&mut Command),
) -> (Child, BufReader<ChildStdout>, serde_json::Value) {
    let web = dir.join("web");
    std::fs::create_dir_all(web.join("app")).unwrap();
    std::fs::write(
        web.join("app/index.html"),
        "<div data-testid=\"app\"></div>",
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_salsa"));
    command
        .args(["serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir"])
        .arg(dir.join("state"))
        .arg("--web-root")
        .arg(&web)
        .arg("--config")
        .arg(config)
        .stdout(Stdio::piped());
    configure(&mut command);
    let mut server = command.spawn().unwrap();
    let mut stdout = BufReader::new(server.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let startup =
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad startup line {line:?}: {e}"));
    (server, stdout, startup)
}

/// The code an open, join or resume was refused with; panics if it wasn't refused.
pub fn refused<T>(result: Result<T, OpenError>) -> String {
    match result {
        Err(OpenError::Refused(code)) => code,
        Err(e) => panic!("expected a refusal, got {e}"),
        Ok(_) => panic!("expected a refusal, but it succeeded"),
    }
}

/// Whether `pid` exists (a zombie counts: it hasn't been reaped).
pub fn exists(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// Waits up to `limit` for `pid` to be gone and reaped.
pub fn gone_within(pid: u32, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if !exists(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    !exists(pid)
}

impl Env {
    /// `GET path` on the server (a dev endpoint), as JSON.
    pub async fn get_json(&self, path: &str) -> serde_json::Value {
        salsa_dev::client::get_json(&self.url, path, true)
            .await
            .unwrap()
    }

    /// The engine's screen for `session` (`/api/dev/sessions/{id}/snapshot`).
    pub async fn snapshot(&self, session: &str) -> serde_json::Value {
        self.get_json(&format!("/api/dev/sessions/{session}/snapshot"))
            .await
    }

    /// `session`'s policy events (`/api/dev/sessions/{id}/policy`).
    pub async fn policy(&self, session: &str) -> serde_json::Value {
        self.get_json(&format!("/api/dev/sessions/{session}/policy"))
            .await
    }

    /// `session`'s stats (`/api/dev/sessions/{id}/stats`).
    pub async fn stats(&self, session: &str) -> serde_json::Value {
        self.get_json(&format!("/api/dev/sessions/{session}/stats"))
            .await
    }

    /// The PTY output `session`'s engine has read.
    pub async fn pty_bytes(&self, session: &str) -> u64 {
        self.stats(session).await["pty_bytes"].as_u64().unwrap()
    }

    /// Waits up to [`STEP`] for `session`'s first viewer to acknowledge diff `seq`.
    pub async fn wait_acked(&self, session: &str, seq: u64) {
        let start = Instant::now();
        loop {
            let acked = self.stats(session).await["viewers"][0]["last_acked"]
                .as_u64()
                .unwrap();
            if acked == seq {
                return;
            }
            assert!(start.elapsed() < STEP, "acked {acked}, expected {seq}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// A TLS server's config for loopback, with a test CA's certificate made in `dir/siem/`, and the
/// CA's file.
pub fn test_tls(dir: &Path) -> (std::sync::Arc<rustls::ServerConfig>, std::path::PathBuf) {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let info = salsa_dev::cert::write_test_cert(
        &dir.join("siem"),
        &["localhost".into()],
        &["127.0.0.1".parse().unwrap()],
    )
    .unwrap();
    let path = |k: &str| std::path::PathBuf::from(info[k].as_str().unwrap());
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path("cert_file"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_file(path("key_file")).unwrap();
    let config = std::sync::Arc::new(
        rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap(),
    );
    (config, path("ca_file"))
}

/// An OTLP/HTTP collector over TLS on loopback, on a thread: its port, its CA's file, and each
/// POST's path and JSON body, from any number of connections, each answered 200 `{}`.
pub fn otlp_receiver(
    dir: &Path,
) -> (
    u16,
    std::path::PathBuf,
    std::sync::mpsc::Receiver<(String, serde_json::Value)>,
) {
    use std::io::{BufRead, Read, Write};
    let (config, ca_file) = test_tls(dir);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let (Ok(tcp), tx, config) = (tcp, tx.clone(), config.clone()) else {
                return;
            };
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut stream = std::io::BufReader::new(rustls::StreamOwned::new(conn, tcp));
                loop {
                    let mut request = String::new();
                    if stream.read_line(&mut request).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                    let mut length = 0;
                    loop {
                        let mut header = String::new();
                        if stream.read_line(&mut header).unwrap_or(0) == 0 {
                            return;
                        }
                        let header = header.trim_end();
                        if header.is_empty() {
                            break;
                        }
                        if let Some((name, value)) = header.split_once(':')
                            && name.eq_ignore_ascii_case("content-length")
                        {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0u8; length];
                    if stream.read_exact(&mut body).is_err() {
                        return;
                    }
                    let answer = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
                    if stream.get_mut().write_all(answer).is_err() {
                        return;
                    }
                    let body = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
                    if tx.send((path, body)).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, ca_file, rx)
}
