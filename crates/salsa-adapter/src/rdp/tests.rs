//! The rdp module's tests: the TLS pin, the client's requests, the GFX relay's
//! translation, checks, dropped repaints and acks, the fills, copies and cache, replaced surfaces
//! and drawing outside frames, a fuzz smoke test against `salsa frame`'s model, and the cursor
//! and input.

use std::sync::{Arc, Mutex};

use ironrdp_connector::{ClientConnector, ClientConnectorState, Sequence as _};
use ironrdp_core::{WriteBuf, decode, encode_vec};
use ironrdp_dvc::{DrdynvcClient, DvcProcessor as _};
use ironrdp_egfx::pdu::{
    CacheImportReplyPdu, CacheToSurfacePdu, CapabilitiesConfirmPdu, CapabilitiesV10Flags,
    CapabilitiesV104Flags, CapabilitiesV107Flags, CapabilitySet, CapabilityVersion, Codec1Type,
    Codec2Type, Color, CreateSurfacePdu, DeleteEncodingContextPdu, DeleteSurfacePdu, EndFramePdu,
    EvictCacheEntryPdu, FrameAcknowledgePdu, GfxPdu, MapSurfaceToOutputPdu,
    MapSurfaceToScaledOutputPdu, MapSurfaceToScaledWindowPdu, MapSurfaceToWindowPdu, PixelFormat,
    Point, QueueDepth, RawCapabilitySet, ResetGraphicsPdu, SolidFillPdu, StartFramePdu,
    SurfaceToCachePdu, SurfaceToSurfacePdu, Timestamp, WireToSurface1Pdu, WireToSurface2Pdu,
};
use ironrdp_graphics::zgfx;
use ironrdp_pdu::gcc::{
    ClientEarlyCapabilityFlags, ConnectionType, HighColorDepth, Monitor, MonitorFlags,
};
use ironrdp_pdu::geometry::ExclusiveRectangle;
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::rdp::client_info::PerformanceFlags;
use ironrdp_pdu::x224::{X224, X224Data};
use ironrdp_pdu::{mcs, nego};
use salsa_ipc::{FailCode, PointerInput, RdpTarget, WheelStep};
use salsa_proto::cursor::CursorShape;
use salsa_proto::display::{
    CODEC_ALPHA, CODEC_CLEARCODEC, CODEC_PLANAR, CODEC_PROGRESSIVE, CODEC_UNCOMPRESSED, Codec,
    CodecPart, DisplayMessage, EpochReason,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::connect::{self, ConnectFailure};
use super::cursor::{self, Cursor, Pointer};
use super::gfx::{self, Broken, GfxCounts, Out, Translator};
use super::input::{self, Input};
use super::sgfx;

/// An rdp target pinned to `pin` (and `disp_tests.rs`'s).
pub(super) fn target(pin: [u8; 32]) -> RdpTarget {
    RdpTarget {
        host: "127.0.0.1".into(),
        port: 3389,
        user: "alice".into(),
        domain: "CORP".into(),
        cert_sha256: pin,
    }
}

/// The server's error info for a sign-in elsewhere, which IronRDP gives as its words, is told from
/// every other end.
#[test]
fn a_sign_in_elsewhere_is_told_from_other_ends() {
    use super::stage::{Ended, terminated};
    use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode as Code};
    let ended = |code| terminated(&ErrorInfo::ProtocolIndependentCode(code).description());
    assert!(matches!(
        ended(Code::DisconnectedByOtherconnection),
        Ended::Failed((FailCode::SignedInElsewhere, _))
    ));
    for code in [
        Code::RpcInitiatedDisconnect,
        Code::RpcInitiatedLogoff,
        Code::IdleTimeout,
        Code::LogonTimeout,
    ] {
        assert!(matches!(ended(code), Ended::TargetClosed));
    }
}

/// A rustls server on 127.0.0.1 with a fresh certificate, accepting one connection with `TLS`
/// `version`: the port, the certificate's SHA-256, and what the server saw: `Ok(bytes read after
/// the handshake)` or `Err(the handshake's error, bytes read after it)`.
async fn tls_server(
    version: &'static rustls::SupportedProtocolVersion,
) -> (
    u16,
    [u8; 32],
    tokio::task::JoinHandle<Result<Vec<u8>, (String, Vec<u8>)>>,
) {
    let ca = salsa_devkit::cert::TestCa::new("RDP test CA", None).unwrap();
    let (cert, key) = ca.server_cert(&["rdp.test".into()], &[], None).unwrap();
    let der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let pin: [u8; 32] = Sha256::digest(der.as_ref()).into();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[version])
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![der], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let accepted = acceptor.accept(&mut tcp).await;
        match accepted {
            Ok(mut tls) => {
                let mut got = Vec::new();
                let _ = tls.read_to_end(&mut got).await;
                Ok(got)
            }
            Err(e) => {
                let mut rest = Vec::new();
                let _ = tcp.read_to_end(&mut rest).await;
                Err((e.to_string(), rest))
            }
        }
    });
    (port, pin, server)
}

/// The pinned certificate completes the handshake, over TLS 1.2 and 1.3; another fails with
/// `certificate_mismatch` and its SHA-256, and the server receives no byte after the handshake
/// fails: nothing of CredSSP.
#[tokio::test]
async fn rdp_tls_accepts_only_the_pinned_certificate() {
    for version in [&rustls::version::TLS13, &rustls::version::TLS12] {
        let (port, pin, server) = tls_server(version).await;
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let (mut tls, key) = connect::tls_upgrade(tcp, "127.0.0.1", pin)
            .await
            .unwrap_or_else(|e| panic!("{version:?}: the pinned certificate was refused: {e:?}"));
        assert!(!key.is_empty(), "the server's public key, for CredSSP");
        tls.write_all(b"credssp").await.unwrap();
        tls.shutdown().await.unwrap();
        drop(tls);
        assert_eq!(server.await.unwrap().unwrap(), b"credssp");

        // Another pin: the handshake fails, naming what the server presented.
        let (port, real, server) = tls_server(version).await;
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut wrong = real;
        wrong[0] ^= 1;
        match connect::tls_upgrade(tcp, "127.0.0.1", wrong).await {
            Err(ConnectFailure::Mismatch { presented }) => assert_eq!(presented, real),
            other => panic!(
                "{version:?}: expected a mismatch, got {:?}",
                other.map(|_| ())
            ),
        }
        let (error, after) = server
            .await
            .unwrap()
            .expect_err("the server's handshake failed");
        assert!(!error.is_empty());
        assert!(
            after.is_empty(),
            "{version:?}: the server received {} bytes after the handshake failed",
            after.len()
        );
    }
    // A DNS name is the SNI; an IP address sends none (both pinned all the same).
    let (port, pin, server) = tls_server(&rustls::version::TLS13).await;
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (tls, _) = connect::tls_upgrade(tcp, "rdp.test", pin).await.unwrap();
    drop(tls);
    let _ = server.await;
}

/// An agent's session turns off wallpaper, full-window drag, menu
/// animations, the cursor's shadow and blink (0x67) and asks for the size it is given; a person's
/// flags are unchanged. An agent's connection is `LAN`, so that Windows keeps its flags,
/// and a person's `AUTODETECT`.
#[test]
fn rdp_agent_profile_turns_off_wallpaper_animations_and_blink() {
    let agent = connect::config(&target([7; 32]), 1366, 768, true, None, None);
    assert_eq!(agent.performance_flags.bits(), 0x67);
    assert_eq!(agent.performance_flags, connect::AGENT_PERFORMANCE);
    assert_eq!(
        (agent.desktop_size.width, agent.desktop_size.height),
        (1366, 768)
    );
    let person = connect::config(&target([7; 32]), 1366, 768, false, None, None);
    assert_eq!(
        person.performance_flags,
        PerformanceFlags::default() - PerformanceFlags::ENABLE_FONT_SMOOTHING
    );
    assert!(
        !person
            .performance_flags
            .contains(PerformanceFlags::DISABLE_WALLPAPER)
    );
    // Everything else is a person's.
    assert_eq!(
        format!("{:?}", agent.desktop_size),
        format!("{:?}", person.desktop_size)
    );
    assert_eq!(
        agent.support_dyn_vc_gfx_protocol,
        person.support_dyn_vc_gfx_protocol
    );
    assert_eq!(agent.keyboard_layout, person.keyboard_layout);
    assert_eq!(agent.connection_type, ConnectionType::Lan);
    assert_eq!(person.connection_type, ConnectionType::Autodetect);
}

/// xrdp hosts: a server that answers an X.224 request with `confirm`'s protocol, then (for SSL)
/// a TLS handshake with a fresh certificate: the port, its SHA-256, and what it saw: the
/// request's protocols, and the bytes read after its handshake within a second (`None` when the
/// handshake failed).
async fn x224_tls_server(
    confirm: nego::SecurityProtocol,
) -> (
    u16,
    [u8; 32],
    tokio::task::JoinHandle<(nego::SecurityProtocol, Option<Vec<u8>>)>,
) {
    let ca = salsa_devkit::cert::TestCa::new("RDP test CA", None).unwrap();
    let (cert, key) = ca.server_cert(&["rdp.test".into()], &[], None).unwrap();
    let der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let pin: [u8; 32] = Sha256::digest(der.as_ref()).into();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![der], key)
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut tpkt = [0u8; 4];
        tcp.read_exact(&mut tpkt).await.unwrap();
        let mut request = tpkt.to_vec();
        request.resize(usize::from(u16::from_be_bytes([tpkt[2], tpkt[3]])), 0);
        tcp.read_exact(&mut request[4..]).await.unwrap();
        let asked = decode::<X224<nego::ConnectionRequest>>(&request)
            .unwrap()
            .0
            .protocol;
        let reply = if asked.contains(confirm) {
            nego::ConnectionConfirm::Response {
                flags: nego::ResponseFlags::empty(),
                protocol: confirm,
            }
        } else {
            nego::ConnectionConfirm::Failure {
                code: nego::FailureCode::SSL_NOT_ALLOWED_BY_SERVER,
            }
        };
        tcp.write_all(&encode_vec(&X224(reply)).unwrap())
            .await
            .unwrap();
        if !asked.contains(confirm) {
            return (asked, None);
        }
        let Ok(mut tls) = acceptor.accept(tcp).await else {
            return (asked, None);
        };
        let mut got = vec![0u8; 4096];
        let n = tokio::time::timeout(std::time::Duration::from_secs(1), tls.read(&mut got))
            .await
            .map_or(0, |r| r.unwrap_or(0));
        got.truncate(n);
        (asked, Some(got))
    });
    (port, pin, server)
}

/// A login with `auth` as alice, password hunter2.
fn login(auth: salsa_ipc::RdpAuth) -> super::credssp::Login {
    super::credssp::Login {
        auth,
        logon: salsa_ipc::RdpLogon::Delegate,
        account: super::credssp::Account {
            user: "alice".into(),
            domain: "CORP".into(),
            password: super::credssp::Password::new("hunter2"),
        },
    }
}

/// Connects to the server at `port` as `target(pin)` with `login`.
async fn connect_with(
    port: u16,
    pin: [u8; 32],
    login: super::credssp::Login,
) -> Result<connect::Connected<tokio::net::TcpStream>, ConnectFailure> {
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let local = tcp.local_addr().unwrap();
    let config = connect::config(&target(pin), 1024, 768, false, None, None);
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let channels = connect::Channels {
        drdynvc: DrdynvcClient::new().with_dynamic_channel(gfx::Relay::new(inbox)),
        cliprdr: None,
        rdpsnd: None,
        drive: None,
    };
    let mut t = target(pin);
    t.port = port;
    connect::connect(
        tcp,
        local,
        &t,
        config,
        channels,
        login,
        None::<super::credssp::NoKdc>,
        &super::redirect::Redirection::None,
        None,
    )
    .await
}

/// xrdp hosts: a tls target asks for TLS alone, never NLA, and an NLA target for NLA alone, so
/// neither falls back to the other; a tls target's certificate must match its pin before
/// anything goes after the handshake, as an NLA target's must before CredSSP.
#[tokio::test]
async fn a_tls_target_asks_for_tls_alone_and_checks_the_pin_first() {
    use nego::SecurityProtocol as P;
    use salsa_ipc::RdpAuth;
    // The pin matches: the request asked for SSL alone, and the client's data followed the
    // handshake (the server answers nothing more, so the connection then fails).
    let (port, pin, server) = x224_tls_server(P::SSL).await;
    let connected = connect_with(port, pin, login(RdpAuth::Tls)).await;
    assert!(connected.is_err());
    let (asked, after) = server.await.unwrap();
    assert_eq!(asked, P::SSL);
    let after = after.expect("the handshake completed");
    assert!(
        decode::<X224<X224Data<'_>>>(&after).is_ok(),
        "the MCS Connect Initial after TLS: {after:?}"
    );
    // Another pin: certificate_mismatch, and nothing after the handshake.
    let (port, real, server) = x224_tls_server(P::SSL).await;
    let mut wrong = real;
    wrong[0] ^= 1;
    match connect_with(port, wrong, login(RdpAuth::Tls)).await {
        Err(ConnectFailure::Mismatch { presented }) => assert_eq!(presented, real),
        Err(ConnectFailure::Failed(f)) => panic!("expected a mismatch, got {f:?}"),
        Err(ConnectFailure::Redirected(r)) => panic!("expected a mismatch, got {r:?}"),
        Ok(_) => panic!("expected a mismatch, got a connection"),
    }
    assert_eq!(server.await.unwrap().1, None);
    // An NLA target on a host that offers TLS alone fails before TLS: no fallback.
    let (port, pin, server) = x224_tls_server(P::SSL).await;
    match connect_with(port, pin, login(RdpAuth::Ntlm)).await {
        Err(ConnectFailure::Failed((code, message))) => {
            assert_eq!(code, FailCode::TargetUnsupported, "{message}");
            assert!(message.contains("doesn't offer NLA"), "{message}");
        }
        _ => panic!("an NLA target took TLS alone"),
    }
    let (asked, after) = server.await.unwrap();
    assert_eq!(asked, P::HYBRID | P::HYBRID_EX);
    assert_eq!(after, None);
    // A tls target on a host that offers NLA alone fails the same way.
    let (port, pin, server) = x224_tls_server(P::HYBRID).await;
    match connect_with(port, pin, login(RdpAuth::Tls)).await {
        Err(ConnectFailure::Failed((code, message))) => {
            assert_eq!(code, FailCode::TargetUnsupported, "{message}");
            assert!(message.contains("doesn't offer TLS"), "{message}");
        }
        _ => panic!("a tls target took NLA"),
    }
    assert_eq!(server.await.unwrap().0, P::SSL);
    // Without NLA there is no Restricted Admin: refused before the X.224 request.
    let (port, pin, server) = x224_tls_server(P::SSL).await;
    let mut restricted = login(RdpAuth::Tls);
    restricted.logon = salsa_ipc::RdpLogon::RestrictedAdmin;
    match connect_with(port, pin, restricted).await {
        Err(ConnectFailure::Failed((code, message))) => {
            assert_eq!(code, FailCode::Internal, "{message}");
            assert!(message.contains("no Restricted Admin"), "{message}");
        }
        _ => panic!("a tls target took Restricted Admin"),
    }
    server.abort();
}

/// xrdp hosts: the connector's copy of a tls target's password is zeroized once the Client Info
/// PDU went, and when the connector drops: [`connect::Scrubbed`].
#[test]
fn a_tls_target_s_password_is_scrubbed_from_the_connector() {
    use ironrdp_connector::Credentials;
    let mut config = connect::config(&target([7; 32]), 1024, 768, false, None, None);
    config.credentials = Credentials::UsernamePassword {
        username: "alice".into(),
        password: "hunter2".into(),
    };
    let mut connector = connect::Scrubbed(ClientConnector::new(
        config,
        "127.0.0.1:50000".parse().unwrap(),
    ));
    connector.scrub();
    match &connector.config.credentials {
        Credentials::UsernamePassword { username, password } => {
            assert_eq!((username.as_str(), password.as_str()), ("alice", ""));
        }
        _ => panic!("the credentials changed kind"),
    }
}

/// The client asks for NLA only, sends the size, 32 bpp, the GFX flag, a US keyboard and
/// DRDYNVC alone in its core data, turns font smoothing off, and advertises the Text profile:
/// V10.7 to V10.2 with `AVC_DISABLED`, never V10.1, `SMALL_CACHE` or `CacheImportOffer`.
#[test]
fn rdp_client_asks_for_nla_and_the_text_profile() {
    let config = connect::config(&target([7; 32]), 1280, 720, false, None, None);
    assert!(
        !config
            .performance_flags
            .contains(PerformanceFlags::ENABLE_FONT_SMOOTHING),
        "{:?}",
        config.performance_flags
    );
    assert_eq!(config.domain.as_deref(), Some("CORP"));
    assert!(config.enable_server_pointer && !config.pointer_software_rendering);
    assert_eq!(config.compression_type, None);
    assert_eq!(config.multitransport_flags, None);
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let drdynvc = DrdynvcClient::new().with_dynamic_channel(gfx::Relay::new(inbox.clone()));
    let mut connector = ClientConnector::new(config, "127.0.0.1:50000".parse().unwrap())
        .with_static_channel(drdynvc);

    // X.224: HYBRID and HYBRID_EX only.
    let mut buf = WriteBuf::new();
    connector.step(&[], None, &mut buf).unwrap();
    let request = decode::<X224<nego::ConnectionRequest>>(buf.filled())
        .unwrap()
        .0;
    assert_eq!(
        request.protocol,
        nego::SecurityProtocol::HYBRID | nego::SecurityProtocol::HYBRID_EX
    );
    // The request is in the clear, before the pin is checked: its cookie names the client, and
    // nothing in it names the account.
    assert_eq!(
        request.nego_data,
        Some(nego::NegoRequestData::cookie("salsa".to_owned()))
    );
    for secret in ["alice", "CORP", "hunter2"] {
        assert!(
            !buf.filled()
                .windows(secret.len())
                .any(|w| w.eq_ignore_ascii_case(secret.as_bytes())),
            "the X.224 request holds {secret:?}: {:?}",
            String::from_utf8_lossy(buf.filled())
        );
    }

    // The server picks HYBRID_EX; after TLS and CredSSP, the client's data.
    let confirm = encode_vec(&X224(nego::ConnectionConfirm::Response {
        flags: nego::ResponseFlags::EXTENDED_CLIENT_DATA_SUPPORTED,
        protocol: nego::SecurityProtocol::HYBRID_EX,
    }))
    .unwrap();
    buf.clear();
    connector.step(&confirm, None, &mut buf).unwrap();
    connector.mark_security_upgrade_as_done();
    connector.mark_credssp_as_done();
    assert!(matches!(
        connector.state,
        ClientConnectorState::BasicSettingsExchangeSendInitial { .. }
    ));
    buf.clear();
    connector.step(&[], None, &mut buf).unwrap();
    let data = decode::<X224<X224Data<'_>>>(buf.filled()).unwrap().0;
    let initial = decode::<mcs::ConnectInitial>(&data.data).unwrap();
    let gcc = initial.conference_create_request.gcc_blocks();
    let core = &gcc.core;
    assert_eq!((core.desktop_width, core.desktop_height), (1280, 720));
    assert_eq!(core.keyboard_layout, 0x0409);
    assert_eq!(core.client_name, "salsa");
    assert_eq!(
        core.optional_data.high_color_depth,
        Some(HighColorDepth::Bpp24)
    );
    let early = core.optional_data.early_capability_flags.unwrap();
    assert!(early.contains(ClientEarlyCapabilityFlags::WANT_32_BPP_SESSION));
    assert!(early.contains(ClientEarlyCapabilityFlags::SUPPORT_DYN_VC_GFX_PROTOCOL));
    // A person's session asks the target to measure its link, and takes the message
    // channel its autodetect requests come on.
    assert_eq!(
        core.optional_data.connection_type,
        Some(ConnectionType::Autodetect)
    );
    assert!(early.contains(
        ClientEarlyCapabilityFlags::VALID_CONNECTION_TYPE
            | ClientEarlyCapabilityFlags::SUPPORT_NET_CHAR_AUTODETECT
    ));
    assert!(gcc.message_channel.is_some());
    let channels: Vec<String> = gcc
        .network
        .as_ref()
        .map(|n| {
            n.channels
                .iter()
                .map(|c| c.name.as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(channels, ["drdynvc"]);

    // The graphics channel's start: one CapabilitiesAdvertise, the Text profile.
    let mut relay = gfx::Relay::new(inbox.clone());
    let started = relay.start(9).unwrap();
    assert_eq!(started.len(), 1);
    let bytes = encode_vec(started[0].as_ref()).unwrap();
    let GfxPdu::CapabilitiesAdvertise(advertise) = decode::<GfxPdu>(&bytes).unwrap() else {
        panic!("not a CapabilitiesAdvertise");
    };
    let sets: Vec<CapabilitySet> = advertise
        .0
        .iter()
        .map(|raw| raw.parsed().unwrap().unwrap())
        .collect();
    assert_eq!(
        sets,
        [
            CapabilitySet::V10_7 {
                flags: CapabilitiesV107Flags::AVC_DISABLED
                    | CapabilitiesV107Flags::SCALEDMAP_DISABLE
            },
            CapabilitySet::V10_6 {
                flags: CapabilitiesV104Flags::AVC_DISABLED
            },
            CapabilitySet::V10_5 {
                flags: CapabilitiesV104Flags::AVC_DISABLED
            },
            CapabilitySet::V10_4 {
                flags: CapabilitiesV104Flags::AVC_DISABLED
            },
            CapabilitySet::V10_3 {
                flags: ironrdp_egfx::pdu::CapabilitiesV103Flags::AVC_DISABLED
            },
            CapabilitySet::V10_2 {
                flags: CapabilitiesV10Flags::AVC_DISABLED
            },
        ]
    );
    for raw in &advertise.0 {
        assert_ne!(raw.version, CapabilityVersion::V10_1);
        assert_eq!(
            u32::from_le_bytes(raw.data[..4].try_into().unwrap()) & 0x02,
            0,
            "SMALL_CACHE in {:?}",
            raw.version
        );
    }
    assert_eq!(inbox.lock().unwrap().channel_id, Some(9));
    // The relay answers nothing else: no CacheImportOffer, ever.
    let mut c = zgfx::Compressor::new();
    let message = zgfx::wrap_uncompressed_recorded(&encode_vec(&confirm_pdu()).unwrap(), &mut c);
    assert!(relay.process(9, &message).unwrap().is_empty());
}

// --- The GFX stream ---------------------------------------------------------------------------

fn confirm_pdu() -> GfxPdu {
    GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::from(
        &CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::AVC_DISABLED | CapabilitiesV107Flags::SCALEDMAP_DISABLE,
        },
    )))
}

fn reset(width: u32, height: u32) -> GfxPdu {
    GfxPdu::ResetGraphics(ResetGraphicsPdu {
        width,
        height,
        monitors: vec![Monitor {
            left: 0,
            top: 0,
            right: width as i32 - 1,
            bottom: height as i32 - 1,
            flags: MonitorFlags::PRIMARY,
        }],
    })
}

fn create(id: u16, width: u16, height: u16) -> GfxPdu {
    GfxPdu::CreateSurface(CreateSurfacePdu {
        surface_id: id,
        width,
        height,
        pixel_format: PixelFormat::XRgb,
    })
}

fn map(id: u16, x: u32, y: u32) -> GfxPdu {
    GfxPdu::MapSurfaceToOutput(MapSurfaceToOutputPdu {
        surface_id: id,
        output_origin_x: x,
        output_origin_y: y,
    })
}

fn start(frame_id: u32) -> GfxPdu {
    GfxPdu::StartFrame(StartFramePdu {
        timestamp: Timestamp {
            milliseconds: 0,
            seconds: 0,
            minutes: 0,
            hours: 0,
        },
        frame_id,
    })
}

fn end(frame_id: u32) -> GfxPdu {
    GfxPdu::EndFrame(EndFramePdu { frame_id })
}

fn rect(left: u16, top: u16, right: u16, bottom: u16) -> ExclusiveRectangle {
    ExclusiveRectangle {
        left,
        top,
        right,
        bottom,
    }
}

/// A raw (no RLE, no alpha) Planar stream of `w` × `h` pixels of colour `rgb`.
fn planar(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    let n = usize::from(w) * usize::from(h);
    let mut out = vec![0x20];
    for c in rgb {
        out.extend(std::iter::repeat_n(c, n));
    }
    out.push(0);
    out
}

/// A Planar payload of one colour as run-length planes with no alpha, as a desktop's tiles
/// come: each plane's first line a value and a run of it, the lines under it runs of no
/// change. `w` 4 to 16.
fn planar_rle(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    assert!((4..=16).contains(&w));
    let mut out = vec![0x30];
    for c in rgb {
        out.extend([0x10 | (w as u8 - 1), c]);
        out.extend(
            std::iter::repeat_n(w as u8 % 16, usize::from(h) - 1).flat_map(|run| {
                // (A run of 16 is two of 8: a nibble holds 15.)
                if run == 0 {
                    vec![0x08, 0x08]
                } else {
                    vec![run]
                }
            }),
        );
    }
    out
}

fn wire(id: u16, codec: Codec1Type, r: ExclusiveRectangle, data: Vec<u8>) -> GfxPdu {
    GfxPdu::WireToSurface1(WireToSurface1Pdu {
        surface_id: id,
        codec_id: codec,
        pixel_format: PixelFormat::XRgb,
        destination_rectangle: r,
        bitmap_data: data,
    })
}

/// A `WireToSurface2`: one Progressive stream for the surface.
fn wire2(id: u16, context: u32, data: Vec<u8>) -> GfxPdu {
    GfxPdu::WireToSurface2(WireToSurface2Pdu {
        surface_id: id,
        codec_id: Codec2Type::RemoteFxProgressive,
        codec_context_id: context,
        pixel_format: PixelFormat::XRgb,
        bitmap_data: data,
    })
}

/// A `SolidFill` of colour `rgb`, with a fourth byte that isn't forwarded.
fn fill(id: u16, rgb: [u8; 3], rects: Vec<ExclusiveRectangle>) -> GfxPdu {
    GfxPdu::SolidFill(SolidFillPdu {
        surface_id: id,
        fill_pixel: Color {
            b: rgb[2],
            g: rgb[1],
            r: rgb[0],
            xa: 0x7F,
        },
        rectangles: rects,
    })
}

fn points(points: &[(u16, u16)]) -> Vec<Point> {
    points.iter().map(|&(x, y)| Point { x, y }).collect()
}

fn copy(src: u16, r: ExclusiveRectangle, dst: u16, to: &[(u16, u16)]) -> GfxPdu {
    GfxPdu::SurfaceToSurface(SurfaceToSurfacePdu {
        source_surface_id: src,
        destination_surface_id: dst,
        source_rectangle: r,
        destination_points: points(to),
    })
}

/// A `SurfaceToCache`, with a key for the persistent cache, which is never forwarded.
fn store(id: u16, slot: u16, r: ExclusiveRectangle) -> GfxPdu {
    GfxPdu::SurfaceToCache(SurfaceToCachePdu {
        surface_id: id,
        cache_key: 0x0123_4567_89AB_CDEF,
        cache_slot: slot,
        source_rectangle: r,
    })
}

fn paste(slot: u16, id: u16, to: &[(u16, u16)]) -> GfxPdu {
    GfxPdu::CacheToSurface(CacheToSurfacePdu {
        cache_slot: slot,
        surface_id: id,
        destination_points: points(to),
    })
}

fn evict(slot: u16) -> GfxPdu {
    GfxPdu::EvictCacheEntry(EvictCacheEntryPdu { cache_slot: slot })
}

fn delete_context(id: u16, context: u32) -> GfxPdu {
    GfxPdu::DeleteEncodingContext(DeleteEncodingContextPdu {
        surface_id: id,
        codec_context_id: context,
    })
}

/// The ZGFX framings a message may come in.
#[derive(Clone, Copy, Debug)]
enum Framing {
    Uncompressed,
    Compressed,
    /// Over one segment's 65,535 bytes: a multipart message.
    Multipart,
}

/// The server's side of the channel: GFX PDUs into ZGFX messages, with one history.
struct Server {
    zgfx: zgfx::Compressor,
}

impl Server {
    fn new() -> Self {
        Self {
            zgfx: zgfx::Compressor::new(),
        }
    }

    fn message(&mut self, pdus: &[GfxPdu], framing: Framing) -> Vec<u8> {
        let mut bytes = Vec::new();
        for pdu in pdus {
            bytes.extend(encode_vec(pdu).unwrap());
        }
        match framing {
            Framing::Uncompressed => zgfx::wrap_uncompressed_recorded(&bytes, &mut self.zgfx),
            Framing::Compressed | Framing::Multipart => {
                zgfx::compress_and_wrap_egfx(&bytes, &mut self.zgfx, zgfx::CompressionMode::Always)
                    .unwrap()
            }
        }
    }
}

/// The client's side: decodes and translates messages until one breaks.
struct Client {
    zgfx: zgfx::Decompressor,
    scratch: Vec<u8>,
    t: Translator,
    out: Vec<Out>,
}

impl Client {
    fn new() -> Self {
        Self {
            zgfx: zgfx::Decompressor::new(),
            scratch: Vec::new(),
            t: Translator::new(),
            out: Vec::new(),
        }
    }

    fn feed(&mut self, message: &[u8]) -> Result<(), Broken> {
        let pdus = gfx::decode_message(&mut self.zgfx, message, &mut self.scratch)?;
        for pdu in pdus {
            self.t.translate(pdu, &mut self.out)?;
        }
        Ok(())
    }

    fn pdus(&mut self, pdus: Vec<GfxPdu>) -> Result<(), Broken> {
        for pdu in pdus {
            self.t.translate(pdu, &mut self.out)?;
        }
        Ok(())
    }

    fn take(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// [`Translator::take_acks`]'s `FrameAcknowledge`s ([`frame_acks`]), with `timeDiffEDR` 0.
    fn acks(
        &mut self,
        frames_done: u64,
        queue_bytes: u32,
        recorder_ok: bool,
    ) -> Vec<FrameAcknowledgePdu> {
        frame_acks(self.t.take_acks(frames_done, queue_bytes, 0, recorder_ok))
    }
}

/// The `FrameAcknowledge`s of [`Translator::take_acks`]'s PDUs, each of which is followed by its
/// frame's `QoeFrameAcknowledge` and by nothing else (every version a session confirms takes
/// QoE acks).
fn frame_acks(pdus: Vec<GfxPdu>) -> Vec<FrameAcknowledgePdu> {
    let mut acks = Vec::new();
    let mut pdus = pdus.into_iter();
    while let Some(pdu) = pdus.next() {
        let GfxPdu::FrameAcknowledge(ack) = pdu else {
            panic!("{} where a FrameAcknowledge belongs", gfx::pdu_name(&pdu));
        };
        match pdus.next() {
            Some(GfxPdu::QoeFrameAcknowledge(qoe)) => {
                assert_eq!(qoe.frame_id, ack.frame_id, "the QoE ack of the frame acked");
            }
            other => panic!(
                "{:?} after frame {}'s ack, where its QoE ack belongs",
                other.as_ref().map(gfx::pdu_name),
                ack.frame_id
            ),
        }
        acks.push(ack);
    }
    acks
}

fn shown(m: DisplayMessage) -> Out {
    Out::Display(m)
}

/// The stream's start, as the shadow server sends it.
fn opening() -> Vec<GfxPdu> {
    vec![
        confirm_pdu(),
        reset(1024, 768),
        create(0, 1024, 768),
        map(0, 0, 0),
    ]
}

fn opened() -> Vec<Out> {
    vec![
        Out::Opened {
            caps: CapabilityVersion::V10_7,
        },
        shown(DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        }),
        shown(DisplayMessage::Layout {
            width: 1024,
            height: 768,
        }),
        shown(DisplayMessage::CreateSurface {
            surface: 1,
            width: 1024,
            height: 768,
        }),
        shown(DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        }),
    ]
}

fn codec(surface: u16, codec: u64, x: u16, y: u16, w: u16, h: u16, payload: Vec<u8>) -> Out {
    shown(DisplayMessage::Codec(Codec {
        surface,
        codec,
        x,
        y,
        width: w,
        height: h,
        payload,
    }))
}

/// A scripted stream in uncompressed, compressed and multipart ZGFX gives the translation table:
/// the epoch, the layout, surfaces with ids shifted, frames numbered from 1, Planar and
/// Uncompressed, and a reactivation's `ResetGraphics`, `CreateSurface` and map.
#[test]
fn gfx_commands_translate_to_display_messages() {
    for framing in [
        Framing::Uncompressed,
        Framing::Compressed,
        Framing::Multipart,
    ] {
        let mut server = Server::new();
        let mut client = Client::new();
        client.feed(&server.message(&opening(), framing)).unwrap();
        assert_eq!(client.take(), opened(), "{framing:?}");

        // A frame with a whole-screen Planar: frame 1 (the GFX frame is 41).
        // Over 65,535 bytes for a multipart message: 200 × 120 is 72,002.
        let (w, h) = if matches!(framing, Framing::Multipart) {
            (200, 120)
        } else {
            (64, 32)
        };
        let full = planar(w, h, [10, 20, 30]);
        client
            .feed(&server.message(
                &[
                    start(41),
                    wire(0, Codec1Type::Planar, rect(0, 0, w, h), full.clone()),
                    end(41),
                ],
                framing,
            ))
            .unwrap();
        assert_eq!(
            client.take(),
            [
                shown(DisplayMessage::FrameBegin { frame: 1 }),
                codec(1, CODEC_PLANAR, 0, 0, w, h, full),
                shown(DisplayMessage::FrameEnd { frame: 1 }),
            ],
            "{framing:?}"
        );
        // Uncompressed, in two messages: frame 2.
        let pixels = vec![0x7F; 4 * 3 * 4];
        client.feed(&server.message(&[start(42)], framing)).unwrap();
        client
            .feed(&server.message(
                &[
                    wire(
                        0,
                        Codec1Type::Uncompressed,
                        rect(10, 20, 14, 23),
                        pixels.clone(),
                    ),
                    end(42),
                ],
                framing,
            ))
            .unwrap();
        assert_eq!(
            client.take(),
            [
                shown(DisplayMessage::FrameBegin { frame: 2 }),
                codec(1, CODEC_UNCOMPRESSED, 10, 20, 4, 3, pixels),
                shown(DisplayMessage::FrameEnd { frame: 2 }),
            ]
        );
        // A reactivation: ResetGraphics, a new surface and its map, with no CapsConfirm.
        client
            .feed(&server.message(
                &[reset(800, 600), create(1, 800, 600), map(1, 0, 0)],
                framing,
            ))
            .unwrap();
        client
            .feed(&server.message(
                &[
                    start(43),
                    wire(
                        1,
                        Codec1Type::Planar,
                        rect(0, 0, 8, 8),
                        planar(8, 8, [1, 2, 3]),
                    ),
                    end(43),
                ],
                framing,
            ))
            .unwrap();
        assert_eq!(
            client.take(),
            [
                shown(DisplayMessage::Layout {
                    width: 800,
                    height: 600
                }),
                shown(DisplayMessage::CreateSurface {
                    surface: 2,
                    width: 800,
                    height: 600
                }),
                shown(DisplayMessage::MapSurfaceToOutput {
                    surface: 2,
                    x: 0,
                    y: 0
                }),
                shown(DisplayMessage::FrameBegin { frame: 3 }),
                codec(2, CODEC_PLANAR, 0, 0, 8, 8, planar(8, 8, [1, 2, 3])),
                shown(DisplayMessage::FrameEnd { frame: 3 }),
            ]
        );
        // A DeleteSurface, inside a frame.
        client
            .feed(&server.message(
                &[
                    start(44),
                    GfxPdu::DeleteSurface(DeleteSurfacePdu { surface_id: 0 }),
                    end(44),
                ],
                framing,
            ))
            .unwrap();
        assert_eq!(
            client.take(),
            [
                shown(DisplayMessage::FrameBegin { frame: 4 }),
                shown(DisplayMessage::DeleteSurface { surface: 1 }),
                shown(DisplayMessage::FrameEnd { frame: 4 }),
            ]
        );
        assert_eq!(client.t.counts.caps, Some("10.7"));
        assert_eq!(client.t.counts.frames, 4);
        assert_eq!(client.t.counts.forwarded, 4);
        assert_eq!(
            (
                client.t.counts.codec("planar"),
                client.t.counts.codec("uncompressed")
            ),
            (2, 1)
        );
    }
}

