//! The edge's egress: the edge ⇄ dialer channel
//! ([`Channel::Egress`](crate::Channel::Egress)), the edge's fd 6. The dialer is the edge's egress
//! proxy. For the authorization server's fetches of Client ID Metadata Documents the edge names a
//! host and a port, and the dialer resolves, checks every address against the special-use table,
//! connects to a checked one, and sends the connected socket back. The other requests name what
//! an admin or the operator set (an LLM provider, a push service, a chat platform, the mail
//! server, a node), each checked as its variant says. TLS and HTTP run in the edge.
//!
//! The edge sends one [`EgressRequest`] at a time on its socket, and waits for its reply.

use serde::{Deserialize, Serialize};

use crate::Message;

/// Edge → dialer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EgressRequest {
    /// Dial `host` (a DNS name, or an IP literal with an IPv6 one's brackets removed) on `port`.
    Dial { host: String, port: u16 },
    /// Dial the LLM provider `name` (Agents in the app): the dialer reads its base URL from the inventory
    /// now, and checks its addresses by the targets' destination policy (an admin named it, as
    /// they name a target), not the special-use table. The edge names no address.
    Provider { name: String },
    /// Dial a push service: `host` and `port` of a person's push subscription's
    /// endpoint. One the config's `[notify] push_services` lists is checked as a provider is, by
    /// the targets' destination policy (the operator named it); any other as `Dial` is.
    Push { host: String, port: u16 },
    /// Dial a chat platform's host: Microsoft Teams' Bot Framework and Entra
    /// endpoints, `host` and `port`. The stand-in `[teams] bot_framework` names is checked as a
    /// provider is (the operator named it); any other as `Dial` is, with a rate limit of its own.
    Chat { host: String, port: u16 },
    /// The client streams' channel's dialer end, its one fd: the dialer asks
    /// the edge on it for a Salsa client's streams ([`crate::clients`]). Sent once, at the edge's
    /// start; answered [`EgressReply::Clients`].
    Clients,
    /// Dial the mail server: the dialer dials the host and port its config's
    /// `[smtp]` names, by the targets' destination policy (the operator named it, as an LLM
    /// provider), and nothing else: with no `[smtp]` it refuses. The edge names no address.
    Mail,
    /// Dial the node `name` of this instance: the dialer reads its address from
    /// the store's `nodes` now, and dials it as the store says, with no policy of its own: the
    /// nodes' rows are the store's, as the targets are, and the relay proves the node it reached
    /// by its key. The edge names no address. A node that is gone is refused (`Unreachable`).
    Node { name: String },
}

/// Dialer → edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EgressReply {
    /// Connected to `peer`. Its fd: the connected TCP socket, with `TCP_NODELAY` and
    /// `O_NONBLOCK` set. The dialer keeps no copy.
    Dialed {
        peer: std::net::SocketAddr,
    },
    Refused {
        code: EgressError,
        message: String,
    },
    /// The dialer took the client streams' channel.
    Clients,
}

/// Why the egress refused a dial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EgressError {
    /// Not a DNS name or an IP literal of at most 253 bytes, or port 0.
    InvalidHost,
    /// An address is in the special-use table.
    SpecialUse,
    /// An address is a cloud's metadata service.
    Metadata,
    /// An address is Salsa's own listener.
    Salsa,
    /// The host had its dials for the window.
    RateLimited,
    /// The name didn't resolve.
    Unresolvable,
    /// No address accepted the connection in time.
    Unreachable,
    /// Agents in the app: no such provider, or the destination policy denies its address.
    Denied,
}

impl EgressError {
    /// The `egress refused` and `client refused` reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidHost => "invalid_host",
            Self::SpecialUse => "special_use",
            Self::Metadata => "metadata",
            Self::Salsa => "salsa",
            Self::RateLimited => "rate_limited",
            Self::Unresolvable => "unresolvable",
            Self::Unreachable => "unreachable",
            Self::Denied => "denied",
        }
    }
}

impl Message for EgressRequest {
    fn fds(&self) -> usize {
        match self {
            Self::Clients => 1,
            _ => 0,
        }
    }
}

impl Message for EgressReply {
    fn fds(&self) -> usize {
        match self {
            Self::Dialed { .. } => 1,
            Self::Refused { .. } | Self::Clients => 0,
        }
    }
}
