//! `salsa serve --container`: plain HTTP to the container's host alone.
//!
//! In a container the listener can't be loopback, or the runtime's published port wouldn't reach
//! it. A browser on the host still needs `http://localhost` (a secure context with no certificate
//! to trust, so passkeys work), so the edge serves plain HTTP on the container's address, and
//! only to the connections the host makes: from loopback (a command inside the container, as the
//! health check); from the container's gateway, which is where Docker's proxy and its masquerade
//! bring a connection to a port published on the host's 127.0.0.1; or from the very address it
//! reached, which is where rootless Podman's pasta brings it (pasta gives the container the
//! host's address, and connects within the container's network namespace). A connection that
//! keeps its own address (a port published on every address of the host, reached from the
//! network) is refused, and the log says what to change.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;

/// How many refused addresses are logged at warn; the rest at debug.
const WARNED_MAX: usize = 64;

/// The peers plain HTTP is served to in a container: loopback, the gateways of the container's
/// default routes, read once as the edge starts (before its sandbox), and the address a connection
/// reached.
#[derive(Debug)]
pub(crate) struct HostPeers {
    gateways: Vec<IpAddr>,
    /// The addresses refused so far, each logged at warn once.
    warned: Mutex<HashSet<IpAddr>>,
}

impl HostPeers {
    /// The gateways of this network namespace's default routes (`/proc/net/route`,
    /// `/proc/net/ipv6_route`). A file that can't be read gives none: loopback alone is served.
    pub(crate) fn read() -> Self {
        let v4 = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
        let v6 = std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
        let gateways: Vec<IpAddr> = default_gateways_v4(&v4)
            .into_iter()
            .map(IpAddr::V4)
            .chain(default_gateways_v6(&v6).into_iter().map(IpAddr::V6))
            .collect();
        Self::of(gateways)
    }

    pub(crate) fn of(gateways: Vec<IpAddr>) -> Self {
        Self {
            gateways,
            warned: Mutex::new(HashSet::new()),
        }
    }

    pub(crate) fn gateways(&self) -> &[IpAddr] {
        &self.gateways
    }

    /// Whether a connection from `peer` to the container's address `local` is the host's: from
    /// loopback, a gateway, or `local` itself. A connection from the address it reached was made
    /// in the container's own network namespace: the kernel drops a packet from beyond it that
    /// claims one of its addresses (`accept_local` is off), and answers such a handshake to
    /// itself. Rootless Podman's pasta makes those for the host's connections to a port published
    /// on its 127.0.0.1, from the container's address, which is the host's own.
    pub(crate) fn admits(&self, peer: IpAddr, local: IpAddr) -> bool {
        let peer = peer.to_canonical();
        peer.is_loopback() || self.gateways.contains(&peer) || peer == local.to_canonical()
    }

    /// Logs a refused connection: at warn the first time from each address (up to
    /// [`WARNED_MAX`] of them), at debug after.
    pub(crate) fn refused(&self, peer: SocketAddr) {
        let first = {
            let mut warned = self.warned.lock().unwrap_or_else(|e| e.into_inner());
            warned.len() < WARNED_MAX && warned.insert(peer.ip().to_canonical())
        };
        let gateways = self
            .gateways
            .iter()
            .map(IpAddr::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        if first {
            tracing::warn!(
                %peer,
                gateway = %gateways,
                "a plain HTTP connection from beyond the container's host refused: in a container, \
                 http://localhost is served to the host alone (from loopback, the container's \
                 gateway, or its own address). Publish the port on the host's loopback (-p 127.0.0.1:8443:8443), or \
                 give [tls] and an https --public-url to serve others"
            );
        } else {
            tracing::debug!(%peer, "a plain HTTP connection from beyond the container's host refused");
        }
    }
}

/// The gateways of `/proc/net/route`'s default routes (destination and mask 0, a gateway set).
/// Each address is the kernel's `__be32` printed as a host-order number.
fn default_gateways_v4(text: &str) -> Vec<Ipv4Addr> {
    let mut gateways = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [_, destination, gateway, _, _, _, _, mask, ..] = fields[..] else {
            continue;
        };
        let parse = |hex: &str| u32::from_str_radix(hex, 16).ok();
        if let (Some(0), Some(0), Some(gateway)) = (parse(destination), parse(mask), parse(gateway))
            && gateway != 0
        {
            let gateway = Ipv4Addr::from(gateway.to_ne_bytes());
            if !gateways.contains(&gateway) {
                gateways.push(gateway);
            }
        }
    }
    gateways
}

