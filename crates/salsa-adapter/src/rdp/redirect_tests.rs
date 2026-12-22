//! Which redirects are followed, what the session host's connection says,
//! and the session's code.

use ironrdp_pdu::gcc::RedirectionFlags;
use ironrdp_pdu::rdp::server_redirection::{ServerRedirectionFlags, ServerRedirectionPdu};
use salsa_ipc::{FailCode, KerberosLogin, RdpAuth, RdpLogon, RdpSessionHost, RdpTarget};

use super::{Hop, Redirection, follow};
use crate::rdp::connect::session_code;
use crate::rdp::credssp::{Account, Login, Password};

fn hosts() -> Vec<RdpSessionHost> {
    ["rdsh1.corp.example", "rdsh2.corp.example"]
        .iter()
        .enumerate()
        .map(|(i, h)| RdpSessionHost {
            host: (*h).into(),
            port: 3389 + i as u16,
            cert_sha256: [i as u8 + 1; 32],
        })
        .collect()
}

fn pdu(fqdn: Option<&str>) -> ServerRedirectionPdu {
    ServerRedirectionPdu {
        session_id: 7,
        target_fqdn: fqdn.map(str::to_owned),
        target_net_address: Some("10.0.0.12".into()),
        load_balance_info: Some(b"Cookie: msts=3640205228.15629.0000\r\n".to_vec()),
        ..ServerRedirectionPdu::default()
    }
}

/// A redirect is followed to the listed host its FQDN names, without case and a final `.`, with
/// the broker's routing token (its CRLF off), the session's id, and a password cookie only when
/// it isn't encrypted for RDSTLS.
#[test]
fn a_redirect_is_followed_to_a_listed_host_by_its_fqdn() {
    let hop = follow(&pdu(Some("RDSH2.corp.example.")), &hosts()).unwrap();
    assert_eq!(
        hop,
        Hop {
            host: hosts()[1].clone(),
            session_id: 7,
            routing_token: Some("Cookie: msts=3640205228.15629.0000".into()),
            password_cookie: None,
        }
    );
    let broker = RdpTarget {
        host: "broker.corp.example".into(),
        port: 443,
        user: "alice".into(),
        domain: "CORP".into(),
        cert_sha256: [9; 32],
    };
    let host = hop.target(&broker);
    assert_eq!(
        (host.host.as_str(), host.port, host.cert_sha256),
        ("rdsh2.corp.example", 3390, [2; 32])
    );
    assert_eq!(
        (host.user.as_str(), host.domain.as_str()),
        ("alice", "CORP")
    );

    let mut cookie = pdu(Some("rdsh1.corp.example"));
    cookie.password = Some(b"cookie".to_vec());
    cookie.load_balance_info = None;
    let hop = follow(&cookie, &hosts()).unwrap();
    assert_eq!(hop.password_cookie.as_deref(), Some(&b"cookie"[..]));
    assert_eq!(hop.routing_token, None);
    cookie.flags = ServerRedirectionFlags::PASSWORD_IS_PK_ENCRYPTED;
    assert_eq!(follow(&cookie, &hosts()).unwrap().password_cookie, None);
}

/// Fails closed: no session hosts (`target_unsupported`, naming the flag), an address without
/// an FQDN (`target_unsupported`), a host not listed (`target_denied`), and load-balancing
/// information that isn't a routing token (`target_protocol`).
#[test]
fn a_redirect_that_isn_t_to_a_listed_fqdn_fails_closed() {
    let refused =
        |pdu: &ServerRedirectionPdu, hosts: &[RdpSessionHost]| follow(pdu, hosts).unwrap_err();
    let (code, message) = refused(&pdu(Some("rdsh1.corp.example")), &[]);
    assert_eq!(code, FailCode::TargetUnsupported);
    assert!(
        message.contains("RDS broker") && message.contains("--session-host"),
        "{message}"
    );
    for fqdn in [None, Some(""), Some("\0")] {
        let (code, message) = refused(&pdu(fqdn), &hosts());
        assert_eq!(code, FailCode::TargetUnsupported, "{fqdn:?}");
        assert!(message.contains("10.0.0.12 without its FQDN"), "{message}");
    }
    let (code, message) = refused(&pdu(Some("rdsh9.corp.example")), &hosts());
    assert_eq!(code, FailCode::TargetDenied);
    assert!(
        message.contains("rdsh9.corp.example, which isn't one"),
        "{message}"
    );
    // A host whose name only starts like a listed one isn't it.
    let (code, _) = refused(&pdu(Some("rdsh1.corp.example.evil")), &hosts());
    assert_eq!(code, FailCode::TargetDenied);
    let mut binary = pdu(Some("rdsh1.corp.example"));
    binary.load_balance_info = Some(vec![0, 1, 2]);
    assert_eq!(refused(&binary, &hosts()).0, FailCode::TargetProtocol);
}

