//! The RDP connection: X.224 asking for NLA only (and Restricted Admin when
//! the target's logon is), TLS whose certificate must match the target's pin before any
//! CredSSP byte is sent, CredSSP ([`super::credssp`]: Kerberos, or NTLM by the target's opt-in),
//! then IronRDP's connection sequence up to the active stage.
//!
//! - **The pin is the trust,** as an SSH host key's is: the SHA-256 of the end-entity
//!   certificate's DER. Chains, names and dates aren't checked; handshake signatures are, with the
//!   ring provider's algorithms. Nothing is trusted on first use: a mismatch fails the open with
//!   `certificate_mismatch`, and logs the SHA-256 the server presented for the admin to check.
//! - **The password** never enters IronRDP's `Config`: CredSSP alone carries it,
//!   and it is zeroized when CredSSP ends. It is never logged.
//! - **A host without NLA** (xrdp hosts: a target's `auth = "tls"`, never a fallback): the X.224
//!   request asks for TLS alone, the pin is checked as above, and only then does the account
//!   enter `Config`, for the Client Info PDU with `INFO_AUTOLOGON`, which the host's own logon
//!   takes. The password is zeroized in `Config` as soon as that PDU went.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use ironrdp_connector::{
    BitmapConfig, ClientConnector, ClientConnectorState, Config, ConnectionOutcome,
    ConnectionResult, ConnectorError, ConnectorErrorKind, Credentials, DesktopSize,
    MultitransportResult, Sequence as _,
};
use ironrdp_core::{MonotonicInstant, WriteBuf};
use ironrdp_pdu::Action;
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp_pdu::nego::NegoRequestData;
use ironrdp_pdu::rdp::capability_sets::{
    BitmapCodecs, CaptureFlags, Codec, CodecProperty, EntropyBits, MajorPlatformType, NsCodec,
    RailSupportLevel, RemoteFxContainer, RfxCaps, RfxCapset, RfxClientCapsContainer, RfxICap,
    RfxICapFlags,
};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_pdu::rdp::multitransport::MultitransportResponsePdu;
use ironrdp_pdu::rdp::session_info::ServerAutoReconnect;
use ironrdp_pdu::x224::X224;
use ironrdp_tokio::bytes::BytesMut;
use ironrdp_tokio::{
    FramedWrite as _, TokioFramed, complete_multitransport, connect_begin, mark_as_upgraded,
    skip_connect_begin,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName as TlsName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use salsa_ipc::layout::KeyboardLayout;
use salsa_ipc::{FailCode, RdpAuth, RdpLogon, RdpTarget};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::recorder::lock;
use crate::{Failure, fail};

/// The client's name where it names no session: the X.224 cookie, CredSSP's computer name, and
/// the core data of a connection that isn't a session's (a probe's, a fetch's).
pub const CLIENT_NAME: &str = "salsa";
/// The most characters of the core data's `clientName` (MS-RDPBCGR 2.2.1.3.2: 15 and a null).
pub const MAX_CLIENT_NAME: usize = 15;
// A session's code, which the edge finds the session by, is as long as the name may be.
const _: () = assert!(MAX_CLIENT_NAME == salsa_ipc::SESSION_CODE_CHARS);

/// A session's code (`design/security.md` §12), the core data's
/// `clientName` and device redirection's computer name, which the target logs (its
/// TerminalServices events, the session's `CLIENTNAME`): the first 15 characters of the
/// session's id, `s-` and 13 of its hex digits, which find the session in Salsa. An id that
/// isn't a session's gives [`CLIENT_NAME`].
pub fn session_code(id: &str) -> String {
    let session = id.len() > MAX_CLIENT_NAME
        && id.starts_with("s-")
        && id[2..].bytes().all(|b| b.is_ascii_hexdigit());
    if session {
        id[..MAX_CLIENT_NAME].to_owned()
    } else {
        CLIENT_NAME.to_owned()
    }
}

/// The TLS stream to the server.
pub type Tls<S> = tokio_rustls::client::TlsStream<S>;

/// An agent's performance flags: no wallpaper, full-window drag, menu
/// animations, cursor shadow or cursor blink, and no font smoothing (0x67).
pub const AGENT_PERFORMANCE: PerformanceFlags = PerformanceFlags::DISABLE_WALLPAPER
    .union(PerformanceFlags::DISABLE_FULLWINDOWDRAG)
    .union(PerformanceFlags::DISABLE_MENUANIMATIONS)
    .union(PerformanceFlags::DISABLE_CURSOR_SHADOW)
    .union(PerformanceFlags::DISABLE_CURSORSETTINGS);

/// The core data's `connectionType`: `AUTODETECT` for a person's session, `LAN` for an
/// agent's, whose performance flags Windows would otherwise ignore.
pub fn connection_type(agent: bool) -> ConnectionType {
    if agent {
        ConnectionType::Lan
    } else {
        ConnectionType::Autodetect
    }
}

/// The core data's `desktopScaleFactor` and `deviceScaleFactor` for `Open.scale`:
/// the scale and its device scale (under 140 → 100, under 180 → 140, else 180), or
/// 0 and none.
pub fn scale_factors(scale: Option<u16>) -> (u32, Option<u32>) {
    use ironrdp_displaycontrol::pdu::DeviceScaleFactor;
    match scale {
        Some(scale) => {
            let scale = u32::from(scale);
            (
                scale,
                Some(DeviceScaleFactor::from_desktop_scale_factor(scale).value()),
            )
        }
        None => (0, None),
    }
}

/// The client's connection settings: NLA only, a cookie that names no account, the
/// desktop size asked for at 32 bits per pixel with the graphics pipeline, the session's keyboard
/// layout (its KLID, type and subtype; US without one), no font
/// smoothing (PLAN §6: V-first sessions), connection type `AUTODETECT` (the target
/// measures the person's link, [`super::autodetect`]), no multitransport and no bulk
/// compression, and server pointers. An agent's session has
/// [`AGENT_PERFORMANCE`]'s flags instead of a person's, and a `LAN` connection: under
/// `AUTODETECT` Windows ignores the client's performance flags, which an agent's rely on. With a `scale`
/// (`Open.scale`, a person's session alone), the core data's `desktopScaleFactor` is it and its
/// `deviceScaleFactor` is MS-RDPEDISP's for it (100, 140 or 180); without one, both are absent.
/// A person's session also offers relative mouse input, for pointer lock (MS-RDPBCGR
/// 2.2.8.1.2.2.7), which announces RDP 10.12 rather than 5.0; an agent's doesn't.
///
/// Its credentials are the account's user with no password: the Client Info PDU
/// names the user, and CredSSP alone carries the password. `target`'s user and domain are the
/// account's: a Kerberos target's domain is its realm.
pub fn config(
    target: &RdpTarget,
    width: u16,
    height: u16,
    agent: bool,
    keyboard: Option<KeyboardLayout>,
    scale: Option<u16>,
) -> Config {
    let layout = keyboard.unwrap_or(KeyboardLayout::Us);
    let (desktop_scale_factor, device_scale_factor) = scale_factors(scale);
    Config {
        desktop_size: DesktopSize { width, height },
        monitor_layout: None,
        desktop_scale_factor,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor,
        monitor_extended_layout: None,
        // A person may lock the pointer (pointer lock): their host is offered relative mouse
        // input, which announces RDP 10.12. An agent's session never locks it.
        relative_mouse_input: !agent,
        enable_tls: false,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: target.user.clone(),
            password: String::new(),
        },
        domain: (!target.domain.is_empty()).then(|| target.domain.clone()),
        client_build: 0,
        client_name: CLIENT_NAME.to_owned(),
        keyboard_type: KeyboardType(layout.keyboard_type()),
        keyboard_subtype: layout.subtype(),
        keyboard_functional_keys_count: 12,
        keyboard_layout: layout.klid(),
        connection_type: connection_type(agent),
        ime_file_name: String::new(),
        // RemoteFX and NSCodec (their surface bits, and RemoteFX inside GFX), which IronRDP's
        // connector advertises with Surface Commands and Frame Acknowledge ([`bitmap_codecs`]).
        bitmap: Some(BitmapConfig {
            lossy_compression: false,
            color_depth: 32,
            codecs: bitmap_codecs(),
        }),
        dig_product_id: String::new(),
        client_dir: String::new(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: MajorPlatformType::UNIX,
        hardware_id: None,
        // The X.224 request goes before TLS, in the clear. With no cookie here, IronRDP sends
        // the user's name as one (`Cookie: mstshash=USER`): the account would reach whoever
        // answers at the target's address, before the pin says who that is.
        request_data: Some(NegoRequestData::cookie(CLIENT_NAME.to_owned())),
        autologon: false,
        // A person's session takes the host's sound: `connector` sets it with RDPSND's channel.
        enable_audio_playback: false,
        enable_audio_capture: false,
        performance_flags: if agent {
            AGENT_PERFORMANCE
        } else {
            PerformanceFlags::default() - PerformanceFlags::ENABLE_FONT_SMOOTHING
        },
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        compression_type: None,
        enable_server_pointer: true,
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: true,
    }
}

/// A lean session's [`config`]: no `salsa frame` draws for it, so it
/// advertises no bitmap codec, and IronRDP's connector neither Surface Commands nor Frame
/// Acknowledge. A host then sends it no surface bits and no RemoteFX inside GFX: one that would
/// (FreeRDP's shadow server prefers CAVIDEO to Progressive) sends what passthrough serves.
pub fn lean(config: Config) -> Config {
    Config {
        bitmap: None,
        ..config
    }
}

/// The surface bits' codec ids Salsa assigns (MS-RDPBCGR 2.2.7.2.10.1.1), FreeRDP's: a host names
/// a Set or Stream Surface Bits' codec by them.
pub const CODEC_ID_NSCODEC: u8 = 1;
pub const CODEC_ID_REMOTEFX: u8 = 3;

/// The bitmap codecs advertised (RemoteFX and NSCodec): RemoteFX with RLGR3, as IronRDP's client
/// advertises it, and NSCodec with FreeRDP's client's properties. `salsa frame` decodes both
/// (design §2.7): a legacy host that takes either sends surface bits, and a GFX host may send
/// RemoteFX as `RDPGFX_CODECID_CAVIDEO`.
pub fn bitmap_codecs() -> BitmapCodecs {
    BitmapCodecs(vec![
        Codec {
            id: CODEC_ID_REMOTEFX,
            property: CodecProperty::RemoteFx(RemoteFxContainer::ClientContainer(
                RfxClientCapsContainer {
                    capture_flags: CaptureFlags::empty(),
                    caps_data: RfxCaps(RfxCapset(vec![RfxICap {
                        flags: RfxICapFlags::empty(),
                        entropy_bits: EntropyBits::Rlgr3,
                    }])),
                },
            )),
        },
        Codec {
            id: CODEC_ID_NSCODEC,
            property: CodecProperty::NsCodec(NsCodec {
                is_dynamic_fidelity_allowed: true,
                is_subsampling_allowed: true,
                color_loss_level: 3,
            }),
        },
    ])
}

/// Accepts exactly the server certificate whose DER hashes to the pin, and remembers what was
/// presented for the log. A fetch's has no pin: it refuses every certificate,
/// and remembers its DER for the admin.
#[derive(Debug)]
pub struct PinVerifier {
    pin: Option<[u8; 32]>,
    /// The end-entity certificate the server presented, as DER.
    presented: Mutex<Option<Vec<u8>>>,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl PinVerifier {
    pub fn new(pin: [u8; 32]) -> Arc<Self> {
        Self::with(Some(pin))
    }

    /// A fetch's verifier: it refuses whatever the server presents, once it has kept it.
    pub fn fetching() -> Arc<Self> {
        Self::with(None)
    }

    fn with(pin: Option<[u8; 32]>) -> Arc<Self> {
        Arc::new(Self {
            pin,
            presented: Mutex::new(None),
            algorithms: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        })
    }

    /// The SHA-256 of the end-entity certificate the server presented, if it got that far.
    pub fn presented(&self) -> Option<[u8; 32]> {
        lock(&self.presented)
            .as_deref()
            .map(|der| Sha256::digest(der).into())
    }

    /// The end-entity certificate the server presented, as DER, if it got that far.
    pub fn presented_der(&self) -> Option<Vec<u8>> {
        lock(&self.presented).clone()
    }
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &TlsName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let presented: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        *lock(&self.presented) = Some(end_entity.as_ref().to_vec());
        if Some(presented) == self.pin {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// TLS 1.2 and 1.3 on the ring provider, trusting what `verifier` does: the pin (or a VNC target's
/// CA, `crate::vnc::vencrypt`). No session resumption: CredSSP binds to the certificate this
/// handshake presented.
pub fn tls_config(verifier: Arc<dyn ServerCertVerifier>) -> Result<rustls::ClientConfig, Failure> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| fail(FailCode::Internal, format!("the TLS config: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

/// The TLS handshake on `stream`, accepting only the pinned certificate: the TLS stream and the
/// server's public key, for CredSSP. SNI is `host` when it is a DNS name, and none for an IP.
pub async fn tls_upgrade<S>(
    stream: S,
    host: &str,
    pin: [u8; 32],
) -> Result<(Tls<S>, Vec<u8>), ConnectFailure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let verifier = PinVerifier::new(pin);
    let config = tls_config(verifier.clone()).map_err(ConnectFailure::Failed)?;
    let name = TlsName::try_from(host.to_owned()).map_err(|e| {
        ConnectFailure::Failed(fail(
            FailCode::Internal,
            format!("the host {host:?} as a TLS name: {e}"),
        ))
    })?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let tls = match connector.connect(name, stream).await {
        Ok(tls) => tls,
        Err(e) => {
            return Err(match verifier.presented() {
                Some(presented) if presented != pin => ConnectFailure::Mismatch { presented },
                _ => ConnectFailure::Failed(fail(
                    FailCode::TargetProtocol,
                    format!("the RDP server's TLS handshake: {e}"),
                )),
            });
        }
    };
    let key = {
        use x509_cert::der::Decode as _;
        let der = tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certs| certs.first())
            .ok_or_else(|| {
                ConnectFailure::Failed(fail(
                    FailCode::TargetProtocol,
                    "the RDP server presented no certificate",
                ))
            })?;
        let cert = x509_cert::Certificate::from_der(der).map_err(|e| {
            ConnectFailure::Failed(fail(
                FailCode::TargetProtocol,
                format!("the RDP server's certificate: {e}"),
            ))
        })?;
        cert.tbs_certificate()
            .subject_public_key_info()
            .subject_public_key
            .as_bytes()
            .ok_or_else(|| {
                ConnectFailure::Failed(fail(
                    FailCode::TargetProtocol,
                    "the RDP server's certificate has an unaligned public key",
                ))
            })?
            .to_vec()
    };
    Ok((tls, key))
}

/// A connected session: the framed TLS stream, IronRDP's connection result, the PDUs that
/// came during the connection sequence that it didn't take (a pointer update, say), in order,
/// for the active stage, and what its login reports.
pub struct Connected<S> {
    pub framed: TokioFramed<Tls<S>>,
    pub result: ConnectionResult,
    pub early: Vec<(Action, BytesMut, Option<MonotonicInstant>)>,
    pub login: LoginReport,
    /// The server's General capability set names Windows: it sends the Save
    /// Session Info logon notification once its user is logged on.
    pub windows: bool,
}

/// A login's report: the `rdp login` log line, the dev stats' `login` and
/// `FromAdapter::Login`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginReport {
    /// `kerberos` or `ntlm`.
    pub mechanism: &'static str,
    pub logon: RdpLogon,
    /// `USER@REALM` for Kerberos; for NTLM the target's user as given, or as typed.
    pub account: String,
    pub kdc_requests: u32,
    /// From the TLS handshake's end to CredSSP's end.
    pub credssp_ms: u64,
}

impl LoginReport {
    /// The dev stats' `login`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "mechanism": self.mechanism,
            "logon": self.logon.as_str(),
            "account": self.account,
            "kdc_requests": self.kdc_requests,
            "credssp_ms": self.credssp_ms,
        })
    }
}

