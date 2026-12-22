//! VeNCrypt against a fake RFB server on loopback that speaks it with real TLS (rustls, its
//! certificate rcgen's): each X.509 sub-type through to SetEncodings and a message after it, a
//! wrong pin and no pin, a CA's certificate for the right name and a wrong one or another CA's, and
//! each refusal, before anything of the password leaves.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use salsa_devkit::cert::TestCa;
use salsa_ipc::{FailCode, VncCert};
use sha2::Digest;

use super::rfb::{self, Connected, Credentials};
use super::vencrypt::{TLS_VNC, X509_NONE, X509_PLAIN, X509_VNC};

const WAIT: Duration = Duration::from_secs(5);
const PASSWORD: &[u8] = b"s3cret-p";

/// What the fake server does.
#[derive(Clone)]
struct Script {
    greeting: &'static [u8],
    /// The security types it offers.
    offers: Vec<u8>,
    /// Its VeNCrypt version.
    version: [u8; 2],
    subtypes: Vec<u32>,
    /// Its answer to the sub-type chosen: 1 accepts.
    accept: u8,
    user: &'static str,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            greeting: b"RFB 003.008\n",
            offers: vec![19],
            version: [0, 2],
            subtypes: vec![X509_NONE, X509_VNC, X509_PLAIN],
            accept: 1,
            user: "ada",
        }
    }
}

/// What the client sent.
#[derive(Debug, Default)]
struct Sent {
    chosen: Option<u8>,
    sub: Option<u32>,
    /// TLS came up.
    tls: bool,
    /// VNC authentication's response was right.
    vnc_auth: Option<bool>,
    /// Plain's user and password.
    plain: Option<(Vec<u8>, Vec<u8>)>,
    shared: Option<u8>,
    /// SetPixelFormat and SetEncodings' bytes.
    tail: usize,
}

struct Cert {
    der: CertificateDer<'static>,
    key: rcgen::KeyPair,
}

impl Cert {
    fn new() -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let params = rcgen::CertificateParams::new(vec!["vnc.test".to_owned()]).unwrap();
        let der = params.self_signed(&key).unwrap().der().clone();
        Self { der, key }
    }

    /// A certificate `ca` signed for `names` and `ips`.
    fn signed(ca: &TestCa, names: &[&str], ips: &[std::net::IpAddr]) -> Self {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let (cert, key) = ca.server_cert(&names, ips, None).unwrap();
        Self {
            der: cert.der().clone(),
            key,
        }
    }

    fn pin(&self) -> [u8; 32] {
        sha2::Sha256::digest(self.der.as_ref()).into()
    }

    fn config(&self) -> Arc<rustls::ServerConfig> {
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.serialize_der()));
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![self.der.clone()], key)
                .unwrap(),
        )
    }
}

fn read<S: Read>(s: &mut S, n: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; n];
    s.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// The server's side, up to the client's SetEncodings, then a Bell.
fn fake_server(script: Script, config: Arc<rustls::ServerConfig>) -> (TcpStream, JoinHandle<Sent>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (mut tcp, _) = l.accept().unwrap();
    tcp.set_read_timeout(Some(WAIT)).unwrap();
    let thread = std::thread::spawn(move || {
        let mut sent = Sent::default();
        let _ = serve(&mut tcp, &script, config, &mut sent);
        sent
    });
    (client, thread)
}

