//! The CredSSP tests: the config without the password, Kerberos alone
//! with the target's KDC and SPN, Restricted Admin asked for and failing closed, the failures'
//! codes, the sign-in round, and the credentials' lifetime.

use ironrdp_connector::sspi::credssp::{
    CredSspServer, CredentialsProxy, ServerMode, ServerState, TsRequest,
};
use ironrdp_connector::sspi::{self, AuthIdentity, Username};
use ironrdp_connector::{ClientConnector, ClientConnectorState, Credentials, Sequence as _};
use ironrdp_core::{WriteBuf, decode, encode_vec};
use ironrdp_pdu::nego;
use ironrdp_pdu::x224::X224;
use salsa_ipc::{FailCode, KerberosLogin, RdpAuth, RdpLogon, RdpTarget};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

use crate::Failure;
use crate::rdp::credssp::{self, Account, Login, NoKdc, Password};
use crate::rdp::kdc::{DialKdc, Kdc, KdcClient};
use crate::rdp::{connect, signin};

const HOST: &str = "rdp.corp.example";

fn kerberos(kdc: &str, pin: Option<[u8; 32]>) -> RdpAuth {
    RdpAuth::Kerberos(KerberosLogin {
        realm: "CORP.EXAMPLE".into(),
        kdc: kdc.into(),
        kdc_cert_sha256: pin,
        spn_host: "host9.corp.example".into(),
    })
}

/// A target as the edge hands a Kerberos one: the user without its realm, the realm as domain.
fn krb_target() -> RdpTarget {
    RdpTarget {
        host: "10.0.0.9".into(),
        port: 3389,
        user: "alice".into(),
        domain: "CORP.EXAMPLE".into(),
        cert_sha256: [7; 32],
    }
}

fn ntlm_target() -> RdpTarget {
    RdpTarget {
        host: HOST.into(),
        port: 3389,
        user: "alice".into(),
        domain: "CORP".into(),
        cert_sha256: [7; 32],
    }
}

fn login(auth: RdpAuth, logon: RdpLogon, password: &str) -> Login {
    let target = ntlm_target();
    Login {
        auth,
        logon,
        account: Account {
            user: target.user,
            domain: target.domain,
            password: Password::new(password),
        },
    }
}

#[test]
fn rdp_config_carries_no_password() {
    for target in [krb_target(), ntlm_target()] {
        let config = connect::config(&target, 1280, 720, false, None, None);
        match &config.credentials {
            Credentials::UsernamePassword { username, password } => {
                assert_eq!(username, "alice");
                assert!(password.is_empty(), "IronRDP's config holds a password");
            }
            other => panic!("{other:?}"),
        }
        // The domain is the realm for Kerberos (the edge's RdpTarget.domain), NTLM's as today.
        assert_eq!(config.domain.as_deref(), Some(target.domain.as_str()));
        assert!(!config.autologon);
    }
}

#[test]
fn rdp_kerberos_negotiates_kerberos_alone_with_the_targets_kdc_and_spn() {
    let auth = kerberos("https://kdc.corp.example/KdcProxy", Some([3; 32]));
    match credssp::client_mode(&auth).unwrap() {
        sspi::credssp::ClientMode::Negotiate(config) => {
            assert_eq!(config.package_list.as_deref(), Some("kerberos,!ntlm"));
            assert_eq!(config.package_list.as_deref(), Some(credssp::KERBEROS_ONLY));
            let protocol = format!("{:?}", config.protocol_config);
            for part in ["\"https\"", "Domain(\"kdc.corp.example\")", "\"/KdcProxy\""] {
                assert!(protocol.contains(part), "the target's KDC: {protocol}");
            }
        }
        other => panic!("a Kerberos target's mode: {other:?}"),
    }
    assert_eq!(
        credssp::service_principal(&auth, &krb_target()),
        "TERMSRV/host9.corp.example"
    );
    assert_eq!(credssp::mechanism(&auth), "kerberos");
    // An NTLM target's: NTLM, and the host's SPN.
    assert!(matches!(
        credssp::client_mode(&RdpAuth::Ntlm).unwrap(),
        sspi::credssp::ClientMode::Ntlm(_)
    ));
    assert_eq!(
        credssp::service_principal(&RdpAuth::Ntlm, &ntlm_target()),
        format!("TERMSRV/{HOST}")
    );
    assert_eq!(credssp::mechanism(&RdpAuth::Ntlm), "ntlm");
    // The modes.
    assert_eq!(
        credssp::credssp_mode(RdpLogon::RestrictedAdmin),
        sspi::credssp::CredSspMode::CredentialLess
    );
    assert_eq!(
        credssp::credssp_mode(RdpLogon::Delegate),
        sspi::credssp::CredSspMode::WithCredentials
    );
}