/// The connector, with its static channels: DRDYNVC always, the clipboard's only when the
/// session has one, and RDPSND's in a person's session,
/// which then clears `INFO_NOAUDIOPLAYBACK`: the host plays its sound to the client. A session
/// with a drive and no sound offers RDPSND and plays nothing ([`super::drive::NoSound`]).
///
/// RDPDR announces the session's drive alone ([`super::drive`]), in a session that has one: no
/// printer, port or smart card is redirected. RDPSND comes with RDPDR too, without a drive with
/// the crate's no-op backend and no device announced. Windows starts its sound for the client only once
/// device redirection's handshake has run (MS-RDPEFS Appendix A<1>; FreeRDP loads RDPDR with
/// sound for this). Seen on Windows Server 2025: without RDPDR the host never
/// opened a sound channel; with it, the host opened `AUDIO_PLAYBACK_DVC` ([`super::sound`]).
pub fn connector(
    mut config: Config,
    client_addr: SocketAddr,
    drdynvc: ironrdp_dvc::DrdynvcClient,
    cliprdr: Option<ironrdp_cliprdr::CliprdrClient>,
    rdpsnd: Option<super::sound::Sound>,
    drive: Option<super::drive::DriveChannel>,
) -> ClientConnector {
    config.enable_audio_playback = rdpsnd.is_some();
    let client_name = config.client_name.clone();
    let mut connector = ClientConnector::new(config, client_addr).with_static_channel(drdynvc);
    if let Some(cliprdr) = cliprdr {
        connector = connector.with_static_channel(cliprdr);
    }
    let sound = rdpsnd.is_some();
    if let Some(rdpsnd) = rdpsnd {
        connector = connector.with_static_channel(rdpsnd);
    }
    if let Some(drive) = drive {
        if !sound {
            connector = connector.with_static_channel(super::drive::NoSound);
        }
        connector = connector.with_static_channel(drive);
    } else if sound {
        connector = connector.with_static_channel(ironrdp_rdpdr::Rdpdr::new(
            Box::new(ironrdp_rdpdr::NoopRdpdrBackend),
            client_name,
        ));
    }
    connector
}

