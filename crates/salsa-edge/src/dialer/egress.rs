//! The egress: the dialer as the authorization server's egress proxy. The
//! edge sends `Dial { host, port }` on its egress socket for a CIMD fetch; the dialer:
//! 1. checks the host's shape (`invalid_host`);
//! 2. counts the dial against the host's rate limit, [`EGRESS_HOST_LIMIT`] per
//!    [`EGRESS_WINDOW_S`] by the lowercase host, before resolving (`rate_limited`);
//! 3. resolves it: an IP literal as itself, a name through the system resolver (`unresolvable`);
//! 4. checks every address, and refuses the whole dial for one refused address: the metadata
//!    services (`metadata`), Salsa's own listener (`salsa`), then [`SPECIAL_USE`]
//!    (`special_use`), where an IPv4-mapped IPv6 address is special-use whatever it maps;
//! 5. connects only to the checked addresses, in the resolver's order, within
//!    [`EGRESS_CONNECT_TIMEOUT`] in all (`unreachable`), and sends the socket to the edge.
//!
//! `--dev`, `[dialer] allow_loopback`, target pins and the inventory never apply here.
//!
//! The edge also sends `Push { host, port }`, a push subscription's endpoint:
//! a push service `[notify] push_services` lists is dialed as an LLM provider is (the operator
//! named it), and any other by these rules, as a `Dial`, but counted against a rate limit of the
//! pushes' own (`super::dial_push`): a person's subscriptions never spend a host's CIMD
//! fetches, nor CIMD fetches a push service's messages.
//!
//! It also sends `Chat { host, port }`, a Teams endpoint: the stand-in
//! `[teams] bot_framework` names as a provider is, any other by these rules with a rate limit of
//! the chats' own (`super::dial_chat`).
//!
//! It also sends `Mail`, which names nothing: the dialer dials `[smtp]`'s
//! host as a provider is (`super::dial_mail`), and with no `[smtp]` refuses.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_ipc::egress::{EgressError, EgressReply, EgressRequest};
use salsa_ipc::{Channel, IpcSocket};
use tokio::time::Instant;

use super::Resolve;
use super::policy::{self, Policy};

/// The most dials to one host in a window.
pub const EGRESS_HOST_LIMIT: usize = 20;
/// The rate limit's sliding window, in seconds.
pub const EGRESS_WINDOW_S: u64 = 60;
/// How long a dial's connects may take, every address included, a pause of the whole VM not
/// counted.
pub const EGRESS_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// The longest host, in bytes.
const MAX_HOST: usize = 253;

/// The special-use blocks (RFC 6890 and IANA's special-purpose registries, plus multicast and
/// broadcast): no CIMD fetch connects to an address in one.
pub const SPECIAL_USE: [(IpAddr, u8); 35] = [
    (v4(0, 0, 0, 0), 8),
    (v4(10, 0, 0, 0), 8),
    (v4(100, 64, 0, 0), 10),
    (v4(127, 0, 0, 0), 8),
    (v4(169, 254, 0, 0), 16),
    (v4(172, 16, 0, 0), 12),
    (v4(192, 0, 0, 0), 24),
    (v4(192, 0, 2, 0), 24),
    (v4(192, 31, 196, 0), 24),
    (v4(192, 52, 193, 0), 24),
    (v4(192, 88, 99, 0), 24),
    (v4(192, 168, 0, 0), 16),
    (v4(192, 175, 48, 0), 24),
    (v4(198, 18, 0, 0), 15),
    (v4(198, 51, 100, 0), 24),
    (v4(203, 0, 113, 0), 24),
    (v4(224, 0, 0, 0), 4),
    // 240.0.0.0/4 holds 255.255.255.255, the broadcast address.
    (v4(240, 0, 0, 0), 4),
    (v6([0, 0, 0, 0, 0, 0, 0, 0]), 128),
    (v6([0, 0, 0, 0, 0, 0, 0, 1]), 128),
    (v6([0, 0, 0, 0, 0, 0xffff, 0, 0]), 96),
    (v6([0, 0, 0, 0, 0, 0, 0, 0]), 96),
    (v6([0x64, 0xff9b, 0, 0, 0, 0, 0, 0]), 96),
    (v6([0x64, 0xff9b, 1, 0, 0, 0, 0, 0]), 48),
    (v6([0x100, 0, 0, 0, 0, 0, 0, 0]), 64),
    (v6([0x2001, 0, 0, 0, 0, 0, 0, 0]), 23),
    (v6([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0]), 32),
    (v6([0x2002, 0, 0, 0, 0, 0, 0, 0]), 16),
    (v6([0x2620, 0x4f, 0x8000, 0, 0, 0, 0, 0]), 48),
    (v6([0x3fff, 0, 0, 0, 0, 0, 0, 0]), 20),
    (v6([0x5f00, 0, 0, 0, 0, 0, 0, 0]), 16),
    (v6([0xfc00, 0, 0, 0, 0, 0, 0, 0]), 7),
    (v6([0xfe80, 0, 0, 0, 0, 0, 0, 0]), 10),
    (v6([0xfec0, 0, 0, 0, 0, 0, 0, 0]), 10),
    (v6([0xff00, 0, 0, 0, 0, 0, 0, 0]), 8),
];

const fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

const fn v6(s: [u16; 8]) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ))
}

/// Whether `ip` is in a block of [`SPECIAL_USE`], as it is: an IPv4-mapped IPv6 address is in
/// `::ffff:0:0/96`.
pub fn special_use(ip: IpAddr) -> bool {
    SPECIAL_USE.iter().any(|&(net, len)| match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(len)).unwrap_or(0);
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(len)).unwrap_or(0);
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    })
}

/// Whether `host` is a DNS name: dot-separated labels of 1–63 letters, digits and hyphens,
/// none starting or ending with a hyphen, with an optional final dot.
fn dns_name(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    !host.is_empty()
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A refused dial: its code, the message for the edge, and the address refused, if one was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) code: EgressError,
    pub(crate) message: String,
    pub(crate) address: Option<IpAddr>,
}

fn refused(code: EgressError, message: String) -> Refusal {
    Refusal {
        code,
        message,
        address: None,
    }
}

/// The egress's rules: its own listener (for the `salsa` rule), the resolver, and the dials each
/// host has had in the window.
pub(crate) struct Egress {
    /// Salsa's listeners, and never loopback: `--dev` and `allow_loopback` don't apply.
    policy: Policy,
    resolver: Box<dyn Resolve>,
    dials: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl Egress {
    pub(crate) fn new(own: Vec<SocketAddr>, resolver: Box<dyn Resolve>) -> Self {
        Self::with_policy(Policy::new(own, false), resolver)
    }

    pub(crate) fn with_policy(policy: Policy, resolver: Box<dyn Resolve>) -> Self {
        Self {
            policy,
            resolver,
            dials: Mutex::default(),
        }
    }

    /// Steps 1–4: the checked addresses to connect to, in the resolver's order.
    pub(crate) async fn addresses(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Vec<SocketAddr>, Refusal> {
        // 1. A DNS name or an IP literal, and a port.
        let literal = host.parse::<IpAddr>().ok();
        if host.len() > MAX_HOST || port == 0 || literal.is_none() && !dns_name(host) {
            return Err(refused(
                EgressError::InvalidHost,
                format!("{host:?}:{port} isn't a host name or an IP address and a port"),
            ));
        }
        // 2. The rate limit, by the lowercase host, before resolving.
        {
            let now = Instant::now();
            let window = Duration::from_secs(EGRESS_WINDOW_S);
            let mut dials = self.dials.lock().unwrap_or_else(|e| e.into_inner());
            dials.retain(|_, times| {
                while times
                    .front()
                    .is_some_and(|t| now.duration_since(*t) >= window)
                {
                    times.pop_front();
                }
                !times.is_empty()
            });
            let times = dials.entry(host.to_ascii_lowercase()).or_default();
            if times.len() >= EGRESS_HOST_LIMIT {
                return Err(refused(
                    EgressError::RateLimited,
                    format!(
                        "{host} had {EGRESS_HOST_LIMIT} fetches in the last {EGRESS_WINDOW_S} s"
                    ),
                ));
            }
            times.push_back(now);
        }
        // 3. Resolve.
        let resolved = match literal {
            Some(ip) => vec![SocketAddr::new(ip, port)],
            None => match self.resolver.resolve(host, port).await {
                Ok(addrs) if !addrs.is_empty() => addrs,
                Ok(_) => {
                    return Err(refused(
                        EgressError::Unresolvable,
                        format!("{host} has no addresses"),
                    ));
                }
                Err(e) => {
                    return Err(refused(
                        EgressError::Unresolvable,
                        format!("can't resolve {host}: {e}"),
                    ));
                }
            },
        };
        // 4. Every address, before any connection.
        let own = self.policy.host_addresses().map_err(|e| {
            refused(
                EgressError::Salsa,
                format!("the dialer can't read the host's addresses: {e}"),
            )
        })?;
        for addr in &resolved {
            let ip = addr.ip();
            let code = if policy::is_metadata(ip) {
                EgressError::Metadata
            } else if self.policy.is_salsa(*addr, &own) {
                EgressError::Salsa
            } else if special_use(ip) {
                EgressError::SpecialUse
            } else {
                continue;
            };
            let what = match code {
                EgressError::Metadata => "a cloud's metadata service",
                EgressError::Salsa => "Salsa's own listener",
                _ => "a special-use address (RFC 6890)",
            };
            let message = match literal {
                Some(_) => format!("{ip} is {what}"),
                None => format!("{host} resolves to {ip}, {what}"),
            };
            return Err(Refusal {
                code,
                message,
                address: Some(ip),
            });
        }
        Ok(resolved)
    }

    /// A whole dial: the connected socket, with `TCP_NODELAY`, and its peer.
    pub(crate) async fn dial(
        &self,
        host: &str,
        port: u16,
    ) -> Result<(OwnedFd, SocketAddr), Refusal> {
        let addrs = self.addresses(host, port).await?;
        // The checked addresses, never the name.
        super::first_connected(addrs, EGRESS_CONNECT_TIMEOUT, super::connect_nodelay)
            .await
            .map_err(|missed| {
                let timed_out = format!(
                    "no connection within {} s",
                    EGRESS_CONNECT_TIMEOUT.as_secs()
                );
                refused(
                    EgressError::Unreachable,
                    format!("{host}:{port}: {}", missed.text(&timed_out)),
                )
            })
    }
}

/// Serves the edge's egress socket until it closes: one `Dial` or `Provider` at a time.
pub(crate) async fn serve(egress: Arc<Egress>, dialer: Arc<super::Dialer>, socket: OwnedFd) {
    let socket = match IpcSocket::from_owned(socket) {
        Ok(socket) => socket,
        Err(e) => {
            tracing::warn!("the egress socket: {e}");
            return;
        }
    };
    // The edge says hello at its first CIMD fetch: an edge that never fetched closes the socket
    // at its exit, before a hello.
    if let Err(e) = socket.hello(Channel::Egress).await {
        tracing::debug!("the egress socket's hello: {e}");
        return;
    }
    loop {
        let (request, fds) = match socket.recv_fds::<EgressRequest>().await {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("the egress socket: {e}");
                return;
            }
        };
        let sent = match request {
            // The client streams' channel, which the dialer asks on.
            EgressRequest::Clients => {
                if let Some(channel) = fds.into_iter().next() {
                    dialer.take_clients(channel);
                }
                socket.send(&EgressReply::Clients).await
            }
            EgressRequest::Provider { name } => {
                let reply = super::dial_provider(&dialer, &name).await;
                match &reply {
                    Ok((_, peer)) => {
                        tracing::info!(provider = %name, peer = %peer, "provider dialed")
                    }
                    Err(refusal) => {
                        tracing::warn!(provider = %name, reason = refusal.code.as_str(), message = %refusal.message, "provider dial refused")
                    }
                }
                reply_with(&socket, reply).await
            }
            // A listed push service by the destination policy, any other by the
            // egress's own rules, as a CIMD host, with the pushes' own rate limit.
            EgressRequest::Push { host, port } => {
                let listed = dialer.listed_push_service(&host, port);
                let reply = super::dial_push(&dialer, &host, port).await;
                match &reply {
                    Ok((_, peer)) => {
                        tracing::info!(host, port, peer = %peer, listed, "push service dialed")
                    }
                    Err(refusal) => {
                        tracing::warn!(host, port, reason = refusal.code.as_str(), message = %refusal.message, listed, "push service dial refused")
                    }
                }
                reply_with(&socket, reply).await
            }
            // The Teams stand-in by the destination policy, any other chat host
            // by the egress's own rules, with the chats' own rate limit.
            EgressRequest::Chat { host, port } => {
                let listed = dialer.listed_chat_service(&host, port);
                let reply = super::dial_chat(&dialer, &host, port).await;
                match &reply {
                    Ok((_, peer)) => {
                        tracing::info!(host, port, peer = %peer, listed, "chat host dialed")
                    }
                    Err(refusal) => {
                        tracing::warn!(host, port, reason = refusal.code.as_str(), message = %refusal.message, listed, "chat host dial refused")
                    }
                }
                reply_with(&socket, reply).await
            }
            // The mail server [smtp] names, by the destination policy.
            EgressRequest::Mail => {
                let reply = super::dial_mail(&dialer).await;
                match &reply {
                    Ok((_, peer)) => tracing::info!(peer = %peer, "mail server dialed"),
                    Err(refusal) => {
                        tracing::warn!(reason = refusal.code.as_str(), message = %refusal.message, "mail server dial refused")
                    }
                }
                reply_with(&socket, reply).await
            }
            // Another node of the instance, at the address its row says.
            EgressRequest::Node { name } => {
                let reply = super::dial_node(&dialer, &name).await;
                match &reply {
                    Ok((_, peer)) => tracing::debug!(node = %name, peer = %peer, "node dialed"),
                    Err(refusal) => {
                        tracing::warn!(node = %name, reason = refusal.code.as_str(), message = %refusal.message, "node dial refused")
                    }
                }
                reply_with(&socket, reply).await
            }
            EgressRequest::Dial { host, port } => {
                let reply = egress.dial(&host, port).await;
                match &reply {
                    Ok((_, peer)) => tracing::info!(host, port, peer = %peer, "egress dialed"),
                    Err(refusal) => match refusal.address {
                        Some(address) => tracing::warn!(
                            host,
                            port,
                            reason = refusal.code.as_str(),
                            address = %address,
                            "egress refused"
                        ),
                        None => {
                            tracing::warn!(
                                host,
                                port,
                                reason = refusal.code.as_str(),
                                "egress refused"
                            )
                        }
                    },
                }
                reply_with(&socket, reply).await
            }
        };
        if let Err(e) = sent {
            tracing::debug!("the egress reply: {e}");
            return;
        }
    }
}

/// Sends a dial's outcome to the edge: the connected socket, whose copy here closes once sent, or
/// the refusal.
async fn reply_with(
    socket: &IpcSocket,
    reply: Result<(OwnedFd, std::net::SocketAddr), Refusal>,
) -> Result<(), salsa_ipc::IpcError> {
    match reply {
        Ok((tcp, peer)) => {
            let sent = socket
                .send_fds(&EgressReply::Dialed { peer }, &[tcp.as_fd()])
                .await;
            // Our copy closes here: the edge holds the connection now.
            drop(tcp);
            sent
        }
        Err(refusal) => {
            socket
                .send(&EgressReply::Refused {
                    code: refusal.code,
                    message: refusal.message,
                })
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;

    use super::*;

    /// A resolver with one answer for every name, counting its calls.
    struct Stub {
        answer: Vec<SocketAddr>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Resolve for Stub {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            port: u16,
        ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let answer = self
                .answer
                .iter()
                .map(|a| SocketAddr::new(a.ip(), port))
                .collect();
            Box::pin(async move { Ok(answer) })
        }
    }

    fn egress(answer: &[&str]) -> (Egress, Arc<std::sync::atomic::AtomicUsize>) {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stub = Stub {
            answer: answer
                .iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 0))
                .collect(),
            calls: calls.clone(),
        };
        let own = vec!["127.0.0.1:8444".parse().unwrap()];
        (Egress::new(own, Box::new(stub)), calls)
    }

    async fn code(e: &Egress, host: &str, port: u16) -> Result<Vec<SocketAddr>, EgressError> {
        e.addresses(host, port).await.map_err(|r| r.code)
    }

    #[tokio::test]
    async fn egress_refuses_special_use_addresses() {
        // One address from every block of the table, as an IP literal: refused before any
        // connection, whatever --dev or allow_loopback say (the egress has neither).
        let blocks = [
            "0.1.2.3",
            "10.9.9.9",
            "100.64.1.1",
            "100.127.255.254",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.1.1",
            "172.16.5.5",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.10",
            "192.31.196.1",
            "192.52.193.1",
            "192.88.99.1",
            "192.168.7.7",
            "192.175.48.1",
            "198.18.0.10",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:7f00:1",
            "::ffff:8.8.8.8",
            "::a00:1",
            "64:ff9b::a09:909",
            "64:ff9b::808:808",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:1ff::1",
            "2001:db8::5",
            "2002::1",
            "2620:4f:8000::1",
            "3fff::1",
            "5f00::1",
            "fc00::1",
            "fd00::5",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "ff02::1",
        ];
        let (e, calls) = egress(&[]);
        for ip in blocks {
            let host = ip.to_owned();
            assert_eq!(
                code(&e, &host, 443).await,
                Err(EgressError::SpecialUse),
                "{ip}"
            );
            assert!(special_use(ip.parse().unwrap()), "{ip}");
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        // The whole table, block for block.
        assert_eq!(SPECIAL_USE.len(), 18 + 17);
        // Their neighbours are public.
        for ip in [
            "11.0.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.0.1.1",
            "192.169.0.1",
            "198.17.255.255",
            "198.20.0.1",
            "223.255.255.254",
            "8.8.8.8",
            "2001:200::1",
            "2001:db9::1",
            "2003::1",
            "2606:4700::1",
            "3ffe::1",
            "fbff::1",
        ] {
            assert!(!special_use(ip.parse().unwrap()), "{ip}");
            assert_eq!(
                code(&e, ip, 443).await,
                Ok(vec![SocketAddr::new(ip.parse().unwrap(), 443)]),
                "{ip}"
            );
        }

        // The metadata services, and Salsa's own listener, by their own rules.
        for ip in [
            "169.254.169.254",
            "169.254.170.2",
            "100.100.100.200",
            "168.63.129.16",
            "fd00:ec2::254",
            "::ffff:169.254.169.254",
        ] {
            assert_eq!(code(&e, ip, 80).await, Err(EgressError::Metadata), "{ip}");
        }
        assert_eq!(code(&e, "127.0.0.1", 8444).await, Err(EgressError::Salsa));
        assert_eq!(code(&e, "127.0.0.2", 8444).await, Err(EgressError::Salsa));
        assert_eq!(code(&e, "::1", 8444).await, Err(EgressError::Salsa));

        // By name: every address is checked, and a mixed answer is refused whole, naming the
        // refused address.
        let (e, calls) = egress(&["11.0.0.1", "127.0.0.1"]);
        let refused = e.addresses("mixed.test", 443).await.unwrap_err();
        assert_eq!(
            (refused.code, refused.address),
            (EgressError::SpecialUse, Some("127.0.0.1".parse().unwrap()))
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let (e, _) = egress(&["11.0.0.1", "169.254.169.254"]);
        assert_eq!(code(&e, "meta.test", 443).await, Err(EgressError::Metadata));
        let (e, _) = egress(&["11.0.0.1", "::ffff:10.0.0.1"]);
        assert_eq!(
            code(&e, "mapped.test", 443).await,
            Err(EgressError::SpecialUse)
        );
        let (e, _) = egress(&["64:ff9b::7f00:1"]);
        assert_eq!(
            code(&e, "nat64.test", 443).await,
            Err(EgressError::SpecialUse)
        );
        // A public answer is dialed and pinned: the addresses, in the resolver's order.
        let (e, _) = egress(&["11.0.0.1", "2001:4860::1"]);
        assert_eq!(
            code(&e, "good.test", 8446).await,
            Ok(vec![
                "11.0.0.1:8446".parse().unwrap(),
                "[2001:4860::1]:8446".parse().unwrap()
            ])
        );
        // No answer, and a bad host.
        let (e, _) = egress(&[]);
        assert_eq!(
            code(&e, "nowhere.test", 443).await,
            Err(EgressError::Unresolvable)
        );
        for bad in [
            "",
            "a b",
            "-x.test",
            "x_y.test",
            &"a".repeat(254),
            "x..test",
            "[::1]",
        ] {
            assert_eq!(
                code(&e, bad, 443).await,
                Err(EgressError::InvalidHost),
                "{bad:?}"
            );
        }
        assert_eq!(
            code(&e, "good.test", 0).await,
            Err(EgressError::InvalidHost)
        );

        // The rate limit: 20 dials a minute to one host (any case), the 21st refused before
        // resolving; another host has its own.
        let (e, calls) = egress(&["11.0.0.1"]);
        for i in 0..EGRESS_HOST_LIMIT {
            let host = if i % 2 == 0 { "rate.test" } else { "RATE.test" };
            assert!(code(&e, host, 443).await.is_ok(), "dial {}", i + 1);
        }
        assert_eq!(
            code(&e, "rate.test", 443).await,
            Err(EgressError::RateLimited)
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            EGRESS_HOST_LIMIT
        );
        assert!(code(&e, "other.test", 443).await.is_ok());

        // Neither --dev nor allow_loopback applies: a policy that allows loopback targets still
        // has no say over the special-use table.
        let loose = Egress::with_policy(
            Policy::new(vec!["127.0.0.1:8444".parse().unwrap()], true),
            Box::new(Stub {
                answer: vec!["127.0.0.1:0".parse().unwrap()],
                calls: Arc::default(),
            }),
        );
        assert_eq!(
            code(&loose, "127.0.0.1", 443).await,
            Err(EgressError::SpecialUse)
        );
        assert_eq!(
            code(&loose, "localhost", 443).await,
            Err(EgressError::SpecialUse)
        );

        // A refused dial never connects: a listener on the refused address sees nothing.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (e, _) = egress(&["127.0.0.1"]);
        for host in ["127.0.0.1", "loopback.test"] {
            let refused = e.dial(host, port).await.unwrap_err();
            assert_eq!(refused.code, EgressError::SpecialUse);
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test(start_paused = true)]
    async fn egress_rate_limit_window_slides() {
        let (e, _) = egress(&["11.0.0.1"]);
        for _ in 0..EGRESS_HOST_LIMIT {
            code(&e, "rate.test", 443).await.unwrap();
        }
        assert_eq!(
            code(&e, "rate.test", 443).await,
            Err(EgressError::RateLimited)
        );
        tokio::time::advance(Duration::from_secs(EGRESS_WINDOW_S - 1)).await;
        assert_eq!(
            code(&e, "rate.test", 443).await,
            Err(EgressError::RateLimited)
        );
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(code(&e, "rate.test", 443).await.is_ok());
    }
}