/// A host that closes the graphics channel and opens it again (a re-opened graphics pipeline) is
/// followed through the session's DRDYNVC client: the new channel gets a relay of its own, which
/// advertises again; the frame the old channel left unacked is never acked; a frame it left open
/// ends; a re-advertise that waited is answered `started: false`; and the new channel's confirm
/// starts an `Epoch` (`reset`)
/// that drops the old surfaces, after which it draws as the first did. Anything before that
/// confirm is refused, and so is a second graphics channel while one is open.
#[test]
fn gfx_follows_a_reopened_graphics_channel() {
    use ironrdp_svc::SvcProcessor as _;
    let create_request = |id: u8| {
        let mut pdu = vec![0x10, id];
        pdu.extend_from_slice(gfx::CHANNEL_NAME.as_bytes());
        pdu.push(0);
        pdu
    };
    let data = |id: u8, message: Vec<u8>| [vec![0x30, id], message].concat();
    // A Create Response's status, and the GFX PDUs the client sent on the channel after it.
    let answer = |messages: Vec<ironrdp_svc::SvcMessage>, id: u8| -> (u32, Vec<GfxPdu>) {
        let mut bytes = messages.iter().map(|m| m.encode_unframed_pdu().unwrap());
        let response = bytes.next().expect("a Create Response");
        assert_eq!(response[..2], [0x10, id]);
        let status = u32::from_le_bytes(response[2..6].try_into().unwrap());
        let sent = bytes
            .map(|message| {
                assert_eq!(message[..2], [0x30, id]);
                decode::<GfxPdu>(&message[2..]).unwrap()
            })
            .collect();
        (status, sent)
    };
    let advertised = |sent: &[GfxPdu]| {
        assert!(
            matches!(sent, [GfxPdu::CapabilitiesAdvertise(_)]),
            "{:?}",
            sent.iter().map(gfx::pdu_name).collect::<Vec<_>>()
        );
    };
    let frame = |n: u32, rgb: [u8; 3]| {
        vec![
            start(n),
            wire(0, Codec1Type::Planar, rect(0, 0, 4, 4), planar(4, 4, rgb)),
            end(n),
        ]
    };

    let inbox: Arc<Mutex<gfx::Inbox>> = Arc::default();
    let mut client = super::drdynvc(gfx::Relay::new(inbox.clone()), false, None);
    client.process(&[0x50, 0x00, 0x01, 0x00]).unwrap();
    let mut t = Translator::new();
    let mut model = salsa_frame::model::Model::default();
    let mut drain = |t: &mut Translator| {
        let mut out = Vec::new();
        gfx::drain(&inbox, t, &mut out).unwrap();
        model_takes(&mut model, &display(out.clone()), "the re-opened channel");
        out
    };

    let (status, sent) = answer(client.process(&create_request(1)).unwrap(), 1);
    assert_eq!(status, 0);
    advertised(&sent);
    // A second graphics channel while the first is open: NO_LISTENER, and nothing sent.
    let (status, sent) = answer(client.process(&create_request(3)).unwrap(), 3);
    assert_eq!(status, 0xC000_0001);
    assert!(sent.is_empty());
    assert_eq!(inbox.lock().unwrap().channel_id, Some(1));

    let mut server = Server::new();
    for pdus in [opening(), frame(1, [9, 9, 9])] {
        client
            .process(&data(1, server.message(&pdus, Framing::Compressed)))
            .unwrap();
    }
    let mut first = opened();
    first.extend([
        shown(DisplayMessage::FrameBegin { frame: 1 }),
        codec(1, CODEC_PLANAR, 0, 0, 4, 4, planar(4, 4, [9, 9, 9])),
        shown(DisplayMessage::FrameEnd { frame: 1 }),
    ]);
    assert_eq!(drain(&mut t), first);
    assert_eq!(t.unacked(), 1);
    // A re-advertise of ours waits for its confirm, and a frame has drawn, when the host closes
    // the channel: the SWP frame ends with what it drew.
    assert!(t.readvertise(Instant::now()).is_some());
    let mut cut = frame(2, [5, 5, 5]);
    cut.pop();
    client
        .process(&data(1, server.message(&cut, Framing::Compressed)))
        .unwrap();
    client.process(&[0x40, 1]).unwrap();
    assert_eq!(inbox.lock().unwrap().channel_id, None);
    assert_eq!(
        drain(&mut t),
        [
            shown(DisplayMessage::FrameBegin { frame: 2 }),
            codec(1, CODEC_PLANAR, 0, 0, 4, 4, planar(4, 4, [5, 5, 5])),
            Out::EpochAnswer { started: false },
            shown(DisplayMessage::FrameEnd { frame: 2 }),
        ]
    );
    assert_eq!(t.unacked(), 0, "the old channel's frame is never acked");
    assert!(!t.asking());
    assert!(t.take_acks(1, 0, 0, true).is_empty());

    let (status, sent) = answer(client.process(&create_request(2)).unwrap(), 2);
    assert_eq!(status, 0);
    advertised(&sent);
    assert_eq!(inbox.lock().unwrap().channel_id, Some(2));
    // The new channel's own ZGFX history.
    let mut server = Server::new();
    let reopening = vec![
        confirm_pdu(),
        reset(800, 600),
        create(0, 800, 600),
        map(0, 0, 0),
    ];
    for pdus in [reopening, frame(1, [7, 7, 7])] {
        client
            .process(&data(2, server.message(&pdus, Framing::Compressed)))
            .unwrap();
    }
    assert_eq!(
        drain(&mut t),
        [
            shown(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Reset,
            }),
            Out::Confirmed {
                caps: CapabilityVersion::V10_7,
            },
            shown(DisplayMessage::Layout {
                width: 800,
                height: 600,
            }),
            shown(DisplayMessage::CreateSurface {
                surface: 1,
                width: 800,
                height: 600,
            }),
            shown(DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            }),
            shown(DisplayMessage::FrameBegin { frame: 3 }),
            codec(1, CODEC_PLANAR, 0, 0, 4, 4, planar(4, 4, [7, 7, 7])),
            shown(DisplayMessage::FrameEnd { frame: 3 }),
        ]
    );
    let acks = frame_acks(t.take_acks(3, 0, 0, true));
    assert_eq!(
        acks.iter()
            .map(|a| (a.frame_id, a.total_frames_decoded))
            .collect::<Vec<_>>(),
        [(1, 1)]
    );
    assert_eq!(
        (t.counts.epochs, t.counts.resets, t.counts.closed),
        (2, 1, 1)
    );

    // Before the re-opened channel's confirm, anything else is refused; before the first
    // confirm, a close leaves nothing to forget.
    let mut t = Translator::new();
    let mut out = Vec::new();
    t.closed(&mut out);
    assert_eq!(t.counts.closed, 0);
    for pdu in opening() {
        t.translate(pdu, &mut out).unwrap();
    }
    t.closed(&mut out);
    let broken = t.translate(reset(800, 600), &mut out).unwrap_err();
    assert_eq!(broken.code, FailCode::TargetProtocol);
    assert_eq!(
        broken.detail,
        "ResetGraphics before the re-opened channel's CapabilitiesConfirm"
    );
}

/// An ARC reconnect's new connection is a re-opened pipeline to the translator: the old one's
/// owed acks and open frame go, its confirm starts an `Epoch` (`reset`) answered `started: true`
/// when the edge's `NewEpoch` asked for it, and nothing when not; the new pipeline draws as the
/// first did, its acks' `totalFramesDecoded` from 1.
#[test]
fn gfx_takes_an_arc_reconnect_s_new_pipeline_as_an_epoch() {
    let frame = |n: u32, rgb: [u8; 3]| {
        vec![
            start(n),
            wire(0, Codec1Type::Planar, rect(0, 0, 4, 4), planar(4, 4, rgb)),
            end(n),
        ]
    };
    let translate = |t: &mut Translator, pdus: Vec<GfxPdu>| {
        let mut out = Vec::new();
        for pdu in pdus {
            t.translate(pdu, &mut out).unwrap();
        }
        out
    };
    for (asked, asked_later) in [(true, false), (false, false), (false, true)] {
        let mut t = Translator::new();
        assert!(!t.ask_at_confirm(), "no reconnect's confirm waits");
        translate(&mut t, opening());
        translate(&mut t, frame(1, [9, 9, 9]));
        let mut open = frame(2, [5, 5, 5]);
        open.pop();
        translate(&mut t, open);
        assert_eq!(t.unacked(), 1);
        let mut out = Vec::new();
        t.reconnected(asked, &mut out);
        assert_eq!(
            out,
            [shown(DisplayMessage::FrameEnd { frame: 2 })],
            "the open frame ends"
        );
        assert_eq!(t.unacked(), 0, "the old connection's frame is never acked");
        // A `NewEpoch` that comes once the reconnect began, unasked (a non-IDR first frame's).
        if asked_later {
            assert!(t.ask_at_confirm());
        }
        let mut want = vec![
            shown(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Reset,
            }),
            Out::Confirmed {
                caps: CapabilityVersion::V10_7,
            },
        ];
        if asked || asked_later {
            want.push(Out::EpochAnswer { started: true });
        }
        assert_eq!(
            translate(&mut t, vec![confirm_pdu()]),
            want,
            "asked {asked}"
        );
        let drawn = translate(
            &mut t,
            [
                vec![reset(800, 600), create(0, 800, 600), map(0, 0, 0)],
                frame(1, [7, 7, 7]),
            ]
            .concat(),
        );
        assert!(drawn.contains(&codec(1, CODEC_PLANAR, 0, 0, 4, 4, planar(4, 4, [7, 7, 7]))));
        let acks = frame_acks(t.take_acks(3, 0, 0, true));
        assert_eq!(
            acks.iter()
                .map(|a| (a.frame_id, a.total_frames_decoded))
                .collect::<Vec<_>>(),
            [(1, 1)]
        );
        assert_eq!(
            (
                t.counts.epochs,
                t.counts.resets,
                t.counts.closed,
                t.counts.reconnects
            ),
            (2, 1, 0, 1)
        );
        assert_eq!(t.counts.json()["reconnects"], 1);
    }
}