/// The static channels a connection attaches: DRDYNVC with the graphics relay registered;
/// the clipboard's, only when the target's policy allows a direction;
/// RDPSND's, in a person's session alone; the drive's, only when the target's files setting
/// allows a direction.
pub struct Channels {
    pub drdynvc: ironrdp_dvc::DrdynvcClient,
    pub cliprdr: Option<ironrdp_cliprdr::CliprdrClient>,
    pub rdpsnd: Option<super::sound::Sound>,
    pub drive: Option<super::drive::DriveChannel>,
}

/// The certificate an RDP server presents, as DER: the X.224 exchange a session
/// starts with (asking for NLA, with no account named), then a TLS handshake whose verifier keeps
/// the server's certificate and refuses it, so the connection ends there and nothing of CredSSP
/// is sent. A server that doesn't offer NLA fails as a session's open would.
pub async fn fetch_certificate<S>(
    stream: S,
    client_addr: SocketAddr,
    host: &str,
    port: u16,
) -> Result<Vec<u8>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync,
{
    // No account: the X.224 request names none anyway (its cookie is the client's name).
    let target = RdpTarget {
        host: host.to_owned(),
        port,
        user: String::new(),
        domain: String::new(),
        cert_sha256: [0; 32],
    };
    let mut framed = TokioFramed::new(stream);
    let mut connector =
        ClientConnector::new(config(&target, 1024, 768, false, None, None), client_addr);
    connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| x224_failure(&e, false))?;
    let (stream, _) = framed.into_inner();
    let verifier = PinVerifier::fetching();
    let config = tls_config(verifier.clone())?;
    let name = TlsName::try_from(host.to_owned()).map_err(|e| {
        fail(
            FailCode::Internal,
            format!("the host {host:?} as a TLS name: {e}"),
        )
    })?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let handshake = connector.connect(name, stream).await;
    match (verifier.presented_der(), handshake) {
        (Some(der), _) => Ok(der),
        (None, Err(e)) => Err(fail(
            FailCode::TargetProtocol,
            format!("the RDP server's TLS handshake: {e}"),
        )),
        (None, Ok(_)) => Err(fail(
            FailCode::TargetProtocol,
            "the RDP server presented no certificate",
        )),
    }
}