/// The next hops of `/proc/net/ipv6_route`'s default routes (`::/0` with a next hop), in
/// network order.
fn default_gateways_v6(text: &str) -> Vec<Ipv6Addr> {
    let mut gateways = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [destination, length, _, _, next_hop, ..] = fields[..] else {
            continue;
        };
        let parse = |hex: &str| u128::from_str_radix(hex, 16).ok();
        if let (Some(0), Ok(0), Some(next_hop)) = (
            parse(destination),
            u8::from_str_radix(length, 16),
            parse(next_hop),
        ) && next_hop != 0
        {
            let next_hop = Ipv6Addr::from(next_hop);
            if !gateways.contains(&next_hop) {
                gateways.push(next_hop);
            }
        }
    }
    gateways
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Docker bridge network's routes, as the container reads them (on a little-endian host,
    /// as aarch64 and x86_64 are).
    #[test]
    fn reads_the_default_routes_gateways() {
        let v4 = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                  eth0\t00000000\t010011AC\t0003\t0\t0\t0\t00000000\t0\t0\t0\n\
                  eth0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n";
        if cfg!(target_endian = "little") {
            assert_eq!(default_gateways_v4(v4), [Ipv4Addr::new(172, 17, 0, 1)]);
        }
        // A network with no default route (an internal one): no gateway.
        let internal = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                        eth0\t000012AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n";
        assert!(default_gateways_v4(internal).is_empty());
        let v6 = "fd000000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001     eth0\n\
                  00000000000000000000000000000000 00 00000000000000000000000000000000 00 fd000000000000000000000000000001 00000400 00000001 00000000 00000003     eth0\n\
                  00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200       lo\n";
        assert_eq!(
            default_gateways_v6(v6),
            ["fd00::1".parse::<Ipv6Addr>().unwrap()]
        );
        assert!(default_gateways_v4("").is_empty());
        assert!(default_gateways_v6("garbage\n").is_empty());
    }

    /// Loopback, the gateway and the address reached are the host; any other address isn't,
    /// IPv4-mapped or not.
    #[test]
    fn admits_loopback_the_gateway_and_the_address_reached_alone() {
        let peers = HostPeers::of(vec![IpAddr::V4(Ipv4Addr::new(172, 17, 0, 1))]);
        let local: IpAddr = "172.17.0.2".parse().unwrap();
        for ok in [
            "127.0.0.1",
            "::1",
            "172.17.0.1",
            "::ffff:172.17.0.1",
            "127.0.0.9",
            // Rootless Podman's pasta: the host's connection from the container's own address.
            "172.17.0.2",
            "::ffff:172.17.0.2",
        ] {
            assert!(peers.admits(ok.parse().unwrap(), local), "{ok}");
        }
        for refused in [
            "172.17.0.3",
            "192.168.1.50",
            "10.0.0.1",
            "::ffff:192.168.1.50",
            "fd00::1",
        ] {
            assert!(!peers.admits(refused.parse().unwrap(), local), "{refused}");
        }
        // The container's address is the host's alone when the connection reached it: one from
        // that address to another of the container's (loopback, here) isn't admitted for it.
        let other: IpAddr = "10.20.1.78".parse().unwrap();
        assert!(peers.admits(other, other));
        assert!(peers.admits(other, "::ffff:10.20.1.78".parse().unwrap()));
        assert!(!peers.admits(other, "127.0.0.1".parse().unwrap()));
        let none = HostPeers::of(Vec::new());
        assert!(none.admits("127.0.0.1".parse().unwrap(), local));
        assert!(!none.admits("172.17.0.1".parse().unwrap(), local));
    }
}