/// sspi's own NTLM server, in-process, behind `stream`: the identity it decrypted from the
/// client's `TSCredentials`, and with `early` the Early User Authorization Result it sends.
struct Accepts(AuthIdentity);

impl CredentialsProxy for Accepts {
    type AuthenticationData = AuthIdentity;
    fn auth_data_by_user(&mut self, _: &Username) -> std::io::Result<AuthIdentity> {
        Ok(self.0.clone())
    }

    fn auth_data(&mut self) -> std::io::Result<Vec<AuthIdentity>> {
        Ok(vec![self.0.clone()])
    }
}

fn identity(user: &str, domain: &str, password: &str) -> AuthIdentity {
    AuthIdentity {
        username: Username::new(user, Some(domain)).unwrap(),
        password: sspi::Secret::new(password.to_owned()),
    }
}

const PUBLIC_KEY: [u8; 32] = [0x42; 32];

async fn read_ts_request(stream: &mut DuplexStream) -> Option<TsRequest> {
    let mut head = vec![0u8; 2];
    stream.read_exact(&mut head).await.ok()?;
    // BER: 0x30, then a short or long length.
    let extra = if head[1] & 0x80 != 0 {
        usize::from(head[1] & 0x7f)
    } else {
        0
    };
    let mut more = vec![0u8; extra];
    stream.read_exact(&mut more).await.ok()?;
    head.extend_from_slice(&more);
    let total = TsRequest::read_length(&head[..]).ok()?;
    let mut rest = vec![0u8; total - head.len()];
    stream.read_exact(&mut rest).await.ok()?;
    head.extend_from_slice(&rest);
    TsRequest::from_buffer(&head).ok()
}

fn ntlm_server(
    mut stream: DuplexStream,
    known: AuthIdentity,
    early: Option<sspi::credssp::EarlyUserAuthResult>,
) -> tokio::task::JoinHandle<Option<AuthIdentity>> {
    tokio::spawn(async move {
        let mut server = CredSspServer::new(
            PUBLIC_KEY.to_vec(),
            Accepts(known),
            ServerMode::Ntlm(sspi::ntlm::NtlmConfig::default()),
        )
        .unwrap();
        loop {
            let request = read_ts_request(&mut stream).await?;
            match server.process(request).resolve_to_result() {
                Ok(ServerState::ReplyNeeded(reply)) => {
                    let mut buf = vec![0u8; usize::from(reply.buffer_len().unwrap())];
                    reply.encode_ts_request(&mut buf[..]).unwrap();
                    stream.write_all(&buf).await.ok()?;
                }
                Ok(ServerState::Finished(identity)) => {
                    if let Some(result) = early {
                        let mut buf = Vec::new();
                        result.to_buffer(&mut buf).unwrap();
                        stream.write_all(&buf).await.ok()?;
                    }
                    return Some(identity);
                }
                Err(e) => {
                    if let Some(reply) = e.ts_request {
                        let mut buf = vec![0u8; usize::from(reply.buffer_len().unwrap())];
                        reply.encode_ts_request(&mut buf[..]).unwrap();
                        let _ = stream.write_all(&buf).await;
                    }
                    return None;
                }
            }
        }
    })
}