/// X.224, TLS with the pin, CredSSP with `login` (its KDC requests through `kdc`, a Kerberos
/// login's) and the connection sequence, up to the active stage. `login`, and its password,
/// are gone when CredSSP ends, before this returns. A tls target's (xrdp hosts) has no CredSSP:
/// its account goes in the Client Info PDU, and the password is zeroized once that went. An ARC
/// reconnect's `cookie` (the host's Auto-Reconnect Cookie, [`super::reconnect`]) goes in the
/// Client Info PDU as its verifier.
#[allow(clippy::too_many_arguments)]
pub async fn connect<S, D>(
    stream: S,
    client_addr: SocketAddr,
    target: &RdpTarget,
    mut config: Config,
    channels: Channels,
    login: super::credssp::Login,
    kdc: Option<D>,
    redirection: &super::redirect::Redirection,
    cookie: Option<&ServerAutoReconnect>,
) -> Result<Connected<S>, ConnectFailure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync,
    D: super::kdc::DialKdc,
{
    let Channels {
        drdynvc,
        cliprdr,
        rdpsnd,
        drive,
    } = channels;
    // xrdp hosts: a tls target asks for TLS alone, and every other for NLA alone.
    let tls_only = login.auth == RdpAuth::Tls;
    if tls_only && login.logon == RdpLogon::RestrictedAdmin {
        return Err(ConnectFailure::Failed(fail(
            FailCode::Internal,
            "a tls target has no Restricted Admin",
        )));
    }
    config.enable_tls = tls_only;
    config.enable_credssp = !tls_only;
    let mut framed = TokioFramed::new(stream);
    let mut connector = connector(config, client_addr, drdynvc, cliprdr, rdpsnd, drive);
    // A broker target says it follows redirects; the session host's
    // connection names the session the broker chose, with its routing token and cookie.
    if let Some(cluster) = redirection.cluster() {
        connector = connector.with_cluster_data(cluster);
    }
    if let super::redirect::Redirection::Followed(hop) = redirection {
        if let Some(token) = &hop.routing_token {
            connector = connector.with_load_balance_info(token.clone());
        }
        if let Some(cookie) = &hop.password_cookie {
            connector = connector.with_redirection_password_cookie(cookie.clone());
        }
    }
    if let Some(cookie) = cookie {
        connector = connector.with_auto_reconnect_cookie(cookie.clone());
    }
    let mut connector = Scrubbed(connector);
    let (mechanism, logon) = (login.mechanism(), login.logon);
    let account = account_name(&login.auth, target);
    let should_upgrade = if logon == RdpLogon::RestrictedAdmin {
        // The request asks for Restricted Admin, and a host that doesn't
        // confirm it fails closed here, before TLS.
        super::credssp::restricted_admin_x224(&mut framed, &mut connector, &target.host)
            .await
            .map_err(ConnectFailure::Failed)?;
        skip_connect_begin(&mut connector)
    } else {
        connect_begin(&mut framed, &mut connector)
            .await
            .map_err(|e| ConnectFailure::Failed(x224_failure(&e, tls_only)))?
    };
    // Any bytes after the X.224 confirm would be TLS: there are none before the client's hello.
    let (stream, leftover) = framed.into_inner();
    if !leftover.is_empty() {
        return Err(ConnectFailure::Failed(fail(
            FailCode::TargetProtocol,
            "the RDP server sent data after its X.224 confirm",
        )));
    }
    let (tls, server_public_key) = tls_upgrade(stream, &target.host, target.cert_sha256).await?;
    let _upgraded = mark_as_upgraded(should_upgrade, &mut connector);
    let mut framed = TokioFramed::new(tls);
    if tls_only {
        // The pin was checked above: only now does the account enter the connector's config.
        if matches!(connector.state, ClientConnectorState::Credssp { .. }) {
            return Err(ConnectFailure::Failed(fail(
                FailCode::TargetProtocol,
                "the RDP server selected NLA, which a tls target didn't ask for",
            )));
        }
        let super::credssp::Account {
            user,
            domain,
            password,
        } = login.account;
        connector.config.credentials = Credentials::UsernamePassword {
            username: user,
            password: password.into_text(),
        };
        connector.config.domain = (!domain.is_empty()).then_some(domain);
        connector.config.autologon = true;
        let login = LoginReport {
            mechanism,
            logon,
            account,
            kdc_requests: 0,
            credssp_ms: 0,
        };
        return finalize(framed, connector, login).await;
    }
    // CredSSP: the pin was checked above, before any CredSSP byte.
    let ClientConnectorState::Credssp { selected_protocol } = connector.state else {
        return Err(ConnectFailure::Failed(fail(
            FailCode::TargetUnsupported,
            "the RDP server didn't select NLA",
        )));
    };
    let hybrid_ex = selected_protocol.contains(ironrdp_pdu::nego::SecurityProtocol::HYBRID_EX);
    let kdc = match (&login.auth, kdc) {
        (RdpAuth::Kerberos(k), Some(dialer)) => {
            let Some(url) = super::kdc::Kdc::new(&k.kdc, k.kdc_cert_sha256) else {
                return Err(ConnectFailure::Failed(fail(
                    FailCode::Internal,
                    format!("the target's KDC {:?} isn't one the adapter takes", k.kdc),
                )));
            };
            Some(super::kdc::KdcClient::new(url, dialer))
        }
        _ => None,
    };
    let report = super::credssp::perform(
        &mut framed,
        server_public_key,
        target,
        login,
        kdc,
        hybrid_ex,
    )
    .await
    .map_err(ConnectFailure::Failed)?;
    connector.mark_credssp_as_done();
    let login = LoginReport {
        mechanism,
        logon,
        account,
        kdc_requests: report.kdc_requests,
        credssp_ms: report.credssp_ms,
    };
    finalize(framed, connector, login).await
}