fn serve(
    tcp: &mut TcpStream,
    script: &Script,
    config: Arc<rustls::ServerConfig>,
    sent: &mut Sent,
) -> Option<()> {
    tcp.write_all(script.greeting).ok()?;
    read(tcp, 12)?;
    let mut offers = vec![script.offers.len() as u8];
    offers.extend_from_slice(&script.offers);
    tcp.write_all(&offers).ok()?;
    let chosen = read(tcp, 1)?[0];
    sent.chosen = Some(chosen);
    if chosen != 19 {
        return None;
    }
    tcp.write_all(&script.version).ok()?;
    read(tcp, 2)?;
    let mut list = vec![0u8, script.subtypes.len() as u8];
    for t in &script.subtypes {
        list.extend_from_slice(&t.to_be_bytes());
    }
    tcp.write_all(&list).ok()?;
    let sub = read(tcp, 4)?;
    let sub = u32::from_be_bytes([sub[0], sub[1], sub[2], sub[3]]);
    sent.sub = Some(sub);
    tcp.write_all(&[script.accept]).ok()?;
    if script.accept == 0 {
        return None;
    }
    let conn = rustls::ServerConnection::new(config).unwrap();
    let mut s = rustls::StreamOwned::new(conn, tcp.try_clone().ok()?);
    while s.conn.is_handshaking() {
        s.conn.complete_io(&mut s.sock).ok()?;
    }
    sent.tls = true;
    let mut ok = true;
    if sub == X509_VNC {
        let challenge: [u8; 16] = std::array::from_fn(|i| (i * 13 + 5) as u8);
        s.write_all(&challenge).ok()?;
        let response = read(&mut s, 16)?;
        ok = response == rfb::vnc_auth_response(PASSWORD, &challenge);
        sent.vnc_auth = Some(ok);
    }
    if sub == X509_PLAIN {
        let lens = read(&mut s, 8)?;
        let user = read(
            &mut s,
            u32::from_be_bytes(lens[..4].try_into().unwrap()) as usize,
        )?;
        let password = read(
            &mut s,
            u32::from_be_bytes(lens[4..].try_into().unwrap()) as usize,
        )?;
        ok = user == script.user.as_bytes() && password == PASSWORD;
        sent.plain = Some((user, password));
    }
    s.write_all(&u32::from(!ok).to_be_bytes()).ok()?;
    if !ok {
        s.write_all(&6u32.to_be_bytes()).ok()?;
        s.write_all(b"denied").ok()?;
        s.flush().ok()?;
        return None;
    }
    sent.shared = Some(read(&mut s, 1)?[0]);
    let mut init = Vec::new();
    init.extend_from_slice(&800u16.to_be_bytes());
    init.extend_from_slice(&600u16.to_be_bytes());
    init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    init.extend_from_slice(&4u32.to_be_bytes());
    init.extend_from_slice(b"desk");
    s.write_all(&init).ok()?;
    let mut tail = read(&mut s, 24)?;
    let count = u16::from_be_bytes([tail[22], tail[23]]);
    tail.extend(read(&mut s, usize::from(count) * 4)?);
    sent.tail = tail.len();
    // A Bell, through the relay once the handshake is over.
    s.write_all(&[2]).ok()?;
    s.flush().ok()?;
    // Until the client hangs up.
    let mut sink = [0u8; 64];
    while matches!(s.read(&mut sink), Ok(n) if n > 0) {}
    Some(())
}

/// The handshake against `script`, the server's certificate `cert`; on success, the first
/// message's type after it.
fn shake(
    script: Script,
    cert: &Cert,
    user: Option<&str>,
    password: Option<&[u8]>,
    pin: Option<[u8; 32]>,
) -> (Result<(Connected, u8), crate::Failure>, Sent) {
    let trust = pin.map(VncCert::Pin);
    shake_at(script, cert, "127.0.0.1", user, password, trust.as_ref())
}

/// [`shake`], with the target's host and how it trusts the certificate.
fn shake_at(
    script: Script,
    cert: &Cert,
    host: &str,
    user: Option<&str>,
    password: Option<&[u8]>,
    trust: Option<&VncCert>,
) -> (Result<(Connected, u8), crate::Failure>, Sent) {
    let (client, server) = fake_server(script, cert.config());
    let mut socket = super::Socket::from(client);
    let credentials = Credentials {
        user,
        password,
        host,
        cert: trust,
    };
    let result =
        rfb::handshake(&mut socket, credentials, rfb::HANDSHAKE_TIMEOUT, false).map(|connected| {
            let mut reader = rfb::Reader::new(socket);
            let first = reader
                .message_type()
                .expect("a message after the handshake");
            (connected, first)
        });
    (result, server.join().unwrap())
}

