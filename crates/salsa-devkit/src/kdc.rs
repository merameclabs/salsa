//! `salsa-dev testenv kdc`: a Kerberos realm on this machine, for the
//! Kerberos tests and `just dev-ssh`. MIT's KDC, unprivileged, with the stand-in patch
//! (`$SALSA_KDC_BIN`), and a KDC proxy (MS-KKDCP) in this process beside it.
//!
//! - **The realm** is `SALSA.TEST`, in a new directory (0700) removed at stop: its database (a
//!   random master password, which guards only this throwaway database), `kdc.conf`, and
//!   `krb5.conf` for the shadow server.
//! - **The KDC:** `krb5kdc -n` on 127.0.0.1, one free port for TCP and UDP, logging to
//!   `DIR/kdc.log`; aes256 and aes128 only. Salsa's targets name it (`kdc`, and the proxy's).
//! - **The host's KDC:** a second `krb5kdc -n` on the same database at its own port, logging to
//!   `DIR/host-kdc.log`, and the one `krb5.conf` names. The shadow server's acceptor fetches its
//!   own TGT on every connection, as a domain member reaches its own DC: stopping the first KDC
//!   (`kdc_pid`) breaks the client's path alone, so the host still answers.
//! - **Accounts:** each `--account NAME=FILE` is `NAME@SALSA.TEST`, with `+requires_preauth`
//!   and FILE's first line as its password, which reaches `kadmin.local` on stdin alone.
//! - **The service:** `TERMSRV/localhost@SALSA.TEST` with a random key, in `DIR/rdp.keytab`.
//! - **The KDC proxy:** HTTPS on 127.0.0.1 at a free port, with a fresh self-signed P-256
//!   certificate for `localhost`. It takes `POST /KdcProxy` alone (405 otherwise) and bodies of at
//!   most 64 KiB, sends the `KDC-PROXY-MESSAGE`'s `kerb-message` to the KDC over TCP as it is, and
//!   answers with the KDC's reply in one, or 503 when the KDC doesn't answer within 5 s. Its log
//!   is `DIR/proxy.log`.

use std::io::Write as _;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::testenv::{PortInUse, free_port, on_picked_port, says_in_use, terminate_child};
use crate::vnc::{log_file, read_password_file};

/// The realm.
pub const REALM: &str = "SALSA.TEST";
/// The service principal the testenv's keytab holds.
pub const SPN: &str = "TERMSRV/localhost";
/// The dev shell's patched MIT KDC programs.
pub const KDC_BIN_VAR: &str = "SALSA_KDC_BIN";
/// What it says without [`KDC_BIN_VAR`].
pub const KDC_BIN_MISSING: &str =
    "testenv kdc needs SALSA_KDC_BIN, the dev shell's patched MIT KDC: run inside nix develop";
/// The largest body the KDC proxy takes.
pub const MAX_PROXY_BODY: usize = 64 * 1024;
/// How long the KDC proxy waits for the KDC.
pub const KDC_WAIT: Duration = Duration::from_secs(5);
/// The longest request head the proxy reads.
const MAX_HEAD: usize = 8 * 1024;

/// The patched KDC's directory: `$SALSA_KDC_BIN`.
pub fn kdc_bin() -> Result<PathBuf> {
    match std::env::var_os(KDC_BIN_VAR) {
        Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
        _ => bail!("{KDC_BIN_MISSING}"),
    }
}

/// A running realm.
pub struct KdcEnv {
    pub kdc_port: u16,
    /// The host's KDC: the shadow server's, through `krb5.conf`.
    pub host_kdc_port: u16,
    pub proxy_port: u16,
    /// The KDC proxy's certificate's SHA-256 (of its DER), lowercase hex.
    pub proxy_cert_sha256: String,
    pub accounts: Vec<String>,
    pub dir: tempfile::TempDir,
    kdc: Child,
    host_kdc: Child,
    proxy: tokio::task::JoinHandle<()>,
}