/// The connector, whose config's password (a tls target's: xrdp hosts) is zeroized once the
/// Client Info PDU went, and in any case when it drops: on a failure, or when the open is
/// abandoned at its deadline.
pub struct Scrubbed(pub ClientConnector);

impl Scrubbed {
    /// Zeroizes the config's password, if it has one.
    pub fn scrub(&mut self) {
        use zeroize::Zeroize as _;
        if let Credentials::UsernamePassword { password, .. } = &mut self.0.config.credentials {
            password.zeroize();
        }
    }

    /// Whether the Client Info PDU went: the connector is past the secure settings exchange.
    fn info_sent(&self) -> bool {
        !matches!(
            self.0.state,
            ClientConnectorState::Consumed
                | ClientConnectorState::ConnectionInitiationSendRequest
                | ClientConnectorState::ConnectionInitiationWaitConfirm { .. }
                | ClientConnectorState::EnhancedSecurityUpgrade { .. }
                | ClientConnectorState::Credssp { .. }
                | ClientConnectorState::BasicSettingsExchangeSendInitial { .. }
                | ClientConnectorState::BasicSettingsExchangeWaitResponse { .. }
                | ClientConnectorState::ChannelConnection { .. }
                | ClientConnectorState::SecureSettingsExchange { .. }
        )
    }
}