/// A codec payload over 1 MiB (here 2 MiB of Uncompressed, through ZGFX's multipart framing) is
/// forwarded as `CodecPart`s of its first bytes and then its `Codec`, each message within 1 MiB,
/// and `salsa frame`'s model draws it whole; Progressive's, which has no rect, goes the same way.
/// One over 16 MiB is still `target_unsupported`.
#[test]
fn gfx_forwards_a_payload_over_1_mib_in_parts() {
    let (w, h) = (1024u16, 512u16);
    let pixels: Vec<u8> = (0..u32::from(w) * u32::from(h) * 4)
        .map(|i| (i % 253) as u8)
        .collect();
    let mut server = Server::new();
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    let mut feed =
        |client: &mut Client, model: &mut salsa_frame::model::Model, pdus: Vec<GfxPdu>| {
            client
                .feed(&server.message(&pdus, Framing::Multipart))
                .unwrap();
            let messages = display(client.take());
            model_takes(model, &messages, "a payload in parts");
            messages
        };
    feed(&mut client, &mut model, opening());
    let messages = feed(
        &mut client,
        &mut model,
        vec![
            start(1),
            wire(
                0,
                Codec1Type::Uncompressed,
                rect(0, 0, w, h),
                pixels.clone(),
            ),
            end(1),
        ],
    );
    let parts: Vec<&CodecPart> = messages
        .iter()
        .filter_map(|m| match m {
            DisplayMessage::CodecPart(p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(parts.len(), 2);
    assert!(parts.iter().all(|p| p.codec == CODEC_UNCOMPRESSED));
    assert!(messages.iter().all(|m| m.encode().len() <= 1024 * 1024));
    let joined: Vec<u8> = parts
        .iter()
        .flat_map(|p| p.payload.iter().copied())
        .chain(
            messages
                .iter()
                .find_map(|m| match m {
                    DisplayMessage::Codec(c) => Some(c.payload.clone()),
                    _ => None,
                })
                .unwrap(),
        )
        .collect();
    assert!(
        joined == pixels,
        "the parts and the Codec join to the payload"
    );
    assert_eq!(client.t.counts.codec("uncompressed"), 1);
    assert_eq!(client.t.counts.payload_max, pixels.len() as u64);
    let picture = model.picture().unwrap();
    let i = (300 * usize::from(1024u16) + 700) * 4;
    assert_eq!(
        picture.pixels[i..i + 3],
        [pixels[i + 2], pixels[i + 1], pixels[i]]
    );

    // Progressive over 1 MiB: parts of codec 5, then the Codec at the surface's whole rect.
    let messages = feed(
        &mut client,
        &mut model,
        vec![start(2), wire2(0, 1, vec![0x55; 1_500_000]), end(2)],
    );
    let parts = messages
        .iter()
        .filter(|m| matches!(m, DisplayMessage::CodecPart(p) if p.codec == CODEC_PROGRESSIVE))
        .count();
    assert_eq!(parts, 1, "{messages:?}");
}

/// RemoteFX inside GFX: a CAVIDEO payload that parses is forwarded as SWP's
/// `remotefx` at its rect, after one `FramedOnly` for the session; it is never dropped as a
/// repaint, and `salsa frame`'s model draws it.
#[test]
fn gfx_relays_remotefx_after_saying_the_session_is_framed_only() {
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.take();
    let message = super::legacy::tests::remotefx(&[(64, 0, 64, 64)]);
    let cavideo = || {
        wire(
            0,
            Codec1Type::RemoteFx,
            rect(0, 0, 128, 64),
            message.clone(),
        )
    };
    client
        .pdus(vec![
            start(1),
            cavideo(),
            end(1),
            start(2),
            cavideo(),
            end(2),
        ])
        .unwrap();
    let outs = client.take();
    assert!(matches!(outs[0], Out::FramedOnly), "{outs:?}");
    assert_eq!(
        outs.iter().filter(|o| matches!(o, Out::FramedOnly)).count(),
        1
    );
    let messages = display(outs);
    let codecs: Vec<_> = messages
        .iter()
        .filter_map(|m| match m {
            DisplayMessage::Codec(c) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(codecs.len(), 2);
    assert_eq!(
        (
            codecs[0].codec,
            codecs[0].surface,
            codecs[0].x,
            codecs[0].width
        ),
        (salsa_proto::display::CODEC_REMOTEFX, 1, 0, 128)
    );
    assert_eq!(codecs[0].payload, message);
    assert_eq!(client.t.counts.codecs.get("remotefx").map(|c| c.0), Some(2));
}

/// Each of the translator's checks ends the session with its code, and nothing of the failing
/// command is forwarded: what this profile never asks for, and what is broken (a RemoteFX
/// message that doesn't parse among it).
#[test]
fn gfx_rejects_what_it_cannot_forward() {
    use FailCode::{TargetProtocol as P, TargetUnsupported as U};
    let in_frame = |pdu: GfxPdu| vec![start(1), pdu];
    let w = |codec, r, data| wire(0, codec, r, data);
    let raw_caps = |version: CapabilityVersion, flags: u32| {
        GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::new(
            version,
            flags.to_le_bytes().to_vec(),
        )))
    };
    // (what, the PDUs after the opening, the code); `None` opening for the first PDUs.
    let cases: Vec<(&str, bool, Vec<GfxPdu>, FailCode)> = vec![
        // Never asked for under this profile, or another phase's.
        (
            "CacheImportReply",
            true,
            vec![GfxPdu::CacheImportReply(CacheImportReplyPdu {
                cache_slots: vec![1],
            })],
            U,
        ),
        (
            "MapSurfaceToWindow",
            true,
            vec![GfxPdu::MapSurfaceToWindow(MapSurfaceToWindowPdu {
                surface_id: 0,
                window_id: 1,
                mapped_width: 10,
                mapped_height: 10,
            })],
            U,
        ),
        (
            "MapSurfaceToScaledOutput",
            true,
            vec![GfxPdu::MapSurfaceToScaledOutput(
                MapSurfaceToScaledOutputPdu {
                    surface_id: 0,
                    output_origin_x: 0,
                    output_origin_y: 0,
                    target_width: 10,
                    target_height: 10,
                },
            )],
            U,
        ),
        (
            "MapSurfaceToScaledWindow",
            true,
            vec![GfxPdu::MapSurfaceToScaledWindow(
                MapSurfaceToScaledWindowPdu {
                    surface_id: 0,
                    window_id: 1,
                    mapped_width: 10,
                    mapped_height: 10,
                    target_width: 10,
                    target_height: 10,
                },
            )],
            U,
        ),
        (
            "RemoteFX inside GFX",
            true,
            in_frame(w(Codec1Type::RemoteFx, rect(0, 0, 1, 1), vec![0; 4])),
            P,
        ),
        (
            "AVC420",
            true,
            in_frame(w(Codec1Type::Avc420, rect(0, 0, 1, 1), vec![0; 4])),
            U,
        ),
        (
            "AVC444",
            true,
            in_frame(w(Codec1Type::Avc444, rect(0, 0, 1, 1), vec![0; 4])),
            U,
        ),
        (
            "AVC444v2 outside a frame",
            true,
            vec![w(Codec1Type::Avc444v2, rect(0, 0, 1, 1), vec![0; 4])],
            U,
        ),
        // A later confirm is followed, but never inside a frame.
        (
            "a CapabilitiesConfirm inside a frame",
            true,
            vec![start(1), confirm_pdu()],
            P,
        ),
        (
            "a payload over 16 MiB",
            true,
            in_frame(w(
                Codec1Type::Planar,
                rect(0, 0, 1024, 768),
                vec![0x20; gfx::MAX_PAYLOAD + 1],
            )),
            U,
        ),
        // Broken.
        (
            "a confirm of a version not advertised",
            false,
            vec![raw_caps(CapabilityVersion::V10, 0x20)],
            P,
        ),
        (
            "a confirm of V10.1",
            false,
            vec![GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(
                RawCapabilitySet::new(CapabilityVersion::V10_1, vec![0; 16]),
            ))],
            P,
        ),
        (
            "a confirm without AVC_DISABLED",
            false,
            vec![raw_caps(CapabilityVersion::V10_7, 0)],
            P,
        ),
        (
            "anything but a confirm first",
            false,
            vec![reset(10, 10)],
            P,
        ),
        (
            "anything but a ResetGraphics after it",
            false,
            vec![confirm_pdu(), create(0, 10, 10)],
            P,
        ),
        (
            "a ResetGraphics inside a frame",
            true,
            in_frame(reset(10, 10)),
            P,
        ),
        ("a ResetGraphics of 0", true, vec![reset(0, 10)], P),
        ("a ResetGraphics over 8192", true, vec![reset(10, 8193)], P),
        (
            "a ResetGraphics with 17 monitors",
            true,
            vec![GfxPdu::ResetGraphics(ResetGraphicsPdu {
                width: 10,
                height: 10,
                monitors: vec![
                    Monitor {
                        left: 0,
                        top: 0,
                        right: 1,
                        bottom: 1,
                        flags: MonitorFlags::empty(),
                    };
                    17
                ],
            })],
            P,
        ),
        (
            "a CreateSurface with id 65535",
            true,
            vec![create(65535, 1, 1)],
            P,
        ),
        ("a CreateSurface of 0", true, vec![create(1, 0, 1)], P),
        (
            "a CreateSurface over 8192",
            true,
            vec![create(1, 8193, 1)],
            P,
        ),
        (
            "a CreateSurface over the pixel budget",
            true,
            vec![create(1, 8192, 4096)],
            P,
        ),
        (
            "the 257th surface",
            true,
            (1..=256).map(|id| create(id, 1, 1)).collect(),
            P,
        ),
        (
            "a map of a surface that doesn't exist",
            true,
            vec![map(5, 0, 0)],
            P,
        ),
        (
            "a delete of a surface that doesn't exist",
            true,
            vec![GfxPdu::DeleteSurface(DeleteSurfacePdu { surface_id: 5 })],
            P,
        ),
        ("a map beyond 8191", true, vec![map(0, 8192, 0)], P),
        (
            "a StartFrame inside a frame",
            true,
            vec![start(1), start(2)],
            P,
        ),
        (
            "an EndFrame for another frame",
            true,
            vec![start(1), end(2)],
            P,
        ),
        ("an EndFrame outside a frame", true, vec![end(1)], P),
        (
            "an empty rect",
            true,
            in_frame(w(
                Codec1Type::Planar,
                rect(5, 5, 5, 9),
                planar(1, 1, [0; 3]),
            )),
            P,
        ),
        (
            "a rect outside its surface",
            true,
            in_frame(w(
                Codec1Type::Planar,
                rect(1000, 0, 1025, 1),
                planar(1, 1, [0; 3]),
            )),
            P,
        ),
        (
            "a WireToSurface1 on a surface that doesn't exist",
            true,
            in_frame(wire(
                3,
                Codec1Type::Planar,
                rect(0, 0, 1, 1),
                planar(1, 1, [0; 3]),
            )),
            P,
        ),
        (
            "an empty payload",
            true,
            in_frame(w(Codec1Type::Planar, rect(0, 0, 1, 1), Vec::new())),
            P,
        ),
        (
            "an Uncompressed payload of the wrong size",
            true,
            in_frame(w(Codec1Type::Uncompressed, rect(0, 0, 2, 2), vec![0; 15])),
            P,
        ),
        (
            "a client's PDU",
            true,
            vec![GfxPdu::FrameAcknowledge(FrameAcknowledgePdu {
                queue_depth: QueueDepth::Unavailable,
                frame_id: 1,
                total_frames_decoded: 1,
            })],
            P,
        ),
    ];
    for (what, open, pdus, code) in cases {
        let broken = refused(what, open, pdus);
        assert_eq!(broken.code, code, "{what}: {broken:?}");
        if what == "RemoteFX inside GFX" {
            assert!(broken.detail.contains("doesn't parse"), "{broken:?}");
        }
    }

    // A Planar payload must be a bitmap stream of its rect's size, as salsa frame's decoder
    // takes it: IronRDP's reference streams and the shadow server's captures fit their sizes, and
    // no other.
    let testdata = |name: &str| {
        std::fs::read(format!(
            "{}/../../testdata/rdp/planar/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    };
    for (name, w, h) in [
        ("32x64_rgb_raw.bin", 32, 64),
        ("64x24_argb_rle.bin", 64, 24),
        ("64x35_ycocg_rle_ss.bin", 64, 35),
        ("64x64_aycocg_rle.bin", 64, 64),
        ("64x64_ycocg_raw_ss.bin", 64, 64),
        ("64x64_ycocg_rle_ss.bin", 64, 64),
        ("shadow_1024x768_idle.bin", 1024, 768),
        ("shadow_800x600_text.bin", 800, 600),
    ] {
        let payload = testdata(name);
        assert!(gfx::planar_fits(&payload, w, h), "{name} at {w} × {h}");
        assert!(
            !gfx::planar_fits(&payload, w + 1, h),
            "{name} a column wider"
        );
        assert!(!gfx::planar_fits(&payload, w, h + 1), "{name} a row taller");
        assert!(
            !gfx::planar_fits(&payload[..payload.len() / 2], w, h),
            "{name} cut"
        );
    }
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.take();
    let broken = client
        .pdus(vec![
            start(1),
            wire(
                0,
                Codec1Type::Planar,
                rect(0, 0, 4, 4),
                planar(4, 3, [0; 3]),
            ),
        ])
        .unwrap_err();
    assert_eq!(broken.code, P, "{broken:?}");
    assert_eq!(
        client.out.len(),
        0,
        "nothing of a stream that isn't its rect's"
    );

    // A ZGFX segment that doesn't decompress, and a PDU that doesn't decode.
    let mut client = Client::new();
    let broken = client.feed(&[0xE0, 0x05, 1, 2, 3]).unwrap_err();
    assert_eq!(broken.code, P, "{broken:?}");
    let mut c = zgfx::Compressor::new();
    let mut client = Client::new();
    let bytes = encode_vec(&confirm_pdu()).unwrap();
    let broken = client
        .feed(&zgfx::wrap_uncompressed_recorded(
            &bytes[..bytes.len() - 1],
            &mut c,
        ))
        .unwrap_err();
    assert_eq!(broken.code, P, "{broken:?}");
    // The relay queues a broken message, and decodes nothing after it.
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let mut relay = gfx::Relay::new(inbox.clone());
    relay.process(1, &[0xE0, 0x05, 1]).unwrap();
    relay
        .process(
            1,
            &zgfx::wrap_uncompressed(&encode_vec(&confirm_pdu()).unwrap()),
        )
        .unwrap();
    let items = &inbox.lock().unwrap().items;
    assert_eq!(items.len(), 1);
    assert!(matches!(items[0], gfx::Incoming::Broken(_)));
}

/// The last PDU of `pdus` must be refused, after the opening if `open`: its `Broken`, once
/// nothing of it was forwarded and the counts are as they were.
fn refused(what: &str, open: bool, pdus: Vec<GfxPdu>) -> Broken {
    let mut client = Client::new();
    if open {
        client.pdus(opening()).unwrap();
        client.take();
    }
    let (last, before) = pdus.split_last().unwrap();
    client
        .pdus(before.to_vec())
        .unwrap_or_else(|b| panic!("{what}: the prefix broke: {b:?}"));
    let forwarded = client.out.len();
    let counts = client.t.counts.clone();
    let broken = client
        .t
        .translate(last.clone(), &mut client.out)
        .expect_err(what);
    assert_eq!(
        client.out.len(),
        forwarded,
        "{what}: something of it was forwarded"
    );
    assert_eq!(client.t.counts, counts, "{what}: it was counted");
    broken
}

fn scaled(id: u16, x: u32, y: u32, width: u32, height: u32) -> GfxPdu {
    GfxPdu::MapSurfaceToScaledOutput(MapSurfaceToScaledOutputPdu {
        surface_id: id,
        output_origin_x: x,
        output_origin_y: y,
        target_width: width,
        target_height: height,
    })
}

/// Windows Server 2019 and 2022 map their surfaces with
/// `MapSurfaceToScaledOutput` at the surface's own size. That is forwarded exactly as a
/// `MapSurfaceToOutput`, and counted.
#[test]
fn scaled_output_at_the_surfaces_size_maps_the_surface() {
    let mut client = Client::new();
    client
        .pdus(vec![
            confirm_pdu(),
            reset(1024, 768),
            create(0, 1024, 768),
            scaled(0, 0, 0, 1024, 768),
            create(1, 64, 32),
            scaled(1, 100, 200, 64, 32),
        ])
        .unwrap();
    let out = client.take();
    assert_eq!(
        &out[..5],
        &opened()[..],
        "the opening, mapped by a scaled map"
    );
    let mut via_map = Client::new();
    via_map.pdus(opening()).unwrap();
    via_map.take();
    via_map
        .pdus(vec![create(1, 64, 32), map(1, 100, 200)])
        .unwrap();
    let mut via_scaled = Client::new();
    via_scaled.pdus(opening()).unwrap();
    via_scaled.take();
    via_scaled
        .pdus(vec![create(1, 64, 32), scaled(1, 100, 200, 64, 32)])
        .unwrap();
    assert_eq!(via_scaled.take(), via_map.take(), "a scaled map is a map");
    assert_eq!(
        via_scaled.t.counts.command("map_surface_to_scaled_output"),
        1
    );
    assert_eq!(via_map.t.counts.command("map_surface_to_scaled_output"), 0);
    assert_eq!(client.t.counts.command("map_surface_to_scaled_output"), 2);
    assert_eq!(
        client.t.counts.json()["commands"]["map_surface_to_scaled_output"],
        2
    );
    // A surface's own size after it was created again at another one.
    let mut again = Client::new();
    again.pdus(opening()).unwrap();
    again
        .pdus(vec![create(0, 800, 600), scaled(0, 0, 0, 800, 600)])
        .unwrap();
    // The origin's checks are MapSurfaceToOutput's.
    let broken = refused(
        "scaled origin past MAX_COORD",
        true,
        vec![scaled(0, 40_000, 0, 1024, 768)],
    );
    assert_eq!(broken.code, FailCode::TargetProtocol, "{broken:?}");
    assert!(
        broken.detail.contains("MapSurfaceToScaledOutput"),
        "{broken:?}"
    );
    let broken = refused(
        "scaled map of an unknown surface",
        true,
        vec![scaled(7, 0, 0, 1024, 768)],
    );
    assert_eq!(broken.code, FailCode::TargetProtocol, "{broken:?}");
    assert!(
        broken.detail.contains("MapSurfaceToScaledOutput"),
        "{broken:?}"
    );
}

/// A scaled map to any other size is refused as `target_unsupported`,
/// naming both sizes; nothing of it is forwarded or counted.
#[test]
fn scaled_output_to_another_size_is_unsupported() {
    for (w, h) in [(2048, 1536), (1024, 767), (1023, 768), (512, 384), (0, 0)] {
        let broken = refused(
            &format!("scaled to {w}x{h}"),
            true,
            vec![scaled(0, 0, 0, w, h)],
        );
        assert_eq!(broken.code, FailCode::TargetUnsupported, "{broken:?}");
        assert_eq!(
            broken.detail,
            format!(
                "MapSurfaceToScaledOutput of a 1024x768 surface to {w}x{h}: Salsa doesn't scale surfaces"
            )
        );
    }
}

/// A repeated identical Planar is dropped with its frame; a different payload, another rect, a
/// draw in between, a deleted surface or a new session's epoch makes the next one forwarded.
/// ClearCodec, Alpha and Progressive payloads are never dropped, and a fill, a copy onto the
/// surface or a paste makes it forget its repaint.
#[test]
fn gfx_drops_repaints_that_change_nothing() {
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.take();
    let a = planar(4, 4, [1, 1, 1]);
    let b = planar(4, 4, [2, 2, 2]);
    let gfx_frame = std::cell::Cell::new(0u32);
    let frame = |client: &mut Client, pdus: Vec<GfxPdu>| -> bool {
        gfx_frame.set(gfx_frame.get() + 1);
        let mut all = vec![start(gfx_frame.get())];
        all.extend(pdus);
        all.push(end(gfx_frame.get()));
        client.pdus(all).unwrap();
        let out = client.take();
        !out.is_empty()
    };
    let draw =
        |data: &Vec<u8>, x: u16| wire(0, Codec1Type::Planar, rect(x, 0, x + 4, 4), data.clone());
    assert!(frame(&mut client, vec![draw(&a, 0)]), "the first");
    assert!(!frame(&mut client, vec![draw(&a, 0)]), "the same again");
    assert!(!frame(&mut client, vec![draw(&a, 0)]), "and again");
    assert_eq!(client.t.counts.dropped, 2);
    assert!(frame(&mut client, vec![draw(&b, 0)]), "a different payload");
    assert!(frame(&mut client, vec![draw(&b, 4)]), "another rect");
    assert!(
        frame(&mut client, vec![draw(&b, 4), draw(&a, 0)]),
        "a draw in between"
    );
    assert!(!frame(&mut client, vec![draw(&a, 0)]));
    // Another surface's draws don't count.
    client.pdus(vec![create(1, 8, 8)]).unwrap();
    assert!(frame(
        &mut client,
        vec![wire(1, Codec1Type::Planar, rect(0, 0, 4, 4), a.clone())]
    ));
    assert!(!frame(&mut client, vec![draw(&a, 0)]));
    // A deleted surface, made again: its memory is gone.
    client
        .pdus(vec![
            GfxPdu::DeleteSurface(DeleteSurfacePdu { surface_id: 0 }),
            create(0, 1024, 768),
        ])
        .unwrap();
    client.take();
    assert!(frame(&mut client, vec![draw(&a, 0)]), "after a delete");
    // A frame of a dropped repaint and a real draw forwards only the draw.
    gfx_frame.set(gfx_frame.get() + 1);
    let n = gfx_frame.get();
    client
        .pdus(vec![start(n), draw(&a, 0), draw(&b, 8), end(n)])
        .unwrap();
    let out = client.take();
    assert_eq!(out.len(), 3, "{out:?}");
    assert!(matches!(&out[1], Out::Display(DisplayMessage::Codec(c)) if c.x == 8));
    // A new session's epoch remembers nothing.
    let mut fresh = Client::new();
    fresh.pdus(opening()).unwrap();
    fresh.take();
    assert!(frame(&mut fresh, vec![draw(&a, 0)]));

    // ClearCodec and Alpha keep state or aren't looked into, and each Progressive stream
    // carries a frame index: equal payloads are forwarded every time.
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.take();
    for _ in 0..3 {
        for pdu in [
            wire(0, Codec1Type::ClearCodec, rect(0, 0, 4, 4), vec![1, 2, 3]),
            wire(0, Codec1Type::Alpha, rect(0, 0, 4, 4), vec![4, 5, 6]),
            wire2(0, 1, vec![7, 8, 9]),
        ] {
            assert!(frame(&mut client, vec![pdu]), "never dropped");
        }
    }
    assert_eq!(client.t.counts.dropped, 0);
    assert_eq!(client.t.counts.codec("clearcodec"), 3);
    assert_eq!(client.t.counts.codec("alpha"), 3);
    assert_eq!(client.t.counts.codec("progressive"), 3);
    // Whatever else draws on the surface makes the next repaint forwarded: another codec, a
    // fill, a copy onto it, a paste.
    client.pdus(vec![create(1, 8, 8)]).unwrap();
    client.take();
    assert!(frame(&mut client, vec![draw(&a, 0)]));
    assert!(!frame(&mut client, vec![draw(&a, 0)]));
    let others: Vec<(&str, Vec<GfxPdu>)> = vec![
        (
            "ClearCodec",
            vec![wire(0, Codec1Type::ClearCodec, rect(9, 9, 10, 10), vec![1])],
        ),
        (
            "Alpha",
            vec![wire(0, Codec1Type::Alpha, rect(9, 9, 10, 10), vec![1])],
        ),
        ("Progressive", vec![wire2(0, 1, vec![1])]),
        ("a fill", vec![fill(0, [1, 2, 3], vec![rect(0, 0, 1, 1)])]),
        (
            "a copy within it",
            vec![copy(0, rect(0, 0, 2, 2), 0, &[(4, 4)])],
        ),
        (
            "a copy onto it",
            vec![copy(1, rect(0, 0, 2, 2), 0, &[(4, 4)])],
        ),
        (
            "a paste",
            vec![store(1, 3, rect(0, 0, 2, 2)), paste(3, 0, &[(0, 0)])],
        ),
    ];
    for (what, pdus) in others {
        assert!(frame(&mut client, pdus), "{what}");
        assert!(frame(&mut client, vec![draw(&a, 0)]), "after {what}");
        assert!(!frame(&mut client, vec![draw(&a, 0)]), "again after {what}");
    }
    // What reads the surface, or draws nothing, leaves its memory: a copy from it, a cache
    // store, a fill with no rect, a paste with no point.
    let dropped = client.t.counts.dropped;
    assert!(frame(
        &mut client,
        vec![
            copy(0, rect(0, 0, 2, 2), 1, &[(4, 4)]),
            store(0, 4, rect(0, 0, 2, 2)),
            fill(0, [1, 2, 3], vec![]),
            paste(4, 0, &[]),
        ]
    ));
    assert!(!frame(&mut client, vec![draw(&a, 0)]));
    assert_eq!(client.t.counts.dropped, dropped + 1);
}

/// A tile that draws the pixels its rect shows is dropped, wherever it stands in its frame,
/// whatever was drawn elsewhere since and wherever the tiles that drew those pixels lay: a
/// moved window's frame is the tiles of the box around it, most of them pixels the screen
/// has. A payload over part of a tile makes that tile drawn again; a frame of nothing but such
/// repaints forwards nothing.
#[test]
fn gfx_drops_each_tile_that_is_drawn_again_as_it_was() {
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.take();
    let tile = |x: u16, y: u16, c: u8| {
        wire(
            0,
            Codec1Type::Planar,
            rect(x, y, x + 4, y + 4),
            planar(4, 4, [c, c, c]),
        )
    };
    let n = std::cell::Cell::new(0u32);
    // The places of the `Codec`s a frame of `pdus` forwards.
    let frame = |client: &mut Client, pdus: Vec<GfxPdu>| -> Vec<(u16, u16)> {
        n.set(n.get() + 1);
        let mut all = vec![start(n.get())];
        all.extend(pdus);
        all.push(end(n.get()));
        client.pdus(all).unwrap();
        (display(client.take()).iter())
            .filter_map(|m| match m {
                DisplayMessage::Codec(c) => Some((c.x, c.y)),
                _ => None,
            })
            .collect()
    };
    let first = vec![tile(0, 0, 1), tile(4, 0, 2), tile(8, 0, 3), tile(0, 4, 4)];
    assert_eq!(
        frame(&mut client, first.clone()),
        [(0, 0), (4, 0), (8, 0), (0, 4)]
    );
    // The same frame again forwards nothing; with one tile changed, that tile.
    assert_eq!(frame(&mut client, first.clone()), []);
    assert_eq!(client.t.counts.dropped, 1, "a frame of repaints alone");
    let moved = vec![tile(0, 0, 1), tile(4, 0, 9), tile(8, 0, 3), tile(0, 4, 4)];
    assert_eq!(frame(&mut client, moved.clone()), [(4, 0)]);
    assert_eq!(frame(&mut client, moved), []);
    // Back to what it was: the tile is drawn, the others are as they were.
    assert_eq!(frame(&mut client, first.clone()), [(4, 0)]);
    // A payload over parts of two tiles: both are forgotten, and it is remembered itself.
    let over = || {
        wire(
            0,
            Codec1Type::Planar,
            rect(2, 0, 6, 4),
            planar(4, 4, [7, 7, 7]),
        )
    };
    assert_eq!(frame(&mut client, vec![over()]), [(2, 0)]);
    assert_eq!(frame(&mut client, vec![over()]), []);
    assert_eq!(
        frame(&mut client, first.clone()),
        [(0, 0), (4, 0)],
        "the two it drew over, not the two it left"
    );
    assert_eq!(
        frame(&mut client, vec![over()]),
        [(2, 0)],
        "and it was drawn over in turn"
    );
    // The same pixels by the other stateless codec are the same pixels: B, G, R and a byte.
    let raw = |b: u8| {
        wire(
            0,
            Codec1Type::Uncompressed,
            rect(8, 0, 12, 4),
            [b, 3, 3, 0].repeat(4 * 4),
        )
    };
    assert_eq!(frame(&mut client, vec![raw(3)]), []);
    assert_eq!(frame(&mut client, vec![raw(5)]), [(8, 0)]);
    assert_eq!(frame(&mut client, vec![raw(5)]), []);
    assert_eq!(frame(&mut client, vec![tile(8, 0, 3)]), [(8, 0)]);
    // And by the planes' run lengths, as a desktop's tiles come.
    let runs = |c: u8| {
        wire(
            0,
            Codec1Type::Planar,
            rect(8, 0, 12, 4),
            planar_rle(4, 4, [c, c, c]),
        )
    };
    assert_eq!(frame(&mut client, vec![runs(3)]), []);
    assert_eq!(frame(&mut client, vec![runs(8)]), [(8, 0)]);
    assert_eq!(frame(&mut client, vec![tile(8, 0, 8)]), []);
    // A tile laid from another corner, as xrdp lays a moved window's box: the same pixels
    // at other rects.
    let all = |client: &mut Client, c: u8| {
        let big = wire(
            0,
            Codec1Type::Planar,
            rect(0, 0, 12, 8),
            planar(12, 8, [c, c, c]),
        );
        frame(client, vec![big])
    };
    assert_eq!(all(&mut client, 6), [(0, 0)]);
    let shifted = vec![tile(1, 1, 6), tile(5, 1, 6), tile(7, 3, 6)];
    assert_eq!(frame(&mut client, shifted), []);
    assert_eq!(
        frame(&mut client, vec![tile(9, 5, 6)]),
        [(9, 5)],
        "past the big one's edge"
    );
}

/// Whatever tiles are drawn and in whatever order, what the translator forwards draws the
/// picture that every tile would have drawn: 400 frames of one to six tiles from a few
/// payloads at a few places, some over one another, held to `salsa frame`'s model.
#[test]
fn gfx_dropped_tiles_leave_the_picture_every_tile_would_draw() {
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    client.pdus(opening()).unwrap();
    model_takes(&mut model, &display(client.take()), "the opening");
    let (width, _) = {
        let p = model.picture().unwrap();
        (usize::from(p.width), usize::from(p.height))
    };
    // What every tile would have drawn, of the 40 × 40 corner the tiles are in.
    let mut want = vec![[0u8; 3]; 40 * 40];
    let mut seed = 0x2545_f491u32;
    let mut next = |most: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % most
    };
    let (mut drawn, mut forwarded) = (0usize, 0usize);
    for n in 1..=400u32 {
        let mut pdus = vec![start(n)];
        for _ in 0..1 + next(6) {
            // On a grid of 8, or off it by 4 (over its neighbours), 8 or 12 a side.
            let (x, y) = ((next(8) * 4) as u16, (next(8) * 4) as u16);
            let (w, h) = (8 + (next(2) * 4) as u16, 8);
            let c = next(3) as u8 * 100 + 20;
            for j in y..(y + h).min(40) {
                for i in x..(x + w).min(40) {
                    want[usize::from(j) * 40 + usize::from(i)] = [c, c / 2, 255 - c];
                }
            }
            // As planes as they are, or as their run lengths: the same pixels either way.
            let payload = match next(2) {
                0 => planar(w, h, [c, c / 2, 255 - c]),
                _ => planar_rle(w, h, [c, c / 2, 255 - c]),
            };
            pdus.push(wire(
                0,
                Codec1Type::Planar,
                rect(x, y, x + w, y + h),
                payload,
            ));
            drawn += 1;
        }
        pdus.push(end(n));
        client.pdus(pdus).unwrap();
        let messages = display(client.take());
        forwarded += (messages.iter())
            .filter(|m| matches!(m, DisplayMessage::Codec(_)))
            .count();
        model_takes(&mut model, &messages, "a frame");
        let picture = model.picture().unwrap();
        for (at, px) in want.iter().enumerate() {
            let i = ((at / 40) * width + at % 40) * 4;
            assert_eq!(picture.pixels[i..i + 3], *px, "frame {n}, pixel {at}");
        }
    }
    assert!(forwarded < drawn, "{forwarded} of {drawn} tiles forwarded");
    assert!(
        forwarded * 4 > drawn,
        "{forwarded} of {drawn} tiles forwarded"
    );
}

/// The display messages of `outs`.
fn display(outs: Vec<Out>) -> Vec<DisplayMessage> {
    outs.into_iter()
        .filter_map(|out| match out {
            Out::Display(m) => Some(m),
            Out::Opened { .. }
            | Out::Confirmed { .. }
            | Out::EpochAnswer { .. }
            | Out::FramedOnly => None,
        })
        .collect()
}

/// Applies what the translator emitted to `salsa frame`'s model, through SWP's codec as the edge
/// checks it. Every message must pass its rules, except rule 6 for a `Codec` of clearcodec,
/// progressive or alpha, whose payload only its decoder can check.
fn model_takes(model: &mut salsa_frame::model::Model, messages: &[DisplayMessage], what: &str) {
    for m in messages {
        let m = DisplayMessage::decode(&m.encode())
            .unwrap_or_else(|e| panic!("{what}: {m:?} doesn't decode: {e:?}"));
        match model.apply(&m) {
            Ok(_) => {}
            Err(e) if e.rule == 6 => {
                let opaque = matches!(&m, DisplayMessage::Codec(c)
                    if [CODEC_CLEARCODEC, CODEC_PROGRESSIVE, CODEC_ALPHA].contains(&c.codec));
                assert!(opaque, "{what}: salsa frame refused {m:?}: {e:?}");
            }
            Err(e) => panic!("{what}: salsa frame refused {m:?}: {e:?}"),
        }
    }
}

/// The cache's mirror holds what `salsa frame`'s cache holds.
fn mirror_agrees(t: &Translator, model: &salsa_frame::model::Model, what: &str) {
    let (slots, bytes) = model.cache();
    assert_eq!(
        (t.counts.cache_slots, t.counts.cache_bytes),
        (slots as u64, bytes),
        "{what}: the cache's mirror"
    );
}

/// The table, row by row, from a scripted stream in ZGFX: ClearCodec and Alpha as codecs
/// 4 and 6; `WireToSurface2` as codec 5 with its surface's whole rect and no context id; a fill
/// of more than 256 rects split; a copy between surfaces, and one within a surface as a message
/// a point; the cache's three commands, with no key; an eviction of an empty slot, a
/// `DeleteEncodingContext` and commands with no rect or point forwarding nothing; the counts.
#[test]
fn gfx_relays_fills_copies_and_the_cache() {
    let mut server = Server::new();
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    let mut feed = |client: &mut Client, pdus: Vec<GfxPdu>, framing| -> Vec<DisplayMessage> {
        client.feed(&server.message(&pdus, framing)).unwrap();
        let out = display(client.take());
        model_takes(&mut model, &out, "the scripted stream");
        mirror_agrees(&client.t, &model, "the scripted stream");
        out
    };
    let mut open = opening();
    open.push(create(1, 64, 64));
    feed(&mut client, open, Framing::Uncompressed);
    let begin = |n| DisplayMessage::FrameBegin { frame: n };
    let finish = |n| DisplayMessage::FrameEnd { frame: n };
    let message = |out: Out| display(vec![out]).remove(0);

    // The codecs.
    let alpha = vec![0x4C, 0x41, 0, 0, 9, 9];
    let out = feed(
        &mut client,
        vec![
            start(10),
            wire(
                0,
                Codec1Type::ClearCodec,
                rect(10, 20, 74, 52),
                vec![1, 2, 3],
            ),
            wire(0, Codec1Type::Alpha, rect(0, 0, 2, 1), alpha.clone()),
            wire2(1, 7, vec![5; 40]),
            delete_context(1, 7),
            end(10),
        ],
        Framing::Compressed,
    );
    assert_eq!(
        out,
        [
            begin(1),
            message(codec(1, CODEC_CLEARCODEC, 10, 20, 64, 32, vec![1, 2, 3])),
            message(codec(1, CODEC_ALPHA, 0, 0, 2, 1, alpha)),
            // The surface's whole rect, and no codec context id.
            message(codec(2, CODEC_PROGRESSIVE, 0, 0, 64, 64, vec![5; 40])),
            finish(1),
        ]
    );

    // Fills: B, G, R and a dropped byte become R, G, B; 300 rects go 256 a message.
    let many: Vec<ExclusiveRectangle> = (0..300).map(|i| rect(i, i, i + 2, i + 3)).collect();
    let out = feed(
        &mut client,
        vec![
            start(11),
            fill(1, [3, 2, 1], vec![rect(0, 0, 64, 64), rect(4, 5, 6, 8)]),
            fill(0, [30, 20, 10], many),
            fill(0, [9, 9, 9], vec![]),
            end(11),
        ],
        Framing::Compressed,
    );
    let values =
        |from: u16, to: u16| -> Vec<u16> { (from..to).flat_map(|i| [i, i, 2, 3]).collect() };
    assert_eq!(
        out,
        [
            begin(2),
            DisplayMessage::SolidFill {
                surface: 2,
                color: [3, 2, 1],
                rects: vec![0, 0, 64, 64, 4, 5, 2, 3],
            },
            DisplayMessage::SolidFill {
                surface: 1,
                color: [30, 20, 10],
                rects: values(0, 256),
            },
            DisplayMessage::SolidFill {
                surface: 1,
                color: [30, 20, 10],
                rects: values(256, 300),
            },
            finish(2),
        ]
    );

    // Copies: between surfaces in one message (256 points a message); within a surface a
    // message a point, in order, since each reads what the points before it left.
    let to: Vec<(u16, u16)> = (0..300).map(|i| (i, 2 * i)).collect();
    let flat =
        |points: &[(u16, u16)]| -> Vec<u16> { points.iter().flat_map(|&(x, y)| [x, y]).collect() };
    let out = feed(
        &mut client,
        vec![
            start(12),
            copy(1, rect(8, 8, 24, 16), 0, &[(0, 0), (1000, 700)]),
            copy(1, rect(0, 0, 4, 4), 0, &to),
            copy(0, rect(0, 0, 100, 50), 0, &[(10, 10), (20, 20), (0, 5)]),
            copy(0, rect(0, 0, 1, 1), 1, &[]),
            end(12),
        ],
        Framing::Compressed,
    );
    let between = |points: &[(u16, u16)], r: [u16; 4]| DisplayMessage::SurfaceToSurface {
        source: 2,
        rect: r,
        destination: 1,
        points: flat(points),
    };
    let within = |x: u16, y: u16| DisplayMessage::SurfaceToSurface {
        source: 1,
        rect: [0, 0, 100, 50],
        destination: 1,
        points: vec![x, y],
    };
    assert_eq!(
        out,
        [
            begin(3),
            between(&[(0, 0), (1000, 700)], [8, 8, 16, 8]),
            between(&to[..256], [0, 0, 4, 4]),
            between(&to[256..], [0, 0, 4, 4]),
            within(10, 10),
            within(20, 20),
            within(0, 5),
            finish(3),
        ]
    );

    // The cache: a store with no key, pastes (256 points a message), a replaced slot, evictions.
    let out = feed(
        &mut client,
        vec![
            start(13),
            store(0, 5, rect(4, 4, 20, 12)),
            paste(5, 1, &[(0, 0), (48, 56)]),
            paste(5, 0, &to),
            paste(5, 0, &[]),
            store(1, 25_600, rect(0, 0, 64, 64)),
            end(13),
        ],
        Framing::Compressed,
    );
    let pasted = |surface: u16, points: &[(u16, u16)]| DisplayMessage::CacheToSurface {
        slot: 5,
        surface,
        points: flat(points),
    };
    assert_eq!(
        out,
        [
            begin(4),
            DisplayMessage::SurfaceToCache {
                surface: 1,
                slot: 5,
                rect: [4, 4, 16, 8],
            },
            pasted(2, &[(0, 0), (48, 56)]),
            pasted(1, &to[..256]),
            pasted(1, &to[256..]),
            DisplayMessage::SurfaceToCache {
                surface: 2,
                slot: 25_600,
                rect: [0, 0, 64, 64],
            },
            finish(4),
        ]
    );
    assert_eq!(
        (client.t.counts.cache_slots, client.t.counts.cache_bytes),
        (2, 16 * 8 * 4 + 64 * 64 * 4)
    );
    // A store into a filled slot gives the old bitmap's bytes back; an eviction empties the
    // slot; an eviction of an empty slot forwards nothing; and both may come outside a frame.
    let out = feed(
        &mut client,
        vec![
            store(0, 25_600, rect(0, 0, 2, 2)),
            evict(5),
            evict(5),
            evict(77),
        ],
        Framing::Uncompressed,
    );
    assert_eq!(
        out,
        [
            DisplayMessage::SurfaceToCache {
                surface: 1,
                slot: 25_600,
                rect: [0, 0, 2, 2],
            },
            DisplayMessage::EvictCache { slot: 5 },
        ]
    );
    assert_eq!(
        (client.t.counts.cache_slots, client.t.counts.cache_bytes),
        (1, 16)
    );

    // The counts, as the dev stats and the probe's report show them.
    let c = &client.t.counts;
    assert_eq!((c.frames, c.forwarded, c.dropped, c.unframed), (4, 4, 0, 0));
    assert_eq!(
        c.json(),
        serde_json::json!({
            "caps": "10.7",
            "profile": "text",
            "avc": false,
            "h264": {
                "views": 0, "idr": 0, "sps": 0, "codec": null,
                "lc": {"both": 0, "main": 0, "aux": 0},
                "poc_types": {"0": 0, "1": 0, "2": 0},
            },
            "frames": 4,
            "dropped": 0,
            "acked": 0,
            "unacked_max": 4,
            "codecs": {"alpha": 1, "clearcodec": 1, "progressive": 1},
            "codec_bytes": {"alpha": 6, "clearcodec": 3, "progressive": 40},
            "payload_max": 40,
            "commands": {
                "cache_to_surface": 3,
                "delete_encoding_context": 1,
                "evict_cache": 3,
                "solid_fill": 3,
                "surface_to_cache": 3,
                "surface_to_surface": 4,
            },
            "cache": {"slots": 1, "bytes": 16},
            "small_cache": false,
            "unframed": 0,
            "replaced": 0,
            "wire_bytes": 0,
            "epochs": 1,
            "readvertises": 0,
            "resets": 0,
            "unreset": 0,
            "closed": 0,
            "reconnects": 0,
            "clear_resets": 0,
            "queue_depth": {"last": 0, "max": 0},
            "qoe": {"acks": 0, "se_ms": 0, "edr_ms": 0},
            "suppressed": false,
            "suppress_outputs": 0,
        })
    );
}

/// Each of the further checks ends the session with its code, and nothing of the failing
/// command is forwarded or counted: surfaces that don't exist; rects that are empty or outside
/// their surface, and copies and pastes that land outside; slots that aren't slots; a paste from
/// an empty slot; a store past the cache's 100 MiB; empty and oversized codec payloads.
#[test]
fn gfx_checks_fills_copies_and_the_cache() {
    use FailCode::{TargetProtocol as P, TargetUnsupported as U};
    // After the opening (surface 0, 1024 × 768): surface 1 (64 × 64), and slot 9 holding 8 × 8.
    let setup = || vec![create(1, 64, 64), store(1, 9, rect(0, 0, 8, 8))];
    let cases: Vec<(&str, GfxPdu, FailCode)> = vec![
        // A surface that doesn't exist.
        ("a WireToSurface2 on no surface", wire2(5, 1, vec![1]), P),
        (
            "a fill on no surface",
            fill(5, [0; 3], vec![rect(0, 0, 1, 1)]),
            P,
        ),
        (
            "a copy from no surface",
            copy(5, rect(0, 0, 1, 1), 0, &[(0, 0)]),
            P,
        ),
        (
            "a copy to no surface",
            copy(0, rect(0, 0, 1, 1), 5, &[(0, 0)]),
            P,
        ),
        (
            "a copy to no surface, with no point",
            copy(0, rect(0, 0, 1, 1), 5, &[]),
            P,
        ),
        ("a store from no surface", store(5, 1, rect(0, 0, 1, 1)), P),
        ("a paste to no surface", paste(9, 5, &[(0, 0)]), P),
        // Rects that are empty, or lie outside their surface.
        (
            "an empty fill rect",
            fill(1, [0; 3], vec![rect(4, 4, 4, 8)]),
            P,
        ),
        (
            "a fill's second rect outside",
            fill(1, [0; 3], vec![rect(0, 0, 8, 8), rect(60, 60, 65, 64)]),
            P,
        ),
        (
            "a copy's source upside down",
            copy(1, rect(0, 8, 8, 4), 0, &[(0, 0)]),
            P,
        ),
        (
            "a copy's source outside",
            copy(1, rect(60, 0, 65, 4), 0, &[(0, 0)]),
            P,
        ),
        (
            "a copy that lands outside",
            copy(0, rect(0, 0, 100, 100), 1, &[(0, 0)]),
            P,
        ),
        (
            "a copy whose second point lands outside",
            copy(1, rect(0, 0, 8, 8), 1, &[(56, 56), (57, 56)]),
            P,
        ),
        ("an empty store", store(1, 2, rect(8, 8, 8, 8)), P),
        ("a store outside", store(1, 2, rect(0, 60, 4, 65)), P),
        (
            "a paste that lands outside",
            paste(9, 1, &[(0, 0), (56, 57)]),
            P,
        ),
        // Slots.
        ("a store into slot 0", store(1, 0, rect(0, 0, 1, 1)), P),
        (
            "a store into slot 25601",
            store(1, 25_601, rect(0, 0, 1, 1)),
            P,
        ),
        ("a paste from slot 0", paste(0, 1, &[(0, 0)]), P),
        ("a paste from slot 25601", paste(25_601, 1, &[(0, 0)]), P),
        ("an eviction of slot 0", evict(0), P),
        ("an eviction of slot 65535", evict(u16::MAX), P),
        ("a paste from an empty slot", paste(8, 1, &[(0, 0)]), P),
        (
            "a paste from an empty slot, with no point",
            paste(8, 1, &[]),
            P,
        ),
        // Codec payloads.
        (
            "an empty ClearCodec payload",
            wire(1, Codec1Type::ClearCodec, rect(0, 0, 1, 1), vec![]),
            P,
        ),
        (
            "an empty Alpha payload",
            wire(1, Codec1Type::Alpha, rect(0, 0, 1, 1), vec![]),
            P,
        ),
        ("an empty Progressive payload", wire2(1, 1, vec![]), P),
        (
            "a ClearCodec rect outside",
            wire(1, Codec1Type::ClearCodec, rect(0, 0, 65, 1), vec![1]),
            P,
        ),
        (
            "a ClearCodec payload over 16 MiB",
            wire(
                1,
                Codec1Type::ClearCodec,
                rect(0, 0, 1, 1),
                vec![0; gfx::MAX_PAYLOAD + 1],
            ),
            U,
        ),
        (
            "a Progressive payload over 16 MiB",
            wire2(1, 1, vec![0; gfx::MAX_PAYLOAD + 1]),
            U,
        ),
        (
            "a RemoteFX payload that isn't a message",
            wire(1, Codec1Type::RemoteFx, rect(0, 0, 1, 1), vec![1]),
            P,
        ),
    ];
    for (what, pdu, code) in cases {
        // Inside a frame, and outside one.
        for framed in [true, false] {
            let mut pdus = setup();
            if framed {
                pdus.push(start(1));
            }
            pdus.push(pdu.clone());
            let broken = refused(what, true, pdus);
            assert_eq!(broken.code, code, "{what}: {broken:?}");
        }
    }
    // A payload of exactly the cap is forwarded.
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client
        .pdus(vec![wire2(0, 1, vec![0; gfx::MAX_PAYLOAD])])
        .unwrap();
    assert_eq!(client.t.counts.payload_max, gfx::MAX_PAYLOAD as u64);

    // The cache's budget: two 4096 × 3200 bitmaps are 104,857,600 bytes exactly. One byte more
    // is refused; a store into a filled slot counts its old bitmap as gone.
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    let mut pdus = opening();
    pdus.extend([
        create(1, 4096, 3200),
        store(1, 1, rect(0, 0, 4096, 3200)),
        store(1, 2, rect(0, 0, 4096, 3200)),
    ]);
    client.pdus(pdus).unwrap();
    assert_eq!(client.t.counts.cache_bytes, gfx::MAX_CACHE_BYTES);
    let before = client.out.len();
    let broken = client
        .pdus(vec![store(0, 3, rect(0, 0, 1, 1))])
        .expect_err("past the budget");
    assert_eq!(broken.code, P, "{broken:?}");
    assert!(broken.detail.contains("104857600"), "{broken:?}");
    assert_eq!(client.out.len(), before);
    assert_eq!(
        (client.t.counts.cache_slots, client.t.counts.cache_bytes),
        (2, gfx::MAX_CACHE_BYTES)
    );
    client
        .pdus(vec![
            store(1, 2, rect(0, 0, 4096, 3200)),
            store(1, 2, rect(0, 0, 4096, 3199)),
            store(0, 3, rect(0, 0, 1024, 4)),
        ])
        .unwrap();
    assert_eq!(client.t.counts.cache_bytes, gfx::MAX_CACHE_BYTES);
    client
        .pdus(vec![store(0, 4, rect(0, 0, 1, 1))])
        .expect_err("past the budget again");
    // An eviction makes room, and the mirror agrees with salsa frame's cache throughout.
    client
        .pdus(vec![evict(3), store(0, 4, rect(0, 0, 1, 1))])
        .unwrap();
    model_takes(&mut model, &display(client.take()), "the budget");
    mirror_agrees(&client.t, &model, "the budget");
    assert_eq!(
        (client.t.counts.cache_slots, client.t.counts.cache_bytes),
        (3, gfx::MAX_CACHE_BYTES - 4096 * 4 + 4)
    );
}

/// An agent's session advertises `SMALL_CACHE` in every set that carries it (all but
/// V10.3), its re-advertise too, and holds the server to 4,096 slots and 16 MB from a confirm of
/// such a set. A confirm of V10.3, which can't carry it, keeps the full cache.
#[test]
fn gfx_agent_session_advertises_and_holds_small_cache() {
    const P: FailCode = FailCode::TargetProtocol;
    // The sets: the Text profile's, with SMALL_CACHE where it fits.
    let sets = gfx::advertised_with(salsa_ipc::GfxProfile::Text, true);
    let plain = gfx::advertised();
    assert_eq!(sets.len(), plain.len());
    for (set, plain) in sets.iter().zip(&plain) {
        assert_eq!(set.version(), plain.version());
        let raw = RawCapabilitySet::from(set);
        let flags = u32::from_le_bytes(raw.data[..4].try_into().unwrap());
        let plain_flags =
            u32::from_le_bytes(RawCapabilitySet::from(plain).data[..4].try_into().unwrap());
        let small = set.version() != CapabilityVersion::V10_3;
        assert_eq!(gfx::carries_small_cache(set.version()), small);
        assert_eq!(flags, plain_flags | if small { 0x02 } else { 0 }, "{set:?}");
    }
    // A person's session never asks for it.
    assert_eq!(
        gfx::advertised_with(salsa_ipc::GfxProfile::Text, false),
        plain
    );
    // The relay sends them when the channel starts.
    let mut relay = gfx::Relay::new(Arc::default()).with_small_cache(true);
    let started = relay.start(9).unwrap();
    let bytes = encode_vec(started[0].as_ref()).unwrap();
    let GfxPdu::CapabilitiesAdvertise(advertise) = decode::<GfxPdu>(&bytes).unwrap() else {
        panic!("not a CapabilitiesAdvertise");
    };
    let parsed: Vec<CapabilitySet> = advertise
        .0
        .iter()
        .map(|raw| raw.parsed().unwrap().unwrap())
        .collect();
    assert_eq!(parsed, sets);

    let agent = || {
        let mut client = Client::new();
        client.t = Translator::new().with_small_cache(true);
        client
    };
    // Slots: 4,096 is the last.
    let mut client = agent();
    client.pdus(opening()).unwrap();
    assert!(client.t.counts.small_cache);
    assert_eq!(
        client.t.cache_limit(),
        (gfx::SMALL_CACHE_SLOTS, gfx::SMALL_CACHE_BYTES)
    );
    client.pdus(vec![store(0, 4096, rect(0, 0, 1, 1))]).unwrap();
    for pdu in [
        store(0, 4097, rect(0, 0, 1, 1)),
        evict(4097),
        GfxPdu::CacheToSurface(CacheToSurfacePdu {
            cache_slot: 4097,
            surface_id: 0,
            destination_points: vec![Point { x: 0, y: 0 }],
        }),
    ] {
        let mut client = agent();
        client.pdus(opening()).unwrap();
        let broken = client.pdus(vec![pdu.clone()]).expect_err("slot 4097");
        assert_eq!(broken.code, P, "{pdu:?}: {broken:?}");
        assert!(broken.detail.contains("4097"), "{broken:?}");
    }
    // Bytes: a 2048 × 2048 bitmap is 16 MB exactly; one byte more is refused.
    let mut client = agent();
    let mut pdus = opening();
    pdus.extend([create(1, 2048, 2048), store(1, 1, rect(0, 0, 2048, 2048))]);
    client.pdus(pdus).unwrap();
    assert_eq!(client.t.counts.cache_bytes, gfx::SMALL_CACHE_BYTES);
    let broken = client
        .pdus(vec![store(0, 2, rect(0, 0, 1, 1))])
        .expect_err("past 16 MB");
    assert_eq!(broken.code, P, "{broken:?}");
    assert!(broken.detail.contains("16777216"), "{broken:?}");
    // Its re-advertise asks for it again.
    let mut client = agent();
    client.pdus(opening()).unwrap();
    let Some(GfxPdu::CapabilitiesAdvertise(again)) = client.t.readvertise(Instant::now()) else {
        panic!("no re-advertise");
    };
    let again: Vec<CapabilitySet> = again
        .0
        .iter()
        .map(|raw| raw.parsed().unwrap().unwrap())
        .collect();
    assert_eq!(again, sets);

    // A confirm of V10.3: the full cache.
    let mut client = agent();
    let mut pdus = opening();
    pdus[0] = GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::from(
        &CapabilitySet::V10_3 {
            flags: ironrdp_egfx::pdu::CapabilitiesV103Flags::AVC_DISABLED,
        },
    )));
    client.pdus(pdus).unwrap();
    assert!(!client.t.counts.small_cache);
    assert_eq!(
        client.t.cache_limit(),
        (gfx::MAX_CACHE_SLOT, gfx::MAX_CACHE_BYTES)
    );
    client.pdus(vec![store(0, 4097, rect(0, 0, 1, 1))]).unwrap();
    // And a person's session keeps the full cache whatever it confirms.
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    assert!(!client.t.counts.small_cache);
    client
        .pdus(vec![store(0, 25_600, rect(0, 0, 1, 1))])
        .unwrap();
}

/// A `CreateSurface` for an id that exists replaces the surface: a
/// `DeleteSurface`, then the `CreateSurface`. The budgets count the new size, the surface's
/// repaint memory is cleared, and `replaced` counts it.
#[test]
fn gfx_replaces_a_surface_created_again() {
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    client.pdus(opening()).unwrap();
    let a = planar(4, 4, [1, 1, 1]);
    let draw = |x: u16| wire(0, Codec1Type::Planar, rect(x, 0, x + 4, 4), a.clone());
    client.pdus(vec![start(1), draw(1000), end(1)]).unwrap();
    model_takes(&mut model, &display(client.take()), "the opening");
    // Outside a frame.
    client.pdus(vec![create(0, 800, 600)]).unwrap();
    let out = display(client.take());
    assert_eq!(
        out,
        [
            DisplayMessage::DeleteSurface { surface: 1 },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 800,
                height: 600,
            },
        ]
    );
    model_takes(&mut model, &out, "the replacement");
    assert_eq!(client.t.counts.replaced, 1);
    // The surface is the new one: what fitted the old size doesn't fit it.
    let broken = client
        .pdus(vec![start(2), draw(1000)])
        .expect_err("outside the new surface");
    assert_eq!(broken.code, FailCode::TargetProtocol, "{broken:?}");

    // Its repaint memory is cleared: the new surface is black, so the same payload draws again.
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    client.pdus(opening()).unwrap();
    client.pdus(vec![start(1), draw(0), end(1)]).unwrap();
    client.pdus(vec![start(2), draw(0), end(2)]).unwrap();
    assert_eq!(client.t.counts.dropped, 1, "a repaint");
    // Inside a frame: the replacement is part of the frame.
    client
        .pdus(vec![start(3), create(0, 1024, 768), draw(0), end(3)])
        .unwrap();
    let out = display(client.take());
    assert_eq!(
        out[out.len() - 5..],
        [
            DisplayMessage::FrameBegin { frame: 2 },
            DisplayMessage::DeleteSurface { surface: 1 },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 1024,
                height: 768,
            },
            display(vec![codec(1, CODEC_PLANAR, 0, 0, 4, 4, a.clone())]).remove(0),
            DisplayMessage::FrameEnd { frame: 2 },
        ]
    );
    model_takes(&mut model, &out, "a replacement inside a frame");
    assert_eq!(client.t.counts.dropped, 1);

    // The budgets count the new size. Surface 1 takes all but 1024 × 768 of the pixel budget.
    client.pdus(vec![create(1, 8192, 4000)]).unwrap();
    for (w, h) in [(1, 1), (1024, 768), (8, 8)] {
        client.pdus(vec![create(0, w, h)]).unwrap();
    }
    let before = client.out.len();
    let broken = client
        .pdus(vec![create(0, 1025, 768)])
        .expect_err("past the pixel budget");
    assert_eq!(broken.code, FailCode::TargetProtocol, "{broken:?}");
    assert_eq!(client.out.len(), before, "nothing of it was forwarded");
    assert_eq!(client.t.counts.replaced, 4);
    // The surface it would have replaced is still there, as it was.
    client
        .pdus(vec![
            create(1, 8192, 4000),
            wire(0, Codec1Type::Planar, rect(4, 4, 8, 8), a.clone()),
        ])
        .unwrap();
    model_takes(&mut model, &display(client.take()), "the budgets");
    // A 256th surface, replaced: no 257th.
    let mut client = Client::new();
    let mut pdus = opening();
    pdus.extend((1..=255).map(|id| create(id, 1, 1)));
    pdus.extend([create(255, 2, 2), create(0, 2, 2)]);
    client.pdus(pdus).unwrap();
    assert_eq!(client.t.counts.replaced, 2);
    client
        .pdus(vec![create(256, 1, 1)])
        .expect_err("a 257th surface");
}

/// A drawing command outside a GFX frame is drawn, as FreeRDP's client draws it:
/// an SWP frame of its own, with no ack owed. Cache stores and evictions go bare.
/// `unframed` counts them.
#[test]
fn gfx_frames_what_is_drawn_outside_a_frame() {
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    let mut pdus = opening();
    pdus.push(create(1, 64, 64));
    client.pdus(pdus).unwrap();
    model_takes(&mut model, &display(client.take()), "the opening");
    let a = planar(4, 4, [1, 1, 1]);
    let draw = || wire(0, Codec1Type::Planar, rect(0, 0, 4, 4), a.clone());
    // Each drawing command, outside a frame: (the PDU, the messages between its frame's ends).
    let drawn: Vec<(GfxPdu, usize)> = vec![
        (draw(), 1),
        (
            wire(0, Codec1Type::ClearCodec, rect(0, 0, 4, 4), vec![1]),
            1,
        ),
        (wire(0, Codec1Type::Alpha, rect(0, 0, 4, 4), vec![1]), 1),
        (wire2(1, 3, vec![1, 2]), 1),
        (fill(0, [1, 2, 3], vec![rect(0, 0, 9, 9)]), 1),
        (copy(0, rect(0, 0, 9, 9), 1, &[(1, 1), (2, 2)]), 1),
        // Within a surface: a message a point, in one frame.
        (copy(0, rect(0, 0, 9, 9), 0, &[(1, 1), (2, 2)]), 2),
    ];
    let mut frames = 0;
    for (pdu, messages) in drawn {
        client.pdus(vec![pdu.clone()]).unwrap();
        let out = display(client.take());
        frames += 1;
        assert_eq!(out.len(), messages + 2, "{pdu:?}: {out:?}");
        assert_eq!(out[0], DisplayMessage::FrameBegin { frame: frames });
        assert_eq!(
            out[out.len() - 1],
            DisplayMessage::FrameEnd { frame: frames }
        );
        model_takes(&mut model, &out, "outside a frame");
        assert_eq!(client.t.counts.unframed, frames);
    }
    // A store and an eviction aren't drawing: bare, in no frame. A paste is.
    client
        .pdus(vec![
            store(0, 2, rect(0, 0, 4, 4)),
            paste(2, 1, &[(8, 8)]),
            evict(2),
        ])
        .unwrap();
    let out = display(client.take());
    frames += 1;
    assert_eq!(
        out,
        [
            DisplayMessage::SurfaceToCache {
                surface: 1,
                slot: 2,
                rect: [0, 0, 4, 4],
            },
            DisplayMessage::FrameBegin { frame: frames },
            DisplayMessage::CacheToSurface {
                slot: 2,
                surface: 2,
                points: vec![8, 8],
            },
            DisplayMessage::FrameEnd { frame: frames },
            DisplayMessage::EvictCache { slot: 2 },
        ]
    );
    model_takes(&mut model, &out, "the cache outside a frame");
    // What forwards nothing gets no frame: a repaint that changes nothing, a fill with no rect,
    // a copy with no point, a DeleteEncodingContext.
    client.pdus(vec![draw()]).unwrap();
    let out = display(client.take());
    assert_eq!(out.len(), 3);
    model_takes(&mut model, &out, "a draw after the fill");
    frames += 1;
    client
        .pdus(vec![
            draw(),
            fill(0, [0; 3], vec![]),
            copy(0, rect(0, 0, 1, 1), 1, &[]),
            delete_context(1, 3),
        ])
        .unwrap();
    assert_eq!(client.take(), []);
    let c = client.t.counts.clone();
    assert_eq!(
        (c.unframed, c.forwarded, c.frames, c.dropped),
        (frames, frames, 0, 0)
    );
    // No GFX frame is behind them: no ack is owed, whatever salsa frame has composed.
    assert_eq!(client.t.unacked(), 0);
    assert!(client.acks(u64::MAX, 0, true).is_empty());
    // A GFX frame after them takes the next SWP frame, and its ack waits for that one.
    client
        .pdus(vec![
            start(40),
            fill(0, [5, 5, 5], vec![rect(0, 0, 2, 2)]),
            end(40),
        ])
        .unwrap();
    let out = display(client.take());
    assert_eq!(out[0], DisplayMessage::FrameBegin { frame: frames + 1 });
    model_takes(&mut model, &out, "a frame after them");
    assert!(client.acks(frames, 0, true).is_empty());
    let acks = client.acks(frames + 1, 0, true);
    assert_eq!(
        acks.iter()
            .map(|a| (a.frame_id, a.total_frames_decoded))
            .collect::<Vec<_>>(),
        [(40, 1)]
    );
    assert_eq!(client.t.counts.unframed, frames);
    assert_eq!(model.frames, frames + 1);
}

/// One ack per GFX frame, in order: a forwarded frame once `FramesDone` covers it and the
/// recorder is below its hold, a dropped one once the frames before it are acked;
/// `totalFramesDecoded` counts them, `queueDepth` is 0, and `SUSPEND` is never sent.
#[test]
fn gfx_acks_follow_salsa_frame() {
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    let a = planar(4, 4, [1, 1, 1]);
    let draw = |data: &Vec<u8>| wire(0, Codec1Type::Planar, rect(0, 0, 4, 4), data.clone());
    // GFX frames 100 (forwarded, SWP 1), 101 (dropped), 102 (forwarded, SWP 2), 103 (dropped).
    for (id, pdus) in [
        (100, vec![draw(&a)]),
        (101, vec![draw(&a)]),
        (102, vec![draw(&planar(4, 4, [9, 9, 9]))]),
        (103, vec![]),
    ] {
        let mut all = vec![start(id)];
        all.extend(pdus);
        all.push(end(id));
        client.pdus(all).unwrap();
    }
    assert_eq!(client.t.unacked(), 4);
    assert_eq!(client.t.counts.unacked_max, 4);
    // Nothing before salsa frame composed SWP frame 1; nothing while the recorder holds.
    assert!(client.acks(0, 0, true).is_empty());
    assert!(client.acks(1, 0, false).is_empty());
    // Frame 1 composed: 100, then the dropped 101; 102 waits for frame 2.
    let acks = client.acks(1, 0, true);
    assert_eq!(
        acks.iter()
            .map(|a| (a.frame_id, a.total_frames_decoded))
            .collect::<Vec<_>>(),
        [(100, 1), (101, 2)]
    );
    let acks = client.acks(2, 0, true);
    assert_eq!(
        acks.iter()
            .map(|a| (a.frame_id, a.total_frames_decoded))
            .collect::<Vec<_>>(),
        [(102, 3), (103, 4)]
    );
    for ack in &acks {
        assert_eq!(ack.queue_depth, QueueDepth::Unavailable);
        let bytes = encode_vec(&GfxPdu::FrameAcknowledge(ack.clone())).unwrap();
        // queueDepth on the wire: 0, never 0xFFFFFFFF.
        assert_eq!(&bytes[8..12], &[0, 0, 0, 0]);
    }
    assert!(client.acks(9, 0, true).is_empty(), "one per frame");
    assert_eq!(client.t.counts.acked, 4);
    // A dropped frame waits behind a forwarded one that isn't composed yet.
    for (id, pdus) in [(104, vec![draw(&a)]), (105, vec![])] {
        let mut all = vec![start(id)];
        all.extend(pdus);
        all.push(end(id));
        client.pdus(all).unwrap();
    }
    assert!(client.acks(2, 0, true).is_empty());
    let acks = client.acks(3, 0, true);
    assert_eq!(
        acks.iter().map(|a| a.frame_id).collect::<Vec<_>>(),
        [104, 105]
    );
}

