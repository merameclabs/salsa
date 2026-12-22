//! `salsa-dev testenv rdp-broker`: a stand-in for an RDS farm's connection
//! broker on 127.0.0.1, for a machine where no RD Connection Broker runs. IronRDP's acceptor
//! takes a client as a broker does: X.224 asking for NLA, TLS with a fresh self-signed
//! certificate (its pin printed), CredSSP with NTLM against the one account it is given, the
//! connection sequence up to licensing (a valid client); then, in place of the Demand Active, an
//! Enhanced Security Server Redirection PDU, and it closes the connection.
//!
//! - **The redirect** names `--to-fqdn` as `TargetFQDN` (and `--to-address` as the address, or
//!   127.0.0.1), with `--session-id` and the load-balancing information
//!   `Cookie: msts=<--routing-token>` + CRLF, as Windows' broker sends it. A client follows it to
//!   a session host of its own choosing: `testenv rdp`'s shadow server, which ignores the token.
//! - **Its log** has one JSON line a connection: whether it redirected the client, or the error
//!   that ended it (a wrong password ends CredSSP), and what the client's basic settings said:
//!   its core data's `client_name`, whether its cluster data says it follows redirects
//!   (`redirection_supported`), and the session a followed redirect names
//!   (`redirected_session_id`, else null). So a second redirect, a client that follows the
//!   broker back to it, shows as a line naming the session the first gave.
//! - The password reaches sspi alone, and no log line.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use ironrdp_acceptor::{Acceptor, BeginResult, DesktopSize};
use ironrdp_connector::Sequence as _;
use ironrdp_core::WriteBuf;
use ironrdp_pdu::gcc::RedirectionFlags;
use ironrdp_pdu::nego::SecurityProtocol;
use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
use ironrdp_pdu::rdp::server_redirection::{ServerRedirectionFlags, ServerRedirectionPdu};
use ironrdp_tokio::{FramedWrite as _, TokioFramed};
use serde_json::json;
use tokio::io::AsyncWriteExt as _;

/// IronRDP's acceptor's MCS channels: the server's (each Send Data Indication's initiator) and
/// the I/O channel's (`ironrdp-acceptor`'s `USER_CHANNEL_ID` and `IO_CHANNEL_ID`).
const SERVER_CHANNEL_ID: u16 = 1002;
const IO_CHANNEL_ID: u16 = 1003;
/// One client's time, from its connection to the redirect.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(15);

/// Where the broker sends its clients, and the account it takes.
#[derive(Debug, Clone)]
pub struct BrokerOptions {
    pub user: String,
    pub password: String,
    /// The redirect's `TargetFQDN`; `None` sends an address alone, which Salsa refuses.
    pub to_fqdn: Option<String>,
    /// The redirect's `TargetNetAddress`.
    pub to_address: String,
    pub session_id: u32,
    /// The value after `Cookie: msts=` in the load-balancing information.
    pub routing_token: String,
}

/// A running broker: its port, its certificate's SHA-256 (lowercase hex), and its log.
pub struct Broker {
    pub port: u16,
    pub cert_sha256: String,
    pub log_file: PathBuf,
}

impl Broker {
    /// Listens on 127.0.0.1 and a free port, logging to `log_file`, until the process exits.
    pub fn start(options: BrokerOptions, log_file: PathBuf) -> Result<Self> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let mut params = rcgen::CertificateParams::new(vec!["localhost".to_owned()])?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "salsa-dev testenv rdp-broker");
        let cert = params.self_signed(&key)?;
        let cert_sha256 =
            salsa_rec::anchor::hex(&<sha2::Sha256 as sha2::Digest>::digest(cert.der()));
        // CredSSP binds to the certificate's public key: the SubjectPublicKey's bits.
        let public_key = key.public_key_raw().to_vec();
        let der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
        let pkcs8 = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![der], pkcs8)?;
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let mut log = std::fs::File::create(&log_file)
            .with_context(|| format!("creating {}", log_file.display()))?;
        // IronRDP's acceptor's futures aren't Send: a thread of its own, on a runtime of its own.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("rdp-broker".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    loop {
                        let Ok((tcp, peer)) = listener.accept().await else {
                            continue;
                        };
                        // One client at a time: each is a second's work, or its timeout's.
                        let mut client = serde_json::Map::new();
                        let served = tokio::time::timeout(
                            CLIENT_TIMEOUT,
                            serve(tcp, &tls, public_key.clone(), &options, &mut client),
                        )
                        .await;
                        let mut line = match served {
                            Ok(Ok(())) => json!({"peer": peer.to_string(), "redirected": true}),
                            Ok(Err(e)) => json!({"peer": peer.to_string(), "redirected": false,
                                         "error": format!("{e:#}")}),
                            Err(_) => json!({"peer": peer.to_string(), "redirected": false,
                                     "error": "timed out"}),
                        };
                        if let Some(line) = line.as_object_mut() {
                            line.extend(client);
                        }
                        let _ = std::io::Write::write_all(&mut log, format!("{line}\n").as_bytes());
                    }
                })
            })?;
        Ok(Self {
            port,
            cert_sha256,
            log_file,
        })
    }

    /// The `--json` line.
    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.port,
            "cert_sha256": self.cert_sha256,
            "log_file": self.log_file,
            "pid": std::process::id(),
        })
    }
}