impl Drop for Scrubbed {
    fn drop(&mut self) {
        self.scrub();
    }
}

impl std::ops::Deref for Scrubbed {
    type Target = ClientConnector;
    fn deref(&self) -> &ClientConnector {
        &self.0
    }
}

impl std::ops::DerefMut for Scrubbed {
    fn deref_mut(&mut self) -> &mut ClientConnector {
        &mut self.0
    }
}

/// The rest of the sequence after the security exchange, as IronRDP's `connect_finalize` drives
/// it, except that a PDU it doesn't take is kept for the active stage rather than dropped: the
/// shadow server sends the pointer's shape while the client finalizes, and only again when it
/// changes.
async fn finalize<S>(
    mut framed: TokioFramed<Tls<S>>,
    mut connector: Scrubbed,
    login: LoginReport,
) -> Result<Connected<S>, ConnectFailure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync,
{
    let failed = |e: ConnectorError| ConnectFailure::Failed(finalize_failure(&e));
    let mut early = Vec::new();
    let mut buf = WriteBuf::new();
    let mut windows = false;
    let outcome = loop {
        if connector.info_sent() {
            connector.scrub();
        }
        if let Some(outcome) = connector.state.take_outcome() {
            break outcome;
        }
        if connector.should_perform_multitransport() {
            // No multitransport (display-and-media.md §2.8): it was never offered.
            let refused = MultitransportResult::Failure(MultitransportResponsePdu::E_ABORT);
            complete_multitransport(&mut connector, &mut framed, refused)
                .await
                .map_err(failed)?;
            continue;
        }
        buf.clear();
        let written = match connector.next_pdu_hint() {
            None => connector.step_no_input(&mut buf).map_err(failed)?,
            Some(hint) => {
                let (action, frame) = framed.read_pdu().await.map_err(|e| {
                    ConnectFailure::Failed(fail(
                        FailCode::TargetProtocol,
                        format!("reading the RDP server's connection sequence: {e}"),
                    ))
                })?;
                let at = framed.last_read_at();
                if !matches!(hint.find_size(&frame), Ok(Some((true, _)))) {
                    early.push((action, frame, at));
                    continue;
                }
                windows |= server_is_windows(&frame);
                connector.step(&frame, at, &mut buf).map_err(failed)?
            }
        };
        if let Some(n) = written.size() {
            let out = &buf.filled()[..n];
            let confirm = auto_reconnect_supported(out);
            framed
                .write_all(confirm.as_deref().unwrap_or(out))
                .await
                .map_err(|e| {
                    ConnectFailure::Failed(fail(
                        FailCode::TargetProtocol,
                        format!("writing to the RDP server: {e}"),
                    ))
                })?;
        }
    };
    match outcome {
        ConnectionOutcome::Connected(result) => Ok(Connected {
            framed,
            result,
            early,
            login,
            windows,
        }),
        // The caller follows it, or fails ([`super::redirect`]).
        ConnectionOutcome::Redirected(pdu) => Err(ConnectFailure::Redirected(pdu)),
    }
}