/// CredSSP with `login` against sspi's NTLM server that knows alice's `known` password.
async fn ntlm_credssp(
    login: Login,
    known: &str,
    early: Option<sspi::credssp::EarlyUserAuthResult>,
) -> (
    Result<credssp::CredsspReport, Failure>,
    Option<AuthIdentity>,
) {
    let (client, server) = tokio::io::duplex(1 << 16);
    let server = ntlm_server(server, identity("alice", "CORP", known), early);
    let mut framed = ironrdp_tokio::TokioFramed::new(client);
    let result = credssp::perform(
        &mut framed,
        PUBLIC_KEY.to_vec(),
        &ntlm_target(),
        login,
        None::<KdcClient<NoKdc>>,
        early.is_some(),
    )
    .await;
    drop(framed);
    (result, server.await.unwrap())
}

/// A connector before its X.224 request.
fn connector() -> ClientConnector {
    let config = connect::config(&ntlm_target(), 1280, 720, false, None, None);
    ClientConnector::new(config, "127.0.0.1:50000".parse().unwrap())
}

/// The connector's own X.224 request.
fn x224_request() -> Vec<u8> {
    let mut buf = WriteBuf::new();
    connector().step_no_input(&mut buf).unwrap();
    buf.filled().to_vec()
}

fn confirm(flags: nego::ResponseFlags) -> Vec<u8> {
    encode_vec(&X224(nego::ConnectionConfirm::Response {
        flags,
        protocol: nego::SecurityProtocol::HYBRID_EX,
    }))
    .unwrap()
}

#[tokio::test]
async fn rdp_restricted_admin_asks_in_the_x224_request_and_sends_no_password() {
    // The request's RDP_NEG_REQ flags: 0x01 with Restricted Admin, 0 without.
    let plain = x224_request();
    let decoded = decode::<X224<nego::ConnectionRequest>>(&plain).unwrap().0;
    assert_eq!(decoded.flags.bits(), 0);
    let asked = credssp::with_restricted_admin(&plain).unwrap();
    let decoded = decode::<X224<nego::ConnectionRequest>>(&asked).unwrap().0;
    assert_eq!(decoded.flags.bits(), 0x01);
    assert!(
        decoded
            .flags
            .contains(nego::RequestFlags::RESTRICTED_ADMIN_MODE_REQUIRED)
    );
    // The rest of the request is the connector's own.
    assert_eq!(asked.len(), plain.len());

    // Over the wire: the request carries the flag, and a confirm that offers the mode moves the
    // connector on to TLS.
    let mut connector = connector();
    let (client, mut server) = tokio::io::duplex(4096);
    let mut framed = ironrdp_tokio::TokioFramed::new(client);
    let host = tokio::spawn(async move {
        let mut request = vec![0u8; 64];
        let n = server.read(&mut request).await.unwrap();
        server
            .write_all(&confirm(
                nego::ResponseFlags::RESTRICTED_ADMIN_MODE_SUPPORTED
                    | nego::ResponseFlags::EXTENDED_CLIENT_DATA_SUPPORTED,
            ))
            .await
            .unwrap();
        request.truncate(n);
        request
    });
    credssp::restricted_admin_x224(&mut framed, &mut connector, HOST)
        .await
        .unwrap();
    let sent = host.await.unwrap();
    let decoded = decode::<X224<nego::ConnectionRequest>>(&sent).unwrap().0;
    assert_eq!(decoded.flags.bits(), 0x01);
    assert!(matches!(
        connector.state,
        ClientConnectorState::EnhancedSecurityUpgrade { .. }
    ));

    // Against sspi's CredSspServer: Restricted Admin's TSCredentials hold no password; a
    // delegating login's hold the vaulted one.
    let (result, got) = ntlm_credssp(
        login(RdpAuth::Ntlm, RdpLogon::RestrictedAdmin, "hunter2"),
        "hunter2",
        None,
    )
    .await;
    result.unwrap();
    let got = got.expect("the server finished");
    assert!(
        got.password.as_ref().is_empty(),
        "Restricted Admin sent a password"
    );
    let (result, got) = ntlm_credssp(
        login(RdpAuth::Ntlm, RdpLogon::Delegate, "hunter2"),
        "hunter2",
        None,
    )
    .await;
    let report = result.unwrap();
    assert_eq!(report.kdc_requests, 0);
    assert_eq!(
        got.expect("the server finished").password.as_ref(),
        "hunter2"
    );
}

