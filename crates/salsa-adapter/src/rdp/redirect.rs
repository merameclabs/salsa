//! An RDS broker's redirect (`design/display-and-media.md` §2.6): a target
//! that is a farm's connection broker answers the login with a Server Redirection PDU, naming
//! the session host the session runs on. The adapter follows it only to one of the target's
//! session hosts (`OpenRdp.session_hosts`), and fails closed otherwise.
//!
//! - **By FQDN alone:** the broker's `TargetFQDN` names the host. Kerberos builds the service
//!   principal from it (`TERMSRV/<FQDN>`), and an address would force NTLM, which a hardened
//!   domain turns off: a redirect with an address and no FQDN isn't followed.
//! - **The host's own pin:** the session host presents a certificate of its own, checked against
//!   its pin before anything of the login is sent, as the target's is.
//! - **Through the dialer:** the adapter asks for the host by name (`DialRequest::SessionHost`),
//!   and the dialer dials it only when the target's row lists it.
//! - **Once:** the session host's connection carries the broker's load-balancing information as
//!   its routing token and the session's id in its Client Cluster Data, so the host attaches the
//!   session the broker chose. A second redirect ends the session.
//! - **The login, kept:** a broker target's login is copied before the broker's CredSSP
//!   ([`super::credssp::Login::spare`]), for the session host's, and dropped, its password
//!   zeroized, once the session opens or fails.

use ironrdp_pdu::gcc::{ClientClusterData, RedirectionFlags, RedirectionVersion};
use ironrdp_pdu::rdp::server_redirection::{ServerRedirectionFlags, ServerRedirectionPdu};
use salsa_ipc::{FailCode, RdpSessionHost, RdpTarget};

use crate::{Failure, fail};

/// The redirection version the client advertises: 4, as mstsc's.
pub const VERSION: RedirectionVersion = RedirectionVersion::V4;

/// What a connection tells its server of redirection.
#[derive(Debug, Default)]
pub enum Redirection {
    /// A target without session hosts: no Client Cluster Data, as before brokers.
    #[default]
    None,
    /// A broker target's first connection: `REDIRECTION_SUPPORTED`.
    Broker,
    /// The session host's connection, after the broker's redirect.
    Followed(Hop),
}

impl Redirection {
    /// The first connection's: [`Redirection::Broker`] when the target has session hosts.
    pub fn first(session_hosts: &[RdpSessionHost]) -> Self {
        if session_hosts.is_empty() {
            Self::None
        } else {
            Self::Broker
        }
    }

    /// The Client Cluster Data the connection sends, if any.
    pub fn cluster(&self) -> Option<ClientClusterData> {
        match self {
            Self::None => None,
            Self::Broker => Some(ClientClusterData {
                flags: RedirectionFlags::REDIRECTION_SUPPORTED,
                redirection_version: VERSION,
                redirected_session_id: 0,
            }),
            Self::Followed(hop) => Some(ClientClusterData {
                flags: RedirectionFlags::REDIRECTION_SUPPORTED
                    | RedirectionFlags::REDIRECTED_SESSION_FIELD_VALID,
                redirection_version: VERSION,
                redirected_session_id: hop.session_id,
            }),
        }
    }
}

/// Where a broker's redirect sends the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// The target's session host the broker named.
    pub host: RdpSessionHost,
    /// The session the broker chose, for the Client Cluster Data.
    pub session_id: u32,
    /// The broker's load-balancing information, the X.224 request's routing token, without its
    /// final CRLF.
    pub routing_token: Option<String>,
    /// The broker's password cookie for the Client Info PDU, when it sent one in the clear.
    pub password_cookie: Option<Vec<u8>>,
}

impl Hop {
    /// The session host as the connection's target: its host, port and pin, with the target's
    /// account.
    pub fn target(&self, broker: &RdpTarget) -> RdpTarget {
        RdpTarget {
            host: self.host.host.clone(),
            port: self.host.port,
            user: broker.user.clone(),
            domain: broker.domain.clone(),
            cert_sha256: self.host.cert_sha256,
        }
    }
}