/// A deterministic xorshift.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// A valid stream: the opening and some frames, as PDU lists, one list per DVC message. Its
/// frames hold Planar and Uncompressed draws, opaque payloads for ClearCodec, Alpha and
/// Progressive, fills, copies within and between surfaces, and the cache's commands; some
/// messages draw outside any frame, and some make a surface again.
fn valid_stream(rng: &mut Rng) -> Vec<Vec<GfxPdu>> {
    let mut messages = vec![opening()];
    let mut surfaces = vec![(0u16, 1024u16, 768u16)];
    // Filled slots, with their bitmaps' sizes.
    let mut slots: Vec<(u16, u16, u16)> = Vec::new();
    for f in 0..(2 + rng.below(6) as u32) {
        // One message in six draws outside a frame.
        let framed = rng.below(6) != 0;
        let mut pdus = Vec::new();
        if framed {
            pdus.push(start(f + 10));
        }
        if rng.below(4) == 0 {
            let id = surfaces.len() as u16;
            let (w, h) = (1 + rng.below(64) as u16, 1 + rng.below(64) as u16);
            pdus.push(create(id, w, h));
            pdus.push(map(id, rng.below(1000) as u32, rng.below(700) as u32));
            surfaces.push((id, w, h));
        } else if rng.below(12) == 0 {
            // A surface made again, at another size.
            let at = rng.below(surfaces.len() as u64) as usize;
            let (w, h) = (20 + rng.below(64) as u16, 20 + rng.below(64) as u16);
            surfaces[at] = (surfaces[at].0, w, h);
            pdus.push(create(surfaces[at].0, w, h));
        }
        for _ in 0..rng.below(5) {
            let (id, sw, sh) = surfaces[rng.below(surfaces.len() as u64) as usize];
            let (x, y) = (
                rng.below(u64::from(sw)) as u16,
                rng.below(u64::from(sh)) as u16,
            );
            let (w, h) = (
                1 + rng.below(u64::from(sw - x).min(16)) as u16,
                1 + rng.below(u64::from(sh - y).min(16)) as u16,
            );
            let r = rect(x, y, x + w, y + h);
            let junk = |rng: &mut Rng| -> Vec<u8> {
                (0..1 + rng.below(40)).map(|_| rng.next() as u8).collect()
            };
            // A point where a w × h bitmap fits a surface, if it fits at all.
            let fits = |rng: &mut Rng, (_, dw, dh): (u16, u16, u16), w: u16, h: u16| {
                (w <= dw && h <= dh).then(|| {
                    (
                        rng.below(u64::from(dw - w) + 1) as u16,
                        rng.below(u64::from(dh - h) + 1) as u16,
                    )
                })
            };
            match rng.below(12) {
                0 | 1 => {
                    let c = rng.next() as u8;
                    pdus.push(wire(
                        id,
                        Codec1Type::Planar,
                        r,
                        planar(w, h, [c, c / 2, c / 3]),
                    ));
                }
                2 => {
                    let len = usize::from(w) * usize::from(h) * 4;
                    let px: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                    pdus.push(wire(id, Codec1Type::Uncompressed, r, px));
                }
                3 => pdus.push(wire(id, Codec1Type::ClearCodec, r, junk(rng))),
                4 => {
                    // A valid raw Alpha stream for the rect, or junk.
                    let data = if rng.below(2) == 0 {
                        let mut data = vec![0x4C, 0x41, 0, 0];
                        data.extend(std::iter::repeat_n(0x80, usize::from(w) * usize::from(h)));
                        data
                    } else {
                        junk(rng)
                    };
                    pdus.push(wire(id, Codec1Type::Alpha, r, data));
                }
                5 => pdus.push(wire2(id, rng.below(4) as u32, junk(rng))),
                6 => {
                    let n = rng.below(4) as usize;
                    let c = rng.next() as u8;
                    pdus.push(fill(id, [c, c / 2, c / 3], vec![r; n]));
                }
                7 | 8 => {
                    // Within the surface, or onto another.
                    let dst = if rng.below(2) == 0 {
                        (id, sw, sh)
                    } else {
                        surfaces[rng.below(surfaces.len() as u64) as usize]
                    };
                    let to: Vec<(u16, u16)> = (0..rng.below(4))
                        .filter_map(|_| fits(rng, dst, w, h))
                        .collect();
                    pdus.push(copy(id, r, dst.0, &to));
                }
                9 => {
                    let slot = 1 + rng.below(6) as u16;
                    slots.retain(|s| s.0 != slot);
                    slots.push((slot, w, h));
                    pdus.push(store(id, slot, r));
                }
                10 if !slots.is_empty() => {
                    let (slot, bw, bh) = slots[rng.below(slots.len() as u64) as usize];
                    let to: Vec<(u16, u16)> = (0..1 + rng.below(3))
                        .filter_map(|_| fits(rng, (id, sw, sh), bw, bh))
                        .collect();
                    pdus.push(paste(slot, id, &to));
                }
                _ => {
                    // A filled slot, or one that may be empty.
                    let slot = 1 + rng.below(8) as u16;
                    slots.retain(|s| s.0 != slot);
                    pdus.push(evict(slot));
                    if rng.below(2) == 0 {
                        pdus.push(delete_context(id, rng.below(4) as u32));
                    }
                }
            }
        }
        if framed {
            pdus.push(end(f + 10));
        }
        messages.push(pdus);
    }
    messages
}

/// A PDU with one field changed at random: ids, slots, rects, points, frames, codecs and sizes,
/// never a Planar payload's pixels.
fn mutate_pdu(rng: &mut Rng, pdu: &mut GfxPdu) {
    let bump = |rng: &mut Rng, v: u16| match rng.below(4) {
        0 => 0,
        1 => u16::MAX,
        2 => v.wrapping_add(1 + rng.below(3) as u16),
        _ => rng.next() as u16,
    };
    let bump_rect = |rng: &mut Rng, r: &mut ExclusiveRectangle| match rng.below(4) {
        0 => r.left = bump(rng, r.left),
        1 => r.top = bump(rng, r.top),
        2 => r.right = bump(rng, r.right),
        _ => r.bottom = bump(rng, r.bottom),
    };
    let bump_points = |rng: &mut Rng, points: &mut Vec<Point>| {
        if points.is_empty() || rng.below(4) == 0 {
            points.push(Point {
                x: rng.next() as u16 % 1100,
                y: rng.next() as u16 % 800,
            });
        } else {
            let at = rng.below(points.len() as u64) as usize;
            if rng.below(2) == 0 {
                points[at].x = bump(rng, points[at].x);
            } else {
                points[at].y = bump(rng, points[at].y);
            }
        }
    };
    match pdu {
        GfxPdu::CreateSurface(c) => match rng.below(3) {
            0 => c.surface_id = bump(rng, c.surface_id),
            1 => c.width = bump(rng, c.width),
            _ => c.height = bump(rng, c.height),
        },
        GfxPdu::MapSurfaceToOutput(m) => match rng.below(3) {
            0 => m.surface_id = bump(rng, m.surface_id),
            1 => m.output_origin_x = rng.next() as u32 % 9000,
            _ => m.output_origin_y = rng.next() as u32 % 9000,
        },
        GfxPdu::StartFrame(s) => s.frame_id = rng.next() as u32 % 20,
        GfxPdu::EndFrame(e) => e.frame_id = rng.next() as u32 % 20,
        GfxPdu::ResetGraphics(r) => match rng.below(2) {
            0 => r.width = rng.next() as u32 % 9000,
            _ => r.height = rng.next() as u32 % 9000,
        },
        GfxPdu::WireToSurface1(w) => match rng.below(6) {
            0 => w.surface_id = bump(rng, w.surface_id),
            1 => w.destination_rectangle.left = bump(rng, w.destination_rectangle.left),
            2 => w.destination_rectangle.right = bump(rng, w.destination_rectangle.right),
            3 => w.destination_rectangle.bottom = bump(rng, w.destination_rectangle.bottom),
            4 => {
                w.codec_id = [
                    Codec1Type::ClearCodec,
                    Codec1Type::Avc420,
                    Codec1Type::Alpha,
                    Codec1Type::RemoteFx,
                    Codec1Type::Planar,
                ][rng.below(5) as usize]
            }
            _ => {
                if w.codec_id == Codec1Type::Uncompressed {
                    let len = w.bitmap_data.len();
                    w.bitmap_data
                        .truncate(len.saturating_sub(1 + rng.below(8) as usize));
                } else {
                    w.bitmap_data.clear();
                }
            }
        },
        GfxPdu::WireToSurface2(w) => match rng.below(2) {
            0 => w.surface_id = bump(rng, w.surface_id),
            _ => w.bitmap_data.clear(),
        },
        GfxPdu::SolidFill(f) => match rng.below(3) {
            0 => f.surface_id = bump(rng, f.surface_id),
            1 if !f.rectangles.is_empty() => {
                let at = rng.below(f.rectangles.len() as u64) as usize;
                bump_rect(rng, &mut f.rectangles[at]);
            }
            _ => f.rectangles.push(rect(0, 0, bump(rng, 8), bump(rng, 8))),
        },
        GfxPdu::SurfaceToSurface(c) => match rng.below(4) {
            0 => c.source_surface_id = bump(rng, c.source_surface_id),
            1 => c.destination_surface_id = bump(rng, c.destination_surface_id),
            2 => bump_rect(rng, &mut c.source_rectangle),
            _ => bump_points(rng, &mut c.destination_points),
        },
        GfxPdu::SurfaceToCache(c) => match rng.below(3) {
            0 => c.surface_id = bump(rng, c.surface_id),
            1 => c.cache_slot = bump(rng, c.cache_slot),
            _ => bump_rect(rng, &mut c.source_rectangle),
        },
        GfxPdu::CacheToSurface(c) => match rng.below(3) {
            0 => c.surface_id = bump(rng, c.surface_id),
            1 => c.cache_slot = bump(rng, c.cache_slot),
            _ => bump_points(rng, &mut c.destination_points),
        },
        GfxPdu::EvictCacheEntry(e) => e.cache_slot = bump(rng, e.cache_slot),
        _ => {}
    }
}

/// At least 5,000 valid streams with random mutations (fields, truncations, order, ZGFX bytes),
/// from fixed seeds, in a debug build: none panics, and every
/// message the translator emits passes `salsa frame`'s model, but for rule 6 on a clearcodec,
/// progressive or alpha payload, since what it can't forward ends the session first. The cache's
/// mirror agrees with the model's cache after every message.
#[test]
fn gfx_translation_fuzz_smoke() {
    let started = std::time::Instant::now();
    let mut cases = 0;
    // What the streams exercised: each must be among them, forwarded.
    let mut seen = GfxCounts::default();
    for seed in 1..=5200u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut messages = valid_stream(&mut rng);
        // Field mutations, and order.
        for _ in 0..rng.below(3) {
            let m = rng.below(messages.len() as u64) as usize;
            if messages[m].is_empty() {
                continue;
            }
            let p = rng.below(messages[m].len() as u64) as usize;
            match rng.below(4) {
                0 | 1 => mutate_pdu(&mut rng, &mut messages[m][p]),
                2 => {
                    let q = rng.below(messages[m].len() as u64) as usize;
                    messages[m].swap(p, q);
                }
                _ => {
                    messages[m].remove(p);
                }
            }
        }
        if rng.below(8) == 0 {
            let a = rng.below(messages.len() as u64) as usize;
            let b = rng.below(messages.len() as u64) as usize;
            messages.swap(a, b);
        }
        // Encode, then byte mutations: truncations, and the ZGFX framing's bytes.
        let mut server = Server::new();
        let framing = [Framing::Uncompressed, Framing::Compressed][rng.below(2) as usize];
        let mut wire_messages: Vec<Vec<u8>> = messages
            .iter()
            .map(|pdus| server.message(pdus, framing))
            .collect();
        for _ in 0..rng.below(2) {
            let m = rng.below(wire_messages.len() as u64) as usize;
            let bytes = &mut wire_messages[m];
            match rng.below(3) {
                0 => {
                    let len = bytes.len();
                    bytes.truncate(rng.below(len as u64) as usize);
                }
                // The descriptor and the compression flags.
                1 if !bytes.is_empty() => {
                    let i = rng.below(bytes.len().min(2) as u64) as usize;
                    bytes[i] ^= 1 << rng.below(8);
                }
                _ => {
                    if bytes.len() > 10 {
                        let i = 2 + rng.below(8) as usize;
                        bytes[i] = rng.next() as u8;
                    }
                }
            }
        }
        let mut client = Client::new();
        let mut model = salsa_frame::model::Model::default();
        let what = format!("seed {seed}");
        for bytes in &wire_messages {
            let fed = client.feed(bytes);
            model_takes(&mut model, &display(client.take()), &what);
            mirror_agrees(&client.t, &model, &what);
            if fed.is_err() {
                break;
            }
        }
        let c = &client.t.counts;
        for (name, (n, bytes)) in &c.codecs {
            let total = seen.codecs.entry(name).or_default();
            total.0 += n;
            total.1 += bytes;
        }
        for (name, n) in &c.commands {
            *seen.commands.entry(name).or_default() += n;
        }
        seen.unframed += c.unframed;
        seen.replaced += c.replaced;
        seen.forwarded += c.forwarded;
        cases += 1;
    }
    assert!(cases >= 5000);
    // The new PDUs were among them, many times each.
    for codec in [
        "planar",
        "uncompressed",
        "clearcodec",
        "alpha",
        "progressive",
    ] {
        assert!(seen.codec(codec) > 500, "{codec}: {seen:?}");
    }
    for command in [
        "solid_fill",
        "surface_to_surface",
        "surface_to_cache",
        "cache_to_surface",
        "evict_cache",
        "delete_encoding_context",
    ] {
        assert!(seen.command(command) > 500, "{command}: {seen:?}");
    }
    assert!(seen.unframed > 500 && seen.replaced > 100, "{seen:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{cases} cases took {:?}",
        started.elapsed()
    );
}

// --- Recorded graphics streams -------------------------------------------------------------------

fn gfx_testdata(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../testdata/rdp/gfx/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A recording through the code a session runs: one ZGFX history, the translator, and `salsa
/// frame`'s model. Its display messages, the translator, the model, and why it stopped early.
fn replay(
    recording: &[u8],
) -> (
    Vec<DisplayMessage>,
    Translator,
    salsa_frame::model::Model,
    Option<Broken>,
) {
    let mut client = Client::new();
    let mut model = salsa_frame::model::Model::default();
    let mut all = Vec::new();
    let mut broken = None;
    for message in sgfx::read(recording).expect("a recording") {
        let fed = client.feed(message);
        for m in display(client.take()) {
            model
                .apply(&m)
                .unwrap_or_else(|e| panic!("salsa frame refused {m:?}: {e:?}"));
            all.push(m);
        }
        if let Err(b) = fed {
            broken = Some(b);
            break;
        }
    }
    (all, client.t, model, broken)
}

/// A stream recorded through the relay's tap and read back gives the same display messages,
/// whatever its ZGFX framing; a session's relay has no tap; nothing after a broken message is
/// recorded; and a reader refuses a wrong first line, a bad length and a file cut inside a record.
#[test]
fn gfx_recording_replays_to_the_same_messages() {
    let stream: Vec<Vec<GfxPdu>> = vec![
        opening(),
        vec![
            start(1),
            wire(
                0,
                Codec1Type::Planar,
                rect(0, 0, 4, 4),
                planar(4, 4, [9, 8, 7]),
            ),
            fill(0, [1, 2, 3], vec![rect(8, 8, 16, 16)]),
            store(0, 3, rect(8, 8, 16, 16)),
            end(1),
        ],
        // Outside a frame, and a repaint that is dropped.
        vec![paste(3, 0, &[(100, 100), (200, 200)])],
        vec![
            start(2),
            copy(0, rect(0, 0, 16, 16), 0, &[(32, 32), (40, 40)]),
            end(2),
        ],
        vec![evict(3)],
    ];
    for framing in [Framing::Uncompressed, Framing::Compressed] {
        let mut server = Server::new();
        let wire_messages: Vec<Vec<u8>> = stream
            .iter()
            .map(|pdus| server.message(pdus, framing))
            .collect();
        // Live: through the relay, with a tap that records.
        let recording = Arc::new(Mutex::new(Some(sgfx::Writer::new(Vec::new()).unwrap())));
        let tap = {
            let recording = recording.clone();
            Box::new(move |message: &[u8]| {
                let mut writer = recording.lock().unwrap();
                writer.as_mut().unwrap().record(message).unwrap();
            })
        };
        let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
        let mut relay = gfx::Relay::tapped(inbox.clone(), tap);
        let mut translator = Translator::new();
        let mut live = Vec::new();
        for message in &wire_messages {
            relay.process(1, message).unwrap();
            gfx::drain(&inbox, &mut translator, &mut live).unwrap();
        }
        let live = display(live);
        assert!(live.len() > 12, "{live:?}");
        let recording = recording.lock().unwrap().take().unwrap().finish().unwrap();
        // The file: the first line, then each message as the server sent it, before ZGFX.
        assert_eq!(&recording[..12], b"salsa-gfx 1\n");
        let recorded = sgfx::read(&recording).unwrap();
        assert_eq!(recorded.len(), wire_messages.len());
        for (recorded, sent) in recorded.iter().zip(&wire_messages) {
            assert_eq!(recorded, sent);
        }
        assert_eq!(
            recording.len(),
            12 + wire_messages.iter().map(|m| 4 + m.len()).sum::<usize>()
        );
        // Replayed: the same display messages, the same counts but for the wire's bytes.
        let (replayed, t, model, broken) = replay(&recording);
        assert_eq!(broken, None);
        assert_eq!(replayed, live, "{framing:?}");
        let mut counts = translator.counts.clone();
        counts.wire_bytes = 0;
        assert_eq!(t.counts, counts);
        assert_eq!(model.frames, 3);
    }

    // A session's relay has no tap, and the probe's records nothing after a message that broke.
    let seen = Arc::new(Mutex::new(Vec::<usize>::new()));
    let tap = {
        let seen = seen.clone();
        Box::new(move |message: &[u8]| seen.lock().unwrap().push(message.len()))
    };
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let mut relay = gfx::Relay::tapped(inbox.clone(), tap);
    let good = zgfx::wrap_uncompressed(&encode_vec(&confirm_pdu()).unwrap());
    relay.process(1, &good).unwrap();
    relay.process(1, &[0xE0, 0x05, 1]).unwrap();
    relay.process(1, &good).unwrap();
    // The broken message itself is recorded: a replay ends where the probe did.
    assert_eq!(*seen.lock().unwrap(), [good.len(), 3]);

    // What a reader refuses.
    let mut file = sgfx::Writer::new(Vec::new()).unwrap();
    file.record(&[1, 2, 3]).unwrap();
    file.record(&[4]).unwrap();
    let file = file.finish().unwrap();
    assert_eq!(sgfx::read(&file).unwrap(), [&[1u8, 2, 3][..], &[4][..]]);
    assert_eq!(sgfx::read(b"salsa-gfx 1\n").unwrap().len(), 0);
    let mut wrong = file.clone();
    wrong[10] = b'2';
    let mut zero = b"salsa-gfx 1\n".to_vec();
    zero.extend(0u32.to_le_bytes());
    let mut huge = b"salsa-gfx 1\n".to_vec();
    huge.extend((sgfx::MAX_RECORD as u32 + 1).to_le_bytes());
    huge.extend([0; 8]);
    let refused: [(&str, &[u8]); 8] = [
        ("an empty file", b""),
        ("a wrong first line", &wrong),
        ("a first line cut short", b"salsa-gfx 1"),
        ("a record of no bytes", &zero),
        ("a record over 16 MiB", &huge),
        ("a file cut inside a record", &file[..file.len() - 1]),
        ("a file cut inside the first record", &file[..12 + 5]),
        ("a file cut inside a length", &file[..file.len() - 3]),
    ];
    for (what, bytes) in refused {
        assert!(sgfx::read(bytes).is_err(), "{what}");
    }
    // A writer takes what a reader takes.
    let mut writer = sgfx::Writer::new(Vec::new()).unwrap();
    assert!(writer.record(&[]).is_err());
}

/// The Windows fixture's stream: five messages, each wrapped with
/// `zgfx::wrap_uncompressed`, around IronRDP's captures from Windows Server 2025.
fn windows_fixture() -> Vec<u8> {
    let haven = |name: &str| gfx_testdata(&format!("haven/{name}.bin"));
    let mut frame = encode_vec(&start(1)).unwrap();
    for name in [
        "wts1_64x32_taskbar_strip",
        "wts1_64x64_clearcodec_tile",
        "wts1_576x128_nscodec_subregion",
    ] {
        frame.extend(haven(name));
    }
    frame.extend(encode_vec(&end(1)).unwrap());
    let messages = [
        encode_vec(&confirm_pdu()).unwrap(),
        encode_vec(&reset(1280, 800)).unwrap(),
        haven("create_surface_1280x800_context"),
        encode_vec(&map(0, 0, 0)).unwrap(),
        frame,
    ];
    let mut file = sgfx::Writer::new(Vec::new()).unwrap();
    for message in messages {
        file.record(&zgfx::wrap_uncompressed(&message)).unwrap();
    }
    file.finish().unwrap()
}

/// Building the stream from `testdata/rdp/gfx/haven/` gives the committed fixture's
/// bytes, and the five captures are IronRDP's, by their SHA-256s. Replayed, the fixture gives
/// Windows' three ClearCodec payloads and the picture FreeRDP's decoders agree on.
/// `SALSA_WRITE_FIXTURES=1` writes the fixture instead of comparing it (testdata's README).
#[test]
fn gfx_fixture_windows_clearcodec_is_current() {
    for (name, sha256) in [
        (
            "create_surface_1280x800_context",
            "35277d088bdc8dd25b1067e30ad31411271463bf8f09aa68d76e3f57812f7c27",
        ),
        (
            "wts1_64x32_taskbar_strip",
            "e55b9dcf82769c295a35c3a6f3366d8d05a2873fd5cfabcde9163ef760e1d81c",
        ),
        (
            "wts1_64x64_clearcodec_tile",
            "5b72854bf5c3b3ddcfb7b94e5d9aa2c45afe405ff5a80d56007b1c0e03871d41",
        ),
        (
            "wts1_576x128_nscodec_subregion",
            "7f955f264847d911db1781cf6e3edf32ad1c6077b04afe4de9f35f8eca7894ca",
        ),
        (
            "wts1_8x4_micro_tile",
            "f9af8056a9d51094e8725c358967e22673ec4824332a1050b599cc176703cf80",
        ),
    ] {
        let file = gfx_testdata(&format!("haven/{name}.bin"));
        assert_eq!(salsa_ipc::hex(&Sha256::digest(&file)), sha256, "{name}");
    }
    let built = windows_fixture();
    let path = format!(
        "{}/../../testdata/rdp/gfx/windows-clearcodec.sgfx",
        env!("CARGO_MANIFEST_DIR")
    );
    if std::env::var_os("SALSA_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, &built).unwrap();
    }
    assert!(
        gfx_testdata("windows-clearcodec.sgfx") == built,
        "testdata/rdp/gfx/windows-clearcodec.sgfx isn't what its captures build"
    );
    // The surface is Windows' own CreateSurface: surface 0, 1280 × 800, ARGB.
    let (messages, t, model, broken) = replay(&built);
    assert_eq!(broken, None);
    assert_eq!(sgfx::read(&built).unwrap().len(), 5);
    assert_eq!(
        messages[..4],
        [
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: 1280,
                height: 800,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 1280,
                height: 800,
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            },
        ]
    );
    assert_eq!(t.counts.codec("clearcodec"), 3);
    assert_eq!(t.counts.codecs.len(), 1);
    assert_eq!((t.counts.frames, t.counts.forwarded), (1, 1));
    assert_eq!(
        salsa_frame::picture_json(&model),
        serde_json::json!({
            "width": 1280,
            "height": 800,
            "sha256": "03ab3e3927b9610e2b3586f4795479af616d1305fc6fdf3741d1704d5dbc3090",
        })
    );
}

/// The compositor fixture: GFX PDUs that exercise everything the browser's
/// compositor does, built from code (deterministic), then each message wrapped in ZGFX's
/// uncompressed framing.
fn compositor_fixture() -> Vec<u8> {
    use ironrdp_graphics::clearcodec::ClearCodecEncoder;
    use ironrdp_graphics::rdp6::{BitmapStreamEncoder, RgbChannels};
    // A pattern of `w` × `h` pixels, `[r, g, b]` each from `seed`.
    let pattern = |w: u16, h: u16, seed: u8| -> Vec<[u8; 3]> {
        (0..u32::from(w) * u32::from(h))
            .map(|i| {
                let (x, y) = ((i % u32::from(w)) as u8, (i / u32::from(w)) as u8);
                [
                    x.wrapping_mul(7).wrapping_add(seed),
                    y.wrapping_mul(13).wrapping_add(seed / 2),
                    (x ^ y).wrapping_mul(29).wrapping_add(seed.wrapping_mul(3)),
                ]
            })
            .collect()
    };
    let bgrx =
        |px: &[[u8; 3]]| -> Vec<u8> { px.iter().flat_map(|p| [p[2], p[1], p[0], 0xFF]).collect() };
    let planar = |w: u16, h: u16, seed: u8| -> Vec<u8> {
        let rgb: Vec<u8> = pattern(w, h, seed).concat();
        let mut dst = vec![0; usize::from(w) * usize::from(h) * 4 + 64];
        let n = BitmapStreamEncoder::new(usize::from(w), usize::from(h))
            .encode_bitmap::<RgbChannels>(&rgb, &mut dst, true)
            .unwrap();
        dst.truncate(n);
        dst
    };
    let mut clear = ClearCodecEncoder::new();
    let clearcodec = clear.encode(&bgrx(&pattern(24, 16, 90)), 24, 16);
    // Alpha: "LA", uncompressed, then 4 × 2 opacities.
    let alpha = [&[0x4C, 0x41, 0, 0][..], &[0x80; 8]].concat();
    let progressive = gfx_testdata("shadow-progressive-first.bin");
    let delete = |id: u16| GfxPdu::DeleteSurface(DeleteSurfacePdu { surface_id: id });

    let mut messages: Vec<Vec<GfxPdu>> = vec![
        vec![confirm_pdu()],
        // An output of 400 × 300, and three surfaces that overlap: 0 (320 × 200, Progressive's)
        // at (0, 0), 1 (96 × 64) at (280, 150), 2 (64 × 64) at (300, 180).
        vec![
            reset(400, 300),
            create(0, 320, 200),
            create(1, 96, 64),
            create(2, 64, 64),
            map(0, 0, 0),
            map(1, 280, 150),
            map(2, 300, 180),
        ],
        // Frame 1: every codec.
        vec![
            start(1),
            wire2(0, 1, progressive),
            wire(
                1,
                Codec1Type::Uncompressed,
                rect(2, 3, 18, 11),
                bgrx(&pattern(16, 8, 10)),
            ),
            wire(
                1,
                Codec1Type::Planar,
                rect(40, 20, 72, 44),
                planar(32, 24, 50),
            ),
            wire(1, Codec1Type::ClearCodec, rect(60, 40, 84, 56), clearcodec),
            wire(
                2,
                Codec1Type::Planar,
                rect(0, 0, 64, 64),
                planar(64, 64, 120),
            ),
            wire(2, Codec1Type::Alpha, rect(8, 8, 12, 10), alpha),
            end(1),
        ],
        // Frame 2: fills; copies between surfaces and within one, overlapping; the cache: a
        // store, a store into the filled slot, pastes at several points, and an eviction; and
        // surface 0 placed again, which brings it to the top.
        vec![
            start(2),
            fill(
                1,
                [200, 30, 40],
                vec![rect(0, 0, 10, 10), rect(80, 50, 96, 64)],
            ),
            fill(2, [10, 220, 90], vec![rect(30, 30, 40, 64)]),
            copy(2, rect(0, 0, 16, 16), 1, &[(4, 40), (24, 44)]),
            copy(1, rect(0, 0, 48, 32), 1, &[(8, 6)]),
            store(1, 1, rect(40, 20, 56, 36)),
            store(2, 1, rect(0, 0, 24, 12)),
            store(1, 2, rect(0, 0, 8, 8)),
            paste(1, 2, &[(0, 50), (30, 0), (40, 40)]),
            paste(2, 1, &[(88, 0)]),
            evict(2),
            map(0, 10, 20),
            end(2),
        ],
        // Drawing outside a frame: the adapter wraps it in a frame of its own.
        vec![fill(0, [255, 255, 0], vec![rect(300, 0, 320, 20)])],
        // Frame 3: surface 2 deleted, and created again at another size, filled and placed.
        vec![start(3), delete(2), end(3)],
        vec![
            create(2, 48, 40),
            start(4),
            fill(2, [70, 80, 90], vec![rect(0, 0, 48, 40)]),
            paste(1, 2, &[(1, 1)]),
            map(2, 340, 250),
            end(4),
        ],
        // A second ResetGraphics, to a smaller output: the surfaces, their places and the
        // cache stay.
        vec![reset(352, 240)],
        vec![
            start(5),
            fill(1, [1, 2, 3], vec![rect(0, 0, 4, 4)]),
            paste(1, 1, &[(60, 30)]),
            end(5),
        ],
    ];
    let mut file = sgfx::Writer::new(Vec::new()).unwrap();
    for pdus in messages.drain(..) {
        let mut message = Vec::new();
        for pdu in pdus {
            message.extend(encode_vec(&pdu).unwrap());
        }
        file.record(&zgfx::wrap_uncompressed(&message)).unwrap();
    }
    file.finish().unwrap()
}

/// Building the compositor fixture gives the committed file's bytes, and its
/// replay through the translator and `salsa frame`'s model keeps every rule and shows each of the
/// commands and codecs it is there for. `SALSA_WRITE_FIXTURES=1` writes it.
#[test]
fn gfx_fixture_compositor_is_current() {
    let built = compositor_fixture();
    let path = format!(
        "{}/../../testdata/rdp/gfx/compositor.sgfx",
        env!("CARGO_MANIFEST_DIR")
    );
    if std::env::var_os("SALSA_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, &built).unwrap();
    }
    assert!(
        gfx_testdata("compositor.sgfx") == built,
        "testdata/rdp/gfx/compositor.sgfx isn't what its code builds"
    );
    let (messages, t, model, broken) = replay(&built);
    assert_eq!(broken, None);
    for codec in [
        "uncompressed",
        "planar",
        "clearcodec",
        "alpha",
        "progressive",
    ] {
        assert!(t.counts.codec(codec) >= 1, "no {codec}: {:?}", t.counts);
    }
    for command in [
        "solid_fill",
        "surface_to_surface",
        "surface_to_cache",
        "cache_to_surface",
        "evict_cache",
    ] {
        assert!(
            t.counts.command(command) >= 1,
            "no {command}: {:?}",
            t.counts
        );
    }
    let count = |f: &dyn Fn(&DisplayMessage) -> bool| messages.iter().filter(|m| f(m)).count();
    assert_eq!(count(&|m| matches!(m, DisplayMessage::Layout { .. })), 2);
    assert_eq!(
        count(&|m| matches!(m, DisplayMessage::DeleteSurface { surface: 3 })),
        1
    );
    assert_eq!(
        count(&|m| matches!(m, DisplayMessage::CreateSurface { surface: 3, .. })),
        2,
        "surface 2 is created again"
    );
    assert_eq!(
        count(&|m| matches!(m, DisplayMessage::MapSurfaceToOutput { surface: 1, .. })),
        2,
        "surface 0 is placed again"
    );
    // Copies within a surface, overlapping, and a store into a filled slot.
    assert!(messages.iter().any(|m| matches!(
        m,
        DisplayMessage::SurfaceToSurface {
            source: 2,
            destination: 2,
            ..
        }
    )));
    assert_eq!(
        count(&|m| matches!(m, DisplayMessage::SurfaceToCache { slot: 1, .. })),
        2
    );
    // Frames 1 to 5, and the one around the drawing outside a frame.
    assert_eq!(count(&|m| matches!(m, DisplayMessage::FrameEnd { .. })), 6);
    let picture = model.picture().unwrap();
    assert_eq!((picture.width, picture.height), (352, 240));
}

/// The PSNR in dB of two RGB pictures of one size, over every channel.
fn psnr(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len(), "the pictures' sizes");
    let sum: f64 = a
        .iter()
        .zip(b)
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum();
    if sum == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (255.0f64.powi(2) / (sum / a.len() as f64)).log10()
}

/// `shadow-progressive.sgfx`, about a second of FreeRDP's shadow server sending Progressive at
/// 320 × 200, through `decode_message`, the translator and `salsa frame`'s model: it replays
/// without an error, as Progressive alone, to a picture within 45 dB of the X screen it showed.
#[test]
fn gfx_shadow_progressive_recording_replays() {
    let recording = gfx_testdata("shadow-progressive.sgfx");
    let screen = gfx_testdata("shadow-progressive.rgb");
    let (messages, t, model, broken) = replay(&recording);
    assert_eq!(broken, None);
    assert!(t.counts.codec("progressive") >= 10, "{:?}", t.counts);
    assert_eq!(t.counts.codecs.len(), 1, "{:?}", t.counts);
    assert_eq!(t.counts.commands.len(), 0, "{:?}", t.counts);
    assert_eq!(t.counts.dropped, 0);
    assert!(messages.iter().all(|m| match m {
        DisplayMessage::Codec(c) =>
            c.codec == CODEC_PROGRESSIVE && (c.x, c.y, c.width, c.height) == (0, 0, 320, 200),
        _ => true,
    }));
    // The first payload is the one salsa frame's own tests decode.
    let first = messages
        .iter()
        .find_map(|m| match m {
            DisplayMessage::Codec(c) => Some(c.payload.clone()),
            _ => None,
        })
        .unwrap();
    assert!(first == gfx_testdata("shadow-progressive-first.bin"));
    let picture = model.picture().unwrap();
    assert_eq!((picture.width, picture.height), (320, 200));
    let rgb = picture.rgb();
    let db = psnr(&rgb, &screen);
    assert!(db >= 45.0, "{db:.2} dB from the X screen, want at least 45");
    assert!(model.progressive_ms.json()["n"].as_u64().unwrap() >= 10);
}

/// `server2025-epoch.sgfx`, Windows Server 2025 confirming a re-advertise with no reset:
/// it replays to its end, the confirm counted as no reset and the next ClearCodec payload
/// given `FLAG_CACHE_RESET`, to the picture the probe drew live. Without that flag, `salsa frame`
/// refuses a ClearCodec payload after the confirm.
#[test]
fn gfx_server2025_confirm_without_a_reset_replays() {
    let (messages, t, model, broken) = replay(&gfx_testdata("server2025-epoch.sgfx"));
    assert_eq!(broken, None);
    assert_eq!(
        (t.counts.epochs, t.counts.unreset, t.counts.clear_resets),
        (1, 1, 1)
    );
    assert!(t.counts.codec("clearcodec") >= 50, "{:?}", t.counts);
    let reset = messages
        .iter()
        .filter(|m| {
            matches!(m, DisplayMessage::Codec(c)
                if c.codec == CODEC_CLEARCODEC && c.payload[0] & 0x04 != 0)
        })
        .count();
    assert_eq!(reset, 1);
    assert_eq!(
        salsa_frame::picture_json(&model)["sha256"],
        "e5dd8adf7476bfbe5f58987c19b686083307ed4b952c3164e03e8cde0433499c"
    );
}

// --- The cursor and input ----------------------------------------------------------------------

fn bitmap(w: u16, h: u16, hot: (u16, u16), fill: u8) -> Pointer {
    Pointer::Bitmap(Arc::new(ironrdp_graphics::pointer::DecodedPointer {
        width: w,
        height: h,
        hotspot_x: hot.0,
        hotspot_y: hot.1,
        bitmap_data: vec![fill; usize::from(w) * usize::from(h) * 4],
    }))
}