impl KdcEnv {
    /// Makes the realm with `accounts` (each a name and its password file), starts the KDC, and
    /// the KDC proxy on the current runtime.
    pub async fn start(accounts: &[(String, PathBuf)]) -> Result<Self> {
        let bin = kdc_bin()?;
        for (name, _) in accounts {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                bail!("--account {name:?}: a name is letters, digits, '.', '_' and '-'");
            }
        }
        let dir = tempfile::Builder::new().prefix("salsa-kdc.").tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let d = dir.path();
        // The database's tools read kdc.conf for its paths, not its port: the KDC's is the one
        // it is started on below.
        let first_pick = free_port()?;
        std::fs::write(d.join("kdc.conf"), kdc_conf(d, first_pick, "kdc.log"))?;
        std::fs::write(d.join("krb5.conf"), krb5_conf(first_pick))?;
        let tool = |name: &str| {
            let mut c = std::process::Command::new(bin.join(name));
            c.env("KRB5_CONFIG", d.join("krb5.conf"))
                .env("KRB5_KDC_PROFILE", d.join("kdc.conf"))
                .current_dir(d);
            c
        };
        // The master password guards only this database, removed at stop: a command line is fine.
        let master = random_text(24)?;
        run(
            tool("kdb5_util").args(["-r", REALM, "create", "-s", "-P", &master]),
            "kdb5_util create",
            None,
        )?;
        for (name, file) in accounts {
            let password = read_password_file(file)?;
            let input = zeroize::Zeroizing::new(format!("{}\n{}\n", *password, *password));
            run(
                tool("kadmin.local").args([
                    "-r",
                    REALM,
                    "-q",
                    &format!("addprinc +requires_preauth {name}"),
                ]),
                &format!("kadmin.local addprinc {name}"),
                Some(input.as_bytes()),
            )?;
        }
        run(
            tool("kadmin.local").args(["-r", REALM, "-q", &format!("addprinc -randkey {SPN}")]),
            "kadmin.local addprinc TERMSRV/localhost",
            None,
        )?;
        let keytab = d.join("rdp.keytab");
        run(
            tool("kadmin.local").args([
                "-r",
                REALM,
                "-q",
                &format!("ktadd -k {} {SPN}", keytab.display()),
            ]),
            "kadmin.local ktadd",
            None,
        )?;
        // Each KDC is told its port by number: on one another process took after the pick, it
        // is started again on another.
        let start_kdc = |conf: &str, log: &str, what: &str, port: u16| -> Result<Child> {
            std::fs::write(d.join(conf), kdc_conf(d, port, &format!("{log}.log")))?;
            let stderr = format!("{log}.stderr");
            let mut kdc = tool("krb5kdc")
                .env("KRB5_KDC_PROFILE", d.join(conf))
                .args(["-n", "-r", REALM])
                .stdin(Stdio::null())
                .stdout(log_file(d, &stderr)?)
                .stderr(log_file(d, &stderr)?)
                .spawn()
                .with_context(|| format!("starting {what}"))?;
            match crate::rdp::wait_listening(&mut kdc, port, what, &d.join(&stderr)) {
                Ok(()) => Ok(kdc),
                // krb5kdc says why it couldn't bind in its log, not on stderr.
                Err(e) if e.downcast_ref::<PortInUse>().is_none() => {
                    let log = std::fs::read_to_string(d.join(format!("{log}.log")));
                    match log.ok().filter(|log| says_in_use(log)) {
                        Some(_) => Err(PortInUse {
                            what: what.to_owned(),
                            port,
                        }
                        .into()),
                        None => Err(e),
                    }
                }
                Err(e) => Err(e),
            }
        };
        let mut first = Some(first_pick);
        let pick = || first.take().map_or_else(free_port, Ok);
        let ((mut kdc, kdc_port), _) = on_picked_port(pick, |port| {
            Ok((start_kdc("kdc.conf", "kdc", "krb5kdc", port)?, port))
        })?;
        let started = (|| {
            let pick = || loop {
                let port = free_port()?;
                if port != kdc_port {
                    return Ok(port);
                }
            };
            let ((mut host_kdc, host_kdc_port), _) = on_picked_port(pick, |port| {
                // What the tools and the shadow server ask: the host's KDC.
                std::fs::write(d.join("krb5.conf"), krb5_conf(port))?;
                let what = "the host's krb5kdc";
                Ok((start_kdc("host-kdc.conf", "host-kdc", what, port)?, port))
            })?;
            match self_signed() {
                Ok(made) => Ok((host_kdc, host_kdc_port, made)),
                Err(e) => {
                    terminate_child(&mut host_kdc);
                    Err(e)
                }
            }
        })();
        let (host_kdc, host_kdc_port, (acceptor, proxy_cert_sha256)) = match started {
            Ok(started) => started,
            Err(e) => {
                terminate_child(&mut kdc);
                return Err(e);
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let proxy_port = listener.local_addr()?.port();
        let log = ProxyLog::open(&d.join("proxy.log"))?;
        let kdc_addr: SocketAddr = ([127, 0, 0, 1], kdc_port).into();
        let proxy = tokio::spawn(serve_proxy(listener, acceptor, kdc_addr, log));
        Ok(Self {
            kdc_port,
            host_kdc_port,
            proxy_port,
            proxy_cert_sha256,
            accounts: accounts.iter().map(|(n, _)| n.clone()).collect(),
            dir,
            kdc,
            host_kdc,
            proxy,
        })
    }

    pub fn info_json(&self) -> serde_json::Value {
        let d = self.dir.path();
        json!({
            "realm": REALM,
            "kdc": format!("tcp://127.0.0.1:{}", self.kdc_port),
            "kdc_port": self.kdc_port,
            "proxy": format!("https://localhost:{}/KdcProxy", self.proxy_port),
            "proxy_port": self.proxy_port,
            "proxy_cert_sha256": self.proxy_cert_sha256,
            "keytab": d.join("rdp.keytab"),
            "krb5_conf": d.join("krb5.conf"),
            "spn": SPN,
            "accounts": self.accounts,
            "pid": std::process::id(),
            "kdc_pid": self.kdc.id(),
            "host_kdc_port": self.host_kdc_port,
            "host_kdc_pid": self.host_kdc.id(),
            "host_kdc_log": d.join("host-kdc.log"),
            "dir": d,
            "log_file": d.join("kdc.log"),
            "proxy_log": d.join("proxy.log"),
        })
    }

    /// What has exited, if anything has. The KDC may be stopped on purpose (the Kerberos checks
    /// stop it alone): the proxy then answers 503. The host's KDC is never stopped alone.
    pub fn exited(&mut self) -> Option<&'static str> {
        if self.proxy.is_finished() {
            return Some("the KDC proxy");
        }
        if matches!(self.host_kdc.try_wait(), Ok(Some(_))) {
            return Some("the host's KDC");
        }
        None
    }

