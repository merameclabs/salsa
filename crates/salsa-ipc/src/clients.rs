//! The client streams' channel: dialer ⇄ edge
//! ([`Channel::Clients`](crate::Channel::Clients)). A Salsa client dials out to the edge and keeps
//! a link open there; a session's stream to its computer comes through the edge. The edge makes
//! the channel's socketpair and sends the dialer its end in
//! [`EgressRequest::Clients`](crate::egress::EgressRequest::Clients); the dialer asks on it.
//!
//! Each [`ClientRequest::Open`] carries one fd: the dialer's end of a socketpair of its own, on
//! which the edge sends the one [`ClientReply`] and closes it. So requests may overlap: each
//! waits for its own client.

use serde::{Deserialize, Serialize};

use crate::Message;

/// Dialer → edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientRequest {
    /// A stream to the Salsa client of `target`, for the session `session`: the edge asks the
    /// client, waits for its stream, and answers on the request's fd.
    Open { target: String, session: String },
    /// A stream to the sshd of the computer whose Salsa client enrolled the client target
    /// `computer`, for the session `session` on the ssh target `target`: the
    /// same link, another stream.
    OpenShell {
        computer: String,
        target: String,
        session: String,
    },
    /// A stream to the file server of the Salsa client of `target`, for the files of the session
    /// `session`: the same link, another stream.
    OpenFiles { target: String, session: String },
}

/// Edge → dialer, on a request's own socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientReply {
    /// The client's stream. Its fd: a connected stream socket whose bytes the edge relays to and
    /// from the client, `O_NONBLOCK` set. `peer` is the client's address as the edge saw it.
    Opened { peer: std::net::SocketAddr },
    /// No stream: the client isn't connected, or didn't answer in time.
    Refused { message: String },
}

impl Message for ClientRequest {
    fn fds(&self) -> usize {
        1
    }
}

impl Message for ClientReply {
    fn fds(&self) -> usize {
        match self {
            Self::Opened { .. } => 1,
            Self::Refused { .. } => 0,
        }
    }
}
