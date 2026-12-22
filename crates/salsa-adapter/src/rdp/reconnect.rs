//! ARC reconnect (PLAN §5.1; `design/display-and-media.md` §7.3): the `Epoch` of a host that
//! doesn't reset its graphics pipeline in-channel (every Windows Server), and the way
//! back from a Video session whose first H.264 frame after an `Epoch` isn't an IDR.
//!
//! - **What it keeps:** the dialer, whose binding still pins the target's address, and a copy of
//!   the session's login (kept for ARC), zeroized when the session
//!   ends; and the host's Auto-Reconnect Cookie, from its latest Save Session Info PDU.
//! - **A reconnect** ends the connection as a client that disconnects does (the controller's keys
//!   released, a Disconnect Provider Ultimatum), dials the target again through the dialer (a
//!   redirected session its session host), and connects anew: TLS with the pin checked again,
//!   CredSSP with the kept login, and the cookie's verifier (its HMAC over the client random, 32
//!   zeros under TLS) in the Client Info PDU, so the host resumes the session it disconnected.
//!   A host that gave no cookie is reconnected by the login alone, as any client's second
//!   connection is: Windows' one session a user puts it back in the same session.
//! - **The new pipeline** is a re-opened one to the translator: its confirm starts the `Epoch`
//!   (reason `reset`), which answers the edge's `NewEpoch` when one asked
//!   ([`super::gfx::Translator::reconnected`]).
//! - **A reconnect that fails** (the dial, the pin, the sign-in) ends the session with its code.

use ironrdp_pdu::rdp::session_info::ServerAutoReconnect;
use salsa_ipc::{FailCode, RdpTarget};

use super::connect::{self, ConnectFailure, Connected};
use super::credssp::Spare;
use crate::{Dialer, Failure, fail};

/// Why a session reconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The edge's `NewEpoch`, on a host that doesn't reset in-channel.
    Epoch,
    /// A surface's first H.264 frame after an `Epoch` wasn't an IDR.
    NotIdr,
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Epoch => "epoch",
            Self::NotIdr => "not_idr",
        }
    }
}

/// Whether a broken display stream reconnects instead of ending the session: a
/// surface's first H.264 frame that isn't an IDR (`not_idr`), in a session that keeps what a
/// reconnect needs (`kept`), once before the next IDR: `idr` is the IDRs forwarded now, and
/// `last` what it was at the latest such reconnect.
pub fn past_not_idr(not_idr: bool, kept: bool, idr: u64, last: Option<u64>) -> bool {
    not_idr && kept && last != Some(idr)
}

/// What a session keeps to reconnect.
pub struct Arc {
    dialer: Dialer,
    login: Spare,
    /// The session host a broker redirected the session to: dialed by name.
    session_host: Option<String>,
    /// The host connected to: the target, or its session host, with that host's pin.
    target: RdpTarget,
    /// The connection's config, whose desktop size each reconnect sets to the session's.
    config: ironrdp_connector::Config,
    /// The host's latest Auto-Reconnect Cookie.
    cookie: Option<ServerAutoReconnect>,
    /// The reconnects made, for the dev stats.
    pub count: u32,
}

impl std::fmt::Debug for Arc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Arc")
            .field("session_host", &self.session_host)
            .field("cookie", &self.cookie.is_some())
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl Arc {
    pub(crate) fn new(
        dialer: Dialer,
        login: Spare,
        session_host: Option<String>,
        target: RdpTarget,
        config: ironrdp_connector::Config,
    ) -> Self {
        Self {
            dialer,
            login,
            session_host,
            target,
            config,
            cookie: None,
            count: 0,
        }
    }

    /// The host's newest cookie: a Save Session Info PDU replaces the one before.
    pub fn cookie(&mut self, cookie: ServerAutoReconnect) {
        self.cookie = Some(cookie);
    }

    /// Whether the host gave a cookie.
    pub fn has_cookie(&self) -> bool {
        self.cookie.is_some()
    }

    /// A new connection to the host at the desktop size `size`, with `channels`, up to the
    /// active stage.
    pub async fn connect(
        &mut self,
        size: (u16, u16),
        channels: connect::Channels,
    ) -> Result<Connected<tokio::net::TcpStream>, Failure> {
        let tcp = match &self.session_host {
            Some(host) => self.dialer.session_host(host).await?,
            None => self.dialer.again().await?,
        };
        let _ = tcp.set_nodelay(true);
        let local = super::local_addr(&tcp)?;
        let login = match &self.session_host {
            Some(host) => self.login.copy().for_host(host),
            None => self.login.copy().into_login(),
        };
        let mut config = self.config.clone();
        config.desktop_size = ironrdp_connector::DesktopSize {
            width: size.0,
            height: size.1,
        };
        self.count += 1;
        let connected = connect::connect(
            tcp,
            local,
            &self.target,
            config,
            channels,
            login,
            Some(&mut self.dialer),
            &super::redirect::Redirection::None,
            self.cookie.as_ref(),
        )
        .await;
        match connected {
            Ok(connected) => Ok(connected),
            Err(ConnectFailure::Mismatch { presented }) => Err(super::pin_mismatch(&presented)),
            Err(ConnectFailure::Failed(failure)) => Err(failure),
            Err(ConnectFailure::Redirected(_)) => Err(fail(
                FailCode::TargetUnsupported,
                "the RDP server redirected an auto-reconnect, which Salsa doesn't follow",
            )),
        }
    }
}