#[test]
fn rfb_vencrypt_x509() {
    let cert = Cert::new();
    let pin = Some(cert.pin());
    let connected = |security| Connected {
        width: 800,
        height: 600,
        security,
        rfb: "3.8",
    };
    // X509Vnc, pinned: VeNCrypt is chosen over VNC authentication offered beside it, and the
    // password's DES response goes inside TLS. The stream after the handshake is the relay's.
    let both = Script {
        offers: vec![2, 19],
        subtypes: vec![X509_VNC],
        ..Script::default()
    };
    let (result, sent) = shake(both.clone(), &cert, None, Some(PASSWORD), pin);
    assert_eq!(result, Ok((connected("x509vnc"), 2)));
    assert_eq!(
        (sent.chosen, sent.sub, sent.tls, sent.vnc_auth, sent.shared),
        (Some(19), Some(X509_VNC), true, Some(true), Some(1))
    );
    assert_eq!(sent.tail, 20 + rfb::PERSON_ENCODINGS.len());
    // A wrong password: auth_failed.
    let (result, _) = shake(both.clone(), &cert, None, Some(b"wrong-pw"), pin);
    assert_eq!(
        result.unwrap_err(),
        (FailCode::AuthFailed, "VNC authentication failed".into())
    );
    // Without a pin, the same server is VNC authentication's, as before VeNCrypt.
    let (result, sent) = shake(both, &cert, None, Some(PASSWORD), None);
    assert!(result.is_err(), "the fake serves only VeNCrypt");
    assert_eq!((sent.chosen, sent.sub), (Some(2), None));

    // X509None: a target without a password.
    let none = Script {
        subtypes: vec![X509_NONE],
        ..Script::default()
    };
    let (result, sent) = shake(none, &cert, None, None, pin);
    assert_eq!(result, Ok((connected("x509none"), 2)));
    assert_eq!((sent.sub, sent.tls), (Some(X509_NONE), true));

    // X509Plain: a user and a password, chosen over X509Vnc; a wrong one is Plain's refusal.
    let (result, sent) = shake(Script::default(), &cert, Some("ada"), Some(PASSWORD), pin);
    assert_eq!(result, Ok((connected("x509plain"), 2)));
    assert_eq!(sent.plain, Some((b"ada".to_vec(), PASSWORD.to_vec())));
    let (result, _) = shake(Script::default(), &cert, Some("bob"), Some(PASSWORD), pin);
    assert_eq!(
        result.unwrap_err(),
        (
            FailCode::AuthFailed,
            "VeNCrypt Plain authentication failed: the server refused the user or password".into()
        )
    );

    // A certificate that isn't the pin: certificate_mismatch, naming it, and nothing sent in TLS.
    let other = Cert::new();
    let (result, sent) = shake(Script::default(), &other, Some("ada"), Some(PASSWORD), pin);
    let (code, message) = result.unwrap_err();
    assert_eq!(code, FailCode::CertificateMismatch);
    assert!(
        message.contains(&salsa_ipc::hex(&other.pin()))
            && message.contains("isn't the target's pin"),
        "{message}"
    );
    // Named so that the edge can show it to the person who opened the session.
    let named = salsa_ipc::hex(&other.pin());
    assert_eq!(
        salsa_ipc::presented_certificate(&message),
        Some(named.as_str())
    );
    assert_eq!((sent.tls, sent.plain, sent.vnc_auth), (false, None, None));
    // No pin, and a server that offers only VeNCrypt: the certificate it presented, to pin.
    let (result, sent) = shake(Script::default(), &cert, None, Some(PASSWORD), None);
    let (code, message) = result.unwrap_err();
    assert_eq!(code, FailCode::CertificateMismatch);
    assert!(
        message.contains(&salsa_ipc::hex(&cert.pin()))
            && message.contains("no cert_sha256 or cert_ca"),
        "{message}"
    );
    let named = salsa_ipc::hex(&cert.pin());
    assert_eq!(
        salsa_ipc::presented_certificate(&message),
        Some(named.as_str())
    );
    assert_eq!((sent.tls, sent.vnc_auth), (false, None));
}