/// What the log names of a client's Connect Initial `pdu` (an X.224 Data PDU): its core data's
/// `clientName`, and its cluster data's redirection.
fn basic_settings(pdu: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>> {
    let x224 =
        ironrdp_core::decode::<ironrdp_pdu::x224::X224<ironrdp_pdu::x224::X224Data<'_>>>(pdu)
            .map_err(|e| anyhow::anyhow!("the basic settings' X.224: {e}"))?;
    let initial = ironrdp_core::decode::<ironrdp_pdu::mcs::ConnectInitial>(x224.0.data.as_ref())
        .map_err(|e| anyhow::anyhow!("the Connect Initial: {e}"))?;
    let gcc = initial.conference_create_request.gcc_blocks();
    let cluster = gcc.cluster.as_ref();
    let flags = cluster.map_or(RedirectionFlags::empty(), |c| c.flags);
    let mut line = serde_json::Map::new();
    line.insert(
        "client_name".into(),
        gcc.core.client_name.trim_end_matches('\0').into(),
    );
    line.insert(
        "redirection_supported".into(),
        flags
            .contains(RedirectionFlags::REDIRECTION_SUPPORTED)
            .into(),
    );
    line.insert(
        "redirected_session_id".into(),
        cluster
            .filter(|_| flags.contains(RedirectionFlags::REDIRECTED_SESSION_FIELD_VALID))
            .map(|c| c.redirected_session_id)
            .into(),
    );
    Ok(line)
}

/// The NTLM exchange makes no network request.
struct NoNetwork;

impl ironrdp_tokio::NetworkClient for NoNetwork {
    async fn send(
        &mut self,
        _request: &ironrdp_connector::sspi::generator::NetworkRequest,
    ) -> ironrdp_connector::ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!(
            "the broker makes no network request"
        ))
    }
}

/// One client: NLA, the sequence to licensing, then the redirect. What its basic settings said
/// goes in `client`, for its log line.
async fn serve(
    tcp: tokio::net::TcpStream,
    tls: &tokio_rustls::TlsAcceptor,
    public_key: Vec<u8>,
    options: &BrokerOptions,
    client: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<()> {
    let mut acceptor = Acceptor::new(
        SecurityProtocol::HYBRID | SecurityProtocol::HYBRID_EX,
        DesktopSize {
            width: 1024,
            height: 768,
        },
        Vec::new(),
        Some(ironrdp_pdu::rdp::client_info::Credentials {
            username: options.user.clone(),
            password: options.password.clone(),
            domain: None,
        }),
    );
    let framed = TokioFramed::new(tcp);
    let BeginResult::ShouldUpgrade(tcp) = ironrdp_acceptor::accept_begin(framed, &mut acceptor)
        .await
        .context("X.224")?
    else {
        anyhow::bail!("the client asked for no TLS");
    };
    let tls = tls.accept(tcp).await.context("TLS")?;
    acceptor.mark_security_upgrade_as_done();
    let mut framed = TokioFramed::new(tls);
    ironrdp_acceptor::accept_credssp(
        &mut framed,
        &mut acceptor,
        &mut NoNetwork,
        ironrdp_connector::ServerName::new("salsa-client"),
        public_key,
        None,
    )
    .await
    .context("CredSSP")?;
    let mut buf = WriteBuf::new();
    // Up to licensing's answer: the next state sends the Demand Active, which a broker doesn't.
    while !matches!(
        acceptor.state().name(),
        "MultitransportBootstrapping" | "CapabilitiesSendServer"
    ) {
        if acceptor.state().name() == "BasicSettingsWaitInitial" {
            // `single_sequence_step`, with the client's Connect Initial read on the way.
            let hint = acceptor
                .next_pdu_hint()
                .context("no PDU hint at the basic settings")?;
            let pdu = framed
                .read_by_hint(hint)
                .await
                .context("reading the basic settings")?;
            *client = basic_settings(&pdu)?;
            buf.clear();
            let written = acceptor
                .step(&pdu, framed.last_read_at(), &mut buf)
                .context("the basic settings")?;
            if written.size().is_some() {
                framed
                    .write_all(buf.filled())
                    .await
                    .context("answering the basic settings")?;
            }
            continue;
        }
        ironrdp_tokio::single_sequence_step(&mut framed, &mut acceptor, &mut buf)
            .await
            .with_context(|| format!("the connection sequence at {}", acceptor.state().name()))?;
    }
    let redirect = ShareControlHeader {
        share_control_pdu: ShareControlPdu::ServerRedirect(ServerRedirectionPdu {
            session_id: options.session_id,
            flags: ServerRedirectionFlags::empty(),
            target_net_address: Some(options.to_address.clone()),
            load_balance_info: Some(
                format!("Cookie: msts={}\r\n", options.routing_token).into_bytes(),
            ),
            target_fqdn: options.to_fqdn.clone(),
            ..ServerRedirectionPdu::default()
        }),
        pdu_source: SERVER_CHANNEL_ID,
        share_id: 0,
    };
    let user_data = ironrdp_core::encode_vec(&redirect).context("the redirect")?;
    let indication = ironrdp_pdu::mcs::SendDataIndication {
        initiator_id: SERVER_CHANNEL_ID,
        channel_id: IO_CHANNEL_ID,
        user_data: std::borrow::Cow::Owned(user_data),
    };
    let pdu = ironrdp_core::encode_vec(&ironrdp_pdu::x224::X224(indication))
        .context("the redirect's indication")?;
    framed
        .write_all(&pdu)
        .await
        .context("writing the redirect")?;
    // A client that follows reads the redirect and closes: wait for that, briefly.
    let (mut tls, _) = framed.into_inner();
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let mut sink = [0u8; 4096];
        loop {
            match tokio::io::AsyncReadExt::read(&mut tls, &mut sink).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await;
    let _ = tls.shutdown().await;
    Ok(())
}
