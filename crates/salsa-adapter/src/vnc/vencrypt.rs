//! VeNCrypt (RFB security type 19): a version exchange, a list of sub-types, then, for the X.509
//! sub-types, TLS by rustls inside the sandbox, and the sub-type's own authentication inside it.
//!
//! - **The sub-types Salsa speaks:** X509None, X509Vnc and X509Plain. The server's certificate
//!   must be the target's pin (`cert_sha256`, the SHA-256 of its DER), as an rdp target's must, or
//!   chain to the target's CA (`cert_ca`: its PEM, or the web PKI's roots) and name the target's
//!   host, as rustls's `WebPkiServerVerifier` checks a WebSocket target's (`crate::ws`). Nothing
//!   is trusted on first use. A target with neither fails `certificate_mismatch`, naming the
//!   certificate the server presented, so that its admin can pin it; one the CA didn't sign for
//!   the host fails it too.
//! - **Refused,** as `target_unsupported`: TLSNone, TLSVnc and TLSPlain, anonymous Diffie-Hellman
//!   TLS, which rustls doesn't speak and which can't tell the server from a man in the middle;
//!   Plain, which would send the password unencrypted; and the SASL sub-types.
//! - **The stream:** once TLS is up, [`start_tls`] runs it on a thread of its own, which copies
//!   between the TLS stream and one end of a `socketpair`. The RFB client goes on, blocking, on
//!   the other end, as it does over a WebSocket target's relay (`crate::ws`): nothing above the
//!   handshake knows TLS is there.

use std::os::unix::net::UnixStream as StdUnix;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::ServerName;
use salsa_ipc::{FailCode, VncCert};
use tokio::io::{AsyncRead, AsyncWrite};

use super::Socket;
use super::rfb::{Credentials, Deadline, read_by, write_all};
use crate::rdp::connect::{PinVerifier, tls_config};
use crate::{Failure, fail};

/// Plain: a user and password, unencrypted. Refused.
pub const PLAIN: u32 = 256;
/// Anonymous Diffie-Hellman TLS, with None, VNC authentication or Plain inside. Refused.
pub const TLS_NONE: u32 = 257;
pub const TLS_VNC: u32 = 258;
pub const TLS_PLAIN: u32 = 259;
/// X.509 TLS, with None, VNC authentication or Plain inside.
pub const X509_NONE: u32 = 260;
pub const X509_VNC: u32 = 261;
pub const X509_PLAIN: u32 = 262;

/// The longest user or password Plain sends: the length is a u32, but nothing needs more.
pub const MAX_PLAIN: usize = 1024;

/// The sub-type spoken: what the handshake does inside TLS, and its name for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sub {
    X509None,
    X509Vnc,
    X509Plain,
}

impl Sub {
    fn code(self) -> u32 {
        match self {
            Self::X509None => X509_NONE,
            Self::X509Vnc => X509_VNC,
            Self::X509Plain => X509_PLAIN,
        }
    }

    /// `vnc connected`'s `security`.
    pub fn name(self) -> &'static str {
        match self {
            Self::X509None => "x509none",
            Self::X509Vnc => "x509vnc",
            Self::X509Plain => "x509plain",
        }
    }
}

/// VeNCrypt's exchange, from its version to TLS: on return `stream` is the TLS stream's plain
/// end, and the sub-type's own authentication comes next.
pub(super) fn negotiate(
    stream: &mut Socket,
    credentials: Credentials<'_>,
    deadline: &Deadline,
) -> Result<Sub, Failure> {
    let mut version = [0u8; 2];
    read_by(stream, &mut version, deadline)?;
    if version < [0, 2] {
        return Err(fail(
            FailCode::TargetUnsupported,
            format!(
                "the VNC server speaks VeNCrypt {}.{}; Salsa speaks 0.2",
                version[0], version[1]
            ),
        ));
    }
    write_all(stream, &[0, 2])?;
    let mut ack = [0u8; 1];
    read_by(stream, &mut ack, deadline)?;
    if ack[0] != 0 {
        return Err(fail(
            FailCode::TargetUnsupported,
            "the VNC server refused VeNCrypt 0.2",
        ));
    }
    let mut count = [0u8; 1];
    read_by(stream, &mut count, deadline)?;
    // A u8 count: at most 255 sub-types, 1 020 bytes.
    if count[0] == 0 {
        return Err(fail(
            FailCode::TargetUnsupported,
            "the VNC server offers no VeNCrypt sub-type",
        ));
    }
    let mut raw = vec![0u8; usize::from(count[0]) * 4];
    read_by(stream, &mut raw, deadline)?;
    let offered: Vec<u32> = raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_be_bytes(*c))
        .collect();
    let sub = choose(&offered, credentials)?;
    write_all(stream, &sub.code().to_be_bytes())?;
    let mut accepted = [0u8; 1];
    read_by(stream, &mut accepted, deadline)?;
    if accepted[0] == 0 {
        return Err(fail(
            FailCode::TargetUnsupported,
            format!(
                "the VNC server refused the VeNCrypt sub-type it offered ({})",
                sub.name()
            ),
        ));
    }
    start_tls(stream, credentials.host, credentials.cert, deadline)?;
    Ok(sub)
}