/// A bitmap's RGBA and hot spot; hidden as 0 × 0; the default as `DEFAULT_ARROW`, the same
/// bytes every time, as is a bitmap over 256 on a side; hidden then a bitmap in one PDU sends only
/// the bitmap; a repeat sends nothing.
#[test]
fn rdp_pointer_shapes_become_cursor_shapes() {
    let arrow = cursor::default_arrow();
    assert_eq!((arrow.hot_x, arrow.hot_y), (0, 0));
    assert!(arrow.width <= 32 && arrow.height <= 32);
    assert_eq!(arrow, cursor::default_arrow(), "the same bytes every time");
    // Black inside, a white outline, clear around.
    let px = |x: usize, y: usize| &arrow.pixels[(y * usize::from(arrow.width) + x) * 4..][..4];
    assert_eq!(px(0, 0), [255, 255, 255, 255]);
    assert_eq!(px(1, 3), [0, 0, 0, 255]);
    assert_eq!(px(11, 0), [0, 0, 0, 0]);

    let mut c = Cursor::default();
    let shape = c.update(&bitmap(9, 16, (4, 8), 0x80)).unwrap();
    assert_eq!(
        shape,
        CursorShape {
            width: 9,
            height: 16,
            hot_x: 4,
            hot_y: 8,
            pixels: vec![0x80; 9 * 16 * 4],
        }
    );
    assert_eq!(c.update(&bitmap(9, 16, (4, 8), 0x80)), None, "a repeat");
    assert_eq!(c.update(&Pointer::Hidden), Some(CursorShape::default()));
    assert_eq!(c.update(&Pointer::Default), Some(arrow.clone()));
    assert_eq!(
        c.update(&bitmap(300, 2, (0, 0), 1)),
        None,
        "over 256: the arrow, again"
    );
    // A cached pointer: IronRDP reports hidden, then the bitmap. The session sends only the
    // PDU's last output, so the bitmap alone.
    let outputs = [Pointer::Hidden, bitmap(16, 16, (7, 7), 0x10)];
    let last = outputs.last().unwrap();
    let shape = c.update(last).unwrap();
    assert_eq!((shape.width, shape.hot_x), (16, 7));
}

/// An XOR cursor (design §9): IronRDP's decode, as the session does it, marks each inverted pixel
/// transparent white, SWP's inverting pixel, which the shape carries to the page. Any other clear
/// pixel is transparent black, so the marker means nothing else (vendor/ironrdp-graphics/SALSA.md).
#[test]
fn rdp_xor_pointers_carry_their_inverted_pixels() {
    use ironrdp_graphics::pointer::{DecodedPointer, PointerBitmapTarget};
    use ironrdp_pdu::pointer::{ColorPointerAttribute, Point16, PointerAttribute};

    // A 4 × 1 monochrome pointer: XOR bits 1 0 0 1, AND bits 1 1 0 0. So: inverted,
    // transparent, black, white. Each mask row is padded to two bytes.
    let mono = PointerAttribute {
        xor_bpp: 1,
        color_pointer: ColorPointerAttribute {
            cache_index: 0,
            hot_spot: Point16 { x: 1, y: 0 },
            width: 4,
            height: 1,
            xor_mask: &[0b1001_0000, 0],
            and_mask: &[0b1100_0000, 0],
        },
    };
    let decoded = DecodedPointer::decode_pointer_attribute(&mono, PointerBitmapTarget::Accelerated)
        .expect("a 1-bpp pointer decodes");
    let shape = cursor::shape(&Pointer::Bitmap(Arc::new(decoded)));
    assert_eq!((shape.width, shape.height, shape.hot_x), (4, 1, 1));
    assert_eq!(
        shape.pixels,
        [
            [255, 255, 255, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 255],
            [255, 255, 255, 255]
        ]
        .concat()
    );

    // A 32-bpp pointer's own transparent white, with its AND bit clear, isn't inverted.
    let argb = PointerAttribute {
        xor_bpp: 32,
        color_pointer: ColorPointerAttribute {
            cache_index: 1,
            hot_spot: Point16 { x: 0, y: 0 },
            width: 1,
            height: 1,
            xor_mask: &[0xff, 0xff, 0xff, 0x00],
            and_mask: &[0, 0],
        },
    };
    let decoded = DecodedPointer::decode_pointer_attribute(&argb, PointerBitmapTarget::Accelerated)
        .expect("a 32-bpp pointer decodes");
    assert_eq!(decoded.bitmap_data, [0, 0, 0, 0]);
}

/// Pointer lock: a person's connection offers relative mouse input, an agent's doesn't; a host that
/// takes it (`INPUT_FLAG_MOUSE_RELATIVE`) gets a locked pointer's motion and buttons as relative
/// mouse events, its wheel as before, and the next position without the lock even when it is the
/// last one sent; a host that doesn't gets the positions, as without the lock.
#[test]
fn rdp_locked_pointer_motion_is_relative_for_a_host_that_takes_it() {
    use ironrdp_pdu::input::mouse_rel::{MouseRelPdu, PointerRelFlags};
    assert!(connect::config(&target([7; 32]), 1024, 768, false, None, None).relative_mouse_input);
    assert!(!connect::config(&target([7; 32]), 1024, 768, true, None, None).relative_mouse_input);

    let p = |x, y, buttons, wheel, relative| PointerInput {
        x,
        y,
        buttons,
        wheel,
        relative,
    };
    let rel = |flags, x_delta, y_delta| {
        FastPathInputEvent::MouseEventRel(MouseRelPdu {
            flags,
            x_delta,
            y_delta,
        })
    };
    let mut input = Input::new(1024, 768).with_relative(true);
    assert_eq!(
        input
            .pointer(p(300, 200, 0, None, None))
            .iter()
            .map(mouse)
            .collect::<Vec<_>>(),
        [(PointerFlags::MOVE, 0, 300, 200)]
    );
    assert_eq!(
        input.pointer(p(310, 195, 0, None, Some((10, -5)))),
        [rel(PointerRelFlags::MOVE, 10, -5)]
    );
    // A press and a release with no motion, then motion with a button held.
    assert_eq!(
        input.pointer(p(310, 195, 1, None, Some((0, 0)))),
        [rel(PointerRelFlags::BUTTON1 | PointerRelFlags::DOWN, 0, 0)]
    );
    assert_eq!(
        input.pointer(p(309, 195, 1 | 4, None, Some((-1, 0)))),
        [
            rel(PointerRelFlags::MOVE, -1, 0),
            rel(PointerRelFlags::BUTTON2 | PointerRelFlags::DOWN, 0, 0)
        ]
    );
    assert_eq!(
        input.pointer(p(309, 195, 0, None, Some((0, 0)))),
        [
            rel(PointerRelFlags::BUTTON1, 0, 0),
            rel(PointerRelFlags::BUTTON2, 0, 0)
        ]
    );
    // A wheel notch, as without the lock, at the page's position.
    assert_eq!(
        input
            .pointer(p(309, 195, 0, Some(WheelStep::Down), Some((0, 0))))
            .iter()
            .map(mouse)
            .collect::<Vec<_>>(),
        [(PointerFlags::VERTICAL_WHEEL, -120, 309, 195)]
    );
    // Unlocked at the position last sent before the motion: it is sent all the same.
    assert_eq!(
        input
            .pointer(p(300, 200, 0, None, None))
            .iter()
            .map(mouse)
            .collect::<Vec<_>>(),
        [(PointerFlags::MOVE, 0, 300, 200)]
    );

    // A host without relative input gets the page's positions, and its buttons there.
    let mut input = Input::new(1024, 768);
    assert_eq!(
        input
            .pointer(p(310, 195, 1, None, Some((10, -5))))
            .iter()
            .map(mouse)
            .collect::<Vec<_>>(),
        [
            (PointerFlags::MOVE, 0, 310, 195),
            (PointerFlags::LEFT_BUTTON | PointerFlags::DOWN, 0, 310, 195)
        ]
    );
    // A reactivation may change what the host takes.
    input.set_relative(true);
    assert_eq!(
        input.pointer(p(311, 195, 1, None, Some((1, 0)))),
        [rel(PointerRelFlags::MOVE, 1, 0)]
    );
}

fn mouse(e: &FastPathInputEvent) -> (PointerFlags, i16, u16, u16) {
    match e {
        FastPathInputEvent::MouseEvent(m) => (
            m.flags,
            m.number_of_wheel_rotation_units,
            m.x_position,
            m.y_position,
        ),
        other => panic!("not a mouse event: {other:?}"),
    }
}

/// `Pointer` becomes moves, buttons and wheels (±120, vertical and horizontal), clamped;
/// `Scancode` keyboard events with the extended and release flags; a `KeySym` reaches the session
/// (an rdp session takes both); and the controller's `Detach` or a freeze releases keys
/// newest first, then buttons.
#[test]
fn rdp_input_reaches_the_target_and_is_released() {
    let mut input = Input::new(1024, 768);
    let p = |x, y, buttons, wheel| PointerInput {
        x,
        y,
        buttons,
        wheel,
        relative: None,
    };
    // A move, then the same position: nothing.
    let events = input.pointer(p(100, 200, 0, None));
    assert_eq!(
        events.iter().map(mouse).collect::<Vec<_>>(),
        [(PointerFlags::MOVE, 0, 100, 200)]
    );
    assert!(input.pointer(p(100, 200, 0, None)).is_empty());
    // Clamped to the output.
    let events = input.pointer(p(5000, 5000, 0, None));
    assert_eq!(mouse(&events[0]), (PointerFlags::MOVE, 0, 1023, 767));
    // Buttons at their position: left down, then right and middle down, left up.
    let events = input.pointer(p(10, 10, 1, None));
    assert_eq!(
        events.iter().map(mouse).collect::<Vec<_>>(),
        [
            (PointerFlags::MOVE, 0, 10, 10),
            (PointerFlags::LEFT_BUTTON | PointerFlags::DOWN, 0, 10, 10)
        ]
    );
    let events = input.pointer(p(10, 10, 2 | 4, None));
    assert_eq!(
        events.iter().map(mouse).collect::<Vec<_>>(),
        [
            (PointerFlags::LEFT_BUTTON, 0, 10, 10),
            (PointerFlags::RIGHT_BUTTON | PointerFlags::DOWN, 0, 10, 10),
            (
                PointerFlags::MIDDLE_BUTTON_OR_WHEEL | PointerFlags::DOWN,
                0,
                10,
                10
            ),
        ]
    );
    // Wheels: up +120, down -120 (0x88 on the wire), right +120, left -120.
    for (step, flag, units) in [
        (WheelStep::Up, PointerFlags::VERTICAL_WHEEL, 120),
        (WheelStep::Down, PointerFlags::VERTICAL_WHEEL, -120),
        (WheelStep::Right, PointerFlags::HORIZONTAL_WHEEL, 120),
        (WheelStep::Left, PointerFlags::HORIZONTAL_WHEEL, -120),
    ] {
        let events = input.pointer(p(10, 10, 2 | 4, Some(step)));
        assert_eq!(
            events.iter().map(mouse).collect::<Vec<_>>(),
            [(flag, units, 10, 10)]
        );
    }
    let frames = input::encode(&input.pointer(p(10, 10, 6, Some(WheelStep::Down))));
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    // header, length, event header, then the flags: 0x0200 | 0x0100 | 0x88.
    assert_eq!(&frame[3..5], &0x0388u16.to_le_bytes());

    // Keys.
    assert_eq!(
        input.scancode(0x1E, true),
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1E)
    );
    assert_eq!(
        input.scancode(0xE04B, true),
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::EXTENDED, 0x4B)
    );
    assert_eq!(
        input.scancode(0x2A, true),
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2A)
    );
    // A repeat is another make code.
    assert_eq!(
        input.scancode(0x2A, true),
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2A)
    );
    assert_eq!(
        input.scancode(0x1E, false),
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1E)
    );
    // The release: held keys newest first (Shift, then the arrow), then the buttons held.
    let released = input.release();
    assert_eq!(
        released[..2],
        [
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x2A),
            FastPathInputEvent::KeyboardEvent(
                KeyboardFlags::RELEASE | KeyboardFlags::EXTENDED,
                0x4B
            ),
        ]
    );
    assert_eq!(
        released[2..].iter().map(mouse).collect::<Vec<_>>(),
        [
            (PointerFlags::RIGHT_BUTTON, 0, 10, 10),
            (PointerFlags::MIDDLE_BUTTON_OR_WHEEL, 0, 10, 10)
        ]
    );
    assert!(input.release().is_empty(), "nothing is held twice");

    // The IPC reader's routing: input, acks and the detach reach the session, and so does a
    // KeySym and the controller's clipboard text.
    use super::{Event, route};
    use salsa_ipc::ToAdapter;
    assert!(matches!(
        route(ToAdapter::Scancode {
            code: 0x1E,
            down: true
        }),
        Some(Event::Scancode {
            code: 0x1E,
            down: true
        })
    ));
    assert!(matches!(
        route(ToAdapter::FramesDone {
            frame: 3,
            queue_bytes: 0,
            render_ms: 9,
        }),
        Some(Event::FramesDone {
            frame: 3,
            queue_bytes: 0,
            render_ms: 9,
        })
    ));
    assert!(matches!(
        route(ToAdapter::Detach {
            viewer_id: "v".into()
        }),
        Some(Event::Detach(_))
    ));
    assert!(matches!(
        route(ToAdapter::KeySym {
            keysym: 0x61,
            down: true,
            code: Some(0x1E),
        }),
        Some(Event::KeySym {
            keysym: 0x61,
            down: true
        })
    ));
    assert!(matches!(
        route(ToAdapter::Clipboard {
            text: "pasted".into()
        }),
        Some(Event::Clipboard(clip)) if clip == "pasted".into()
    ));
    assert!(route(ToAdapter::Shutdown).is_none());
}

// --- Translated keys -------------------------------------------------------------------------------

use super::keys::{self, Controls, Key, KeyCounts};

fn controls() -> Controls {
    Controls::new(Input::new(1024, 768), true, Arc::default())
}

fn sym(c: &mut Controls, keysym: u32, down: bool) -> Vec<FastPathInputEvent> {
    c.key(Key::KeySym { keysym, down })
}

fn press(code: u16) -> FastPathInputEvent {
    input::key_event(code, true)
}

fn lift(code: u16) -> FastPathInputEvent {
    input::key_event(code, false)
}

fn uni(c: char) -> Vec<FastPathInputEvent> {
    keys::unicode_events(c)
}

fn counted(c: &Controls) -> (u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let k: &KeyCounts = &c.counts;
    (
        k.scancodes.load(Relaxed),
        k.unicode.load(Relaxed),
        k.dropped.load(Relaxed),
    )
}

/// The table of named keys, the US layout's 95 characters, and the three rules: with
/// Control or Alt down a character the layout has is its key, whatever Shift says; otherwise it
/// is its key when the layout's Shift state for it is the server's, and a Unicode event when it
/// isn't; a character the layout lacks is a Unicode event. A physical `Scancode` Shift counts.
#[test]
fn rdp_keysyms_translate_to_us_scancodes_or_unicode() {
    // The named keys.
    let table: [(u32, u16); 31] = [
        (0xFF08, 0x0E),
        (0xFF09, 0x0F),
        (0xFF0D, 0x1C),
        (0xFF1B, 0x01),
        (0xFF50, 0xE047),
        (0xFF51, 0xE04B),
        (0xFF52, 0xE048),
        (0xFF53, 0xE04D),
        (0xFF54, 0xE050),
        (0xFF55, 0xE049),
        (0xFF56, 0xE051),
        (0xFF57, 0xE04F),
        (0xFF63, 0xE052),
        (0xFFFF, 0xE053),
        (0xFF67, 0xE05D),
        (0xFF61, 0xE037),
        (0xFF14, 0x46),
        (0xFF7F, 0x45),
        (0xFFE5, 0x3A),
        (0xFFBE, 0x3B),
        (0xFFC7, 0x44),
        (0xFFC8, 0x57),
        (0xFFC9, 0x58),
        (0xFFE1, 0x2A),
        (0xFFE2, 0x36),
        (0xFFE3, 0x1D),
        (0xFFE4, 0xE01D),
        (0xFFE9, 0x38),
        (0xFFEA, 0xE038),
        (0xFFEB, 0xE05B),
        (0xFFEC, 0xE05C),
    ];
    for (keysym, code) in table {
        assert_eq!(keys::named(keysym), Some(code), "{keysym:#x}");
        let mut c = controls();
        assert_eq!(sym(&mut c, keysym, true), [press(code)], "{keysym:#x}");
        assert_eq!(sym(&mut c, keysym, false), [lift(code)], "{keysym:#x}");
    }
    for f in 0..10u32 {
        assert_eq!(keys::named(0xFFBE + f), Some(0x3B + f as u16));
    }
    // Pause, ISO_Level3_Shift and other keysyms outside the printable ranges send nothing.
    let mut c = controls();
    for keysym in [
        0xFF13,
        0xFE03,
        0xFFCA,
        0xFF8D,
        0x7F,
        0x9F,
        0x1F,
        0x0111_0000,
        0x0100_D800,
    ] {
        assert_eq!(keys::named(keysym), None, "{keysym:#x}");
        assert!(sym(&mut c, keysym, true).is_empty(), "{keysym:#x}");
        assert!(sym(&mut c, keysym, false).is_empty(), "{keysym:#x}");
    }
    assert_eq!(counted(&c), (0, 0, 9), "each press counts as dropped");

    // The layout: 95 characters, each key's unshifted and shifted character, as scancode.ts
    // numbers the keys.
    let rows: [(&str, &str, &[u16]); 5] = [
        (
            "`1234567890-=",
            "~!@#$%^&*()_+",
            &[
                0x29, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D,
            ],
        ),
        (
            "qwertyuiop[]",
            "QWERTYUIOP{}",
            &[
                0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B,
            ],
        ),
        (
            "asdfghjkl;'",
            "ASDFGHJKL:\"",
            &[
                0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28,
            ],
        ),
        ("\\", "|", &[0x2B]),
        (
            "zxcvbnm,./",
            "ZXCVBNM<>?",
            &[0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35],
        ),
    ];
    let mut have = 1;
    assert_eq!(keys::us_key(' '), Some((0x39, false)));
    for (plain, shifted, codes) in rows {
        for (i, code) in codes.iter().enumerate() {
            let (p, s) = (
                plain.chars().nth(i).unwrap(),
                shifted.chars().nth(i).unwrap(),
            );
            assert_eq!(keys::us_key(p), Some((*code, false)), "{p}");
            assert_eq!(keys::us_key(s), Some((*code, true)), "{s}");
            have += 2;
        }
    }
    assert_eq!(have, 95);
    assert_eq!(
        (0x20u8..=0x7E)
            .filter(|b| keys::us_key(char::from(*b)).is_some())
            .count(),
        95
    );
    for c in ['é', '€', '日', '😀', '\n', '\t', '\u{7f}', '\u{a0}'] {
        assert_eq!(keys::us_key(c), None, "{c:?}");
    }
    // A printable keysym's character: Latin-1 as itself, the rest from 0x01000000.
    assert_eq!(keys::character(0x61), Some('a'));
    assert_eq!(keys::character(0xE9), Some('é'));
    assert_eq!(keys::character(0x0100_20AC), Some('€'));
    assert_eq!(keys::character(0x0101_F600), Some('😀'));
    assert_eq!(keys::character(0x0100_0041), Some('A'));
    for keysym in [
        0x1F,
        0x7F,
        0x80,
        0x9F,
        0x100,
        0xFF0D,
        0x0100_D800,
        0x0111_0000,
    ] {
        assert_eq!(keys::character(keysym), None, "{keysym:#x}");
    }

    // Rule 2: no modifier down. An unshifted character is its key; a shifted one isn't the
    // server's Shift state, so it is a Unicode event (Caps Lock, or composed text).
    let mut c = controls();
    assert_eq!(sym(&mut c, 0x61, true), [press(0x1E)]);
    assert_eq!(sym(&mut c, 0x61, false), [lift(0x1E)]);
    assert_eq!(sym(&mut c, 0x41, true), uni('A'));
    assert!(sym(&mut c, 0x41, false).is_empty());
    assert_eq!(sym(&mut c, 0x21, true), uni('!'));
    assert!(sym(&mut c, 0x21, false).is_empty());
    assert_eq!(counted(&c), (1, 2, 0));
    // With Shift held, by its keysym, left or right: the shifted character is its key, and an
    // unshifted one is a Unicode event.
    for shift in [0xFFE1, 0xFFE2] {
        let mut c = controls();
        let code = keys::named(shift).unwrap();
        assert_eq!(sym(&mut c, shift, true), [press(code)]);
        assert_eq!(sym(&mut c, 0x41, true), [press(0x1E)]);
        assert_eq!(sym(&mut c, 0x41, false), [lift(0x1E)]);
        assert_eq!(
            sym(&mut c, 0x3A, true),
            [press(0x27)],
            "':' is Shift and ';'"
        );
        assert_eq!(sym(&mut c, 0x3A, false), [lift(0x27)]);
        assert_eq!(sym(&mut c, 0x2F, true), uni('/'), "a German Shift+7");
        assert!(sym(&mut c, 0x2F, false).is_empty());
        // Shift up again: back to the unshifted rule. No Shift was pressed or released but the
        // user's.
        assert_eq!(sym(&mut c, shift, false), [lift(code)]);
        assert_eq!(sym(&mut c, 0x41, true), uni('A'));
        assert!(sym(&mut c, 0x41, false).is_empty());
        assert_eq!(sym(&mut c, 0x2F, true), [press(0x35)]);
        assert_eq!(sym(&mut c, 0x2F, false), [lift(0x35)]);
    }
    // A physical Shift, sent as a Scancode, counts the same.
    let mut c = controls();
    assert_eq!(
        c.key(Key::Scancode {
            code: 0x2A,
            down: true
        }),
        [press(0x2A)]
    );
    assert_eq!(sym(&mut c, 0x41, true), [press(0x1E)]);
    assert_eq!(sym(&mut c, 0x61, true), uni('a'));
    assert_eq!(
        counted(&c),
        (2, 1, 0),
        "a Scancode's press counts as a scancode"
    );

    // Rule 1: Control or Alt down, left or right: a character the layout has is its key,
    // whatever Shift says. A shortcut names a key.
    for modifier in [0xFFE3, 0xFFE4, 0xFFE9, 0xFFEA] {
        let mut c = controls();
        let code = keys::named(modifier).unwrap();
        assert_eq!(sym(&mut c, modifier, true), [press(code)]);
        assert_eq!(sym(&mut c, 0x63, true), [press(0x2E)], "Ctrl+C");
        assert_eq!(sym(&mut c, 0x63, false), [lift(0x2E)]);
        assert_eq!(
            sym(&mut c, 0x43, true),
            [press(0x2E)],
            "C with Caps Lock on"
        );
        assert_eq!(sym(&mut c, 0x43, false), [lift(0x2E)]);
        // What the layout lacks is still a Unicode event.
        assert_eq!(sym(&mut c, 0xE9, true), uni('é'));
        assert!(sym(&mut c, 0xE9, false).is_empty());
        // The modifier up: Shift's rule again.
        assert_eq!(sym(&mut c, modifier, false), [lift(code)]);
        assert_eq!(sym(&mut c, 0x43, true), uni('C'));
    }
    // Meta is tracked like any key, and changes no rule.
    let mut c = controls();
    assert_eq!(sym(&mut c, 0xFFEB, true), [press(0xE05B)]);
    assert_eq!(sym(&mut c, 0x52, true), uni('R'));

    // Rule 3: a character the layout doesn't have is a Unicode event, Shift or not.
    let mut c = controls();
    assert_eq!(sym(&mut c, 0xDF, true), uni('ß'));
    assert_eq!(sym(&mut c, 0xFFE1, true), [press(0x2A)]);
    assert_eq!(sym(&mut c, 0x0100_044F, true), uni('я'));
    assert_eq!(sym(&mut c, 0x0100_000A, true), uni('\n'));

    // A server without INPUT_FLAG_UNICODE gets no Unicode event: the keysym is dropped, and
    // what has a key still types.
    let mut c = Controls::new(Input::new(1024, 768), false, Arc::default());
    assert!(sym(&mut c, 0xE9, true).is_empty());
    assert!(sym(&mut c, 0x41, true).is_empty());
    assert_eq!(sym(&mut c, 0x61, true), [press(0x1E)]);
    assert_eq!(counted(&c), (1, 0, 2));
    c.set_unicode(true);
    assert_eq!(sym(&mut c, 0xDF, true), uni('ß'));
}

/// A character by its Unicode keysym is typed as itself though the US layout has a key for it,
/// as the server's layout may be another; under Control or Alt, and at a server that takes no
/// Unicode events, it is its key.
#[test]
fn rdp_a_unicode_keysym_is_the_character_not_a_key() {
    let mut c = controls();
    for ch in ['z', 'A', '"', '@'] {
        assert_eq!(sym(&mut c, 0x0100_0000 + ch as u32, true), uni(ch));
        assert!(sym(&mut c, 0x0100_0000 + ch as u32, false).is_empty());
    }
    assert_eq!(sym(&mut c, 0xFFE3, true), [press(0x1D)]);
    assert_eq!(sym(&mut c, 0x0100_007A, true), [press(0x2C)]);
    assert_eq!(sym(&mut c, 0x0100_007A, false), [lift(0x2C)]);
    let mut c = Controls::new(Input::new(1024, 768), false, Arc::default());
    assert_eq!(sym(&mut c, 0x0100_007A, true), [press(0x2C)]);
}

/// A Unicode event is a fast-path `UnicodeKeyboardEvent` for each UTF-16 code unit of the
/// character, a press and then a release, in order: two events for `é`, four for `😀`.
#[test]
fn rdp_unicode_events_carry_utf16_units() {
    let (down, up) = (KeyboardFlags::empty(), KeyboardFlags::RELEASE);
    let unit = FastPathInputEvent::UnicodeKeyboardEvent;
    let mut c = controls();
    assert_eq!(
        sym(&mut c, 0xE9, true),
        [unit(down, 0x00E9), unit(up, 0x00E9)]
    );
    assert_eq!(
        sym(&mut c, 0x0101_F600, true),
        [
            unit(down, 0xD83D),
            unit(up, 0xD83D),
            unit(down, 0xDE00),
            unit(up, 0xDE00)
        ]
    );
    // One press event per unit is counted.
    assert_eq!(counted(&c), (0, 3, 0));
    // On the wire: one fast-path input PDU, whose events are Unicode ones (event code 4), the
    // release with its flag (1), each carrying its unit, little-endian.
    let frames = input::encode(&uni('😀'));
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    let events = &frame[frame.len() - 12..];
    assert_eq!(
        events,
        [
            0x80, 0x3D, 0xD8, // press 0xD83D
            0x81, 0x3D, 0xD8, // release
            0x80, 0x00, 0xDE, // press 0xDE00
            0x81, 0x00, 0xDE, // release
        ]
    );
}

/// A release sends the release of the scancode its press sent, even when Shift has changed
/// since; a press of a keysym that is already down presses again; a Unicode keysym's release
/// sends nothing; and a detach releases everything held, and forgets it.
#[test]
fn rdp_translated_keys_release_and_repeat() {
    let mut c = controls();
    // 'A' pressed under Shift, Shift released first: the release is the key's, not a Unicode one.
    assert_eq!(sym(&mut c, 0xFFE1, true), [press(0x2A)]);
    assert_eq!(sym(&mut c, 0x41, true), [press(0x1E)]);
    assert_eq!(sym(&mut c, 0xFFE1, false), [lift(0x2A)]);
    assert_eq!(sym(&mut c, 0x41, false), [lift(0x1E)]);
    // A repeat: the same press again, as RDP repeats a key; one release ends it.
    assert_eq!(sym(&mut c, 0x62, true), [press(0x30)]);
    assert_eq!(sym(&mut c, 0x62, true), [press(0x30)]);
    assert_eq!(sym(&mut c, 0x62, true), [press(0x30)]);
    assert_eq!(sym(&mut c, 0x62, false), [lift(0x30)]);
    assert!(sym(&mut c, 0x62, false).is_empty(), "it is up already");
    // A repeat keeps the scancode its first press found, though Shift came down meanwhile.
    assert_eq!(sym(&mut c, 0x61, true), [press(0x1E)]);
    assert_eq!(sym(&mut c, 0xFFE1, true), [press(0x2A)]);
    assert_eq!(sym(&mut c, 0x61, true), [press(0x1E)]);
    // The page then repeats the key as 'A', and releases it once, as 'a': the key is up.
    assert_eq!(sym(&mut c, 0x41, true), [press(0x1E)]);
    assert_eq!(sym(&mut c, 0x61, false), [lift(0x1E)]);
    assert!(sym(&mut c, 0x41, false).is_empty());
    assert_eq!(sym(&mut c, 0xFFE1, false), [lift(0x2A)]);
    // A Unicode keysym: its repeat is the events again, and its release nothing.
    assert_eq!(sym(&mut c, 0xE9, true), uni('é'));
    assert_eq!(sym(&mut c, 0xE9, true), uni('é'));
    assert!(sym(&mut c, 0xE9, false).is_empty());
    // A release of what was never pressed sends nothing: no modifier but the user's.
    assert!(sym(&mut c, 0xFFE3, false).is_empty());

    // A detach (or a freeze): held keys newest first, whichever message pressed them, then the
    // buttons; and nothing is held afterwards.
    assert_eq!(sym(&mut c, 0xFFE3, true), [press(0x1D)]);
    assert_eq!(sym(&mut c, 0x63, true), [press(0x2E)]);
    assert_eq!(
        c.key(Key::Scancode {
            code: 0xE04B,
            down: true
        }),
        [press(0xE04B)]
    );
    assert_eq!(sym(&mut c, 0xE9, true), uni('é'));
    c.pointer(PointerInput {
        x: 5,
        y: 6,
        buttons: 1,
        wheel: None,
        relative: None,
    });
    let released = c.release();
    assert_eq!(released[..3], [lift(0xE04B), lift(0x2E), lift(0x1D)]);
    assert_eq!(
        released[3..].iter().map(mouse).collect::<Vec<_>>(),
        [(PointerFlags::LEFT_BUTTON, 0, 5, 6)]
    );
    assert!(c.release().is_empty());
    // Forgotten: the releases that follow from the page send nothing, and 'c' with no Control
    // held at the server is an ordinary key again.
    assert!(sym(&mut c, 0x63, false).is_empty());
    assert!(sym(&mut c, 0xFFE3, false).is_empty());
    assert_eq!(sym(&mut c, 0x43, true), uni('C'));
}

// --- The clipboard, against ironrdp-cliprdr's server half in memory ---------------------------------

use std::time::{Duration, Instant};

use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags,
    ClipboardPdu, FileContentsFlags, FileContentsRequest, FileContentsResponse, FormatDataRequest,
    FormatDataResponse, LockDataId, OwnedFormatDataResponse,
};
use ironrdp_cliprdr::{CliprdrClient, CliprdrServer};
use ironrdp_svc::{SvcMessage, SvcProcessor as _};
use salsa_ipc::{ClipboardPolicy, FromAdapter};

use super::clip::{self, Admit, Clip, Did, Guard};

const CF_UNICODETEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;

/// What the server half's backend was told.
#[derive(Debug, Default)]
struct ServerSeen {
    /// The capabilities negotiated with the client.
    caps: Option<ClipboardGeneralCapabilityFlags>,
    /// Each format list of the client's, as format ids.
    lists: Vec<Vec<u32>>,
    /// The client's answers to the server's format lists.
    list_answers: Vec<bool>,
    /// The formats the client asked data for.
    requests: Vec<u32>,
    /// The client's data responses: the bytes, or `None` for a failure.
    data: Vec<Option<Vec<u8>>>,
}

/// A server's clipboard, with every capability a Windows host has.
#[derive(Debug)]
struct ServerBackend(Arc<Mutex<ServerSeen>>);

ironrdp_core::impl_as_any!(ServerBackend);

impl CliprdrBackend for ServerBackend {
    fn temporary_directory(&self) -> &str {
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
            | ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {}

    fn on_format_list_response(&mut self, ok: bool) {
        self.0.lock().unwrap().list_answers.push(ok);
    }

    fn on_process_negotiated_capabilities(&mut self, caps: ClipboardGeneralCapabilityFlags) {
        self.0.lock().unwrap().caps = Some(caps);
    }

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let ids = formats.iter().map(|f| f.id().value()).collect();
        self.0.lock().unwrap().lists.push(ids);
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.0.lock().unwrap().requests.push(request.format.value());
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let data = (!response.is_error()).then(|| response.data().to_vec());
        self.0.lock().unwrap().data.push(data);
    }

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _: LockDataId) {}

    fn on_unlock(&mut self, _: LockDataId) {}
}

/// The adapter's clipboard and the crate's server half, joined in memory: each side's messages
/// are encoded and handed to the other, as the channel would carry them.
struct Wire {
    clip: Clip,
    offers: super::offered::Offers<super::offered::Reader>,
    client: CliprdrClient,
    server: CliprdrServer,
    seen: Arc<Mutex<ServerSeen>>,
    /// Every PDU the client sent, encoded, in order.
    sent: Vec<Vec<u8>>,
    /// The server doesn't hear the client: what it sends waits in `unheard`.
    deaf: bool,
    unheard: Vec<SvcMessage>,
    /// What the clipboard gave the edge.
    edge: Vec<FromAdapter>,
    /// The key holds it started, and how many answers it saw.
    holds: Vec<Instant>,
    answers: usize,
}

impl Wire {
    fn new(mode: &str) -> Self {
        Self::with_policy(ClipboardPolicy::from_mode(mode).unwrap())
    }

    fn with_policy(policy: ClipboardPolicy) -> Self {
        let clip = Clip::new(policy);
        let client = clip.processor().expect("a clipboard channel");
        let seen: Arc<Mutex<ServerSeen>> = Arc::default();
        Self {
            clip,
            offers: Default::default(),
            client,
            server: CliprdrServer::new(Box::new(ServerBackend(seen.clone()))),
            seen,
            sent: Vec::new(),
            deaf: false,
            unheard: Vec::new(),
            edge: Vec::new(),
            holds: Vec::new(),
            answers: 0,
        }
    }

    /// The channel's start: the server's capabilities and Monitor Ready, and what follows.
    fn start(&mut self, now: Instant) {
        let hello = self.server.start().unwrap();
        self.client_gets(hello, now);
    }

    /// Does what the session does with a `Did`.
    fn did(&mut self, did: Did, now: Instant) {
        self.edge.extend(did.edge);
        self.holds.extend(did.hold_until);
        self.answers += usize::from(did.answered);
        self.server_gets(did.server, now);
    }

    fn server_gets(&mut self, messages: Vec<SvcMessage>, now: Instant) {
        for m in messages {
            self.sent.push(m.encode_unframed_pdu().unwrap());
            if self.deaf {
                self.unheard.push(m);
                continue;
            }
            let bytes = m.encode_unframed_pdu().unwrap();
            let replies = self.server.process(&bytes).unwrap();
            self.client_gets(replies, now);
        }
    }

    fn client_gets(&mut self, messages: Vec<SvcMessage>, now: Instant) {
        for m in messages {
            self.feed(&m.encode_unframed_pdu().unwrap(), now);
        }
    }

    /// One PDU for the client, as bytes.
    fn feed(&mut self, bytes: &[u8], now: Instant) {
        let replies = self.client.process(bytes).unwrap();
        self.server_gets(replies, now);
        let did = self.clip.heard(&mut self.client, &self.offers, now);
        self.did(did, now);
    }

    /// The server hears again, starting with what it missed.
    fn hear(&mut self, now: Instant) {
        self.deaf = false;
        for m in std::mem::take(&mut self.unheard) {
            let replies = self
                .server
                .process(&m.encode_unframed_pdu().unwrap())
                .unwrap();
            self.client_gets(replies, now);
        }
    }

    /// The controller's text.
    fn text(&mut self, text: &str, now: Instant) {
        let did = self.clip.text(Some(&mut self.client), text.into(), now);
        self.did(did, now);
    }

    /// The controller's rich clipboard.
    fn rich(&mut self, clip: salsa_ipc::RichClip, now: Instant) {
        let did = self.clip.text(Some(&mut self.client), clip, now);
        self.did(did, now);
    }