#[tokio::test]
async fn rdp_restricted_admin_fails_closed_when_the_host_does_not_offer_it() {
    // A confirm without RESTRICTED_ADMIN_MODE_SUPPORTED, and a host that closes after the
    // request: target_unsupported, naming the fix, and no byte after the request.
    for offer in [
        Some(nego::ResponseFlags::EXTENDED_CLIENT_DATA_SUPPORTED),
        None,
    ] {
        let mut connector = connector();
        let (client, mut server) = tokio::io::duplex(4096);
        let mut framed = ironrdp_tokio::TokioFramed::new(client);
        let host = tokio::spawn(async move {
            let mut request = vec![0u8; 64];
            let n = server.read(&mut request).await.unwrap();
            assert!(n > 0);
            match offer {
                Some(flags) => {
                    server.write_all(&confirm(flags)).await.unwrap();
                    // Whatever comes after is what the client sent after the confirm.
                    let mut after = Vec::new();
                    server.read_to_end(&mut after).await.unwrap();
                    after
                }
                None => Vec::new(),
            }
        });
        let (code, message) = credssp::restricted_admin_x224(&mut framed, &mut connector, HOST)
            .await
            .unwrap_err();
        assert_eq!(code, FailCode::TargetUnsupported, "{offer:?}");
        assert_eq!(
            message,
            format!(
                "{HOST} doesn't allow Restricted Admin: allow it on the host \
                 (DisableRestrictedAdmin = 0), or let the target delegate (--logon delegate)"
            )
        );
        drop(framed);
        assert!(
            host.await.unwrap().is_empty(),
            "{offer:?}: the client sent bytes (TLS) after a refusal"
        );
        assert!(!matches!(
            connector.state,
            ClientConnectorState::EnhancedSecurityUpgrade { .. }
        ));
    }
}

/// A KDC dialer that fails each dial with `failure`.
struct Refuses(Failure);

impl DialKdc for Refuses {
    type Stream = DuplexStream;
    async fn dial_kdc(&mut self) -> Result<DuplexStream, Failure> {
        Err(self.0.clone())
    }
}

/// sspi's `process` as it is when Kerberos asks the KDC at `url`: one request, then sspi's
/// failure for whatever the network client answered.
fn asks_kdc(url: &str) -> credssp::Process<'static> {
    use ironrdp_connector::sspi::network_client::NetworkProtocol;
    let protocol = if url.starts_with("https") {
        NetworkProtocol::Https
    } else {
        NetworkProtocol::Tcp
    };
    let request = sspi::generator::NetworkRequest {
        protocol,
        url: url::Url::parse(url).unwrap(),
        data: b"\x00\x00\x00\x02as".to_vec(),
    };
    sspi::generator::Generator::new(
        move |mut yield_point: sspi::generator::YieldPoint<_, sspi::Result<Vec<u8>>>| async move {
            let reply: Vec<u8> = yield_point.suspend(request).await?;
            Err::<sspi::credssp::ClientState, _>(sspi::Error::new(
                sspi::ErrorKind::InvalidToken,
                format!("an answer of {} bytes", reply.len()),
            ))
        },
    )
}

/// A Kerberos `process` through `kdc`: its failure.
async fn kerberos_failure<D: DialKdc>(mut kdc: KdcClient<D>, url: &str) -> Failure {
    credssp::resolve(&mut asks_kdc(url), Some(&mut kdc))
        .await
        .unwrap_err()
}