/// The sub-type for what the target has: X509Plain with a user and a password, X509Vnc with a
/// password, X509None otherwise; never one whose password the target lacks.
pub fn choose(offered: &[u32], credentials: Credentials<'_>) -> Result<Sub, Failure> {
    let has = |t: u32| offered.contains(&t);
    let user = credentials.user.is_some();
    match credentials.password {
        Some(_) if user && has(X509_PLAIN) => return Ok(Sub::X509Plain),
        Some(_) if has(X509_VNC) => return Ok(Sub::X509Vnc),
        _ if has(X509_NONE) => return Ok(Sub::X509None),
        None if has(X509_VNC) || has(X509_PLAIN) => {
            return Err(fail(
                FailCode::AuthFailed,
                "the VNC server asks for a password (VeNCrypt), and the target has no \
                 password_ref",
            ));
        }
        Some(_) if has(X509_PLAIN) => {
            return Err(fail(
                FailCode::AuthFailed,
                "the VNC server asks for a user and a password (VeNCrypt X509Plain), and the \
                 target has no user",
            ));
        }
        _ => {}
    }
    tracing::info!(offered = ?offered, "no VeNCrypt sub-type Salsa speaks");
    if [TLS_NONE, TLS_VNC, TLS_PLAIN].into_iter().any(has) {
        return Err(fail(
            FailCode::TargetUnsupported,
            format!(
                "the VNC server offers VeNCrypt sub-types {offered:?}: its TLS ones (257-259: \
                 TLSNone, TLSVnc, TLSPlain) are anonymous, with no certificate to check, which \
                 Salsa doesn't speak. Give the server a certificate and the X.509 sub-types \
                 (TigerVNC: -SecurityTypes X509Vnc -X509Cert FILE -X509Key FILE)"
            ),
        ));
    }
    if has(PLAIN) {
        return Err(fail(
            FailCode::TargetUnsupported,
            "the VNC server offers VeNCrypt Plain (256), which would send the password \
             unencrypted; Salsa speaks X509None, X509Vnc and X509Plain",
        ));
    }
    Err(fail(
        FailCode::TargetUnsupported,
        format!(
            "the VNC server offers VeNCrypt sub-types {offered:?}; Salsa speaks 260, 261 and 262 \
             (X509None, X509Vnc and X509Plain)"
        ),
    ))
}

/// Plain's credentials, inside TLS: the user's and the password's lengths, then each. A user or
/// password over [`MAX_PLAIN`] bytes is `auth_failed`, before anything is sent.
pub fn plain_message(user: &str, password: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>, Failure> {
    if user.len() > MAX_PLAIN || password.len() > MAX_PLAIN {
        return Err(fail(
            FailCode::AuthFailed,
            format!("VeNCrypt Plain takes a user and a password of at most {MAX_PLAIN} bytes"),
        ));
    }
    let mut out = zeroize::Zeroizing::new(Vec::with_capacity(8 + user.len() + password.len()));
    out.extend_from_slice(&(user.len() as u32).to_be_bytes());
    out.extend_from_slice(&(password.len() as u32).to_be_bytes());
    out.extend_from_slice(user.as_bytes());
    out.extend_from_slice(password);
    Ok(out)
}

/// The certificate's failure: not the pin, or no pin to check it against. Either names what the
/// server presented.
fn certificate_failure(pin: Option<[u8; 32]>, presented: &[u8; 32]) -> Failure {
    let presented = salsa_ipc::presented(presented);
    fail(
        FailCode::CertificateMismatch,
        match pin {
            Some(_) => {
                format!("the VNC server's certificate isn't the target's pin: it {presented}")
            }
            None => format!(
                "the VNC server's certificate can't be checked: the target has no cert_sha256 or \
                 cert_ca. It {presented}; pin that if it is the server's"
            ),
        },
    )
}

/// How the handshake checks the server's certificate: against the pin, with the verifier that
/// keeps what the server presented, or by the target's CA and its host's name.
enum Check {
    Pin {
        pin: Option<[u8; 32]>,
        verifier: Arc<PinVerifier>,
    },
    Ca(Arc<dyn ServerCertVerifier>),
}

impl Check {
    fn of(cert: Option<&VncCert>) -> Result<Self, Failure> {
        Ok(match cert {
            None => Self::Pin {
                pin: None,
                verifier: PinVerifier::fetching(),
            },
            Some(VncCert::Pin(pin)) => Self::Pin {
                pin: Some(*pin),
                verifier: PinVerifier::new(*pin),
            },
            Some(VncCert::Ca(pem)) => Self::Ca(crate::ws::web_pki(ca_roots(pem)?)?),
            Some(VncCert::WebPki) => Self::Ca(crate::ws::web_pki(crate::ws::builtin_roots())?),
        })
    }

    fn verifier(&self) -> Arc<dyn ServerCertVerifier> {
        match self {
            Self::Pin { verifier, .. } => verifier.clone(),
            Self::Ca(verifier) => verifier.clone(),
        }
    }
}

/// The roots of a target's CA, from its PEM: the edge stores only one whose every certificate a
/// root store takes, so anything else here is `internal`.
fn ca_roots(pem: &str) -> Result<rustls::RootCertStore, Failure> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
        let cert =
            cert.map_err(|e| fail(FailCode::Internal, format!("the target's cert_ca: {e}")))?;
        roots
            .add(cert)
            .map_err(|e| fail(FailCode::Internal, format!("the target's cert_ca: {e}")))?;
    }
    if roots.is_empty() {
        return Err(fail(
            FailCode::Internal,
            "the target's cert_ca holds no certificate",
        ));
    }
    Ok(roots)
}