    /// Stops both KDCs and the proxy, and removes the directory.
    pub fn stop(mut self) {
        self.proxy.abort();
        terminate_child(&mut self.kdc);
        terminate_child(&mut self.host_kdc);
    }
}

fn run(command: &mut std::process::Command, what: &str, input: Option<&[u8]>) -> Result<()> {
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {what}"))?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .expect("piped")
            .write_all(input)
            .with_context(|| format!("{what}'s stdin"))?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "{what} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn random_text(n: usize) -> Result<String> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("random bytes: {e}"))?;
    Ok(bytes
        .iter()
        .map(|b| char::from(b"abcdefghijklmnopqrstuvwxyz0123456789"[usize::from(*b) % 36]))
        .collect())
}

/// A KDC's profile: the realm's one database, and `port` and `log` its own.
fn kdc_conf(dir: &Path, port: u16, log: &str) -> String {
    let d = dir.display();
    format!(
        "[kdcdefaults]\n kdc_listen = 127.0.0.1:{port}\n kdc_tcp_listen = 127.0.0.1:{port}\n\n\
         [realms]\n {REALM} = {{\n  database_name = {d}/principal\n  key_stash_file = {d}/stash\n  \
         acl_file = {d}/kadm5.acl\n  master_key_type = aes256-cts-hmac-sha1-96\n  \
         supported_enctypes = aes256-cts-hmac-sha1-96:normal aes128-cts-hmac-sha1-96:normal\n }}\n\n\
         [logging]\n kdc = FILE:{d}/{log}\n"
    )
}

