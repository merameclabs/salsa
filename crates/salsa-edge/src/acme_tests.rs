//! The edge's ACME client against Pebble, a local ACME server, which the dev
//! shell has, and a DNS server of the test's own that answers every name with 127.0.0.1. Pebble
//! checks TLS-ALPN-01 on the port its config names, which here is the edge's.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::{CertificateDer, ServerName};
use salsa_devkit::cert::TestCa;
use sha2::{Digest, Sha256};

use crate::EdgeConfig;
use crate::acme::{Acme, Paths, Settings};
use crate::testlog::Logs;

/// Pebble and its DNS, stopped when dropped.
struct Pebble {
    child: Child,
    _dns: Dns,
    dir: tempfile::TempDir,
    directory: url::Url,
    management: u16,
}

impl Drop for Pebble {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A DNS server on a UDP port of its own that answers each `A` query with 127.0.0.1, and any
/// other with no record, until it is dropped. Its socket is bound before Pebble starts, so
/// Pebble's first check finds it answering: a server in a process of its own may not have bound
/// its port yet, or may find it taken by a UDP socket of another test's (a QUIC one).
struct Dns {
    port: u16,
    _running: std::sync::mpsc::Sender<()>,
}

impl Dns {
    fn start() -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let port = socket.local_addr().unwrap().port();
        let (running, stopped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut query = [0u8; 512];
            while let Err(std::sync::mpsc::TryRecvError::Empty) = stopped.try_recv() {
                let Ok((n, from)) = socket.recv_from(&mut query) else {
                    continue;
                };
                if let Some(answer) = dns_answer(&query[..n]) {
                    let _ = socket.send_to(&answer, from);
                }
            }
        });
        Self {
            port,
            _running: running,
        }
    }
}

/// The answer to the DNS query `query` (RFC 1035, 4.1): its question, and 127.0.0.1 if it asks
/// for an `A` record. None for what isn't a query of one question.
fn dns_answer(query: &[u8]) -> Option<Vec<u8>> {
    let header = query.get(..12)?;
    let flags = u16::from_be_bytes([header[2], header[3]]);
    if flags & 0x8000 != 0 || header[4..6] != [0, 1] {
        return None;
    }
    // The question: its name's labels up to the empty one, then its type and class.
    let mut end = 12;
    while *query.get(end)? != 0 {
        end += 1 + usize::from(query[end]);
    }
    let question = query.get(12..end + 5)?;
    let a = question[question.len() - 4..] == [0, 1, 0, 1];
    // A response, authoritative, with the query's opcode and recursion desired, and recursion
    // available: no error.
    let flags = 0x8000 | 0x0400 | (flags & 0x7900) | 0x0080;
    let mut answer = Vec::with_capacity(12 + question.len() + 16);
    answer.extend_from_slice(&header[..2]);
    answer.extend_from_slice(&flags.to_be_bytes());
    answer.extend_from_slice(&[0, 1, 0, u8::from(a), 0, 0, 0, 0]);
    answer.extend_from_slice(question);
    if a {
        // The question's name (a pointer to it), A, IN, a TTL of 0, and the address.
        answer.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 0, 0, 4, 127, 0, 0, 1]);
    }
    Some(answer)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

impl Pebble {
    /// Pebble checking TLS-ALPN-01 on `tls_port`, issuing certificates valid `validity_s`, and
    /// refusing the names in `blocked`.
    fn start(tls_port: u16, validity_s: u64, blocked: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ca = TestCa::new("Pebble's own TLS (test)", None).unwrap();
        let (cert, key) = ca
            .server_cert(&["localhost".into()], &[[127, 0, 0, 1].into()], None)
            .unwrap();
        std::fs::write(dir.path().join("ca.pem"), ca.cert.pem()).unwrap();
        std::fs::write(dir.path().join("cert.pem"), cert.pem()).unwrap();
        std::fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        let (wfe, management, dns) = (free_port(), free_port(), Dns::start());
        let config = serde_json::json!({"pebble": {
            "listenAddress": format!("127.0.0.1:{wfe}"),
            "managementListenAddress": format!("127.0.0.1:{management}"),
            "certificate": dir.path().join("cert.pem"),
            "privateKey": dir.path().join("key.pem"),
            "httpPort": free_port(),
            "tlsPort": tls_port,
            "ocspResponderURL": "",
            "externalAccountBindingRequired": false,
            "domainBlocklist": blocked,
            "certificateValidityPeriod": validity_s,
        }});
        std::fs::write(dir.path().join("pebble.json"), config.to_string()).unwrap();
        let child = Command::new("pebble")
            .arg("-config")
            .arg(dir.path().join("pebble.json"))
            .args(["-dnsserver", &format!("127.0.0.1:{}", dns.port)])
            // No wait before a check, no nonce refused at random, and every order's
            // authorization checked anew: the renewal answers a challenge too.
            .env("PEBBLE_VA_NOSLEEP", "1")
            .env("PEBBLE_WFE_NONCEREJECT", "0")
            .env("PEBBLE_AUTHZREUSE", "0")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("pebble is in the dev shell (nix develop)");
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::net::TcpStream::connect(("127.0.0.1", wfe)).is_err() {
            assert!(std::time::Instant::now() < deadline, "pebble didn't start");
            std::thread::sleep(Duration::from_millis(50));
        }
        Self {
            child,
            _dns: dns,
            directory: format!("https://localhost:{wfe}/dir").parse().unwrap(),
            management,
            dir,
        }
    }