/// TLS over `stream` within the handshake's deadline, the server's certificate the pin or one the
/// CA signed for `host`: then `stream` is the client's end of a `socketpair` whose other end a
/// thread of its own copies to and from the TLS stream, for the session's life.
pub(super) fn start_tls(
    stream: &mut Socket,
    host: &str,
    cert: Option<&VncCert>,
    deadline: &Deadline,
) -> Result<(), Failure> {
    let internal = |what: &str, e: std::io::Error| fail(FailCode::Internal, format!("{what}: {e}"));
    let check = Check::of(cert)?;
    // SNI is the host when it is a name; an address sends none. A pin is checked alone, never the
    // name; a CA's certificate must name the host, a DNS name or an IP address.
    let name = match (ServerName::try_from(host.to_owned()), &check) {
        (Ok(name), _) => name,
        (Err(_), Check::Pin { .. }) => ServerName::IpAddress(std::net::Ipv4Addr::LOCALHOST.into()),
        (Err(e), Check::Ca(_)) => {
            return Err(fail(
                FailCode::CertificateMismatch,
                format!(
                    "the target's host {host:?} isn't a name its CA's certificate can carry: {e}"
                ),
            ));
        }
    };
    let raw = stream
        .try_clone()
        .map_err(|e| internal("the VNC socket", e))?;
    let (ours, theirs) = StdUnix::pair().map_err(|e| internal("the TLS socketpair", e))?;
    let left = deadline.left();
    let (tx, rx) = mpsc::channel::<Result<(), Failure>>();
    std::thread::Builder::new()
        .name("vnc-tls".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = tx.send(Err(internal("a runtime for TLS", e)));
                    return;
                }
            };
            runtime.block_on(async move {
                let io = match tokio_io(raw) {
                    Ok(io) => io,
                    Err(e) => {
                        let _ = tx.send(Err(internal("the VNC socket", e)));
                        return;
                    }
                };
                match handshake(io, name, check, left).await {
                    Ok(tls) => {
                        let _ = tx.send(Ok(()));
                        relay(tls, theirs).await;
                    }
                    Err(failure) => {
                        let _ = tx.send(Err(failure));
                    }
                }
            });
        })
        .map_err(|e| internal("the TLS thread", e))?;
    rx.recv()
        .map_err(|_| fail(FailCode::Internal, "the TLS thread ended"))??;
    *stream = Socket::Unix(ours);
    Ok(())
}

/// A byte stream TLS runs over: the dialed TCP socket, or a WebSocket relay's end.
type Io = Box<dyn crate::ws::Duplex>;

fn tokio_io(raw: Socket) -> std::io::Result<Io> {
    Ok(match raw {
        Socket::Tcp(s) => {
            s.set_nonblocking(true)?;
            Box::new(tokio::net::TcpStream::from_std(s)?)
        }
        Socket::Unix(s) => {
            s.set_nonblocking(true)?;
            Box::new(tokio::net::UnixStream::from_std(s)?)
        }
    })
}