/// The realm's krb5.conf, for the tools and the shadow server: the host's KDC.
fn krb5_conf(port: u16) -> String {
    format!(
        "[libdefaults]\n default_realm = {REALM}\n dns_lookup_kdc = false\n dns_lookup_realm = false\n \
         rdns = false\n dns_canonicalize_hostname = false\n qualify_shortname = \"\"\n \
         permitted_enctypes = aes256-cts-hmac-sha1-96 aes128-cts-hmac-sha1-96\n\n\
         [realms]\n {REALM} = {{\n  kdc = 127.0.0.1:{port}\n }}\n\n\
         [domain_realm]\n localhost = {REALM}\n"
    )
}

/// A fresh self-signed P-256 certificate for `localhost`: the acceptor, and the SHA-256 of its
/// DER in lowercase hex.
fn self_signed() -> Result<(tokio_rustls::TlsAcceptor, String)> {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_owned()])?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "salsa-dev testenv kdc proxy");
    let cert = params.self_signed(&key)?;
    let pin = salsa_rec::anchor::hex(&<sha2::Sha256 as sha2::Digest>::digest(cert.der()));
    let der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    Ok((acceptor(der, key)?, pin))
}

/// A TLS 1.2 and 1.3 acceptor with `cert`, built as the edge's own server config is
/// (`salsa_edge::tls::server_config`: ring, the safe default versions, HTTP/1.1 alone). A copy,
/// because this crate never depends on the edge (lib.rs).
pub fn acceptor(
    cert: rustls::pki_types::CertificateDer<'static>,
    key: rustls::pki_types::PrivateKeyDer<'static>,
) -> Result<tokio_rustls::TlsAcceptor> {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

/// The KDC proxy's log: one line a request, sizes and errors only.
#[derive(Clone)]
pub struct ProxyLog(Arc<std::sync::Mutex<std::fs::File>>);

impl ProxyLog {
    pub fn open(path: &Path) -> Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        Ok(Self(Arc::new(std::sync::Mutex::new(file))))
    }

    fn line(&self, text: &str) {
        let mut file = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = crate::write_line(&mut *file, text);
    }
}

/// Serves the KDC proxy on `listener` until aborted: each connection one request.
pub async fn serve_proxy(
    listener: tokio::net::TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    kdc: SocketAddr,
    log: ProxyLog,
) {
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            continue;
        };
        let (acceptor, log) = (acceptor.clone(), log.clone());
        tokio::spawn(async move {
            if let Ok(Ok(mut tls)) =
                tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await
            {
                let (status, body) = match tokio::time::timeout(
                    Duration::from_secs(15),
                    answer(&mut tls, kdc, &log),
                )
                .await
                {
                    Ok(answered) => answered,
                    Err(_) => (408, Vec::new()),
                };
                let reason = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    405 => "Method Not Allowed",
                    408 => "Request Timeout",
                    413 => "Payload Too Large",
                    _ => "Service Unavailable",
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/kerberos\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = tls.write_all(head.as_bytes()).await;
                let _ = tls.write_all(&body).await;
                let _ = tls.shutdown().await;
            }
        });
    }
}

/// One request's status and body.
async fn answer<S>(stream: &mut S, kdc: SocketAddr, log: &ProxyLog) -> (u16, Vec<u8>)
where
    S: tokio::io::AsyncRead + Unpin,
{
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return (400, Vec::new());
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return (400, Vec::new()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    if (request.next(), request.next()) != (Some("POST"), Some("/KdcProxy")) {
        return (405, Vec::new());
    }
    let length = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok());
    let Some(length) = length else {
        return (400, Vec::new());
    };
    if length > MAX_PROXY_BODY {
        return (413, Vec::new());
    }
    let mut body = buf.split_off(head_end);
    body.truncate(length);
    let have = body.len();
    body.resize(length, 0);
    if stream.read_exact(&mut body[have..]).await.is_err() {
        return (400, Vec::new());
    }
    let Some(message) = ProxyMessage::decode(&body) else {
        return (400, Vec::new());
    };
    log.line(&format!(
        "kdc-proxy: {} bytes for {}",
        message.kerb_message.len(),
        message.target_domain.as_deref().unwrap_or("-")
    ));
    match tokio::time::timeout(KDC_WAIT, exchange(kdc, &message.kerb_message)).await {
        Ok(Ok(reply)) => {
            log.line(&format!("kdc-proxy: answered {} bytes", reply.len()));
            let answer = ProxyMessage {
                kerb_message: reply,
                target_domain: None,
                dclocator_hint: None,
            };
            (200, answer.encode())
        }
        Ok(Err(e)) => {
            log.line(&format!("kdc-proxy: the KDC didn't answer: {e}"));
            (503, Vec::new())
        }
        Err(_) => {
            log.line("kdc-proxy: the KDC didn't answer: timed out");
            (503, Vec::new())
        }
    }
}