    /// The rich clips the edge was given.
    fn rich_clips(&self) -> Vec<&salsa_ipc::RichClip> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::RichClipboard { clip } => Some(clip),
                _ => None,
            })
            .collect()
    }

    /// The server's clipboard changes: these formats.
    fn server_copies(&mut self, formats: &[ClipboardFormat], now: Instant) {
        let list = self.server.initiate_copy(formats).unwrap();
        self.client_gets(list.into(), now);
    }

    /// The server asks the client for its data in `format`.
    fn server_pastes(&mut self, format: ClipboardFormatId, now: Instant) {
        let request = self.server.initiate_paste(format).unwrap();
        self.client_gets(request.into(), now);
    }

    /// The server's answer to the client's data request.
    fn server_gives(&mut self, response: OwnedFormatDataResponse, now: Instant) {
        let data = self.server.submit_format_data(response).unwrap();
        self.client_gets(data.into(), now);
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, ServerSeen> {
        self.seen.lock().unwrap()
    }

    /// The PDUs the client sent, decoded.
    fn sent(&self) -> Vec<ClipboardPdu<'_>> {
        self.sent
            .iter()
            .map(|b| decode::<ClipboardPdu<'_>>(b).unwrap())
            .collect()
    }

    /// The format ids of each format list the client sent.
    fn advertised(&self) -> Vec<Vec<u32>> {
        self.sent()
            .iter()
            .filter_map(|pdu| match pdu {
                ClipboardPdu::FormatList(list) => Some(
                    list.get_formats(true)
                        .unwrap()
                        .iter()
                        .map(|f| f.id().value())
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    }

    /// The texts the edge was given.
    fn texts(&self) -> Vec<&str> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::Clipboard { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The refusals the edge was given: kind, detail and count.
    fn notices(&self) -> Vec<(&str, &str, u64)> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::Notice(n) => {
                    assert!(!n.allowed && n.controller_only, "{n:?}");
                    Some((n.kind.as_str(), n.detail.as_deref().unwrap(), n.count))
                }
                _ => None,
            })
            .collect()
    }
}

fn utf16le(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn text_format() -> ClipboardFormat {
    ClipboardFormat::new(CF_UNICODETEXT)
}

/// The controller's text is advertised as `CF_UNICODETEXT` and handed over as UTF-16LE with CR LF
/// and a NUL, cut at a NUL of its own; a server's copy is fetched and decoded, CR LF to LF, up
/// to its first NUL.
#[test]
fn cliprdr_text_crosses_both_ways() {
    let t0 = Instant::now();
    let mut w = Wire::new("both");
    assert!(!w.client.is_ready());
    w.start(t0);
    // The channel's start: capabilities, the (empty) temporary directory and an empty format
    // list, which the server confirmed.
    assert!(w.client.is_ready());
    assert!(matches!(
        w.sent()[..],
        [
            ClipboardPdu::Capabilities(_),
            ClipboardPdu::TemporaryDirectory(_),
            ClipboardPdu::FormatList(_)
        ]
    ));
    assert_eq!(w.advertised(), [Vec::<u32>::new()]);
    assert_eq!((w.answers, w.holds.len()), (1, 0));

    // To the target: the advertisement, and the keys' hold for its answer.
    w.text("one\ntwo\r\nthree é😀\rfour\0cut off", t0);
    assert_eq!(w.advertised().last().unwrap(), &[13]);
    assert_eq!(w.seen().lists.last().unwrap(), &[13]);
    assert_eq!(w.holds, [t0 + clip::HOLD]);
    assert_eq!(w.answers, 2, "the server confirmed the format list");
    // The server asks for the data: UTF-16LE, a lone LF as CR LF, cut at the NUL, NUL-terminated.
    w.server_pastes(CF_UNICODETEXT, t0);
    let mut want = utf16le("one\r\ntwo\r\nthree é😀\rfour");
    want.extend_from_slice(&[0, 0]);
    assert_eq!(w.seen().data.last().unwrap().as_deref(), Some(&want[..]));
    // Asked again, it is given again: the text is kept while the server may want it.
    w.server_pastes(CF_UNICODETEXT, t0);
    assert_eq!(w.seen().data.len(), 2);
    assert_eq!(w.seen().data[1].as_deref(), Some(&want[..]));
    // A newer text replaces it.
    w.text("newer", t0);
    w.server_pastes(CF_UNICODETEXT, t0);
    let mut newer = utf16le("newer");
    newer.extend_from_slice(&[0, 0]);
    assert_eq!(w.seen().data.last().unwrap().as_deref(), Some(&newer[..]));
    // The edge's clear of a holder's text (an empty text) is an empty format list: the server's
    // clipboard is empty at once, with nothing for it to ask.
    // A text after it is advertised again.
    w.text("", t0);
    assert_eq!(w.advertised().last().unwrap(), &Vec::<u32>::new());
    assert_eq!(w.seen().lists.last().unwrap(), &Vec::<u32>::new());
    w.text("newer", t0);
    assert_eq!(w.advertised().last().unwrap(), &[13]);

    // From the target: the server's format list is answered, its text asked for, and decoded.
    w.server_copies(
        &[
            text_format(),
            ClipboardFormat::new(ClipboardFormatId::CF_TEXT),
        ],
        t0,
    );
    assert_eq!(w.seen().list_answers, [true]);
    assert_eq!(w.seen().requests, [13], "CF_UNICODETEXT, and nothing else");
    let mut data = utf16le("line1\r\nline2 é😀\r\n\rlone");
    data.extend_from_slice(&[0, 0]);
    data.extend_from_slice(&utf16le("after the NUL"));
    w.server_gives(OwnedFormatDataResponse::new_data(data), t0);
    assert_eq!(w.texts(), ["line1\nline2 é😀\n\rlone"]);
    // The server's clipboard is its own now: the controller's text is no longer handed over.
    w.server_pastes(CF_UNICODETEXT, t0);
    assert_eq!(w.seen().data.last().unwrap(), &None);

    // A failed response, an empty text and an odd byte are no text; a lone surrogate is U+FFFD.
    w.server_copies(&[text_format()], t0);
    w.server_gives(OwnedFormatDataResponse::new_error(), t0);
    w.server_copies(&[text_format()], t0);
    w.server_gives(OwnedFormatDataResponse::new_data(vec![0, 0]), t0);
    w.server_copies(&[text_format()], t0);
    w.server_gives(OwnedFormatDataResponse::new_data(vec![0x41]), t0);
    assert_eq!(w.texts().len(), 1);
    w.server_copies(&[text_format()], t0);
    w.server_gives(
        OwnedFormatDataResponse::new_data(vec![0x61, 0, 0x3D, 0xD8, 0x62, 0, 0x7A]),
        t0,
    );
    assert_eq!(w.texts()[1], "a\u{FFFD}b");
    assert_eq!(w.notices(), [], "nothing was refused");

    // What the wire can carry: 1 MiB of text passes; a response over 2 MiB + 2 bytes isn't
    // decoded, and text over 1 MiB of UTF-8 isn't handed on: one `size` notice a second.
    let mib = 1024 * 1024;
    w.server_copies(&[text_format()], t0);
    let mut most = utf16le(&"m".repeat(mib));
    most.extend_from_slice(&[0, 0]);
    assert_eq!(most.len(), clip::MAX_DATA);
    w.server_gives(OwnedFormatDataResponse::new_data(most), t0);
    assert_eq!(w.texts()[2].len(), mib);
    w.server_copies(&[text_format()], t0);
    w.server_gives(
        OwnedFormatDataResponse::new_data(vec![0x61; clip::MAX_DATA + 2]),
        t0,
    );
    assert_eq!(w.notices(), [("clipboard_from_remote", "size", 1)]);
    let later = t0 + Duration::from_secs(1);
    w.server_copies(&[text_format()], later);
    w.server_gives(
        OwnedFormatDataResponse::new_data(utf16le(&"é".repeat(mib))),
        later,
    );
    assert_eq!(w.notices().len(), 2, "2 MiB of UTF-8");
    assert_eq!(w.texts().len(), 3);

    // The conversions, on their own: one allocation each.
    let encoded = clip::to_unicodetext("a\nb\r\nc\rd\n\n");
    assert_eq!(
        &encoded[..],
        [utf16le("a\r\nb\r\nc\rd\r\n\r\n"), vec![0, 0]].concat()
    );
    assert_eq!(encoded.capacity(), encoded.len());
    assert_eq!(&clip::to_unicodetext("")[..], [0, 0]);
    assert_eq!(&clip::to_unicodetext("\0x")[..], [0, 0]);
    assert_eq!(
        clip::from_unicodetext(&utf16le("a\r\nb\rc\n\r\n")).as_str(),
        "a\nb\rc\n\n"
    );
    assert_eq!(clip::from_unicodetext(&[]).as_str(), "");
}

/// What the session does with a `Did` for its keys: an advertisement starts their wait, and its
/// answer ends it.
fn keys_follow(did: &Did, controls: &mut Controls) -> Vec<FastPathInputEvent> {
    if let Some(until) = did.hold_until {
        controls.hold(until);
    }
    if did.answered {
        return controls.resume();
    }
    Vec::new()
}

/// Keys sent after a `Clipboard` wait for the server's answer to the format list, and go in order
/// when it comes; with no answer they go after 1,000 ms; the pointer never waits; a detach drops
/// what waited; and nothing is sent twice.
#[test]
fn cliprdr_holds_keys_until_the_format_list_is_confirmed() {
    assert_eq!(clip::HOLD, Duration::from_millis(1000));
    let t0 = Instant::now();
    let mut w = Wire::new("both");
    w.start(t0);
    let mut controls = controls();
    let ctrl_v = [
        Key::KeySym {
            keysym: 0xFFE3,
            down: true,
        },
        Key::KeySym {
            keysym: 0x76,
            down: true,
        },
        Key::KeySym {
            keysym: 0x76,
            down: false,
        },
        Key::KeySym {
            keysym: 0xFFE3,
            down: false,
        },
    ];
    let typed = [press(0x1D), press(0x2F), lift(0x2F), lift(0x1D)];

    // The paste's text, then its keystroke: the keys wait for the server's answer.
    w.deaf = true;
    let did = w.clip.text(Some(&mut w.client), "pasted".into(), t0);
    assert_eq!(did.hold_until, Some(t0 + clip::HOLD));
    assert!(keys_follow(&did, &mut controls).is_empty());
    w.did(did, t0);
    for key in ctrl_v {
        assert!(controls.key(key).is_empty(), "{key:?} waits");
    }
    assert!(
        controls
            .key(Key::Scancode {
                code: 0x1E,
                down: true
            })
            .is_empty(),
        "a Scancode waits too"
    );
    // The pointer doesn't.
    let moved = controls.pointer(PointerInput {
        x: 9,
        y: 9,
        buttons: 1,
        wheel: None,
        relative: None,
    });
    assert_eq!(moved.len(), 2, "{moved:?}");
    assert_eq!(controls.hold_deadline(), Some(t0 + clip::HOLD));
    // The server confirms the format list: the keys go, in the order they came, translated as
    // they go (Control is down by the time `v` is looked up).
    w.hear(t0 + Duration::from_millis(40));
    assert_eq!(w.answers, 2);
    let did = Did {
        answered: true,
        ..Did::default()
    };
    let mut want = typed.to_vec();
    want.push(press(0x1E));
    assert_eq!(keys_follow(&did, &mut controls), want);
    assert_eq!(controls.hold_deadline(), None);
    // Nothing waits now: a key goes at once, and a second answer sends nothing again.
    assert_eq!(
        controls.key(Key::Scancode {
            code: 0x1E,
            down: false
        }),
        [lift(0x1E)]
    );
    assert!(keys_follow(&did, &mut controls).is_empty());

    // No answer: the keys go at the deadline, 1,000 ms after the advertisement, and a late
    // answer sends nothing more.
    let t1 = t0 + Duration::from_secs(5);
    w.deaf = true;
    let did = w.clip.text(Some(&mut w.client), "again".into(), t1);
    keys_follow(&did, &mut controls);
    w.did(did, t1);
    for key in ctrl_v {
        assert!(controls.key(key).is_empty());
    }
    assert_eq!(
        controls.hold_deadline(),
        Some(t1 + Duration::from_millis(1000))
    );
    assert_eq!(
        controls.resume(),
        typed,
        "what the session does at the deadline"
    );
    assert_eq!(controls.hold_deadline(), None);
    w.hear(t1 + Duration::from_millis(1500));
    assert!(keys_follow(&did_answered(), &mut controls).is_empty());

    // A detach (or a freeze) while keys wait: they are dropped, what was held is released, and
    // the wait is over.
    let t2 = t1 + Duration::from_secs(5);
    assert_eq!(
        controls.key(Key::KeySym {
            keysym: 0xFFE1,
            down: true
        }),
        [press(0x2A)]
    );
    w.deaf = true;
    let did = w.clip.text(Some(&mut w.client), "third".into(), t2);
    keys_follow(&did, &mut controls);
    for key in ctrl_v {
        assert!(controls.key(key).is_empty());
    }
    let released = controls.release();
    assert_eq!(released[0], lift(0x2A));
    assert_eq!(controls.hold_deadline(), None);
    assert!(
        controls.resume().is_empty(),
        "the keys that waited are gone"
    );
    assert_eq!(
        controls.key(Key::KeySym {
            keysym: 0x61,
            down: true
        }),
        [press(0x1E)]
    );
}

/// A second paste never overtakes the first's keystroke, and never stretches its wait: a
/// text that comes while keys wait is advertised only after they have gone, at the first list's
/// answer or deadline; and only the answer to the newest list ends a hold, never an older one's.
#[test]
fn cliprdr_a_second_paste_waits_behind_the_first_paste_keys() {
    let t0 = Instant::now();
    let mut w = Wire::new("both");
    w.start(t0);
    let lists = w.advertised().len();
    let mut controls = controls();
    let v = |down| Key::KeySym { keysym: 0x76, down };
    let a = |down| Key::KeySym { keysym: 0x61, down };

    // The first paste, at 0: advertised, and its keystroke (at 100 ms) waits for the answer,
    // which never comes.
    w.deaf = true;
    let first = controls.text("first".into()).expect("nothing waits yet");
    let did = w.clip.text(Some(&mut w.client), first, t0);
    assert_eq!(did.hold_until, Some(t0 + clip::HOLD));
    keys_follow(&did, &mut controls);
    w.did(did, t0);
    assert_eq!(w.advertised().len(), lists + 1);
    assert!(controls.key(v(true)).is_empty());
    assert!(controls.key(v(false)).is_empty());

    // The second paste, at 900 ms: it waits behind those keys. No list goes yet, the first hold
    // keeps its deadline, and a key after the second paste waits behind it.
    assert!(controls.text("second".into()).is_none(), "it waits");
    assert_eq!(w.advertised().len(), lists + 1);
    assert_eq!(controls.hold_deadline(), Some(t0 + clip::HOLD));
    assert!(controls.key(a(true)).is_empty());
    assert!(controls.key(a(false)).is_empty());

    // The first deadline, at 1,000 ms: the first paste's keys go, then the second paste's list,
    // whose own hold keeps `a` back.
    let t1 = t0 + clip::HOLD;
    let resumed = w.clip.resume(&mut controls, Some(&mut w.client), t1);
    let [clip::Resumed::Keys(keys), clip::Resumed::Clip(did)] = &resumed[..] else {
        panic!("keys, then the second list: {resumed:?}");
    };
    assert_eq!(keys, &[press(0x2F), lift(0x2F)]);
    assert_eq!(did.hold_until, Some(t1 + clip::HOLD));
    assert_eq!(controls.hold_deadline(), Some(t1 + clip::HOLD));
    for next in resumed {
        if let clip::Resumed::Clip(did) = next {
            w.did(did, t1);
        }
    }
    assert_eq!(w.advertised().len(), lists + 2);
    assert_eq!(w.advertised().last().unwrap(), &[13]);

    // The server hears both lists. The first one's answer ends nothing; the second's does, and
    // `a` goes.
    let t2 = t1 + Duration::from_millis(200);
    let answers = w.answers;
    w.deaf = false;
    let unheard = std::mem::take(&mut w.unheard);
    assert_eq!(unheard.len(), 2, "the two format lists");
    let mut unheard = unheard.into_iter();
    let first_list = unheard.next().unwrap();
    let replies = w
        .server
        .process(&first_list.encode_unframed_pdu().unwrap())
        .unwrap();
    w.client_gets(replies, t2);
    assert_eq!(w.answers, answers, "an older list's answer ends no hold");
    assert_eq!(controls.hold_deadline(), Some(t1 + clip::HOLD));
    let second_list = unheard.next().unwrap();
    let replies = w
        .server
        .process(&second_list.encode_unframed_pdu().unwrap())
        .unwrap();
    w.client_gets(replies, t2);
    assert_eq!(w.answers, answers + 1, "the newest list's answer ends it");
    let resumed = w.clip.resume(&mut controls, Some(&mut w.client), t2);
    let [clip::Resumed::Keys(keys)] = &resumed[..] else {
        panic!("the keys after the second paste: {resumed:?}");
    };
    assert_eq!(keys, &[press(0x1E), lift(0x1E)]);
    assert_eq!(controls.hold_deadline(), None);

    // The server's request now gets the second text.
    w.server_pastes(CF_UNICODETEXT, t2);
    let mut second = utf16le("second");
    second.extend_from_slice(&[0, 0]);
    assert_eq!(w.seen().data.last().unwrap().as_deref(), Some(&second[..]));

    // Pastes under a second apart, never answered: each paste's keys go by its own list's
    // deadline, ahead of the next list, and nothing is lost or sent twice.
    w.deaf = true;
    let mut at = t2 + Duration::from_secs(5);
    let first = controls.text("p0".into()).expect("nothing waits");
    let did = w.clip.text(Some(&mut w.client), first, at);
    keys_follow(&did, &mut controls);
    w.did(did, at);
    let mut sent = Vec::new();
    for _ in 1..4 {
        assert!(controls.key(v(true)).is_empty());
        assert!(controls.key(v(false)).is_empty());
        assert!(controls.text("pn".into()).is_none());
        let deadline = controls.hold_deadline().unwrap();
        assert!(deadline <= at + clip::HOLD, "the hold is never stretched");
        at = deadline;
        for next in w.clip.resume(&mut controls, Some(&mut w.client), at) {
            match next {
                clip::Resumed::Keys(keys) => sent.push(keys),
                clip::Resumed::Clip(did) => {
                    assert_eq!(did.hold_until, Some(at + clip::HOLD));
                    w.did(did, at);
                }
            }
        }
    }
    assert_eq!(sent, vec![vec![press(0x2F), lift(0x2F)]; 3]);
}

fn did_answered() -> Did {
    Did {
        answered: true,
        ..Did::default()
    }
}

/// The connector's static channels, by name, and whether it asks the host for its sound.
fn connector_with(
    cliprdr: Option<CliprdrClient>,
    rdpsnd: Option<super::sound::Sound>,
) -> (Vec<String>, bool) {
    connector_with_drive(cliprdr, rdpsnd, None)
}

fn connector_with_drive(
    cliprdr: Option<CliprdrClient>,
    rdpsnd: Option<super::sound::Sound>,
    drive: Option<super::drive::DriveChannel>,
) -> (Vec<String>, bool) {
    let config = connect::config(&target([7; 32]), 1280, 720, false, None, None);
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let drdynvc = DrdynvcClient::new().with_dynamic_channel(gfx::Relay::new(inbox));
    let connector = connect::connector(
        config,
        "127.0.0.1:50000".parse().unwrap(),
        drdynvc,
        cliprdr,
        rdpsnd,
        drive,
    );
    let mut names: Vec<String> = connector
        .static_channels
        .values()
        .map(|c| c.channel_name().as_str().unwrap_or_default().to_owned())
        .collect();
    names.sort();
    (names, connector.config.enable_audio_playback)
}

/// The connector's static channels, by name.
fn channels_with(cliprdr: Option<CliprdrClient>) -> Vec<String> {
    connector_with(cliprdr, None).0
}

/// A person's session has RDPSND's channel and asks for the host's sound; an
/// agent's has neither, nor has a person's session of a target whose sound is off,
/// and neither has `salsa rdp probe`'s connection, which passes no channel.
/// RDPDR comes with RDPSND, with no device: Windows starts its sound only then.
#[test]
fn rdp_person_sessions_join_rdpsnd_and_agents_and_the_probe_do_not() {
    let (out, _rx) = std::sync::mpsc::channel();
    let person =
        super::session_audio(false, true, false, &out, None).expect("a person's session has sound");
    assert!(super::session_audio(true, true, true, &out, None).is_none());
    // A target whose sound is off: no sound, so neither RDPSND's static channel nor its dynamic
    // ones (`drdynvc`'s factories are the sound's `dvc_channels`), whatever the codec.
    for aac in [false, true] {
        assert!(super::session_audio(false, false, aac, &out, None).is_none());
    }
    let (names, audio) = connector_with(None, Some(person.channel()));
    assert_eq!(names, ["drdynvc", "rdpdr", "rdpsnd"]);
    assert!(audio);
    let clip = Clip::new(ClipboardPolicy::from_mode("both").unwrap());
    let (names, audio) = connector_with(clip.processor(), Some(person.channel()));
    assert_eq!(names, ["cliprdr", "drdynvc", "rdpdr", "rdpsnd"]);
    assert!(audio);
    // An agent's session, and the probe: no channel, and INFO_NOAUDIOPLAYBACK stays.
    let (names, audio) = connector_with(None, None);
    assert_eq!(names, ["drdynvc"]);
    assert!(!audio);
    // The config alone never asks for it: only the channel does.
    let config = connect::config(&target([7; 32]), 1280, 720, false, None, None);
    assert!(!config.enable_audio_playback);
    // The dev stats: null for an agent's session, the object for a person's.
    let agent = super::Stats {
        agent: true,
        ..super::Stats::default()
    };
    let json: serde_json::Value = serde_json::from_str(&agent.json()).unwrap();
    assert!(json["audio"].is_null());
    let stats = super::Stats {
        audio: Some(person),
        ..super::Stats::default()
    };
    let json: serde_json::Value = serde_json::from_str(&stats.json()).unwrap();
    assert_eq!(json["audio"]["offered"], serde_json::json!([]));
    assert_eq!(json["audio"]["frames"], 0);
}

/// A session with a drive has one RDPDR channel, the drive's, with its sound and without, and
/// asks for sound only when it has sound.
#[test]
fn rdp_a_drive_takes_the_place_of_the_sounds_empty_rdpdr() {
    let (out, _rx) = std::sync::mpsc::channel();
    let sound = super::session_audio(false, true, false, &out, None).expect("sound");
    let drive = super::drive::Drive::new(salsa_ipc::FilesPolicy {
        upload: true,
        download: false,
    })
    .expect("a drive");
    let channel = || Some(drive.channel("SALSA".to_owned()));
    let (names, audio) = connector_with_drive(None, Some(sound.channel()), channel());
    assert_eq!(names, ["drdynvc", "rdpdr", "rdpsnd"]);
    assert!(audio);
    let (names, audio) = connector_with_drive(None, None, channel());
    // Windows serves no drive without RDPSND's channel; the login still asks for no sound.
    assert_eq!(names, ["drdynvc", "rdpdr", "rdpsnd"]);
    assert!(!audio);
    assert!(super::drive::Drive::new(salsa_ipc::FilesPolicy::default()).is_none());
}

/// With `off` no CLIPRDR channel is attached, so none of its bytes is ever parsed. With
/// `to-remote` alone a server's format list is never followed by a data request, and gets the
/// `policy` notice; with `from-remote` alone the controller's text is never advertised.
#[test]
fn cliprdr_is_absent_when_policy_is_off() {
    let off = Clip::new(ClipboardPolicy::from_mode("off").unwrap());
    assert!(off.processor().is_none());
    assert_eq!(channels_with(off.processor()), ["drdynvc"]);
    for mode in ["both", "to-remote", "from-remote"] {
        let clip = Clip::new(ClipboardPolicy::from_mode(mode).unwrap());
        assert_eq!(
            channels_with(clip.processor()),
            ["cliprdr", "drdynvc"],
            "{mode}"
        );
    }
    // A text that reaches an `off` session anyway (the edge refuses them) goes nowhere.
    let t0 = Instant::now();
    let mut off = off;
    let did = off.text(None, "nowhere".into(), t0);
    assert!(did.server.is_empty() && did.edge.is_empty() && did.hold_until.is_none());
    assert_eq!(off.deadline(), None);

    // to-remote: the server's copy is acknowledged, as the protocol asks, and never fetched.
    let mut w = Wire::new("to-remote");
    w.start(t0);
    w.server_copies(&[text_format()], t0);
    assert_eq!(w.seen().list_answers, [true]);
    assert_eq!(w.seen().requests, [] as [u32; 0], "no data request");
    assert_eq!(w.notices(), [("clipboard_from_remote", "policy", 1)]);
    // Again within a second: still no request, and no second notice yet.
    w.server_copies(&[text_format()], t0 + Duration::from_millis(500));
    assert_eq!(w.seen().requests, [] as [u32; 0]);
    assert_eq!(w.notices().len(), 1);
    w.server_copies(&[text_format()], t0 + Duration::from_millis(1000));
    assert_eq!(
        w.notices().last().unwrap(),
        &("clipboard_from_remote", "policy", 2)
    );
    assert!(
        !w.sent()
            .iter()
            .any(|pdu| matches!(pdu, ClipboardPdu::FormatDataRequest(_))),
        "the client never asked for data"
    );
    // A list with no format the clipboard carries is no refusal; a picture alone is one, as
    // images cross since the rich clipboard, and it isn't fetched either.
    w.server_copies(
        &[ClipboardFormat::new(ClipboardFormatId::CF_HDROP)],
        t0 + Duration::from_secs(5),
    );
    assert_eq!(w.notices().len(), 2);
    w.server_copies(
        &[ClipboardFormat::new(ClipboardFormatId::CF_DIB)],
        t0 + Duration::from_secs(5),
    );
    assert_eq!(w.notices().len(), 3);
    assert_eq!(w.seen().requests, [] as [u32; 0]);
    // Its own direction works.
    w.text("to the target", t0);
    assert_eq!(w.advertised().last().unwrap(), &[13]);
    assert!(w.texts().is_empty());

    // from-remote: the controller's text is never advertised or handed over, and holds no key;
    // the server's is fetched.
    let mut w = Wire::new("from-remote");
    w.start(t0);
    w.text("not for the target", t0);
    assert_eq!(
        w.advertised(),
        [Vec::<u32>::new()],
        "the start's empty list alone"
    );
    assert!(w.holds.is_empty());
    w.server_pastes(CF_UNICODETEXT, t0);
    assert_eq!(w.seen().data, [None]);
    w.server_copies(&[text_format()], t0);
    assert_eq!(w.seen().requests, [13]);
    w.server_gives(OwnedFormatDataResponse::new_unicode_string("copied"), t0);
    assert_eq!(w.texts(), ["copied"]);
    assert_eq!(w.notices(), []);
}

/// An X.224 frame carrying one chunk of a static channel's message: the channel PDU header
/// (the message's declared length, and its flags) and the chunk.
pub(super) fn channel_chunk(channel_id: u16, declared: u32, flags: u32, chunk: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&declared.to_le_bytes());
    data.extend_from_slice(&flags.to_le_bytes());
    data.extend_from_slice(chunk);
    encode_vec(&X224(mcs::McsMessage::SendDataIndication(
        mcs::SendDataIndication {
            initiator_id: 1002,
            channel_id,
            user_data: data.into(),
        },
    )))
    .unwrap()
}

/// The capabilities carry no file or lock flag, and the temporary directory is empty; the only
/// format ever offered is `CF_UNICODETEXT`; a request for another format, and a file request,
/// fail; a lock is ignored; a channel that never becomes ready gives `unsupported` once, 2 s
/// after the text came, and holds no key; and a message too large to read is dropped before
/// IronRDP reassembles it.
#[test]
fn cliprdr_declines_files_and_other_formats() {
    let t0 = Instant::now();
    let mut w = Wire::new("both");
    w.start(t0);
    // No file capability, whatever the server offers.
    let sent = w.sent();
    let ClipboardPdu::Capabilities(caps) = &sent[0] else {
        panic!("not capabilities: {:?}", sent[0]);
    };
    assert_eq!(
        caps.flags(),
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    );
    let ClipboardPdu::TemporaryDirectory(dir) = &sent[1] else {
        panic!("not a temporary directory: {:?}", sent[1]);
    };
    assert_eq!(dir.temporary_directory_path().unwrap(), "");
    assert_eq!(
        w.seen().caps,
        Some(ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES),
        "what the server negotiated: nothing of files or locks"
    );

    // Another format of the kept text: a failure. The text's own: the data.
    w.text("only text", t0);
    for format in [
        ClipboardFormatId::CF_TEXT,
        ClipboardFormatId::CF_OEMTEXT,
        ClipboardFormatId::CF_DIB,
        ClipboardFormatId::CF_HDROP,
        ClipboardFormatId::new(0xC0A1),
    ] {
        w.server_pastes(format, t0);
        assert_eq!(w.seen().data.last().unwrap(), &None, "{format:?}");
    }
    w.server_pastes(CF_UNICODETEXT, t0);
    assert!(w.seen().data.last().unwrap().is_some());
    // With no text kept, the text's own format fails too.
    let mut bare = Wire::new("both");
    bare.start(t0);
    bare.server_pastes(CF_UNICODETEXT, t0);
    assert_eq!(bare.seen().data, [None]);

    // A server's files: acknowledged, and nothing is asked for. (Its pictures are fetched
    // since the rich clipboard: `cliprdr_html_and_images_cross_both_ways`.)
    w.server_copies(
        &[
            ClipboardFormat::new(ClipboardFormatId::new(0xC0A2))
                .with_name(ClipboardFormatName::FILE_LIST),
            ClipboardFormat::new(ClipboardFormatId::CF_HDROP),
        ],
        t0,
    );
    assert_eq!(w.seen().list_answers, [true]);
    assert_eq!(w.seen().requests, [] as [u32; 0]);
    // A file contents request: answered as a failure. A lock, which has no answer: ignored.
    let before = w.sent.len();
    let request = ClipboardPdu::FileContentsRequest(FileContentsRequest {
        stream_id: 7,
        index: 0,
        flags: FileContentsFlags::SIZE,
        position: 0,
        requested_size: 8,
        data_id: None,
    });
    w.feed(&encode_vec(&request).unwrap(), t0);
    assert_eq!(w.sent.len(), before + 1);
    match w.sent().last().unwrap() {
        ClipboardPdu::FileContentsResponse(r) => {
            assert!(r.is_error());
            assert_eq!(r.stream_id(), 7);
        }
        other => panic!("not a file contents response: {other:?}"),
    }
    for pdu in [
        ClipboardPdu::LockData(LockDataId(3)),
        ClipboardPdu::UnlockData(LockDataId(3)),
    ] {
        w.feed(&encode_vec(&pdu).unwrap(), t0);
    }
    assert_eq!(w.sent.len(), before + 1, "nothing answers a lock");
    // Every format list the client ever sent holds CF_UNICODETEXT, or nothing.
    for list in w.advertised() {
        assert!(list.is_empty() || list == [13], "{list:?}");
    }
    assert!(w.texts().is_empty() && w.notices().is_empty());

    // A channel that never becomes ready (a server without CLIPRDR never says Monitor Ready):
    // the text is kept, no key is held, and one `unsupported` notice comes 2 s after it.
    let mut never = Wire::new("both");
    let did = never.clip.text(Some(&mut never.client), "kept".into(), t0);
    assert!(did.server.is_empty() && did.edge.is_empty());
    assert_eq!(did.hold_until, None, "no key waits");
    assert_eq!(never.clip.deadline(), Some(t0 + clip::UNSUPPORTED_AFTER));
    assert_eq!(clip::UNSUPPORTED_AFTER, Duration::from_secs(2));
    assert!(never.clip.tick(t0 + Duration::from_millis(1999)).is_none());
    let notice = never.clip.tick(t0 + Duration::from_secs(2)).unwrap();
    never.edge.push(notice);
    assert_eq!(never.notices(), [("clipboard_to_remote", "unsupported", 1)]);
    assert_eq!(never.clip.deadline(), None);
    assert!(
        never.clip.tick(t0 + Duration::from_secs(9)).is_none(),
        "one notice"
    );
    // The same with no channel at all in the session.
    let mut none = Clip::new(ClipboardPolicy::default());
    let did = none.text(None, "kept".into(), t0);
    assert!(did.server.is_empty() && did.hold_until.is_none());
    assert_eq!(none.deadline(), Some(t0 + clip::UNSUPPORTED_AFTER));
    // If the server asks after all, the text that waited is in the first format list.
    never.start(t0 + Duration::from_secs(10));
    assert_eq!(never.advertised(), [[13]]);
    assert!(never.holds.is_empty());
    never.server_pastes(CF_UNICODETEXT, t0 + Duration::from_secs(10));
    let mut kept = utf16le("kept");
    kept.extend_from_slice(&[0, 0]);
    assert_eq!(
        never.seen().data.last().unwrap().as_deref(),
        Some(&kept[..])
    );

    // The guard: each chunk's header is read before IronRDP reassembles anything.
    const FIRST: u32 = 1;
    const LAST: u32 = 2;
    let max = clip::MAX_MESSAGE as u32;
    assert_eq!(clip::MAX_MESSAGE, 2 * 1024 * 1024 + 2 + 8);
    let response_head = [5u8, 0, 1, 0, 0, 0, 0, 0];
    let mut guard = Guard::new(1005, clip::MAX_MESSAGE);
    // Another channel's frame, and what isn't channel data at all, pass untouched.
    assert_eq!(
        guard.admit(&channel_chunk(1004, u32::MAX, FIRST, &[0; 16])),
        Admit::Pass
    );
    assert_eq!(guard.admit(&[3, 0, 0, 4]), Admit::Pass);
    // A whole small message, and one of exactly the limit in chunks.
    assert_eq!(
        guard.admit(&channel_chunk(1005, 8, FIRST | LAST, &response_head)),
        Admit::Pass
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, max, FIRST, &[0; 1600])),
        Admit::Pass
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, max, 0, &[0; 1600])),
        Admit::Pass
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, max, LAST, &[0; 1600])),
        Admit::Pass
    );
    // One byte more: refused at its first chunk, and dropped through its last.
    let mut head = response_head.to_vec();
    head.extend_from_slice(&[0x61; 1592]);
    assert_eq!(
        guard.admit(&channel_chunk(1005, max + 1, FIRST, &head)),
        Admit::TooLarge {
            data_response: true
        }
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, max + 1, 0, &[0x61; 1600])),
        Admit::Drop
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, max + 1, LAST, &[0x61; 1600])),
        Admit::Drop
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, 8, FIRST | LAST, &response_head)),
        Admit::Pass,
        "the next message is read"
    );
    // Whole messages in chunks that are neither first nor last are each their own, however many.
    let mut small = Guard::new(1005, 1000);
    for _ in 0..3 {
        assert_eq!(
            small.admit(&channel_chunk(1005, 800, 0, &[0; 800])),
            Admit::Pass
        );
    }
    // Inside a message they add up, also behind an empty first chunk.
    for (chunk, want) in [
        (channel_chunk(1005, 800, FIRST, &[]), Admit::Pass),
        (channel_chunk(1005, 800, 0, &[0; 800]), Admit::Pass),
        (channel_chunk(1005, 800, 0, &[0; 800]), Admit::Violation),
    ] {
        assert_eq!(small.admit(&chunk), want);
    }
    // A channel nothing is read on lets nothing through to be put together.
    let mut shut = Guard::new(1005, 0);
    for flags in [FIRST, 0, 0, LAST, 0, FIRST | LAST] {
        let chunk = channel_chunk(1005, u32::MAX, flags, &[0; 1600]);
        assert_ne!(shut.admit(&chunk), Admit::Pass);
    }
    // A format list that large isn't a data response; a single chunk has nothing to drop after.
    assert_eq!(
        guard.admit(&channel_chunk(
            1005,
            u32::MAX,
            FIRST | LAST,
            &[2, 0, 0, 0, 0, 0, 0, 0]
        )),
        Admit::TooLarge {
            data_response: false
        }
    );
    assert_eq!(
        guard.admit(&channel_chunk(1005, 8, FIRST | LAST, &response_head)),
        Admit::Pass
    );
    // A message that outgrows a small declared length broke the protocol.
    let big = vec![0u8; 16_000];
    assert_eq!(
        guard.admit(&channel_chunk(1005, 100, FIRST, &big)),
        Admit::Pass
    );
    let mut passed = 1;
    let verdict = loop {
        let verdict = guard.admit(&channel_chunk(1005, 100, 0, &big));
        if verdict != Admit::Pass || passed > 1000 {
            break verdict;
        }
        passed += 1;
    };
    assert_eq!(verdict, Admit::Violation);
    assert_eq!(
        passed,
        clip::MAX_MESSAGE / 16_000,
        "what fits was let through"
    );

    // The request a refused response answered isn't left waiting: the processor hears a failure
    // in its place, the edge gets `size`, and the next copy is fetched as usual.
    let mut w = Wire::new("both");
    w.start(t0);
    w.server_copies(&[text_format()], t0);
    assert_eq!(w.seen().requests, [13]);
    clip::fail_data_response(&mut w.client);
    let did = w.clip.heard(&mut w.client, &w.offers, t0);
    w.did(did, t0);
    let notice = w.clip.too_large(t0).unwrap();
    w.edge.push(notice);
    assert_eq!(w.notices(), [("clipboard_from_remote", "size", 1)]);
    assert!(w.texts().is_empty());
    w.server_copies(&[text_format()], t0);
    w.server_gives(OwnedFormatDataResponse::new_unicode_string("next"), t0);
    assert_eq!(w.texts(), ["next"]);
}