/// The TLS handshake, accepting only the pinned certificate, or one the CA signed for `name`,
/// within `left` of running time.
async fn handshake<S>(
    io: S,
    name: ServerName<'static>,
    check: Check,
    left: Duration,
) -> Result<tokio_rustls::client::TlsStream<S>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let config = tls_config(check.verifier())?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let host = name.to_str().into_owned();
    let connected = crate::pause::timeout(left, connector.connect(name, io)).await;
    let e = match connected {
        Ok(Ok(tls)) => return Ok(tls),
        Ok(Err(e)) => e,
        Err(_) => {
            return Err(fail(
                FailCode::TargetUnreachable,
                "the VNC handshake timed out",
            ));
        }
    };
    let unreachable = |e: &std::io::Error| {
        fail(
            FailCode::TargetUnreachable,
            format!("the VNC server's TLS handshake (VeNCrypt): {e}"),
        )
    };
    match check {
        Check::Pin { pin, verifier } => match verifier.presented() {
            Some(presented) if Some(presented) != pin => {
                match pin {
                    Some(_) => tracing::info!(
                        presented = %salsa_ipc::hex(&presented),
                        "the VNC server's certificate isn't the target's pin"
                    ),
                    None => tracing::info!(
                        presented = %salsa_ipc::hex(&presented),
                        "the VNC server's certificate can't be checked: the target has no pin"
                    ),
                }
                Err(certificate_failure(pin, &presented))
            }
            _ => Err(unreachable(&e)),
        },
        Check::Ca(_) => {
            let why = e
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>());
            match why {
                Some(rustls::Error::InvalidCertificate(why)) => {
                    tracing::info!(host, why = ?why, "the VNC server's certificate doesn't verify by the target's CA");
                    Err(fail(
                        FailCode::CertificateMismatch,
                        format!(
                            "the VNC server's certificate doesn't verify by the target's CA \
                             (cert_ca) for {host}: {why:?}"
                        ),
                    ))
                }
                _ => Err(unreachable(&e)),
            }
        }
    }
}

/// Copies between the TLS stream and the client's socketpair until either ends; then both close,
/// so the client sees the target close.
async fn relay<S>(mut tls: tokio_rustls::client::TlsStream<S>, local: StdUnix)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let local = local
        .set_nonblocking(true)
        .and_then(|()| tokio::net::UnixStream::from_std(local));
    let Ok(mut local) = local else {
        tracing::warn!("the VNC TLS relay's socket couldn't be made");
        return;
    };
    if let Err(e) = tokio::io::copy_bidirectional(&mut tls, &mut local).await {
        // The server closing without close_notify is an end too.
        tracing::info!("the VNC TLS stream ended: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login<'a>(user: Option<&'a str>, password: Option<&'a [u8]>) -> Credentials<'a> {
        Credentials {
            user,
            password,
            ..Credentials::default()
        }
    }

    #[test]
    fn vencrypt_chooses_what_the_target_can_answer() {
        let all = [X509_NONE, X509_VNC, X509_PLAIN, TLS_VNC, PLAIN];
        let pw = Some(&b"secret"[..]);
        assert_eq!(choose(&all, login(Some("u"), pw)), Ok(Sub::X509Plain));
        assert_eq!(choose(&all, login(None, pw)), Ok(Sub::X509Vnc));
        assert_eq!(choose(&all, login(None, None)), Ok(Sub::X509None));
        // A user with only X509Vnc: VNC authentication, as without ARD.
        assert_eq!(choose(&[X509_VNC], login(Some("u"), pw)), Ok(Sub::X509Vnc));
        assert_eq!(
            choose(&[X509_VNC], login(None, None)).unwrap_err().0,
            FailCode::AuthFailed
        );
        assert_eq!(
            choose(&[X509_PLAIN], login(None, pw)).unwrap_err().0,
            FailCode::AuthFailed
        );
        // Anonymous TLS, Plain in clear, and SASL: target_unsupported, saying why.
        let (code, message) = choose(&[TLS_VNC], login(None, pw)).unwrap_err();
        assert_eq!(code, FailCode::TargetUnsupported);
        assert!(message.contains("anonymous"), "{message}");
        let (code, message) = choose(&[PLAIN], login(Some("u"), pw)).unwrap_err();
        assert_eq!(code, FailCode::TargetUnsupported);
        assert!(message.contains("unencrypted"), "{message}");
        assert_eq!(
            choose(&[263, 264], login(None, pw)).unwrap_err().0,
            FailCode::TargetUnsupported
        );
    }

    #[test]
    fn vencrypt_plain_message() {
        let m = plain_message("ada", b"pw").unwrap();
        assert_eq!(&m[..], b"\0\0\0\x03\0\0\0\x02adapw");
        assert_eq!(
            plain_message("ada", &[b'p'; MAX_PLAIN + 1]).unwrap_err().0,
            FailCode::AuthFailed
        );
    }
}