/// One TCP exchange with the KDC: `message` as it came (its length first), the reply likewise.
async fn exchange(kdc: SocketAddr, message: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut tcp = tokio::net::TcpStream::connect(kdc).await?;
    tcp.write_all(message).await?;
    let mut prefix = [0u8; 4];
    tcp.read_exact(&mut prefix).await?;
    let n = u32::from_be_bytes(prefix) as usize;
    if n > MAX_PROXY_BODY {
        return Err(std::io::Error::other(format!("a reply of {n} bytes")));
    }
    let mut reply = prefix.to_vec();
    reply.resize(4 + n, 0);
    tcp.read_exact(&mut reply[4..]).await?;
    Ok(reply)
}

/// A `KDC-PROXY-MESSAGE` (MS-KKDCP 2.2.2): `SEQUENCE { kerb-message [0] OCTET STRING,
/// target-domain [1] KerberosString OPTIONAL, dclocator-hint [2] INTEGER OPTIONAL }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyMessage {
    pub kerb_message: Vec<u8>,
    pub target_domain: Option<String>,
    pub dclocator_hint: Option<Vec<u8>>,
}

impl ProxyMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut inner = tlv(0xA0, &tlv(0x04, &self.kerb_message));
        if let Some(domain) = &self.target_domain {
            inner.extend(tlv(0xA1, &tlv(0x1B, domain.as_bytes())));
        }
        if let Some(hint) = &self.dclocator_hint {
            inner.extend(tlv(0xA2, &tlv(0x02, hint)));
        }
        tlv(0x30, &inner)
    }

    /// The message in `der`, exactly: `None` for anything else, trailing bytes included.
    pub fn decode(der: &[u8]) -> Option<Self> {
        let (tag, body, rest) = read_tlv(der)?;
        if tag != 0x30 || !rest.is_empty() {
            return None;
        }
        let mut message = Self {
            kerb_message: Vec::new(),
            target_domain: None,
            dclocator_hint: None,
        };
        let (tag, field, mut rest) = read_tlv(body)?;
        if tag != 0xA0 {
            return None;
        }
        let (tag, octets, after) = read_tlv(field)?;
        if tag != 0x04 || !after.is_empty() {
            return None;
        }
        message.kerb_message = octets.to_vec();
        while !rest.is_empty() {
            let (tag, field, after) = read_tlv(rest)?;
            rest = after;
            let (inner_tag, value, tail) = read_tlv(field)?;
            if !tail.is_empty() {
                return None;
            }
            match (tag, inner_tag) {
                (0xA1, 0x1B | 0x16 | 0x0C) => {
                    message.target_domain = Some(String::from_utf8(value.to_vec()).ok()?);
                }
                (0xA2, 0x02) => message.dclocator_hint = Some(value.to_vec()),
                _ => return None,
            }
        }
        Some(message)
    }
}

fn tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = value.len();
    if n < 0x80 {
        out.push(n as u8);
    } else {
        let bytes: Vec<u8> = n
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend_from_slice(value);
    out
}