    fn settings(&self) -> Settings {
        Settings {
            directory: self.directory.clone(),
            email: Some("ops@salsa.test".into()),
            ca_file: Some(self.dir.path().join("ca.pem")),
        }
    }

    /// The root Pebble issues under (made as it starts).
    async fn root(&self) -> CertificateDer<'static> {
        use rustls::pki_types::pem::PemObject;
        let ca = std::fs::read(self.dir.path().join("ca.pem")).unwrap();
        let ca = CertificateDer::from_pem_slice(&ca).unwrap();
        let http = salsa_control::oidc::http::HyperClient::new(&[ca], "test").unwrap();
        let url = format!("https://localhost:{}/roots/0", self.management);
        let answer = http
            .jose(&url.parse().unwrap(), None, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(answer.status, 200);
        CertificateDer::from_pem_slice(&answer.body).unwrap()
    }
}

/// A TLS client that trusts `root` alone, as a browser that trusts the ACME server's root does.
fn client(root: &CertificateDer<'static>) -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root.clone()).unwrap();
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

type Tls = rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>;

/// A connection to the edge on `port` as `name`, if its certificate is one `config` trusts.
fn connect(config: &rustls::ClientConfig, port: u16, name: &str) -> Option<Tls> {
    let conn = rustls::ClientConnection::new(
        Arc::new(config.clone()),
        ServerName::try_from(name.to_owned()).unwrap(),
    )
    .unwrap();
    let tcp = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    tls.conn.complete_io(&mut tls.sock).ok()?;
    Some(tls)
}

/// The SHA-256 of the leaf `tls` was given.
fn leaf(tls: &Tls) -> String {
    let der = &tls.conn.peer_certificates().unwrap()[0];
    salsa_ipc::hex(&Sha256::digest(der.as_ref()))
}

/// `GET /healthz` on `tls`, kept alive: the status line.
fn healthz(tls: &mut Tls, name: &str) -> String {
    write!(tls, "GET /healthz HTTP/1.1\r\nhost: {name}\r\n\r\n").unwrap();
    tls.flush().unwrap();
    let mut got = Vec::new();
    let mut byte = [0u8; 1];
    // The status line and headers; /healthz's body is short and follows.
    while !got.ends_with(b"\r\n\r\n") {
        tls.read_exact(&mut byte).unwrap();
        got.push(byte[0]);
    }
    let head = String::from_utf8(got).unwrap();
    let length: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse().unwrap())
        })
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    tls.read_exact(&mut body).unwrap();
    head.lines().next().unwrap().to_owned()
}

/// [`connect`] off the runtime's thread, which the edge serves on.
async fn connecting(config: &rustls::ClientConfig, port: u16, name: &str) -> Option<Tls> {
    let (config, name) = (config.clone(), name.to_owned());
    tokio::task::spawn_blocking(move || connect(&config, port, &name))
        .await
        .unwrap()
}