#[tokio::test]
async fn rdp_login_failures_map_to_their_codes() {
    const TCP: &str = "tcp://kdc.corp.example:88";
    // The dialer's refusals keep their codes and messages: a policy refusal or no KDC is
    // target_denied; a KDC that doesn't resolve or connect, target_unreachable.
    for (code, message) in [
        (
            FailCode::TargetDenied,
            "the KDC 10.0.0.2:88: the destination policy denies 10.0.0.2 (private)",
        ),
        (FailCode::TargetDenied, "the target k names no KDC"),
        (
            FailCode::TargetUnreachable,
            "the KDC kdc.corp.example:88: Connection refused (os error 111)",
        ),
    ] {
        let kdc = KdcClient::new(
            Kdc::new(TCP, None).unwrap(),
            Refuses((code, message.into())),
        );
        assert_eq!(kerberos_failure(kdc, TCP).await, (code, message.into()));
    }
    // A KDC proxy whose certificate isn't its pin: certificate_mismatch, naming the proxy.
    const PROXY: &str = "https://kdc.corp.example/KdcProxy";
    let (real, serve) = crate::rdp::kdc::tests::proxy_server(200, Vec::new());
    let mut wrong = real;
    wrong[0] ^= 1;
    let (dialer, _, mut servers) = crate::rdp::kdc::tests::pipes();
    let kdc = KdcClient::new(Kdc::new(PROXY, Some(wrong)).unwrap(), dialer);
    let (failure, _) = tokio::join!(kerberos_failure(kdc, PROXY), async {
        serve(servers.recv().await.unwrap()).await
    });
    assert_eq!(failure.0, FailCode::CertificateMismatch);
    assert!(failure.1.contains("KDC proxy"), "{}", failure.1);
    // A proxy that answers another status: target_unreachable, naming it.
    let (pin, serve) = crate::rdp::kdc::tests::proxy_server(503, b"busy".to_vec());
    let (dialer, _, mut servers) = crate::rdp::kdc::tests::pipes();
    let kdc = KdcClient::new(Kdc::new(PROXY, Some(pin)).unwrap(), dialer);
    let (failure, _) = tokio::join!(kerberos_failure(kdc, PROXY), async {
        serve(servers.recv().await.unwrap()).await
    });
    assert_eq!(failure.0, FailCode::TargetUnreachable);
    assert!(
        failure.1.contains("503") && failure.1.contains(PROXY),
        "{}",
        failure.1
    );

    // A KRB-ERROR is auth_failed with sspi's text, which names the error.
    for kind in [
        sspi::ErrorKind::KdcInvalidRequest,
        sspi::ErrorKind::TimeSkew,
        sspi::ErrorKind::LogonDenied,
        sspi::ErrorKind::InvalidToken,
    ] {
        let e = sspi::Error::new(kind, "KDC_ERR_PREAUTH_FAILED");
        let (code, message) = credssp::sspi_failure(&e);
        assert_eq!(code, FailCode::AuthFailed, "{kind:?}");
        assert!(message.contains("KDC_ERR_PREAUTH_FAILED"), "{message}");
    }
    // The server refusing CredSSP (NTLM, a wrong password), or an early result that denies:
    // auth_failed.
    let (result, _) = ntlm_credssp(
        login(RdpAuth::Ntlm, RdpLogon::Delegate, "wrong"),
        "hunter2",
        None,
    )
    .await;
    assert_eq!(result.unwrap_err().0, FailCode::AuthFailed);
    let (result, _) = ntlm_credssp(
        login(RdpAuth::Ntlm, RdpLogon::Delegate, "hunter2"),
        "hunter2",
        Some(sspi::credssp::EarlyUserAuthResult::AccessDenied),
    )
    .await;
    let (code, message) = result.unwrap_err();
    assert_eq!(code, FailCode::AuthFailed);
    assert!(message.contains("access denied"), "{message}");
    let (result, _) = ntlm_credssp(
        login(RdpAuth::Ntlm, RdpLogon::Delegate, "hunter2"),
        "hunter2",
        Some(sspi::credssp::EarlyUserAuthResult::Success),
    )
    .await;
    result.unwrap();
    // A vaulted password that isn't UTF-8, and a sign-in answer that isn't a user of the realm:
    // auth_failed.
    assert!(Password::from_secret(salsa_ipc::Secret::new(vec![0xff, 0xfe])).is_none());
    let (code, message) = signin::account(
        &kerberos(TCP, None),
        signin::answers(&["alice@OTHER.EXAMPLE", "pw"]),
    )
    .unwrap_err();
    assert_eq!(code, FailCode::AuthFailed);
    assert_eq!(message, "the user must be USER or USER@CORP.EXAMPLE");
}