/// Over generated sequences of `FramesDone{frame, queue_bytes}` and GFX
/// frames, forwarded and dropped, the acks keep Windows' rules: one per GFX frame, in order;
/// `totalFramesDecoded` never ahead of the frames received; `queueDepth` never `SUSPEND`.
#[test]
fn acks_keep_the_windows_rules() {
    let mut rng = Rng(0x5eed_0034_acc5_0001);
    for _ in 0..200 {
        let mut client = Client::new();
        client.pdus(opening()).unwrap();
        let mut sent: Vec<u32> = Vec::new();
        let mut acked: Vec<u32> = Vec::new();
        let mut next_id = rng.below(1000) as u32;
        let mut done = 0u64;
        for _ in 0..(1 + rng.below(40)) {
            match rng.below(3) {
                // A GFX frame: forwarded (a draw of its own colour) or dropped (nothing in it).
                0 | 1 => {
                    let mut all = vec![start(next_id)];
                    if rng.below(2) == 0 {
                        let c = (next_id % 251) as u8;
                        all.push(wire(
                            0,
                            Codec1Type::Planar,
                            rect(0, 0, 4, 4),
                            planar(4, 4, [c, c.wrapping_add(1), 7]),
                        ));
                    }
                    all.push(end(next_id));
                    client.pdus(all).unwrap();
                    sent.push(next_id);
                    next_id = next_id.wrapping_add(1);
                }
                // FramesDone, which may lag, repeat or run ahead; any queue, the extremes too.
                _ => {
                    done = match rng.below(3) {
                        0 => done.saturating_sub(rng.below(3)),
                        1 => done + rng.below(4),
                        _ => rng.below(64),
                    };
                    let queue_bytes = match rng.below(4) {
                        0 => 0,
                        1 => u32::MAX,
                        2 => 0xFFFF_FFFE,
                        _ => rng.next() as u32,
                    };
                    let recorder_ok = rng.below(5) != 0;
                    for ack in client.acks(done, queue_bytes, recorder_ok) {
                        assert_ne!(ack.queue_depth, QueueDepth::Suspend);
                        assert_eq!(ack.queue_depth, gfx::queue_depth(queue_bytes));
                        let bytes = encode_vec(&GfxPdu::FrameAcknowledge(ack.clone())).unwrap();
                        assert_ne!(&bytes[8..12], &[0xFF; 4], "never SUSPEND on the wire");
                        acked.push(ack.frame_id);
                        assert_eq!(u64::from(ack.total_frames_decoded), acked.len() as u64);
                        assert!(
                            u64::from(ack.total_frames_decoded) <= client.t.counts.frames,
                            "never ahead of the frames received"
                        );
                    }
                    assert_eq!(acked[..], sent[..acked.len()], "one per frame, in order");
                }
            }
        }
        // Everything composed: every frame is acked, once, in order.
        for ack in client.acks(u64::MAX, 1, true) {
            acked.push(ack.frame_id);
            assert_eq!(u64::from(ack.total_frames_decoded), acked.len() as u64);
        }
        assert_eq!(acked, sent);
        assert_eq!(client.t.counts.acked, sent.len() as u64);
        assert!(client.acks(u64::MAX, 1, true).is_empty());
    }
}

/// `queue_bytes` 0 is `Unavailable`, n is `AvailableBytes(min(n,
/// 0xFFFF_FFFE))`, every ack of a call carries the call's value, and the stats keep the last and
/// the largest.
#[test]
fn acks_carry_the_queue_depth() {
    assert_eq!(gfx::queue_depth(0), QueueDepth::Unavailable);
    assert_eq!(gfx::queue_depth(1), QueueDepth::AvailableBytes(1));
    assert_eq!(
        gfx::queue_depth(156_000),
        QueueDepth::AvailableBytes(156_000)
    );
    assert_eq!(
        gfx::queue_depth(0xFFFF_FFFE),
        QueueDepth::AvailableBytes(0xFFFF_FFFE)
    );
    assert_eq!(
        gfx::queue_depth(u32::MAX),
        QueueDepth::AvailableBytes(0xFFFF_FFFE)
    );

    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    for id in 1..=4 {
        let c = id as u8;
        client
            .pdus(vec![
                start(id),
                wire(
                    0,
                    Codec1Type::Planar,
                    rect(0, 0, 4, 4),
                    planar(4, 4, [c, c, c]),
                ),
                end(id),
            ])
            .unwrap();
    }
    let acks = client.acks(2, 40_000, true);
    assert_eq!(acks.len(), 2);
    for ack in &acks {
        assert_eq!(ack.queue_depth, QueueDepth::AvailableBytes(40_000));
        let bytes = encode_vec(&GfxPdu::FrameAcknowledge(ack.clone())).unwrap();
        assert_eq!(&bytes[8..12], &40_000u32.to_le_bytes());
    }
    let acks = client.acks(4, 0, true);
    assert_eq!(acks.len(), 2);
    for ack in &acks {
        assert_eq!(ack.queue_depth, QueueDepth::Unavailable);
    }
    assert_eq!(client.t.counts.queue_depth_last, 0);
    assert_eq!(client.t.counts.queue_depth_max, 40_000);
    let json = client.t.counts.json();
    assert_eq!(
        json["queue_depth"],
        serde_json::json!({"last": 0, "max": 40_000})
    );
}

/// RDP QoE frame acks: each `FrameAcknowledge` is followed by its frame's
/// `QoeFrameAcknowledge`, never before the ack: `timeDiffSE` from its `StartFrame` to its
/// `EndFrame`, `timestamp` its `StartFrame`'s, `timeDiffEDR` the call's `render_ms` (the edge's
/// `FramesDone`). Only versions from 10 take them.
#[test]
fn qoe_acks_follow_their_frames_acks() {
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    let draw = |c: u8| {
        wire(
            0,
            Codec1Type::Planar,
            rect(0, 0, 4, 4),
            planar(4, 4, [c, c, c]),
        )
    };
    // Frame 1 takes 30 ms from its StartFrame to its EndFrame; frame 2 none.
    client.pdus(vec![start(1), draw(1)]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    client
        .pdus(vec![end(1), start(2), draw(2), end(2)])
        .unwrap();
    // Nothing before salsa frame composed frame 1: no QoE ack ahead of its frame's ack.
    assert_eq!(client.t.take_acks(0, 0, 7, true), []);
    let pdus = client.t.take_acks(1, 0, 17, true);
    let [
        GfxPdu::FrameAcknowledge(ack),
        GfxPdu::QoeFrameAcknowledge(first),
    ] = &pdus[..]
    else {
        panic!("{:?}", pdus.iter().map(gfx::pdu_name).collect::<Vec<_>>());
    };
    assert_eq!((ack.frame_id, first.frame_id), (1, 1));
    assert!(first.time_diff_se >= 30, "{}", first.time_diff_se);
    assert_eq!(first.time_diff_dr, 17);
    let pdus = client.t.take_acks(2, 0, 4, true);
    let [
        GfxPdu::FrameAcknowledge(ack),
        GfxPdu::QoeFrameAcknowledge(second),
    ] = &pdus[..]
    else {
        panic!("{:?}", pdus.iter().map(gfx::pdu_name).collect::<Vec<_>>());
    };
    assert_eq!((ack.frame_id, second.frame_id), (2, 2));
    assert!(second.time_diff_se < 30, "{}", second.time_diff_se);
    assert_eq!(second.time_diff_dr, 4);
    assert!(second.timestamp >= first.timestamp + 30);
    // On the wire: frameId, timestamp, timeDiffSE, timeDiffEDR after the 8-byte header.
    let bytes = encode_vec(&GfxPdu::QoeFrameAcknowledge(second.clone())).unwrap();
    assert_eq!(
        &bytes[0..2],
        &0x0016u16.to_le_bytes(),
        "RDPGFX_CMDID_QOEFRAMEACKNOWLEDGE"
    );
    assert_eq!(&bytes[8..12], &2u32.to_le_bytes());
    assert_eq!(&bytes[12..16], &second.timestamp.to_le_bytes());
    assert_eq!(&bytes[16..18], &second.time_diff_se.to_le_bytes());
    assert_eq!(&bytes[18..20], &4u16.to_le_bytes());
    let c = &client.t.counts;
    assert_eq!((c.acked, c.qoe, c.qoe_edr_ms), (2, 2, 4));
    assert_eq!(c.json()["qoe"]["acks"], 2);

    for version in [CapabilityVersion::V8, CapabilityVersion::V8_1] {
        assert!(!gfx::takes_qoe(version), "{}", gfx::version_name(version));
    }
    for caps in gfx::advertised_for(salsa_ipc::GfxProfile::Video) {
        assert!(
            gfx::takes_qoe(caps.version()),
            "{}",
            gfx::version_name(caps.version())
        );
    }
}

/// `SuppressOutput{true}` writes a Suppress Output PDU with no rect, and
/// `{false}` one with the whole desktop, inclusive; a repeat writes nothing; a server without
/// `suppressOutputSupport` gets nothing; a reactivation tells a suppressed server again; and the
/// stats count the PDUs.
#[test]
fn suppress_output_toggles_the_target() {
    use super::suppress::{self, Suppression};
    use ironrdp_pdu::geometry::InclusiveRectangle;
    use ironrdp_pdu::rdp::headers::{ShareControlPdu, ShareDataPdu};

    // The bytes on the wire decode back to the PDU, on the io channel with the share's id.
    let decoded = |bytes: Vec<u8>| -> Option<InclusiveRectangle> {
        let data = decode::<X224<mcs::SendDataRequest<'_>>>(&bytes).unwrap().0;
        assert_eq!(data.initiator_id, 1007);
        assert_eq!(data.channel_id, 1003);
        let ctl = decode::<ironrdp_pdu::rdp::headers::ShareControlHeader>(&data.user_data).unwrap();
        assert_eq!(ctl.share_id, 0x0001_03EA);
        let ShareControlPdu::Data(header) = ctl.share_control_pdu else {
            panic!("not share data: {ctl:?}");
        };
        let ShareDataPdu::SuppressOutput(pdu) = header.share_data_pdu else {
            panic!("not Suppress Output: {header:?}");
        };
        pdu.desktop_rect
    };
    let wire = |s: &mut Suppression, supported: bool| {
        s.next(supported, (1024, 768))
            .map(|pdu| decoded(suppress::encode(1007, 1003, 0x0001_03EA, pdu).unwrap()))
    };

    let mut s = Suppression::default();
    assert!(!s.suppressed());
    // Allowed already: nothing to say.
    s.want(false);
    assert_eq!(wire(&mut s, true), None);
    s.want(true);
    assert_eq!(wire(&mut s, true), Some(None), "suppress: no rect");
    assert!(s.suppressed());
    s.want(true);
    assert_eq!(wire(&mut s, true), None, "a repeat writes nothing");
    s.want(false);
    assert_eq!(
        wire(&mut s, true),
        Some(Some(InclusiveRectangle {
            left: 0,
            top: 0,
            right: 1023,
            bottom: 767
        })),
        "allow: the whole desktop, inclusive"
    );
    assert!(!s.suppressed());
    assert_eq!(s.count, 2);

    // A reactivation while suppressed: the server is told again; while allowed, nothing.
    s.want(true);
    assert_eq!(wire(&mut s, true), Some(None));
    s.reactivated();
    assert_eq!(wire(&mut s, true), Some(None));
    assert_eq!(s.count, 4);
    s.want(false);
    assert!(wire(&mut s, true).is_some());
    s.reactivated();
    assert_eq!(wire(&mut s, true), None);
    assert_eq!(s.count, 5);

    // A server without suppressOutputSupport gets nothing, and stays unsuppressed.
    let mut s = Suppression::default();
    s.want(true);
    assert_eq!(wire(&mut s, false), None);
    assert!(!s.suppressed());
    assert_eq!(s.count, 0);

    // The stats carry the state and the count.
    let mut s = Suppression::default();
    s.want(true);
    assert!(wire(&mut s, true).is_some());
    let mut counts = GfxCounts::default();
    s.record(&mut counts);
    let json = counts.json();
    assert_eq!(json["suppressed"], true);
    assert_eq!(json["suppress_outputs"], 1);
    s.want(false);
    assert!(wire(&mut s, true).is_some());
    s.record(&mut counts);
    let json = counts.json();
    assert_eq!(json["suppressed"], false);
    assert_eq!(json["suppress_outputs"], 2);
}

// --- Epochs by re-advertise -----------------------------------------------------------------------

/// A GFX frame `id` with one Planar draw of its own colour on surface 0.
fn drawn_frame(id: u32) -> Vec<GfxPdu> {
    let c = (id % 251) as u8;
    vec![
        start(id),
        wire(
            0,
            Codec1Type::Planar,
            rect(0, 0, 4, 4),
            planar(4, 4, [c, c.wrapping_add(1), 7]),
        ),
        end(id),
    ]
}

/// The PDUs of the patched shadow server's reset: `ResetGraphics`, the surface made again
/// with the same id, mapped, and a whole frame.
fn reset_sequence(frame_id: u32) -> Vec<GfxPdu> {
    let mut pdus = vec![reset(1024, 768), create(0, 1024, 768), map(0, 0, 0)];
    pdus.extend(drawn_frame(frame_id));
    pdus
}

/// `NewEpoch` makes one `CapabilitiesAdvertise` with the session's sets,
/// and a second while it waits makes nothing (the session answers `started: false`); a confirm
/// then `ResetGraphics` emits `Epoch{2, reset}` then `Layout`, empties the surfaces and the cache
/// mirror, and answers `started: true` after the `Epoch`'s messages; a payload on an old surface
/// id after the reset is `target_protocol` unless a `CreateSurface` made it again.
#[test]
fn readvertise_follows_an_in_channel_reset() {
    let t0 = std::time::Instant::now();
    // Before the pipeline opens there is nothing to re-advertise.
    let mut client = Client::new();
    assert!(client.t.readvertise(t0).is_none());
    client.pdus(opening()).unwrap();
    // A second surface and a cache slot, which the reset must drop.
    client
        .pdus(vec![
            create(1, 64, 64),
            start(1),
            fill(1, [1, 2, 3], vec![rect(0, 0, 8, 8)]),
            store(1, 7, rect(0, 0, 8, 8)),
            end(1),
        ])
        .unwrap();
    assert_eq!(client.t.counts.cache_slots, 1);
    client.take();

    // The re-advertise: exactly the session's own sets.
    let pdu = client.t.readvertise(t0).expect("the pipeline is open");
    assert_eq!(pdu, gfx::caps_advertise());
    let GfxPdu::CapabilitiesAdvertise(advertise) = &pdu else {
        panic!("not an advertise: {pdu:?}");
    };
    let sets: Vec<CapabilitySet> = advertise
        .0
        .iter()
        .map(|raw| raw.parsed().unwrap().unwrap())
        .collect();
    assert_eq!(sets, gfx::advertised());
    assert_eq!(client.t.counts.readvertises, 1);
    assert!(client.t.asking());
    // A second while it waits: nothing.
    assert!(client.t.readvertise(t0).is_none());
    assert_eq!(client.t.counts.readvertises, 1);

    // The confirm, then the reset: the Epoch, then the Layout, then the new surface; the answer
    // after the Epoch's messages.
    client.pdus(vec![confirm_pdu()]).unwrap();
    assert_eq!(
        client.take(),
        [Out::Confirmed {
            caps: CapabilityVersion::V10_7
        }],
        "a confirm alone emits no display message"
    );
    assert!(client.t.asking(), "the next PDU decides");
    client.pdus(vec![reset(1024, 768)]).unwrap();
    assert_eq!(
        client.take(),
        [
            shown(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Reset,
            }),
            shown(DisplayMessage::Layout {
                width: 1024,
                height: 768,
            }),
            Out::EpochAnswer { started: true },
        ]
    );
    assert!(!client.t.asking());
    assert_eq!(client.t.counts.epochs, 2);
    assert_eq!(client.t.counts.resets, 1);
    assert_eq!(client.t.counts.unreset, 0);
    assert_eq!(client.t.counts.caps, Some("10.7"));
    assert_eq!(client.t.counts.cache_slots, 0);
    assert_eq!(client.t.counts.cache_bytes, 0);
    let json = client.t.counts.json();
    assert_eq!(
        [
            &json["epochs"],
            &json["readvertises"],
            &json["resets"],
            &json["unreset"]
        ],
        [
            &serde_json::json!(2),
            &serde_json::json!(1),
            &serde_json::json!(1),
            &serde_json::json!(0)
        ]
    );

    // The old surfaces are gone: a draw on either, or a paste from the old cache slot, is refused.
    for (what, pdu) in [
        (
            "a draw on surface 0",
            wire(
                0,
                Codec1Type::Planar,
                rect(0, 0, 4, 4),
                planar(4, 4, [1, 1, 1]),
            ),
        ),
        (
            "a fill on surface 1",
            fill(1, [1, 1, 1], vec![rect(0, 0, 2, 2)]),
        ),
    ] {
        let mut probe = Client::new();
        probe.pdus(opening()).unwrap();
        probe.t.readvertise(t0).unwrap();
        probe
            .pdus(vec![confirm_pdu(), reset(1024, 768), start(9)])
            .unwrap();
        let broken = probe.t.translate(pdu, &mut probe.out).expect_err(what);
        assert_eq!(broken.code, FailCode::TargetProtocol, "{what}: {broken:?}");
    }
    // Made again, surface 0 takes payloads; the frame goes to salsa frame's model, which follows
    // the Epoch: every message passes its rules.
    client
        .pdus(vec![create(0, 1024, 768), map(0, 0, 0)])
        .unwrap();
    client.pdus(drawn_frame(2)).unwrap();
    let out = client.take();
    assert!(matches!(
        out[0],
        Out::Display(DisplayMessage::CreateSurface { surface: 1, .. })
    ));
    let mut model = salsa_frame::model::Model::default();
    let mut whole = Client::new();
    whole.pdus(opening()).unwrap();
    whole.t.readvertise(t0).unwrap();
    whole.pdus(vec![confirm_pdu()]).unwrap();
    whole.pdus(reset_sequence(3)).unwrap();
    model_takes(
        &mut model,
        &display(whole.take()),
        "the epoch and its repaint",
    );
}

/// A confirm with no reset (Windows Server 2025) restarts what the host restarts:
/// `totalFramesDecoded` counts from the confirm (else Windows drops the connection), and, since the
/// host starts its ClearCodec V-bar storage again without saying so, the first ClearCodec payload
/// after it is forwarded with `FLAG_CACHE_RESET`, and only that one; its other bytes are as they
/// came. A confirm that a `ResetGraphics` follows starts an `Epoch`, which resets ClearCodec
/// itself, and sets nothing.
#[test]
fn confirm_without_a_reset_restarts_what_windows_restarts() {
    let clear = |flags: u8| {
        wire(
            0,
            Codec1Type::ClearCodec,
            rect(0, 0, 4, 4),
            vec![flags, 9, 1, 2, 3],
        )
    };
    let payloads = |out: Vec<Out>| -> Vec<Vec<u8>> {
        display(out)
            .into_iter()
            .filter_map(|m| match m {
                DisplayMessage::Codec(c) if c.codec == CODEC_CLEARCODEC => Some(c.payload),
                _ => None,
            })
            .collect()
    };
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.pdus(vec![start(1), clear(0x01), end(1)]).unwrap();
    assert_eq!(payloads(client.take()), [vec![0x01, 9, 1, 2, 3]]);
    let decoded = |acks: Vec<FrameAcknowledgePdu>| {
        acks.iter()
            .map(|a| (a.frame_id, a.total_frames_decoded))
            .collect::<Vec<_>>()
    };
    assert_eq!(decoded(client.acks(1, 0, true)), [(1, 1)]);
    client.t.readvertise(Instant::now()).unwrap();
    client.pdus(vec![confirm_pdu()]).unwrap();
    client
        .pdus(vec![
            start(2),
            fill(0, [1, 2, 3], vec![rect(0, 0, 1, 1)]),
            clear(0x01),
            clear(0x00),
            end(2),
        ])
        .unwrap();
    assert_eq!(
        payloads(client.take()),
        [vec![0x05, 9, 1, 2, 3], vec![0x00, 9, 1, 2, 3]]
    );
    assert_eq!(client.t.counts.clear_resets, 1);
    assert_eq!(decoded(client.acks(2, 0, true)), [(2, 1)]);

    // A reset: the Epoch resets ClearCodec, and the payload goes as it came.
    client.pdus(vec![confirm_pdu()]).unwrap();
    client
        .pdus(vec![reset(1024, 768), create(0, 1024, 768), map(0, 0, 0)])
        .unwrap();
    client.pdus(vec![start(3), clear(0x00), end(3)]).unwrap();
    assert_eq!(payloads(client.take()), [vec![0x00, 9, 1, 2, 3]]);
    assert_eq!(client.t.counts.clear_resets, 1);
}

/// A confirm then a `StartFrame` emits no `Epoch`; drawing on the surfaces
/// from before is forwarded; `unreset` counts it and the answer is `started: false`; a confirm
/// without `AVC_DISABLED`, of a version not advertised, or inside a frame is `target_protocol`.
#[test]
fn confirm_without_a_reset_carries_on() {
    let t0 = std::time::Instant::now();
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.take();
    client.t.readvertise(t0).unwrap();
    client.pdus(vec![confirm_pdu()]).unwrap();
    client.pdus(drawn_frame(5)).unwrap();
    let out = client.take();
    assert_eq!(
        out[..2],
        [
            Out::Confirmed {
                caps: CapabilityVersion::V10_7
            },
            Out::EpochAnswer { started: false }
        ]
    );
    let messages = display(out);
    assert!(
        !messages
            .iter()
            .any(|m| matches!(m, DisplayMessage::Epoch { .. })),
        "no Epoch: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, DisplayMessage::Codec(c) if c.surface == 1)),
        "the draw on the surface from before is forwarded"
    );
    assert_eq!(client.t.counts.epochs, 1);
    assert_eq!(client.t.counts.unreset, 1);
    assert_eq!(client.t.counts.resets, 0);
    assert!(!client.t.asking());
    // An unasked confirm without a reset: counted, and no answer.
    client.pdus(vec![confirm_pdu()]).unwrap();
    client.pdus(drawn_frame(6)).unwrap();
    assert_eq!(client.t.counts.unreset, 2);
    assert!(
        !client
            .take()
            .iter()
            .any(|o| matches!(o, Out::EpochAnswer { .. }))
    );

    // The confirm's checks hold for every confirm.
    let no_avc = GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::from(
        &CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::SCALEDMAP_DISABLE,
        },
    )));
    let v10 = GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::new(
        CapabilityVersion::V10,
        vec![0x20, 0, 0, 0],
    )));
    for (what, pdus) in [
        ("a confirm without AVC_DISABLED", vec![no_avc]),
        ("a confirm of V10", vec![v10]),
        ("a confirm inside a frame", vec![start(9), confirm_pdu()]),
    ] {
        let broken = refused(what, true, pdus);
        assert_eq!(broken.code, FailCode::TargetProtocol, "{what}: {broken:?}");
    }
}

/// The ack rules, over generated sequences of `FramesDone`, GFX frames, a re-advertise, its
/// confirm, and a reset or none: no frame that ended between the re-advertise and its confirm is
/// ever acked; `totalFramesDecoded` counts from 0 at every confirm; at a reset no ack of the old
/// pipeline follows; without a confirm in 5 s (on a simulated clock) the held frames are acked and the answer is
/// `started: false`; otherwise one ack a frame, in order, never ahead of the frames received,
/// never `Suspend`.
#[test]
fn acks_around_a_reset_keep_the_windows_rules() {
    use std::time::Duration;
    let mut rng = Rng(0x5eed_0035_acc5_0001);
    let (mut resets, mut unresets, mut expiries) = (0, 0, 0);
    for _ in 0..400 {
        let mut now = std::time::Instant::now();
        let mut client = Client::new();
        client.pdus(opening()).unwrap();
        client.take();
        // Each frame's id, and its pipeline (counted by the resets).
        let mut sent: Vec<(u32, u32)> = Vec::new();
        let mut held: Vec<u32> = Vec::new();
        let mut never: Vec<u32> = Vec::new();
        let mut acked: Vec<u32> = Vec::new();
        let mut pipeline = 0u32;
        let mut decoded = 0u32;
        let mut frames_this_pipeline = 0u64;
        let mut next_id = rng.below(1000) as u32;
        let mut done = 0u64;
        let mut waiting = false;
        let mut answers: Vec<bool> = Vec::new();
        let mut asked_answers = 0;
        for _ in 0..(1 + rng.below(60)) {
            match rng.below(9) {
                // A GFX frame, forwarded or dropped.
                0..=2 => {
                    let mut all = vec![start(next_id)];
                    if rng.below(2) == 0 {
                        let c = (next_id % 251) as u8;
                        all.push(wire(
                            0,
                            Codec1Type::Planar,
                            rect(0, 0, 4, 4),
                            planar(4, 4, [c, 3, 7]),
                        ));
                    }
                    all.push(end(next_id));
                    client.pdus(all).unwrap();
                    sent.push((next_id, pipeline));
                    frames_this_pipeline += 1;
                    if waiting {
                        held.push(next_id);
                    }
                    next_id = next_id.wrapping_add(1);
                }
                // The edge's NewEpoch.
                3 => {
                    let made = client.t.readvertise(now).is_some();
                    assert_eq!(made, !waiting, "a re-advertise only when none waits");
                    if made {
                        waiting = true;
                        asked_answers += 1;
                    } else {
                        // The session answers this one false at once.
                        asked_answers += 1;
                        answers.push(false);
                    }
                }
                // The confirm, then a reset or not.
                4 => {
                    let asked = waiting;
                    client.pdus(vec![confirm_pdu()]).unwrap();
                    decoded = 0;
                    if asked {
                        never.append(&mut held);
                        waiting = false;
                    }
                    if rng.below(2) == 0 {
                        client.pdus(reset_sequence(next_id)).unwrap();
                        pipeline += 1;
                        resets += 1;
                        sent.push((next_id, pipeline));
                        frames_this_pipeline = 1;
                        next_id = next_id.wrapping_add(1);
                    } else {
                        client.pdus(drawn_frame(next_id)).unwrap();
                        sent.push((next_id, pipeline));
                        frames_this_pipeline += 1;
                        next_id = next_id.wrapping_add(1);
                        unresets += 1;
                    }
                    for o in client.take() {
                        if let Out::EpochAnswer { started } = o {
                            answers.push(started);
                        }
                    }
                }
                // Time passes: past 5 s with no confirm, the held frames are let go.
                5 => {
                    now += Duration::from_millis(rng.below(6_000));
                    if client.t.confirm_expired(now) {
                        assert!(waiting);
                        answers.push(false);
                        expiries += 1;
                        held.clear();
                        waiting = false;
                    } else if waiting {
                        assert!(client.t.confirm_deadline().unwrap() > now);
                    }
                }
                // FramesDone, which may lag, repeat or run ahead.
                _ => {
                    done = match rng.below(3) {
                        0 => done.saturating_sub(rng.below(3)),
                        1 => done + rng.below(4),
                        _ => rng.below(128),
                    };
                    let queue_bytes = match rng.below(3) {
                        0 => 0,
                        1 => u32::MAX,
                        _ => rng.next() as u32,
                    };
                    for ack in client.acks(done, queue_bytes, rng.below(5) != 0) {
                        assert_ne!(ack.queue_depth, QueueDepth::Suspend);
                        assert!(
                            !never.contains(&ack.frame_id),
                            "a frame between a re-advertise and its confirm was acked"
                        );
                        assert!(
                            !held.contains(&ack.frame_id),
                            "a held frame was acked before its confirm or timeout"
                        );
                        let (_, of) = sent.iter().find(|(id, _)| *id == ack.frame_id).unwrap();
                        assert_eq!(*of, pipeline, "an ack of an old pipeline after its reset");
                        decoded += 1;
                        assert_eq!(
                            ack.total_frames_decoded, decoded,
                            "totalFramesDecoded counts from the latest confirm"
                        );
                        assert!(
                            u64::from(ack.total_frames_decoded) <= frames_this_pipeline,
                            "never ahead of the frames received"
                        );
                        if let Some(&last) = acked.last() {
                            let pos = |id| sent.iter().position(|(s, _)| *s == id).unwrap();
                            assert!(pos(ack.frame_id) > pos(last), "in order");
                        }
                        acked.push(ack.frame_id);
                    }
                }
            }
        }
        // Each frame is acked at most once.
        let mut unique = acked.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), acked.len(), "one ack a frame");
        // Every NewEpoch that made a re-advertise was answered, or still waits.
        let pending = usize::from(client.t.asking());
        assert_eq!(answers.len() + pending, asked_answers);
    }
    assert!(
        resets > 50 && unresets > 50 && expiries > 20,
        "{resets} {unresets} {expiries}"
    );
}

/// A confirm and `ResetGraphics` with no `NewEpoch` (the host's own reset)
/// emit an `Epoch` with the reason `reset`, and no `EpochAnswer`.
#[test]
fn an_unasked_reset_starts_an_epoch() {
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    client.pdus(drawn_frame(1)).unwrap();
    client.take();
    client.pdus(vec![confirm_pdu()]).unwrap();
    client.pdus(reset_sequence(2)).unwrap();
    let out = client.take();
    assert!(
        !out.iter().any(|o| matches!(o, Out::EpochAnswer { .. })),
        "no answer: {out:?}"
    );
    assert_eq!(
        out[1],
        shown(DisplayMessage::Epoch {
            epoch: 2,
            reason: EpochReason::Reset,
        })
    );
    assert_eq!(client.t.counts.epochs, 2);
    assert_eq!(client.t.counts.resets, 1);
    assert_eq!(client.t.counts.readvertises, 0);
    // Frame 1 of the old pipeline is never acked; frame 2 is the new pipeline's first.
    let acks = client.acks(u64::MAX, 0, true);
    assert_eq!(
        acks.iter()
            .map(|a| (a.frame_id, a.total_frames_decoded))
            .collect::<Vec<_>>(),
        [(2, 1)]
    );
    // And a third epoch, the same way.
    client.pdus(vec![confirm_pdu()]).unwrap();
    client.pdus(reset_sequence(3)).unwrap();
    assert_eq!(
        client.take()[1],
        shown(DisplayMessage::Epoch {
            epoch: 3,
            reason: EpochReason::Reset,
        })
    );
}

mod h264;

// --- Keyboard layouts and lock states -------------------------------------------------------------

/// The connection carries the session's layout, its KLID, keyboard type and subtype,
/// with 12 function keys; `None` is US. The dev stats' `keyboard` says the same.
#[test]
fn rdp_config_carries_the_session_layout() {
    use ironrdp_pdu::gcc::KeyboardType;
    use salsa_ipc::layout::KeyboardLayout;
    let rows = [
        (None, 0x0409, KeyboardType::IBM_ENHANCED, 0),
        (
            Some(KeyboardLayout::De),
            0x0407,
            KeyboardType::IBM_ENHANCED,
            0,
        ),
        (Some(KeyboardLayout::Jp), 0x0411, KeyboardType::JAPANESE, 2),
    ];
    for (keyboard, klid, ty, subtype) in rows {
        let config = connect::config(&target([7; 32]), 1280, 720, false, keyboard, None);
        assert_eq!(config.keyboard_layout, klid, "{keyboard:?}");
        assert_eq!(config.keyboard_type, ty, "{keyboard:?}");
        assert_eq!(config.keyboard_subtype, subtype, "{keyboard:?}");
        assert_eq!(config.keyboard_functional_keys_count, 12, "{keyboard:?}");
    }
    // Every layout goes as its table row says.
    for layout in KeyboardLayout::ALL {
        let config = connect::config(&target([7; 32]), 1280, 720, false, Some(layout), None);
        assert_eq!(config.keyboard_layout, layout.klid());
        assert_eq!(config.keyboard_type, KeyboardType(layout.keyboard_type()));
        assert_eq!(config.keyboard_subtype, layout.subtype());
    }
    // The dev stats.
    assert_eq!(
        super::keyboard_json(None),
        serde_json::json!({"layout": null, "klid": 1033, "type": 4, "subtype": 0})
    );
    assert_eq!(
        super::keyboard_json(Some(KeyboardLayout::Jp)),
        serde_json::json!({"layout": "jp", "klid": 1041, "type": 7, "subtype": 2})
    );
    let stats = super::Stats {
        keyboard: Some(KeyboardLayout::De),
        ..super::Stats::default()
    };
    let json: serde_json::Value = serde_json::from_str(&stats.json()).unwrap();
    assert_eq!(
        json["keyboard"],
        serde_json::json!({"layout": "de", "klid": 1031, "type": 4, "subtype": 0})
    );
    assert_eq!(json["keys"]["syncs"], 0);
}

/// In a session whose layout isn't US, a printable keysym goes as a Unicode event, and is dropped
/// without `INPUT_FLAG_UNICODE`; in a shortcut it is the key that types it there; named keys go by
/// the table. In a `Us` session (and one with no layout) the US table still applies.
#[test]
fn rdp_keysyms_in_a_non_us_session_go_as_unicode() {
    use salsa_ipc::layout::KeyboardLayout;
    let de = || controls().with_layout(Some(KeyboardLayout::De));

    // `a` and `@`, with nothing down, then with Control down: Unicode events each time.
    let mut c = de();
    assert_eq!(sym(&mut c, 0x61, true), uni('a'));
    assert!(sym(&mut c, 0x61, false).is_empty());
    assert_eq!(sym(&mut c, 0x40, true), uni('@'));
    assert!(sym(&mut c, 0x40, false).is_empty());
    assert_eq!(
        sym(&mut c, 0xFFE3, true),
        [press(0x1D)],
        "Control_L is named"
    );
    // Ctrl+Z means z, which is where a US keyboard has Y.
    assert_eq!(sym(&mut c, 0x7A, true), [press(0x15)], "z with Control");
    assert_eq!(sym(&mut c, 0x7A, false), [lift(0x15)]);
    assert_eq!(sym(&mut c, 0x40, true), uni('@'), "@ with Control down");
    assert!(sym(&mut c, 0x40, false).is_empty());
    assert_eq!(sym(&mut c, 0xFFE3, false), [lift(0x1D)]);
    // With Alt and Shift down too.
    assert_eq!(sym(&mut c, 0xFFE9, true), [press(0x38)]);
    assert_eq!(sym(&mut c, 0x71, true), [press(0x10)]);
    assert_eq!(sym(&mut c, 0x71, false), [lift(0x10)]);
    assert_eq!(sym(&mut c, 0xFFE9, false), [lift(0x38)]);
    assert_eq!(sym(&mut c, 0xFFE1, true), [press(0x2A)]);
    assert_eq!(sym(&mut c, 0x41, true), uni('A'));
    assert!(sym(&mut c, 0x41, false).is_empty());
    assert_eq!(sym(&mut c, 0xFFE1, false), [lift(0x2A)]);
    // Named keys are their scancodes.
    assert_eq!(sym(&mut c, 0xFF0D, true), [press(0x1C)], "Return");
    assert_eq!(sym(&mut c, 0xFF0D, false), [lift(0x1C)]);
    assert_eq!(sym(&mut c, 0xFF51, true), [press(0xE04B)], "Left");
    assert_eq!(sym(&mut c, 0xFF51, false), [lift(0xE04B)]);
    // Physical keys pass through.
    assert_eq!(
        c.key(Key::Scancode {
            code: 0x10,
            down: true
        }),
        [press(0x10)]
    );
    // Counts: scancodes Control, z, Alt, q, Shift, Return, Left and the physical Q; Unicode a, @,
    // @, A.
    assert_eq!(counted(&c), (8, 4, 0));

    // Without INPUT_FLAG_UNICODE the characters count as dropped; named keys still go.
    let mut c = Controls::new(Input::new(1024, 768), false, Arc::default())
        .with_layout(Some(KeyboardLayout::De));
    assert!(sym(&mut c, 0x61, true).is_empty());
    assert!(sym(&mut c, 0x61, false).is_empty());
    assert!(sym(&mut c, 0xFFE3, true).len() == 1);
    assert!(sym(&mut c, 0x40, true).is_empty());
    assert_eq!(sym(&mut c, 0xFF0D, true), [press(0x1C)]);
    assert_eq!(counted(&c), (2, 0, 2));

    // Every other layout but US: `gb` included, whose `@` is elsewhere.
    for layout in KeyboardLayout::ALL {
        let mut c = controls().with_layout(Some(layout));
        let a = sym(&mut c, 0x61, true);
        if layout == KeyboardLayout::Us {
            assert_eq!(a, [press(0x1E)], "{layout:?}");
        } else {
            assert_eq!(a, uni('a'), "{layout:?}");
        }
    }
    // A Us session and one with no layout use the US table.
    for keyboard in [None, Some(KeyboardLayout::Us)] {
        let mut c = controls().with_layout(keyboard);
        assert_eq!(sym(&mut c, 0x61, true), [press(0x1E)], "{keyboard:?}");
        assert_eq!(sym(&mut c, 0x61, false), [lift(0x1E)]);
        assert_eq!(sym(&mut c, 0xFFE3, true), [press(0x1D)]);
        assert_eq!(
            sym(&mut c, 0x40, true),
            [press(0x03)],
            "@ under Control is its key"
        );
    }
}

/// An agent's `key` names keys: a character's plain keysym is the key that types it on the
/// session's layout, with Shift down too, and its text (by Unicode keysyms) stays characters.
#[test]
fn rdp_an_agent_s_key_is_the_key_it_names() {
    use salsa_ipc::layout::KeyboardLayout;
    let mut c = controls()
        .with_layout(Some(KeyboardLayout::De))
        .for_agent(true);
    assert_eq!(sym(&mut c, 0x7A, true), [press(0x15)]);
    assert_eq!(sym(&mut c, 0x7A, false), [lift(0x15)]);
    assert_eq!(sym(&mut c, 0x0100_007A, true), uni('z'));
    assert!(sym(&mut c, 0x0100_007A, false).is_empty());
    // A character no key types alone.
    assert_eq!(sym(&mut c, 0x40, true), uni('@'));
    assert!(sym(&mut c, 0x40, false).is_empty());
    let mut c = controls().for_agent(true);
    assert_eq!(sym(&mut c, 0xFFE1, true), [press(0x2A)]);
    assert_eq!(sym(&mut c, 0x37, true), [press(0x08)], "Shift+7");
    assert_eq!(sym(&mut c, 0x37, false), [lift(0x08)]);
    // The text a host other than Windows gets: a shifted character, with its Shift.
    assert_eq!(sym(&mut c, 0x41, true), [press(0x1E)]);
}