#[test]
fn rfb_vencrypt_x509_by_the_targets_ca() {
    let ca = TestCa::new("Salsa test VNC CA", None).unwrap();
    let trust = VncCert::Ca(ca.cert.pem());
    let x509_vnc = || Script {
        subtypes: vec![X509_VNC],
        ..Script::default()
    };
    let connected = Connected {
        width: 800,
        height: 600,
        security: "x509vnc",
        rfb: "3.8",
    };
    // A certificate the CA signed for the target's host: it opens, the password inside TLS. The
    // CA's PEM may come with text around it, as a file often has.
    let named = Cert::signed(&ca, &["vnc.test"], &[]);
    let (result, sent) = shake_at(
        x509_vnc(),
        &named,
        "vnc.test",
        None,
        Some(PASSWORD),
        Some(&trust),
    );
    assert_eq!(result, Ok((connected, 2)));
    assert_eq!(
        (sent.sub, sent.tls, sent.vnc_auth),
        (Some(X509_VNC), true, Some(true))
    );
    let commented = VncCert::Ca(format!("# the lab's CA\n{}", ca.cert.pem()));
    let (result, _) = shake_at(
        x509_vnc(),
        &named,
        "vnc.test",
        None,
        Some(PASSWORD),
        Some(&commented),
    );
    assert_eq!(result, Ok((connected, 2)));
    // An address is a name too: the certificate must carry it as an IP address.
    let at_ip = Cert::signed(&ca, &[], &["127.0.0.1".parse().unwrap()]);
    let (result, _) = shake_at(
        x509_vnc(),
        &at_ip,
        "127.0.0.1",
        None,
        Some(PASSWORD),
        Some(&trust),
    );
    assert_eq!(result, Ok((connected, 2)));

    // Refused as certificate_mismatch, saying why, before anything of the password leaves: the
    // CA's certificate for another name, for the host's address when the target names it, the
    // name's certificate from another CA, or from one with the CA's own name (an impostor), and
    // the self-signed certificate a pin would take.
    let other_ca = TestCa::new("Another CA", None).unwrap();
    let impostor = TestCa::new("Salsa test VNC CA", None).unwrap();
    let refusals = [
        (
            Cert::signed(&ca, &["other.test"], &[]),
            "vnc.test",
            "NotValidForName",
        ),
        (
            Cert::signed(&ca, &["vnc.test"], &[]),
            "127.0.0.1",
            "NotValidForName",
        ),
        (
            Cert::signed(&other_ca, &["vnc.test"], &[]),
            "vnc.test",
            "UnknownIssuer",
        ),
        (
            Cert::signed(&impostor, &["vnc.test"], &[]),
            "vnc.test",
            "BadSignature",
        ),
        (Cert::new(), "vnc.test", "UnknownIssuer"),
    ];
    for (cert, host, why) in refusals {
        let (result, sent) = shake_at(x509_vnc(), &cert, host, None, Some(PASSWORD), Some(&trust));
        let (code, message) = result.unwrap_err();
        assert_eq!(code, FailCode::CertificateMismatch, "{host}: {message}");
        assert!(
            message.contains("doesn't verify by the target's CA") && message.contains(why),
            "{host}: {message}"
        );
        // A CA's failure names no certificate to pin.
        assert_eq!(salsa_ipc::presented_certificate(&message), None);
        assert_eq!((sent.tls, sent.vnc_auth), (false, None));
    }

    // The web PKI's roots: the test CA isn't among them.
    let (result, sent) = shake_at(
        x509_vnc(),
        &named,
        "vnc.test",
        None,
        Some(PASSWORD),
        Some(&VncCert::WebPki),
    );
    let (code, message) = result.unwrap_err();
    assert_eq!(code, FailCode::CertificateMismatch);
    assert!(message.contains("UnknownIssuer"), "{message}");
    assert_eq!((sent.tls, sent.vnc_auth), (false, None));

    // A target with a CA takes VeNCrypt or nothing, as a pinned one does.
    let vnc_auth_only = Script {
        offers: vec![2],
        ..Script::default()
    };
    let (result, sent) = shake_at(
        vnc_auth_only,
        &named,
        "vnc.test",
        None,
        Some(PASSWORD),
        Some(&trust),
    );
    let (code, message) = result.unwrap_err();
    assert_eq!(code, FailCode::TargetUnsupported);
    assert!(message.contains("cert_ca"), "{message}");
    assert_eq!(sent.chosen, None);
}

#[test]
fn rfb_vencrypt_refusals() {
    let cert = Cert::new();
    let pin = Some(cert.pin());
    let refused = |script: Script, pin| {
        let (result, sent) = shake(script, &cert, None, Some(PASSWORD), pin);
        let (code, message) = result.unwrap_err();
        (code, message, sent)
    };
    // TigerVNC's default TLSVnc alone: anonymous TLS, which Salsa doesn't speak; never chosen.
    let anonymous = Script {
        subtypes: vec![TLS_VNC],
        ..Script::default()
    };
    for pin in [pin, None] {
        let (code, message, sent) = refused(anonymous.clone(), pin);
        assert_eq!(code, FailCode::TargetUnsupported);
        assert!(message.contains("anonymous"), "{message}");
        assert_eq!(sent.sub, None);
    }
    // A pinned target and a server without VeNCrypt: refused, not connected without TLS.
    let (code, message, sent) = refused(
        Script {
            offers: vec![1, 2],
            ..Script::default()
        },
        pin,
    );
    assert_eq!(code, FailCode::TargetUnsupported);
    assert!(message.contains("without TLS"), "{message}");
    assert_eq!(sent.chosen, None);
    // RFB 3.3 has no VeNCrypt: the same.
    let (code, message, _) = refused(
        Script {
            greeting: b"RFB 003.003\n",
            ..Script::default()
        },
        pin,
    );
    assert_eq!(code, FailCode::TargetUnsupported);
    assert!(message.contains("3.3"), "{message}");
    // VeNCrypt 0.1, and a sub-type the server then refuses.
    let (code, _, sent) = refused(
        Script {
            version: [0, 1],
            ..Script::default()
        },
        pin,
    );
    assert_eq!((code, sent.sub), (FailCode::TargetUnsupported, None));
    let (code, _, sent) = refused(
        Script {
            accept: 0,
            ..Script::default()
        },
        pin,
    );
    assert_eq!(
        (code, sent.sub, sent.tls),
        (FailCode::TargetUnsupported, Some(X509_VNC), false)
    );
}