#[tokio::test(start_paused = true)]
async fn rdp_sign_in_prompt_asks_for_user_and_password_and_checks_the_realm() {
    // The round's text: Kerberos names the service host and the realm; NTLM the host.
    let auth = kerberos("tcp://kdc.corp.example", None);
    let p = signin::prompt(&krb_target(), &auth);
    assert_eq!((p.round, p.name.as_str()), (1, ""));
    assert_eq!(
        p.instruction,
        "Your account for host9.corp.example (CORP.EXAMPLE)"
    );
    let prompts: Vec<_> = p
        .prompts
        .iter()
        .map(|l| (l.text.as_str(), l.echo))
        .collect();
    assert_eq!(prompts, [("User", true), ("Password", false)]);
    let p = signin::prompt(&ntlm_target(), &RdpAuth::Ntlm);
    assert_eq!(p.instruction, format!("Your account for {HOST}"));

    // Kerberos's users: USER or USER@REALM, the realm in any case; the account is in the realm.
    for (typed, user) in [
        ("alice", "alice"),
        ("alice@CORP.EXAMPLE", "alice"),
        ("alice@corp.example", "alice"),
    ] {
        let a = signin::account(&auth, signin::answers(&[typed, "pw"])).unwrap();
        assert_eq!((a.user.as_str(), a.domain.as_str()), (user, "CORP.EXAMPLE"));
    }
    for typed in [
        "alice@OTHER.TEST",
        "CORP\\alice",
        "",
        "@CORP.EXAMPLE",
        "al\nice",
        &"u".repeat(257),
    ] {
        let (code, _) = signin::account(&auth, signin::answers(&[typed, "pw"])).unwrap_err();
        assert_eq!(code, FailCode::AuthFailed, "{typed:?}");
    }
    // NTLM's: the user's forms, split at a backslash.
    for (typed, user, domain) in [
        ("alice", "alice", ""),
        ("CORP\\alice", "alice", "CORP"),
        ("alice@corp.example", "alice@corp.example", ""),
    ] {
        let a = signin::account(&RdpAuth::Ntlm, signin::answers(&[typed, "pw"])).unwrap();
        assert_eq!((a.user.as_str(), a.domain.as_str()), (user, domain));
    }
    for typed in ["", "a\\b\\c", "\\alice", "CORP\\"] {
        assert!(signin::account(&RdpAuth::Ntlm, signin::answers(&[typed, "pw"])).is_err());
    }
    // Not two answers.
    assert!(signin::account(&auth, signin::answers(&["alice"])).is_err());

    // The round over the session's channels: the prompt goes out, the answer comes back, and the
    // session's target takes the account's user and domain.
    let (out, sent) = std::sync::mpsc::channel();
    let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut target = RdpTarget {
        user: String::new(),
        domain: String::new(),
        ..krb_target()
    };
    events
        .send(crate::rdp::Event::AuthAnswer {
            round: 1,
            answers: signin::answers(&["alice@corp.example", "pw"]),
        })
        .unwrap();
    let account = signin::ask(&out, &mut rx, &mut target, &auth, 60)
        .await
        .unwrap();
    assert_eq!(
        (target.user.as_str(), target.domain.as_str()),
        ("alice", "CORP.EXAMPLE")
    );
    assert_eq!(account.user, "alice");
    assert!(matches!(
        sent.try_recv().unwrap(),
        salsa_ipc::FromAdapter::AuthPrompt(p) if p.round == 1
    ));
    // No answer within the timeout: auth_timeout, naming the host, the port and the time.
    let started = tokio::time::Instant::now();
    let (_keep, mut rx) = tokio::sync::mpsc::unbounded_channel::<crate::rdp::Event>();
    match signin::ask(&out, &mut rx, &mut target, &auth, 5).await {
        Err(signin::NoAccount::Failed((code, message))) => {
            assert_eq!(code, FailCode::AuthTimeout);
            assert_eq!(
                message,
                "10.0.0.9:3389: no answer to the sign-in prompt within 5 s"
            );
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
}

#[tokio::test]
async fn rdp_credentials_are_zeroized_after_credssp_and_never_printed() {
    // No type holding a secret prints it.
    let secret = "hunter2-very-secret";
    let shown = [
        format!("{:?}", Password::new(secret)),
        format!("{:?}", login(RdpAuth::Ntlm, RdpLogon::Delegate, secret)),
        format!(
            "{:?}",
            salsa_ipc::RdpCredentials::Vault(salsa_ipc::NamedSecret {
                name: "pw".into(),
                value: salsa_ipc::Secret::new(secret.as_bytes().to_vec()),
            })
        ),
        format!("{:?}", signin::answers(&["alice", secret])),
    ];
    for s in &shown {
        assert!(!s.contains(secret), "{s}");
    }

    // Every type holding one zeroizes it when dropped.
    const fn zeroized<T: zeroize::ZeroizeOnDrop>() {}
    const _: () = {
        zeroized::<Password>();
        zeroized::<Account>();
        zeroized::<Login>();
        zeroized::<salsa_ipc::Secret>();
        zeroized::<salsa_ipc::NamedSecret>();
        zeroized::<salsa_ipc::RdpCredentials>();
        zeroized::<salsa_ipc::Answers>();
        zeroized::<sspi::Secret<String>>();
    };

    // The adapter's copy is gone once CredSSP returns, on success and on failure.
    assert_eq!(credssp::live::count(), 0);
    let l = login(RdpAuth::Ntlm, RdpLogon::Delegate, "hunter2");
    assert_eq!(credssp::live::count(), 1);
    let (result, _) = ntlm_credssp(l, "hunter2", None).await;
    result.unwrap();
    assert_eq!(credssp::live::count(), 0, "after a login");
    let l = login(RdpAuth::Ntlm, RdpLogon::Delegate, "wrong");
    assert_eq!(credssp::live::count(), 1);
    let (result, _) = ntlm_credssp(l, "hunter2", None).await;
    assert!(result.is_err());
    assert_eq!(credssp::live::count(), 0, "after a refusal");
    // And a Kerberos login that fails.
    let l = login(
        kerberos("tcp://kdc.corp.example", None),
        RdpLogon::Delegate,
        "pw",
    );
    assert_eq!(credssp::live::count(), 1);
    // Its host takes sspi's opening token, then closes.
    let (client, mut server) = tokio::io::duplex(1 << 16);
    let host = tokio::spawn(async move { read_ts_request(&mut server).await.is_some() });
    let mut framed = ironrdp_tokio::TokioFramed::new(client);
    let kdc = KdcClient::new(
        Kdc::new("tcp://kdc.corp.example", None).unwrap(),
        Refuses((FailCode::TargetUnreachable, "down".into())),
    );
    let result = credssp::perform(
        &mut framed,
        PUBLIC_KEY.to_vec(),
        &krb_target(),
        l,
        Some(kdc),
        false,
    )
    .await;
    assert!(result.is_err());
    assert!(host.await.unwrap(), "Kerberos sent its opening token");
    assert_eq!(credssp::live::count(), 0, "after a failed Kerberos login");
}