/// Each refusal that a person can act on starts with its word, which the page says in place of
/// the code's own words: none listed, an address alone, a host not listed, the host's pin, a
/// second redirect.
#[test]
fn a_refused_redirect_names_its_cause_for_the_page() {
    let why = |(code, message): (FailCode, String)| salsa_ipc::failure_why(code, &message);
    let refused =
        |pdu: &ServerRedirectionPdu, hosts: &[RdpSessionHost]| follow(pdu, hosts).unwrap_err();
    assert_eq!(
        why(refused(&pdu(Some("rdsh1.corp.example")), &[])),
        Some(salsa_ipc::REDIRECT_NO_SESSION_HOSTS)
    );
    assert_eq!(
        why(refused(&pdu(None), &hosts())),
        Some(salsa_ipc::REDIRECT_UNNAMED)
    );
    assert_eq!(
        why(refused(&pdu(Some("rdsh9.corp.example")), &hosts())),
        Some(salsa_ipc::REDIRECT_UNLISTED)
    );
    let hop = follow(&pdu(Some("rdsh1.corp.example")), &hosts()).unwrap();
    let pin = super::host_mismatch(&hop, &[7; 32]);
    assert_eq!(why(pin.clone()), Some(salsa_ipc::REDIRECT_PIN));
    // The page never offers the session host's certificate as the target's (the broker's) pin.
    assert_eq!(salsa_ipc::presented_certificate(&pin.1), None);
    assert_eq!(why(super::again(&hop)), Some(salsa_ipc::REDIRECT_AGAIN));
}

/// The Client Cluster Data: none for a target without session hosts, as before brokers;
/// `REDIRECTION_SUPPORTED` for a broker's first connection; and the session's id, marked valid,
/// for the session host's.
#[test]
fn the_cluster_data_says_what_the_connection_is() {
    assert_eq!(Redirection::first(&[]).cluster(), None);
    let first = Redirection::first(&hosts()).cluster().unwrap();
    assert_eq!(first.flags, RedirectionFlags::REDIRECTION_SUPPORTED);
    assert_eq!(first.redirection_version, super::VERSION);
    let hop = follow(&pdu(Some("rdsh1.corp.example")), &hosts()).unwrap();
    let followed = Redirection::Followed(hop).cluster().unwrap();
    assert_eq!(
        followed.flags,
        RedirectionFlags::REDIRECTION_SUPPORTED | RedirectionFlags::REDIRECTED_SESSION_FIELD_VALID
    );
    assert_eq!(followed.redirected_session_id, 7);
}

/// The login kept for the session host is the same account with a password of its own, and a
/// Kerberos login's service principal becomes the host's.
#[test]
fn the_spare_login_is_the_host_s() {
    let kerberos = Login {
        auth: RdpAuth::Kerberos(KerberosLogin {
            realm: "CORP.EXAMPLE".into(),
            kdc: "tcp://kdc.corp.example".into(),
            kdc_cert_sha256: None,
            spn_host: "broker.corp.example".into(),
        }),
        logon: RdpLogon::Delegate,
        account: Account {
            user: "alice".into(),
            domain: "CORP.EXAMPLE".into(),
            password: Password::new("pw"),
        },
    };
    let live = crate::rdp::credssp::live::count();
    let spare = kerberos.spare();
    assert_eq!(crate::rdp::credssp::live::count(), live + 1);
    drop(kerberos);
    let login = spare.for_host("rdsh1.corp.example");
    match &login.auth {
        RdpAuth::Kerberos(k) => assert_eq!(k.spn_host, "rdsh1.corp.example"),
        other => panic!("{other:?}"),
    }
    assert_eq!(login.account.user, "alice");
    drop(login);
    assert_eq!(crate::rdp::credssp::live::count(), live - 1);
}

/// The session's code is the first 15 characters of its id; anything else is `salsa`.
#[test]
fn the_client_name_is_the_session_s_code() {
    let id = "s-0123456789abcdef01234567";
    assert_eq!(session_code(id), "s-0123456789abc");
    assert_eq!(
        session_code(id).len(),
        super::super::connect::MAX_CLIENT_NAME
    );
    assert!(id.starts_with(&session_code(id)));
    for other in ["", "probe", "s-short", "s-0123456789abcdefg"] {
        assert_eq!(session_code(other), "salsa", "{other}");
    }
}