/// A `Sync` is exactly a `TS_SYNC_EVENT` of its flags; behind a clipboard hold it
/// waits with the keys and keeps its place; `keys.syncs` counts each one sent. The IPC reader
/// routes it to the session.
#[test]
fn rdp_sync_goes_in_order_with_keys() {
    use ironrdp_pdu::input::fast_path::SynchronizeFlags;
    use std::sync::atomic::Ordering::Relaxed;
    let mut c = controls();
    let sync = |locks| FastPathInputEvent::SyncEvent(SynchronizeFlags::from_bits_truncate(locks));
    assert_eq!(
        c.key(Key::Sync { locks: 5 }),
        [FastPathInputEvent::SyncEvent(
            SynchronizeFlags::SCROLL_LOCK | SynchronizeFlags::CAPS_LOCK
        )]
    );
    assert_eq!(c.counts.syncs.load(Relaxed), 1);
    assert_eq!(c.key(Key::Sync { locks: 15 }), [sync(15)]);
    assert_eq!(
        sync(15),
        FastPathInputEvent::SyncEvent(SynchronizeFlags::all())
    );
    assert_eq!(c.counts.syncs.load(Relaxed), 2);
    // A Sync changes nothing that is held.
    assert_eq!(sym(&mut c, 0x61, true), [press(0x1E)]);
    assert_eq!(c.key(Key::Sync { locks: 0 }), [sync(0)]);
    assert_eq!(sym(&mut c, 0x61, false), [lift(0x1E)]);
    assert_eq!(c.counts.syncs.load(Relaxed), 3);

    // Behind a hold: a key, the Sync, another key all wait, and go in that order.
    let t0 = Instant::now();
    c.hold(t0 + Duration::from_secs(1));
    assert!(sym(&mut c, 0x62, true).is_empty());
    assert!(c.key(Key::Sync { locks: 4 }).is_empty(), "the Sync waits");
    assert!(sym(&mut c, 0x62, false).is_empty());
    assert_eq!(c.counts.syncs.load(Relaxed), 3, "not sent yet");
    assert_eq!(c.resume(), [press(0x30), sync(4), lift(0x30)]);
    assert_eq!(c.counts.syncs.load(Relaxed), 4);
    // A release (a detach, a freeze) drops a Sync that waited, with the keys.
    c.hold(t0 + Duration::from_secs(1));
    assert!(c.key(Key::Sync { locks: 2 }).is_empty());
    c.release();
    assert!(c.resume().is_empty());
    assert_eq!(c.counts.syncs.load(Relaxed), 4);
    assert_eq!(c.counts.json()["syncs"], 4);

    // The IPC reader routes it.
    use super::{Event, route};
    use salsa_ipc::ToAdapter;
    assert!(matches!(
        route(ToAdapter::Sync { locks: 6 }),
        Some(Event::Sync(6))
    ));
}

/// RDP's pointer path records a move's clamped position; a press, a release
/// or a wheel notch at the same place records nothing.
#[test]
fn rdp_pointer_positions_are_recorded_when_they_move() {
    use crate::recorder::tests::{ID, capture_hooks, recorded_pointers, recording};
    use crate::recorder::{End, Recorder};
    use salsa_ipc::RecordingMode;

    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _edge, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut controls = super::test_controls();
    let mut go = |x, y, buttons, wheel| {
        let p = PointerInput {
            x,
            y,
            buttons,
            wheel,
            relative: None,
        };
        super::pointer_input(&mut controls, Some(&r), p)
    };
    let moved = |events: &[FastPathInputEvent]| {
        events.iter().any(|e| {
            matches!(e, FastPathInputEvent::MouseEvent(m) if m.flags.contains(PointerFlags::MOVE))
        })
    };
    assert!(moved(&go(10, 20, 0, None)));
    // A press, a release and a wheel notch where it is: events, but no move and no record.
    for (buttons, wheel) in [(1, None), (0, None), (0, Some(WheelStep::Up))] {
        let events = go(10, 20, buttons, wheel);
        assert_eq!(events.len(), 1);
        assert!(!moved(&events));
    }
    // Clamped to the output; the same clamped place again records nothing.
    assert!(moved(&go(5000, 900, 0, None)));
    assert!(go(1500, 800, 0, None).is_empty());
    assert!(moved(&go(30, 40, 4, None)));
    drop(go);
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(recorded_pointers(&path), [(10, 20), (1023, 767), (30, 40)]);
}

/// `--window`'s hold, on a test clock with a real translator. A quarter of
/// the way through, the acks stop while the translator keeps owing them; W is the most owed at
/// once; the hold ends when no frame has ended for 1 s after one did (the host waited), or after
/// 3 s; then every owed ack goes, in order, for frames the model has and no others; the first
/// frame after the release gives `resumed`. A watch that ends during the hold sends nothing more.
#[test]
fn window_probe_holds_acks_then_sends_them_all() {
    use crate::rdp::watch::{WINDOW_HOLD, WINDOW_QUIET, Window};
    let t0 = std::time::Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let time = Duration::from_secs(8);
    let ids = |acks: &[FrameAcknowledgePdu]| acks.iter().map(|a| a.frame_id).collect::<Vec<_>>();

    // A host that waits: 5 frames during the hold, then nothing.
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    let mut window = Window::new();
    assert_eq!(window.due(t0, time), Some(ms(2000)), "a quarter of 8 s");
    for f in 1..=3 {
        client.pdus(drawn_frame(f)).unwrap();
        window.frames_ended(ms(100 * u64::from(f)), client.t.unacked());
        assert_eq!(
            ids(&frame_acks(window.take_acks(&mut client.t, f.into()))),
            [f]
        );
    }
    assert!(
        !window.step(ms(2000), t0, client.t.unacked()),
        "the hold starts"
    );
    assert!(window.holding());
    for (i, f) in (4..=8).enumerate() {
        client.pdus(drawn_frame(f)).unwrap();
        window.frames_ended(ms(2100 + 100 * i as u64), client.t.unacked());
        assert!(
            window.take_acks(&mut client.t, f.into()).is_empty(),
            "held: {f}"
        );
    }
    assert_eq!(client.t.unacked(), 5, "the translator still owes them");
    assert_eq!(window.seen.w, 5);
    let due = window.due(t0, time).unwrap();
    assert_eq!(
        due,
        ms(2500) + WINDOW_QUIET,
        "1 s after the last frame's end"
    );
    assert!(window.step(due, t0, client.t.unacked()), "released");
    assert!(!window.holding());
    // The model has frames up to 7 only: 4 to 7 go, in order, and 8 when it has 8.
    assert_eq!(
        ids(&frame_acks(window.take_acks(&mut client.t, 7))),
        [4, 5, 6, 7]
    );
    assert_eq!(ids(&frame_acks(window.take_acks(&mut client.t, 8))), [8]);
    client.pdus(drawn_frame(9)).unwrap();
    window.frames_ended(due + Duration::from_millis(40), client.t.unacked());
    window.frames_ended(due + Duration::from_millis(90), client.t.unacked());
    let seen = &window.seen;
    assert_eq!(seen.held_at, Some(Duration::from_millis(2000)));
    assert_eq!(seen.held, Some(Duration::from_millis(1500)));
    assert!(seen.stalled);
    assert_eq!(
        seen.resumed,
        Some(Duration::from_millis(40)),
        "the first end after it"
    );
    assert_eq!(window.due(t0, time), None, "once");
    let json = seen.json();
    assert_eq!(json["held_at_ms"], 2000.0);
    assert_eq!(json["held_ms"], 1500.0);
    assert_eq!(json["w"], 5);
    assert_eq!(json["stalled"], true);
    assert_eq!(json["resumed_ms"], 40.0);

    // A host that doesn't wait: a frame every 500 ms; the hold ends at 3 s.
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    let mut window = Window::new();
    window.step(ms(2000), t0, client.t.unacked());
    for (i, f) in (1..=6).enumerate() {
        client.pdus(drawn_frame(f)).unwrap();
        window.frames_ended(ms(2000 + 500 * i as u64), client.t.unacked());
        assert!(window.take_acks(&mut client.t, f.into()).is_empty());
    }
    assert_eq!(window.due(t0, time), Some(ms(2000) + WINDOW_HOLD));
    assert!(window.step(ms(5000), t0, client.t.unacked()));
    assert_eq!(
        ids(&frame_acks(window.take_acks(&mut client.t, 6))),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(window.seen.w, 6);
    assert!(!window.seen.stalled);
    assert_eq!(window.seen.held, Some(WINDOW_HOLD));
    assert_eq!(window.seen.resumed, None, "no frame after the release yet");
    assert_eq!(window.seen.json()["resumed_ms"], serde_json::Value::Null);

    // A watch that ends during the hold: its hold lasted until then, and nothing was acked.
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    let mut window = Window::new();
    window.step(ms(2000), t0, client.t.unacked());
    client.pdus(drawn_frame(1)).unwrap();
    window.frames_ended(ms(2100), client.t.unacked());
    window.ended(ms(2600));
    assert!(window.take_acks(&mut client.t, 1).is_empty());
    assert_eq!(window.seen.held, Some(Duration::from_millis(600)));
    assert!(!window.seen.stalled);
}

/// `fps_max`, on a test clock. Frames that end a second apart are in different seconds; a
/// steady 30 a second gives 30 however long the watch; frames read at one instant (the server
/// catching up after it was held up) count together; a pause counts nothing. Whatever the pacing,
/// it is at most every frame and at least the busiest whole second's share: what probe.sh checks
/// of the report.
#[test]
fn fps_max_is_the_most_frames_ending_within_one_second() {
    use salsa_proto::display::FrameRate;
    let t0 = std::time::Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);

    let mut rate = FrameRate::default();
    rate.ended(ms(0), 1);
    rate.ended(ms(1000), 1);
    assert_eq!(rate.max, 1, "a second apart");
    rate.ended(ms(1999), 1);
    assert_eq!(rate.max, 2, "under a second apart");

    // 30 a second for 3 s, one every 33⅓ ms: 90 frames, 30 in any second.
    let mut rate = FrameRate::default();
    for f in 0..90u64 {
        rate.ended(ms(f * 100 / 3), 1);
    }
    assert_eq!(rate.max, 30);

    // 20 a second, then nothing for 700 ms, then 25 read at once, then 20 a second again.
    let mut rate = FrameRate::default();
    let mut total = 0;
    for f in 0..20u64 {
        rate.ended(ms(f * 50), 1);
        total += 1;
    }
    rate.ended(ms(1650), 25);
    total += 25;
    assert_eq!(
        rate.max,
        25 + 6,
        "the burst and the frames of 700 to 950 ms"
    );
    for f in 0..20u64 {
        rate.ended(ms(1700 + f * 50), 1);
        total += 1;
    }
    assert_eq!(
        rate.max,
        25 + 19,
        "the burst and the 19 after it within the second"
    );
    // Watched for 2.7 s: three whole seconds, and the busiest holds at least a third of all.
    assert!(
        rate.max <= total && rate.max * 3 >= total,
        "{} of {total}",
        rate.max
    );
}

/// The adapter reads the server's platform from its Demand Active's General
/// capability set: Windows notifies its logon, and an agent's settles wait for it. FreeRDP's
/// servers name their own platform (UNIX); any other PDU, or a Demand Active without a General
/// set, says nothing.
#[test]
fn a_windows_server_is_known_by_its_demand_active() {
    use ironrdp_pdu::rdp::capability_sets::{
        self as caps, DemandActive, General, GeneralExtraFlags, MajorPlatformType,
        MinorPlatformType, ServerDemandActive,
    };
    use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
    let demand = |sets: Vec<caps::CapabilitySet>| {
        let header = ShareControlHeader {
            share_control_pdu: ShareControlPdu::ServerDemandActive(ServerDemandActive {
                pdu: DemandActive {
                    source_descriptor: "RDP".into(),
                    capability_sets: sets,
                },
            }),
            pdu_source: 1002,
            share_id: 0x1_03ea,
        };
        let data = encode_vec(&header).unwrap();
        encode_vec(&X224(mcs::McsMessage::SendDataIndication(
            mcs::SendDataIndication {
                initiator_id: 1002,
                channel_id: 1003,
                user_data: data.into(),
            },
        )))
        .unwrap()
    };
    let general = |major, minor| {
        caps::CapabilitySet::General(General {
            major_platform_type: major,
            minor_platform_type: minor,
            protocol_version: caps::PROTOCOL_VER,
            extra_flags: GeneralExtraFlags::empty(),
            refresh_rect_support: true,
            suppress_output_support: true,
        })
    };
    let windows = demand(vec![general(
        MajorPlatformType::WINDOWS,
        MinorPlatformType::WINDOWS_NT,
    )]);
    assert!(connect::server_is_windows(&windows));
    let unix = demand(vec![general(
        MajorPlatformType::UNIX,
        MinorPlatformType::NATIVE_XSERVER,
    )]);
    assert!(!connect::server_is_windows(&unix));
    assert!(!connect::server_is_windows(&demand(Vec::new())));
    assert!(!connect::server_is_windows(&channel_chunk(
        1003, 4, 3, b"abcd"
    )));
    assert!(!connect::server_is_windows(b"\x03\x00"));
}

/// ARC: the client's Confirm Active says it supports auto-reconnect, which Windows needs before it
/// gives an Auto-Reconnect Cookie; the rest of it is as IronRDP made it, and any other PDU is left
/// alone.
#[test]
fn the_confirm_active_says_auto_reconnect_is_supported() {
    use ironrdp_pdu::rdp::capability_sets::{
        self as caps, ClientConfirmActive, DemandActive, General, GeneralExtraFlags,
        MajorPlatformType, MinorPlatformType,
    };
    use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
    let general = |extra_flags| {
        caps::CapabilitySet::General(General {
            major_platform_type: MajorPlatformType::UNIX,
            minor_platform_type: MinorPlatformType::UNSPECIFIED,
            protocol_version: caps::PROTOCOL_VER,
            extra_flags,
            refresh_rect_support: false,
            suppress_output_support: false,
        })
    };
    let confirm = |extra_flags| {
        let header = ShareControlHeader {
            share_control_pdu: ShareControlPdu::ClientConfirmActive(ClientConfirmActive {
                originator_id: 1002,
                pdu: DemandActive {
                    source_descriptor: "IRONRDP".into(),
                    capability_sets: vec![
                        general(extra_flags),
                        caps::CapabilitySet::Pointer(caps::Pointer {
                            color_pointer_cache_size: 25,
                            pointer_cache_size: 25,
                        }),
                    ],
                },
            }),
            pdu_source: 1007,
            share_id: 0x1_03ea,
        };
        encode_vec(&X224(mcs::McsMessage::SendDataRequest(
            mcs::SendDataRequest {
                initiator_id: 1007,
                channel_id: 1003,
                user_data: encode_vec(&header).unwrap().into(),
            },
        )))
        .unwrap()
    };
    let ironrdp =
        GeneralExtraFlags::FASTPATH_OUTPUT_SUPPORTED | GeneralExtraFlags::NO_BITMAP_COMPRESSION_HDR;
    assert_eq!(
        connect::auto_reconnect_supported(&confirm(ironrdp)),
        Some(confirm(
            ironrdp | GeneralExtraFlags::AUTORECONNECT_SUPPORTED
        ))
    );
    assert_eq!(
        connect::auto_reconnect_supported(&channel_chunk(1003, 4, 3, b"abcd")),
        None
    );
    assert_eq!(connect::auto_reconnect_supported(b"\x03\x00"), None);
}

// --- The rich clipboard: "HTML Format" and CF_DIB, against the server half --------------------

/// The server's "HTML Format", by an id of its own.
fn html_format() -> ClipboardFormat {
    ClipboardFormat::new(ClipboardFormatId::new(0xC1F0))
        .with_name(ClipboardFormatName::new("HTML Format"))
}

/// A 2 × 1 24-bit bottom-up DIB: a red pixel, then a blue one.
fn tiny_dib() -> Vec<u8> {
    let mut d = Vec::new();
    for v in [40u32, 2, 1] {
        d.extend_from_slice(&v.to_le_bytes());
    }
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&24u16.to_le_bytes());
    d.extend_from_slice(&[0; 24]);
    d.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]);
    d
}

/// A PNG of `tiny_dib`'s picture.
fn tiny_png() -> Vec<u8> {
    crate::clip_image::dib_to_png(&tiny_dib()).unwrap()
}

fn rich_clip(text: Option<&str>, html: Option<&str>, png: Option<Vec<u8>>) -> salsa_ipc::RichClip {
    salsa_ipc::RichClip {
        text: text.map(Into::into),
        html: html.map(Into::into),
        png: png.map(salsa_ipc::ClipBytes::new),
    }
}

/// The controller's text, HTML and image are advertised together and handed over as
/// CF_UNICODETEXT, a sanitized CF_HTML and a CF_DIB; a server's copy of the three is fetched a
/// format at a time and reaches the edge as one rich clip, its HTML sanitized and its image a
/// PNG.
#[test]
fn cliprdr_html_and_images_cross_both_ways() {
    let t0 = Instant::now();
    let mut w = Wire::new("both");
    w.start(t0);

    // To the target.
    w.rich(
        rich_clip(
            Some("hi"),
            Some(r#"<b>hi</b><img src="\\evil\share\x.png"><a href="file:///C:/x">x</a>"#),
            Some(tiny_png()),
        ),
        t0,
    );
    assert_eq!(w.advertised().last().unwrap(), &[13, 0xC0A0, 8]);
    let named = w.sent().iter().rev().find_map(|pdu| match pdu {
        ClipboardPdu::FormatList(list) => Some(
            list.get_formats(true).unwrap()[1]
                .name()
                .map(|n| n.value().to_owned()),
        ),
        _ => None,
    });
    assert_eq!(named, Some(Some("HTML Format".to_owned())));
    w.server_pastes(ClipboardFormatId::new(0xC0A0), t0);
    let html = w.seen().data.last().unwrap().clone().expect("CF_HTML");
    assert_eq!(
        crate::clip_html::from_cf_html(&html).as_deref(),
        Some("<b>hi</b><img><a>x</a>"),
        "sanitized: no UNC path, no file:"
    );
    w.server_pastes(ClipboardFormatId::CF_DIB, t0);
    let dib = w.seen().data.last().unwrap().clone().expect("CF_DIB");
    // 32 bits, bottom-up, the same two pixels.
    assert_eq!(dib[4..16], [2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 32, 0]);
    assert_eq!(dib[40..], [0, 0, 255, 0, 255, 0, 0, 0]);
    w.server_pastes(CF_UNICODETEXT, t0);
    assert_eq!(
        w.seen().data.last().unwrap().as_deref(),
        Some(&utf16le("hi\0")[..])
    );

    // From the target: a request at a time, text, HTML, then the image.
    w.server_copies(
        &[
            text_format(),
            html_format(),
            ClipboardFormat::new(ClipboardFormatId::CF_DIB),
        ],
        t0,
    );
    assert_eq!(w.seen().requests, [13]);
    let mut text = utf16le("copied");
    text.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(text), t0);
    assert_eq!(w.seen().requests, [13, 0xC1F0]);
    w.server_gives(
        OwnedFormatDataResponse::new_data(crate::clip_html::to_cf_html(
            r#"<i>it</i><img src="file://evil/x"><script>x()</script>"#,
        )),
        t0,
    );
    assert_eq!(w.seen().requests, [13, 0xC1F0, 8]);
    assert!(
        w.rich_clips().is_empty(),
        "nothing goes before the last format"
    );
    w.server_gives(OwnedFormatDataResponse::new_data(tiny_dib()), t0);
    let clips = w.rich_clips();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].text.as_ref().unwrap().as_str(), "copied");
    assert_eq!(clips[0].html.as_ref().unwrap().as_str(), "<i>it</i><img>");
    assert_eq!(clips[0].png.as_ref().unwrap().as_slice(), &tiny_png()[..]);
    assert!(w.texts().is_empty() && w.notices().is_empty());

    // A failed or unreadable format is left out, and the rest goes.
    w.server_copies(
        &[
            text_format(),
            ClipboardFormat::new(ClipboardFormatId::CF_DIB),
        ],
        t0,
    );
    let mut text = utf16le("again");
    text.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(text), t0);
    w.server_gives(OwnedFormatDataResponse::new_data(vec![1, 2, 3]), t0);
    assert_eq!(w.texts(), ["again"], "text alone is the plain-text message");
    // An image alone.
    w.server_copies(&[ClipboardFormat::new(ClipboardFormatId::CF_DIB)], t0);
    w.server_gives(OwnedFormatDataResponse::new_data(tiny_dib()), t0);
    let last = w.rich_clips().last().copied().cloned().unwrap();
    assert_eq!(last.formats(), "image");

    // A newer copy while one is fetched: the old request's answer is dropped.
    let before = w.edge.len();
    w.server_copies(&[text_format(), html_format()], t0);
    w.server_copies(&[text_format()], t0);
    let mut old = utf16le("old");
    old.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(old), t0);
    assert_eq!(w.edge.len(), before, "the old copy's answer goes nowhere");
    let mut new = utf16le("new");
    new.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(new), t0);
    assert_eq!(w.texts().last(), Some(&"new"));
    assert_eq!(w.edge.len(), before + 1);
    // A newer copy of nothing the clipboard carries (files) ends the fetch too: the old copy
    // never reaches the edge.
    w.server_copies(&[text_format(), html_format()], t0);
    w.server_copies(&[ClipboardFormat::new(ClipboardFormatId::CF_HDROP)], t0);
    let mut gone = utf16le("gone");
    gone.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(gone), t0);
    assert_eq!(w.edge.len(), before + 1, "the files' copy replaced it");
}

/// An image the DIB can't carry (beyond `clip_image`'s bounds: a 5K screenshot) is never
/// offered to the server: it is left out from its header, the rest of the paste goes, and the
/// controller's notice names the image. One whose pixels fail when the server asks is named
/// too; and so is a server's image that is too large or unreadable, beside its text.
#[test]
fn cliprdr_an_image_it_cannot_carry_is_left_out_and_named() {
    use crate::clip_image::png_header;
    let t0 = Instant::now();
    let at = |s: u64| t0 + Duration::from_secs(s);
    let mut w = Wire::new("both");
    w.start(t0);

    // A 5K screenshot with its text: the text alone is offered.
    w.rich(
        rich_clip(Some("hi"), None, Some(png_header(5120, 2880))),
        t0,
    );
    assert_eq!(w.advertised().last().unwrap(), &[13]);
    assert_eq!(w.notices(), [("clipboard_to_remote", "size:image", 1)]);
    w.server_pastes(ClipboardFormatId::CF_DIB, t0);
    assert_eq!(
        w.seen().data.last(),
        Some(&None),
        "never offered, never given"
    );
    // Alone, nothing is offered: the server's clipboard keeps the text before it.
    let lists = w.advertised().len();
    w.rich(rich_clip(None, None, Some(png_header(5120, 2880))), at(2));
    assert_eq!(w.advertised().len(), lists);
    assert_eq!(w.notices()[1], ("clipboard_to_remote", "size:image", 1));
    w.server_pastes(CF_UNICODETEXT, at(2));
    assert_eq!(
        w.seen().data.last().unwrap().as_deref(),
        Some(&utf16le("hi\0")[..])
    );
    // A header within the bounds with no pixels behind it: offered, and named when it fails.
    w.rich(rich_clip(None, None, Some(png_header(2, 1))), at(4));
    assert_eq!(w.advertised().last().unwrap(), &[8]);
    w.server_pastes(ClipboardFormatId::CF_DIB, at(4));
    assert_eq!(w.seen().data.last(), Some(&None));
    assert_eq!(
        w.notices()[2],
        ("clipboard_to_remote", "unsupported:image", 1)
    );

    // From the target: a DIB of 5120 × 2880 beside a text. The text goes, the image is named.
    let mut huge = tiny_dib();
    huge[4..8].copy_from_slice(&5120u32.to_le_bytes());
    huge[8..12].copy_from_slice(&2880u32.to_le_bytes());
    w.server_copies(
        &[
            text_format(),
            ClipboardFormat::new(ClipboardFormatId::CF_DIB),
        ],
        at(6),
    );
    let mut text = utf16le("words");
    text.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(text), at(6));
    w.server_gives(OwnedFormatDataResponse::new_data(huge), at(6));
    assert_eq!(w.texts(), ["words"]);
    assert_eq!(w.notices()[3], ("clipboard_from_remote", "size:image", 1));
    // An image alone that isn't one to read: unsupported, named.
    w.server_copies(&[ClipboardFormat::new(ClipboardFormatId::CF_DIB)], at(8));
    w.server_gives(OwnedFormatDataResponse::new_data(vec![1, 2, 3]), at(8));
    assert_eq!(
        w.notices()[4],
        ("clipboard_from_remote", "unsupported:image", 1)
    );
    assert!(w.rich_clips().is_empty());
}

/// A target whose formats are text alone: HTML and images are neither advertised nor asked
/// for, and its guard lets no more than text's largest message through.
#[test]
fn cliprdr_text_only_policy_carries_text_alone() {
    let t0 = Instant::now();
    let mut policy = ClipboardPolicy::default();
    policy.set_formats("text").unwrap();
    let mut w = Wire::with_policy(policy);
    w.start(t0);
    w.rich(rich_clip(Some("t"), Some("<b>t</b>"), Some(tiny_png())), t0);
    assert_eq!(w.advertised().last().unwrap(), &[13]);
    w.server_pastes(ClipboardFormatId::new(0xC0A0), t0);
    w.server_pastes(ClipboardFormatId::CF_DIB, t0);
    assert_eq!(w.seen().data, [None, None]);
    w.server_copies(
        &[
            text_format(),
            html_format(),
            ClipboardFormat::new(ClipboardFormatId::CF_DIB),
        ],
        t0,
    );
    assert_eq!(w.seen().requests, [13]);
    let mut text = utf16le("plain");
    text.extend_from_slice(&[0, 0]);
    w.server_gives(OwnedFormatDataResponse::new_data(text), t0);
    assert_eq!(w.texts(), ["plain"]);
    assert!(w.rich_clips().is_empty());
    // The guard's most: text's alone, against every format's.
    assert_eq!(w.clip.max_message(), clip::MAX_MESSAGE);
    assert_eq!(
        Clip::new(ClipboardPolicy::default()).max_message(),
        crate::clip_image::MAX_DIB + 8
    );
}

/// RemoteFX and NSCodec: a session's Confirm Active advertises both bitmap codecs, which IronRDP's
/// connector sends with Surface Commands and Frame Acknowledge; a lean session's
/// ([`connect::lean`]) none of the three, so that a host which prefers RemoteFX inside GFX to
/// Progressive (FreeRDP's shadow server) sends a lean session, which has no `salsa frame`, what
/// passthrough serves.
#[test]
fn a_lean_session_advertises_no_bitmap_codec() {
    use ironrdp_connector::connection_activation::ConnectionActivationSequence;
    use ironrdp_pdu::rdp::capability_sets::{
        CapabilitySet as Caps, DemandActive, ServerDemandActive,
    };
    use ironrdp_pdu::rdp::headers::{ShareControlHeader, ShareControlPdu};
    let demand = encode_vec(&X224(mcs::McsMessage::SendDataIndication(
        mcs::SendDataIndication {
            initiator_id: 1002,
            channel_id: 1003,
            user_data: encode_vec(&ShareControlHeader {
                share_control_pdu: ShareControlPdu::ServerDemandActive(ServerDemandActive {
                    pdu: DemandActive {
                        source_descriptor: "RDP".into(),
                        capability_sets: Vec::new(),
                    },
                }),
                pdu_source: 1002,
                share_id: 0x1_03ea,
            })
            .unwrap()
            .into(),
        },
    )))
    .unwrap();
    // The capability sets the client confirms with `config`: (bitmap codec ids, Surface
    // Commands, Frame Acknowledge).
    let confirmed = |config| {
        let mut activation = ConnectionActivationSequence::new(config, 1003, 1007);
        let mut buf = WriteBuf::new();
        activation.step(&demand, None, &mut buf).unwrap();
        let mcs::McsMessage::SendDataRequest(request) =
            decode::<X224<mcs::McsMessage<'_>>>(buf.filled()).unwrap().0
        else {
            panic!("no Send Data Request");
        };
        let header = decode::<ShareControlHeader>(&request.user_data).unwrap();
        let ShareControlPdu::ClientConfirmActive(confirm) = header.share_control_pdu else {
            panic!("no Confirm Active");
        };
        let sets = confirm.pdu.capability_sets;
        let codecs: Vec<u8> = sets
            .iter()
            .filter_map(|c| match c {
                Caps::BitmapCodecs(codecs) => Some(codecs.0.iter().map(|c| c.id)),
                _ => None,
            })
            .flatten()
            .collect();
        (
            codecs,
            sets.iter().any(|c| matches!(c, Caps::SurfaceCommands(_))),
            sets.iter().any(|c| matches!(c, Caps::FrameAcknowledge(_))),
        )
    };
    let config = || connect::config(&target([7; 32]), 1280, 720, false, None, None);
    assert_eq!(
        confirmed(config()),
        (
            vec![connect::CODEC_ID_REMOTEFX, connect::CODEC_ID_NSCODEC],
            true,
            true
        )
    );
    assert_eq!(
        confirmed(connect::lean(config())),
        (Vec::new(), false, false)
    );
}

/// A reactivation (a Deactivate All, at xrdp's every change of the desktop's size): the client's
/// Confirm Active is followed at once by its Synchronize, Control Cooperate, Request Control and
/// Font List, with no PDU of the server's between. xrdp sends nothing after its Demand Active
/// until it has them; a client that waited for the server to speak first (as Windows and
/// FreeRDP's servers do) never finished, and its desktop kept its old size, or stayed black
/// where xrdp set the size itself. The server's answers then finalize it, at the new size.
#[test]
fn a_reactivation_sends_the_clients_finalization_without_a_word_from_the_server() {
    use super::stage;
    use ironrdp_connector::connection_activation::{
        ConnectionActivationSequence, ConnectionActivationState,
    };
    use ironrdp_pdu::rdp::capability_sets::{
        self as caps, Bitmap, BitmapDrawingFlags, DemandActive, ServerDemandActive,
    };
    use ironrdp_pdu::rdp::client_info::CompressionType;
    use ironrdp_pdu::rdp::finalization_messages::{
        ControlAction, ControlPdu, FontPdu, SynchronizePdu,
    };
    use ironrdp_pdu::rdp::headers::{
        CompressionFlags, ShareControlHeader, ShareControlPdu, ShareDataHeader, ShareDataPdu,
        StreamPriority,
    };
    const IO: u16 = 1003;
    const USER: u16 = 1007;
    const SHARE: u32 = 0x1_03ea;
    let from_server = |pdu: ShareControlPdu| {
        let header = ShareControlHeader {
            share_control_pdu: pdu,
            pdu_source: 1002,
            share_id: SHARE,
        };
        encode_vec(&X224(mcs::McsMessage::SendDataIndication(
            mcs::SendDataIndication {
                initiator_id: 1002,
                channel_id: IO,
                user_data: encode_vec(&header).unwrap().into(),
            },
        )))
        .unwrap()
    };
    let data = |pdu: ShareDataPdu| {
        from_server(ShareControlPdu::Data(ShareDataHeader {
            share_data_pdu: pdu,
            stream_priority: StreamPriority::Medium,
            compression_flags: CompressionFlags::empty(),
            compression_type: CompressionType::K8,
        }))
    };
    // xrdp's Demand Active after a resize: the desktop's new size in its Bitmap set.
    let demand = from_server(ShareControlPdu::ServerDemandActive(ServerDemandActive {
        pdu: DemandActive {
            source_descriptor: "RDP".into(),
            capability_sets: vec![caps::CapabilitySet::Bitmap(Bitmap {
                pref_bits_per_pix: 32,
                desktop_width: 1440,
                desktop_height: 900,
                desktop_resize_flag: true,
                drawing_flags: BitmapDrawingFlags::empty(),
            })],
        },
    }));
    // What the client sent, by name.
    let sent = |frames: &[Vec<u8>]| -> Vec<String> {
        frames
            .iter()
            .map(|frame| {
                let mcs::McsMessage::SendDataRequest(request) =
                    decode::<X224<mcs::McsMessage<'_>>>(frame).unwrap().0
                else {
                    panic!("no Send Data Request");
                };
                assert_eq!((request.initiator_id, request.channel_id), (USER, IO));
                let header = decode::<ShareControlHeader>(&request.user_data).unwrap();
                match header.share_control_pdu {
                    ShareControlPdu::ClientConfirmActive(_) => "ConfirmActive".to_owned(),
                    ShareControlPdu::Data(data) => match data.share_data_pdu {
                        ShareDataPdu::Synchronize(_) => "Synchronize".to_owned(),
                        ShareDataPdu::Control(c) => format!("Control {:?}", c.action),
                        ShareDataPdu::FontList(_) => "FontList".to_owned(),
                        other => format!("{other:?}"),
                    },
                    other => format!("{other:?}"),
                }
            })
            .collect()
    };
    let config = connect::config(&target([7; 32]), 1280, 800, false, None, None);
    let mut sequence = ConnectionActivationSequence::new(config, IO, USER);
    let frames = stage::reactivate(&mut sequence, &demand, None).unwrap();
    assert_eq!(
        sent(&frames),
        [
            "ConfirmActive",
            "Synchronize",
            "Control Cooperate",
            "Control RequestControl",
            "FontList"
        ],
        "the client's whole flight, with nothing from the server since its Demand Active"
    );
    // The Confirm Active is the one a connect sends: auto-reconnect supported.
    assert_eq!(
        connect::auto_reconnect_supported(&frames[0]).as_deref(),
        Some(frames[0].as_slice())
    );
    assert!(!sequence.state().is_terminal());
    assert!(
        sequence.next_pdu_hint().is_some(),
        "it waits for the server"
    );
    // The server's answers, each of which the client answers with nothing; its Font Map ends it.
    let answers = [
        data(ShareDataPdu::Synchronize(SynchronizePdu {
            target_user_id: USER,
        })),
        data(ShareDataPdu::Control(ControlPdu {
            action: ControlAction::Cooperate,
            grant_id: 0,
            control_id: 0,
        })),
        data(ShareDataPdu::Control(ControlPdu {
            action: ControlAction::GrantedControl,
            grant_id: USER,
            control_id: 1002,
        })),
        data(ShareDataPdu::FontMap(FontPdu::default())),
    ];
    for (i, answer) in answers.iter().enumerate() {
        assert!(!sequence.state().is_terminal(), "before answer {i}");
        let frames = stage::reactivate(&mut sequence, answer, None).unwrap();
        assert!(frames.is_empty(), "answer {i}: {:?}", sent(&frames));
    }
    let ConnectionActivationState::Finalized { desktop_size, .. } =
        sequence.connection_activation_state()
    else {
        panic!("not finalized: {:?}", sequence.state().name());
    };
    assert_eq!((desktop_size.width, desktop_size.height), (1440, 900));
    // A server that speaks first (Windows, FreeRDP's): its Synchronize and Cooperate come after
    // the client's flight has gone, and are taken as answers, in any order with the rest.
    let config = connect::config(&target([7; 32]), 1280, 800, false, None, None);
    let mut sequence = ConnectionActivationSequence::new(config, IO, USER);
    assert_eq!(
        stage::reactivate(&mut sequence, &demand, None)
            .unwrap()
            .len(),
        5
    );
    for answer in [&answers[1], &answers[0], &answers[2], &answers[3]] {
        assert!(
            stage::reactivate(&mut sequence, answer, None)
                .unwrap()
                .is_empty()
        );
    }
    assert!(sequence.state().is_terminal());
}

/// A lean session advertised no RemoteFX bitmap codec: a host's RemoteFX inside GFX ends it
/// `target_unsupported`, as a codec it never asked for does, and nothing of it is forwarded.
#[test]
fn gfx_refuses_remotefx_a_lean_session_never_advertised() {
    let mut client = Client::new();
    client.t = Translator::new().with_remotefx(false);
    client.pdus(opening()).unwrap();
    client.take();
    let message = super::legacy::tests::remotefx(&[(0, 0, 64, 64)]);
    let broken = client
        .pdus(vec![
            start(1),
            wire(0, Codec1Type::RemoteFx, rect(0, 0, 64, 64), message),
        ])
        .unwrap_err();
    assert_eq!(broken.code, FailCode::TargetUnsupported, "{broken:?}");
    let outs = client.take();
    assert!(
        !outs.iter().any(|o| matches!(o, Out::FramedOnly)),
        "{outs:?}"
    );
    assert_eq!(client.t.counts.codecs.get("remotefx"), None);
}