/// A DER TLV's tag, value and what follows it.
fn read_tlv(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = der.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let k = usize::from(first & 0x7f);
        if k == 0 || k > 4 || rest.len() < k {
            return None;
        }
        let len = rest[..k]
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
        (len, &rest[k..])
    };
    if rest.len() < len {
        return None;
    }
    Some((tag, &rest[..len], &rest[len..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A TLS client to the proxy at `port` that trusts anything, for the test.
    async fn post(port: u16, request: &[u8]) -> (u16, Vec<u8>) {
        #[derive(Debug)]
        struct Any;
        impl rustls::client::danger::ServerCertVerifier for Any {
            fn verify_server_cert(
                &self,
                _: &rustls::pki_types::CertificateDer<'_>,
                _: &[rustls::pki_types::CertificateDer<'_>],
                _: &rustls::pki_types::ServerName<'_>,
                _: &[u8],
                _: rustls::pki_types::UnixTime,
            ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self,
                _: &[u8],
                _: &rustls::pki_types::CertificateDer<'_>,
                _: &rustls::DigitallySignedStruct,
            ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
            {
                Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
            }
            fn verify_tls13_signature(
                &self,
                _: &[u8],
                _: &rustls::pki_types::CertificateDer<'_>,
                _: &rustls::DigitallySignedStruct,
            ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
            {
                Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
            }
            fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
                rustls::crypto::ring::default_provider()
                    .signature_verification_algorithms
                    .supported_schemes()
            }
        }
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Any))
        .with_no_client_auth();
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect("localhost".try_into().unwrap(), tcp)
            .await
            .unwrap();
        tls.write_all(request).await.unwrap();
        let mut answer = Vec::new();
        let _ = tls.read_to_end(&mut answer).await;
        let text = String::from_utf8_lossy(&answer).into_owned();
        let status = text[9..12].parse().unwrap();
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        (status, answer[end..].to_vec())
    }

    fn http_post(path: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/kerberos\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[tokio::test]
    async fn kdc_proxy_relays_a_kerberos_message_and_its_answer() {
        // The DER round trip, as sspi (picky-krb) writes one: a realm, no hint; and a long body.
        let message = ProxyMessage {
            kerb_message: [&[0, 0, 0, 3][..], b"abc"].concat(),
            target_domain: Some(REALM.into()),
            dclocator_hint: None,
        };
        let der = message.encode();
        assert_eq!(der[0], 0x30);
        assert_eq!(ProxyMessage::decode(&der), Some(message.clone()));
        let long = ProxyMessage {
            kerb_message: vec![7; 1000],
            target_domain: None,
            dclocator_hint: Some(vec![1]),
        };
        assert_eq!(ProxyMessage::decode(&long.encode()), Some(long));
        for bad in [
            &der[..der.len() - 1],
            &[der.clone(), vec![0]].concat()[..],
            b"\x04\x00",
        ] {
            assert_eq!(ProxyMessage::decode(bad), None);
        }

        // A KDC that answers each framed message with a framed reply.
        let kdc = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let kdc_addr = kdc.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = kdc.accept().await {
                let mut prefix = [0u8; 4];
                tcp.read_exact(&mut prefix).await.unwrap();
                let mut body = vec![0u8; u32::from_be_bytes(prefix) as usize];
                tcp.read_exact(&mut body).await.unwrap();
                assert_eq!(body, b"abc");
                tcp.write_all(&[0, 0, 0, 5]).await.unwrap();
                tcp.write_all(b"reply").await.unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("proxy.log");
        let serve = |kdc: SocketAddr| {
            let log = ProxyLog::open(&log_path).unwrap();
            async move {
                let (acceptor, _) = self_signed().unwrap();
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                tokio::spawn(serve_proxy(listener, acceptor, kdc, log));
                port
            }
        };
        let port = serve(kdc_addr).await;
        let (status, body) = post(port, &http_post("/KdcProxy", &der)).await;
        assert_eq!(status, 200);
        let answer = ProxyMessage::decode(&body).unwrap();
        assert_eq!(answer.kerb_message, b"\x00\x00\x00\x05reply");
        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("kdc-proxy: 7 bytes for SALSA.TEST"), "{log}");
        assert!(log.contains("kdc-proxy: answered 9 bytes"), "{log}");

        // GET, or another path: 405.
        let (status, _) = post(port, b"GET /KdcProxy HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
        assert_eq!(status, 405);
        let (status, _) = post(port, &http_post("/other", &der)).await;
        assert_eq!(status, 405);
        // A body over 64 KiB: refused.
        let (status, _) = post(
            port,
            format!(
                "POST /KdcProxy HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
                MAX_PROXY_BODY + 1
            )
            .as_bytes(),
        )
        .await;
        assert_eq!(status, 413);

        // The KDC down: 503, and the log says why.
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let down = closed.local_addr().unwrap();
        drop(closed);
        let port = serve(down).await;
        let (status, _) = post(port, &http_post("/KdcProxy", &der)).await;
        assert_eq!(status, 503);
        let log = std::fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("kdc-proxy: the KDC didn't answer: "), "{log}");
    }
}