/// ARC ([`super::reconnect`]): `frame` with its General capability set's `AUTORECONNECT_SUPPORTED`
/// set, when it is a Client Confirm Active PDU; `None` for any other PDU. IronRDP's Confirm Active
/// doesn't say it, and Windows gives its Auto-Reconnect Cookie only to a client that does.
pub fn auto_reconnect_supported(frame: &[u8]) -> Option<Vec<u8>> {
    use ironrdp_pdu::mcs::{McsMessage, SendDataRequest};
    use ironrdp_pdu::rdp::capability_sets::{CapabilitySet, GeneralExtraFlags};
    use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
    let X224(McsMessage::SendDataRequest(request)) =
        ironrdp_core::decode::<X224<McsMessage<'_>>>(frame).ok()?
    else {
        return None;
    };
    let mut header = ironrdp_core::decode::<ShareControlHeader>(&request.user_data).ok()?;
    let ShareControlPdu::ClientConfirmActive(confirm) = &mut header.share_control_pdu else {
        return None;
    };
    for set in &mut confirm.pdu.capability_sets {
        if let CapabilitySet::General(general) = set {
            general.extra_flags |= GeneralExtraFlags::AUTORECONNECT_SUPPORTED;
        }
    }
    let user_data = ironrdp_core::encode_vec(&header).ok()?;
    ironrdp_core::encode_vec(&X224(McsMessage::SendDataRequest(SendDataRequest {
        initiator_id: request.initiator_id,
        channel_id: request.channel_id,
        user_data: std::borrow::Cow::Owned(user_data),
    })))
    .ok()
}