/// The hop a broker's redirect `pdu` asks for, when the target's `session_hosts` list the host
/// it names; else why it isn't followed: no session hosts (the target isn't known as a broker),
/// no FQDN (an address alone), a host not listed, or load-balancing information that can't be a
/// routing token. Each message but the last starts with its word for the page
/// ([`salsa_ipc::redirect`]).
pub fn follow(
    pdu: &ServerRedirectionPdu,
    session_hosts: &[RdpSessionHost],
) -> Result<Hop, Failure> {
    let shown = named(pdu);
    if session_hosts.is_empty() {
        return Err(fail(
            FailCode::TargetUnsupported,
            salsa_ipc::redirect(
                salsa_ipc::REDIRECT_NO_SESSION_HOSTS,
                &format!(
                    "the RDP server is an RDS broker: it redirected the session to {shown}, and \
                     the target lists no session hosts to follow it to (salsa target add \
                     --session-host)"
                ),
            ),
        ));
    }
    let Some(fqdn) = fqdn(pdu) else {
        return Err(fail(
            FailCode::TargetUnsupported,
            salsa_ipc::redirect(
                salsa_ipc::REDIRECT_UNNAMED,
                &format!(
                    "the RDS broker redirected the session to {shown} without its FQDN: Salsa \
                     follows a redirect by name alone (Kerberos names the host's service by it)"
                ),
            ),
        ));
    };
    let bare = fqdn.strip_suffix('.').unwrap_or(fqdn);
    let Some(host) = session_hosts
        .iter()
        .find(|h| h.host.eq_ignore_ascii_case(bare))
    else {
        return Err(fail(
            FailCode::TargetDenied,
            salsa_ipc::redirect(
                salsa_ipc::REDIRECT_UNLISTED,
                &format!(
                    "the RDS broker redirected the session to {}, which isn't one of the \
                     target's session hosts",
                    bare.escape_default()
                ),
            ),
        ));
    };
    let routing_token = pdu
        .load_balance_info
        .as_deref()
        .map(routing_token)
        .transpose()?;
    let password_cookie = pdu.password.clone().filter(|_| {
        !pdu.flags
            .contains(ServerRedirectionFlags::PASSWORD_IS_PK_ENCRYPTED)
    });
    Ok(Hop {
        host: host.clone(),
        session_id: pdu.session_id,
        routing_token,
        password_cookie,
    })
}

/// The redirect's `TargetFQDN`, its final nulls off: `None` when it gave none, or an empty one.
fn fqdn(pdu: &ServerRedirectionPdu) -> Option<&str> {
    pdu.target_fqdn
        .as_deref()
        .map(|fqdn| fqdn.trim_end_matches('\0'))
        .filter(|fqdn| !fqdn.is_empty())
}

/// The host a redirect names, for a message: its FQDN, else its address or NetBIOS name.
fn named(pdu: &ServerRedirectionPdu) -> String {
    fqdn(pdu)
        .map(str::to_owned)
        .or_else(|| pdu.target_net_address.clone())
        .or_else(|| pdu.target_netbios_name.clone())
        .map_or_else(
            || "a host it didn't name".to_owned(),
            |h| h.escape_default().to_string(),
        )
}

/// The broker's load-balancing information as the routing token IronRDP sends: printable ASCII,
/// its final CRLF (which IronRDP writes again) taken off.
fn routing_token(info: &[u8]) -> Result<String, Failure> {
    let info = info.strip_suffix(b"\r\n").unwrap_or(info);
    let printable =
        !info.is_empty() && info.len() <= 238 && info.iter().all(|b| (0x20..=0x7e).contains(b));
    if !printable {
        return Err(fail(
            FailCode::TargetProtocol,
            format!(
                "the RDS broker's load-balancing information ({} bytes) isn't a routing token: \
                 1 to 238 printable ASCII bytes",
                info.len()
            ),
        ));
    }
    Ok(String::from_utf8_lossy(info).into_owned())
}

/// `salsa rdp probe`'s answer to a broker: it dials nothing once its sandbox is on, so it
/// doesn't follow a redirect.
pub fn unfollowed_by_probe(pdu: &ServerRedirectionPdu) -> Failure {
    fail(
        FailCode::TargetUnsupported,
        format!(
            "the RDP server is an RDS broker: it redirected the session to {}, which salsa rdp \
             probe doesn't follow; probe a session host as a target of its own",
            named(pdu)
        ),
    )
}

/// A second redirect, from the session host: not followed.
pub fn again(hop: &Hop) -> Failure {
    fail(
        FailCode::TargetProtocol,
        salsa_ipc::redirect(
            salsa_ipc::REDIRECT_AGAIN,
            &format!(
                "the session host {} redirected the session again: Salsa follows one redirect",
                hop.host.host
            ),
        ),
    )
}

/// The session host's certificate isn't its pin (`session_host_pin`). Its SHA-256 is named for
/// the log, without the `presented` that a target's mismatch has: the page offers that one as the
/// target's new pin.
pub fn host_mismatch(hop: &Hop, presented: &[u8; 32]) -> Failure {
    fail(
        FailCode::CertificateMismatch,
        salsa_ipc::redirect(
            salsa_ipc::REDIRECT_PIN,
            &format!(
                "the session host {}'s certificate isn't its pin: its SHA-256 is {}",
                hop.host.host,
                salsa_ipc::hex(presented)
            ),
        ),
    )
}

#[cfg(test)]
#[path = "redirect_tests.rs"]
mod tests;