/// Waits up to `within` for `f` to give something; else fails with what the edge logged.
async fn eventually<T, F: Future<Output = Option<T>>>(
    within: Duration,
    logs: &Logs,
    mut f: impl FnMut() -> F,
) -> T {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if let Some(t) = f().await {
            return t;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not within {within:?}; the log:\n{}",
            logs.text()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// The edge gets its certificate from the ACME server, serves it, and renews it with no
/// restart: a connection open across the renewal goes on, and new ones get the new
/// certificate.
#[tokio::test]
async fn the_edge_gets_and_renews_its_certificate_with_no_restart() {
    let (logs, _guard) = Logs::capture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // 30 s certificates: renewed once 20 s of each have passed.
    let pebble = Pebble::start(port, 30, &[]);
    let root = tempfile::tempdir().unwrap();
    let state_dir: PathBuf = root.path().join("state");
    let name = "salsa.test";
    let edge = EdgeConfig {
        web_root: Some(root.path().to_path_buf()),
        state_dir: state_dir.clone(),
        public_url: Some(format!("https://{name}:{port}")),
        targets: crate::config::Config::login_without_file(),
        acme: Some(pebble.settings()),
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(edge, supervisor).await;
    let edge = crate::Edge::with_state(state.clone(), listener, None)
        .await
        .unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(edge.serve(stop.clone().cancelled_owned()));
    let trusted = client(&pebble.root().await);

    // The first certificate, which a client that trusts the ACME server's root accepts.
    let open = eventually(Duration::from_secs(60), &logs, || {
        connecting(&trusted, port, name)
    })
    .await;
    let first = leaf(&open);
    let paths = Paths::new(&state_dir);
    assert_eq!(
        (mode(&paths.dir), mode(&paths.account), mode(&paths.key)),
        (0o700, 0o600, 0o600)
    );
    assert_eq!(
        std::fs::read_to_string(&paths.directory).unwrap(),
        pebble.settings().directory.as_str()
    );
    let stored = crate::tls::read_cert_info(&paths.cert).unwrap();
    assert_eq!(stored.sha256, first);
    assert!(stored.not_after - stored.not_before <= 31, "{stored:?}");
    // No pin is offered for a certificate that changes: the web PKI checks it.
    assert!(state.serving_cert.get().is_none());
    // The admin's Operations page names it, and it doesn't need them.
    let (kind, shown, due) = state
        .acme
        .get()
        .unwrap()
        .serving(salsa_control::store::now());
    assert_eq!(
        (kind, shown.sha256.as_str(), due),
        ("acme", first.as_str(), false)
    );
    // The connection is used every 2 s across the renewal, as a session's is: the edge closes
    // one that sends nothing for 10 s, renewal or not.
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let using = {
        let (done, name) = (done.clone(), name.to_owned());
        let mut tls = open;
        tokio::task::spawn_blocking(move || {
            let mut requests = 0;
            loop {
                assert_eq!(
                    healthz(&mut tls, &name),
                    "HTTP/1.1 200 OK",
                    "request {requests}"
                );
                requests += 1;
                if done.load(std::sync::atomic::Ordering::Relaxed) {
                    return (tls, requests);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })
    };
    // The renewal: a new connection gets a new certificate, with no restart.
    let renewed = eventually(Duration::from_secs(60), &logs, || async {
        let sha = leaf(&connecting(&trusted, port, name).await?);
        (sha != first).then_some(sha)
    })
    .await;
    assert_eq!(
        crate::tls::read_cert_info(&paths.cert).unwrap().sha256,
        renewed
    );
    // The connection opened before it goes on, with the certificate it had.
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let (open, requests) = using.await.unwrap();
    assert_eq!(leaf(&open), first);
    assert!(requests >= 5, "{requests} requests across the renewal");

    // A restart serves the certificate in acme/ at once, before any order.
    stop.cancel();
    serving.await.unwrap().unwrap();
    let (again, _) = Acme::prepare(&state_dir, pebble.settings(), name, "test").unwrap();
    assert!(again.renew_at() > salsa_control::store::now());
    // One from another directory (staging's, before Let's Encrypt's own) is ordered again.
    let mut other = pebble.settings();
    other.directory.set_path("/other-dir");
    let (other, _) = Acme::prepare(&state_dir, other, name, "test").unwrap();
    assert_eq!(other.renew_at(), 0, "no certificate of its directory's yet");
}

/// A name that doesn't reach Salsa, an ACME server that refuses the name, and a directory that
/// can't be reached: each fails with why and what to change, and the certificate Salsa has goes on
/// being served.
#[tokio::test]
async fn failures_say_why_and_what_to_change() {
    // Nothing listens where Pebble checks the name.
    let dead = free_port();
    let pebble = Pebble::start(dead, 3600, &["blocked.test"]);
    let state = tempfile::tempdir().unwrap();

    let (acme, _) = Acme::prepare(state.path(), pebble.settings(), "salsa.test", "test").unwrap();
    let failure = acme.obtain().await.unwrap_err();
    assert!(
        failure
            .why
            .starts_with("salsa.test doesn't reach this Salsa: the ACME server's check failed ("),
        "{failure:?}"
    );
    assert!(
        failure.change.starts_with(
            "point salsa.test's DNS at this host, and let its port 443 reach Salsa's listener"
        ),
        "{failure:?}"
    );
    // Until the first comes, the admin's Operations page says the self-signed one is served in its
    // place, and needs them.
    let (kind, shown, due) = acme.serving(salsa_control::store::now());
    let self_signed =
        crate::tls::read_cert_info(&crate::tls::DevCertPaths::new(state.path()).cert).unwrap();
    assert_eq!((kind, shown, due), ("acme_waiting", self_signed, true));

    let (acme, _) = Acme::prepare(state.path(), pebble.settings(), "blocked.test", "test").unwrap();
    let failure = acme.obtain().await.unwrap_err();
    assert!(
        failure
            .why
            .starts_with("the ACME server refused: rejectedIdentifier: "),
        "{failure:?}"
    );
    assert!(
        failure
            .change
            .starts_with("give a public URL whose name the ACME server issues for"),
        "{failure:?}"
    );

    let mut unreachable = pebble.settings();
    let nothing = free_port();
    unreachable.directory = format!("https://localhost:{nothing}/dir").parse().unwrap();
    let (acme, _) = Acme::prepare(state.path(), unreachable, "salsa.test", "test").unwrap();
    let failure = acme.obtain().await.unwrap_err();
    assert!(
        failure.why.starts_with(&format!(
            "the ACME directory https://localhost:{nothing}/dir: connecting to localhost"
        )),
        "{failure:?}"
    );
    assert!(
        failure.change.starts_with("check --acme's URL"),
        "{failure:?}"
    );

    // What the log says of a failure, with the certificate it goes on serving.
    let (logs, _guard) = Logs::capture();
    let (acme, _) = Acme::prepare(state.path(), pebble.settings(), "salsa.test", "test").unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    let running = tokio::spawn(Arc::new(acme).run(stop.clone()));
    let line = eventually(Duration::from_secs(30), &logs, || async {
        logs.text()
            .lines()
            .find(|l| l.contains("ACME: the order failed"))
            .map(str::to_owned)
    })
    .await;
    stop.cancel();
    running.await.unwrap();
    for field in [
        "why=salsa.test doesn't reach this Salsa: the ACME server's check failed (",
        "change=point salsa.test's DNS at this host, and let its port 443 reach Salsa's listener",
        "retry_in_s=120",
        "serving=the self-signed certificate",
    ] {
        assert!(line.contains(field), "{field} in {line}");
    }
    assert!(
        line.starts_with("ERROR") || line.contains(" ERROR "),
        "{line}"
    );
}

/// A certificate due for renewal as soon as it is issued (a host clock ahead) is a failure, so
/// the loop waits before it orders again, not ordering at once until the ACME server's limit on
/// certificates for the name stops it.
#[test]
fn a_certificate_due_at_once_waits_before_the_next_order() {
    use crate::acme::due_already;
    use crate::tls::CertInfo;
    let info = CertInfo {
        sha256: String::new(),
        not_before: 1_000_000,
        not_after: 1_000_000 + 90 * 86_400,
    };
    let renew = 1_000_000 + 60 * 86_400;
    assert_eq!(due_already(&info, "salsa.test", renew - 1), Ok(()));
    let failure = due_already(&info, "salsa.test", renew).unwrap_err();
    assert!(
        failure.why.starts_with(
            "the certificate just issued for salsa.test, valid from 1970-01-12T13:46:40Z to "
        ) && failure
            .why
            .contains("is due for renewal already by this host's clock"),
        "{failure:?}"
    );
    assert!(
        failure
            .change
            .starts_with("set this host's clock right (NTP)"),
        "{failure:?}"
    );
}

/// A renewal an hour late needs the admin, on the Operations page: its orders have been failing.
#[test]
fn a_renewal_an_hour_late_needs_the_admin() {
    use crate::acme::{OVERDUE_S, overdue};
    use crate::tls::CertInfo;
    let info = CertInfo {
        sha256: String::new(),
        not_before: 1_000_000,
        not_after: 1_000_000 + 90 * 86_400,
    };
    let renew = 1_000_000 + 60 * 86_400;
    assert!(!overdue(&info, renew + OVERDUE_S - 1));
    assert!(overdue(&info, renew + OVERDUE_S));
}