/// Whether `frame` is a Server Demand Active PDU whose General capability set names Windows as
/// the server's platform. IronRDP's connector keeps the capability sets to
/// itself, so the frame is read here as well. FreeRDP's servers (its shadow server, GNOME Remote
/// Desktop) name their own platform and send no logon notification.
pub fn server_is_windows(frame: &[u8]) -> bool {
    use ironrdp_pdu::rdp::capability_sets::{CapabilitySet, MajorPlatformType};
    use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
    let Ok(ctx) = ironrdp_pdu::mcs::decode_send_data_indication(frame) else {
        return false;
    };
    let Ok(header) = ironrdp_core::decode::<ShareControlHeader>(ctx.user_data) else {
        return false;
    };
    let ShareControlPdu::ServerDemandActive(demand) = header.share_control_pdu else {
        return false;
    };
    demand.pdu.capability_sets.iter().any(|c| {
        matches!(c, CapabilitySet::General(g) if g.major_platform_type == MajorPlatformType::WINDOWS)
    })
}

/// The account a login names: `USER@REALM` for Kerberos; for NTLM the
/// user as given (`DOMAIN\USER` when it has a domain).
pub fn account_name(auth: &RdpAuth, target: &RdpTarget) -> String {
    match auth {
        RdpAuth::Kerberos(k) => format!("{}@{}", target.user, k.realm),
        RdpAuth::Ntlm | RdpAuth::Tls if target.domain.is_empty() => target.user.clone(),
        RdpAuth::Ntlm | RdpAuth::Tls => format!("{}\\{}", target.domain, target.user),
    }
}

/// Why the connection failed before the active stage.
#[derive(Debug)]
pub enum ConnectFailure {
    /// The server's certificate isn't the pin: the SHA-256 it presented.
    Mismatch {
        presented: [u8; 32],
    },
    Failed(Failure),
    /// The server is an RDS broker, and redirected the session.
    Redirected(Box<ironrdp_pdu::rdp::server_redirection::ServerRedirectionPdu>),
}

/// An X.224 failure: the server refused NLA (or TLS alone, a tls target's), or broke the
/// protocol.
fn x224_failure(e: &ConnectorError, tls_only: bool) -> Failure {
    let asked = if tls_only { "TLS" } else { "NLA" };
    match e.kind() {
        // A negotiation failure, or a protocol that wasn't asked for.
        ConnectorErrorKind::Negotiation(_) | ConnectorErrorKind::Reason(_) => fail(
            FailCode::TargetUnsupported,
            format!("the RDP server doesn't offer {asked}: {e}"),
        ),
        _ => fail(
            FailCode::TargetProtocol,
            format!("the RDP server's X.224 confirm: {e}"),
        ),
    }
}

/// A failure of CredSSP or the connection sequence. NTLM's refusal and an early user
/// authorization result that denies are `auth_failed`.
fn finalize_failure(e: &ConnectorError) -> Failure {
    match e.kind() {
        ConnectorErrorKind::Credssp(_) | ConnectorErrorKind::AccessDenied => fail(
            FailCode::AuthFailed,
            format!("the RDP server refused the login: {e}"),
        ),
        _ => fail(
            FailCode::TargetProtocol,
            format!("the RDP connection sequence: {e}"),
        ),
    }
}
