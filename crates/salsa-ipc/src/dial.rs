//! The dialer's channels:
//! - supervisor ⇄ dialer ([`Channel::Dialer`](crate::Channel::Dialer)), the dialer's fd 3:
//!   [`ToDialer`] and [`FromDialer`];
//! - dialer ⇄ adapter ([`Channel::Dial`](crate::Channel::Dial)), the adapter's fd 4:
//!   [`DialRequest`] and [`DialReply`]. The adapter names no address: the dialer dials the
//!   target its binding names.
//!
//! The edge's egress is [`crate::egress`]: its socket reaches the dialer in
//! [`ToDialer::Egress`].

use serde::{Deserialize, Serialize};

use crate::Message;

/// Supervisor → dialer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToDialer {
    /// A new binding: its fd is the dial socket's dialer end, bound to the target `target`, which
    /// it dials only while the target's owner is `owner` (a sandbox target's
    /// owner; empty for any other target). The binding ends when the socket closes.
    Bind {
        session: String,
        target: String,
        owner: String,
    },
    /// The egress socket's dialer end: the edge's fd 6 is the other.
    Egress,
    /// A binding to `host` and `port` rather than a target, for a fetch of what
    /// the host presents for its trust. The destination policy holds as for a target's dial (the
    /// admin named the address as they name a target's); its `Kdc` is denied.
    BindAddress {
        session: String,
        host: String,
        port: u16,
    },
}

/// Dialer → supervisor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromDialer {
    /// The dialer has read its config.
    Ready,
}

/// Adapter → dialer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialRequest {
    /// Dial the binding's target.
    Dial,
    /// Dial the binding's target's KDC: its `rdp_kdc`, which the dialer
    /// reads from the inventory. Answered as `Dial` is.
    Kdc,
    /// Dial the session host `host` of the binding's target: an RDS
    /// broker's redirect, by the DNS name the broker gave. The dialer dials it only when the
    /// target's row lists it (`target_rdp_session_hosts`), at the port listed, under the same
    /// policy as the target's dial; else `Denied`. Answered as `Dial` is.
    SessionHost { host: String },
    /// A stream to the file server of the Salsa client of the binding's target, a client target:
    /// `Denied` for any other. Answered as `Dial` is, the fd a connected stream socket that speaks
    /// SFTP version 3 from its first byte. Each SFTP session asks for one of its own.
    Files,
}

/// Dialer → adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialReply {
    /// Connected to `peer`. Its fd: the connected TCP socket, with `TCP_NODELAY` and
    /// `O_NONBLOCK` set.
    Dialed {
        peer: std::net::SocketAddr,
    },
    Failed {
        code: DialError,
        message: String,
    },
}

/// Why a dial failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialError {
    /// The destination policy refused an address, or the dialer has no such target.
    Denied,
    /// The target's host didn't resolve.
    Unresolvable,
    /// No address accepted the connection in time.
    Unreachable,
}

impl Message for ToDialer {
    fn fds(&self) -> usize {
        match self {
            Self::Bind { .. } | Self::BindAddress { .. } | Self::Egress => 1,
        }
    }
}

impl Message for FromDialer {}
impl Message for DialRequest {}

impl Message for DialReply {
    fn fds(&self) -> usize {
        match self {
            Self::Dialed { .. } => 1,
            Self::Failed { .. } => 0,
        }
    }
}
