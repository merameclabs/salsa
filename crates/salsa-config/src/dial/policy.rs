//! The destination policy: which addresses the dialer may connect to.
//!
//! The rules are checked in order, and the first match names the denial. Any other address,
//! private or public, is allowed when it is a CLI or config target's. An agent's sandbox target's
//! must then pass `[sandboxes]`' allow-list too ([`super::allow`]), whose
//! denials are `private` and `unlisted`.
//!
//! Behind an unspecified listener (`0.0.0.0` or `::`), Salsa answers on every address of the
//! host, so the `salsa` rule covers each interface address on its port.
//! Those are read at each check, which is a binding's first resolution, so an address the host
//! gains later counts for new sessions; a failed read denies.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use super::allow::Sandboxes;

/// Why an address is denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// 0.0.0.0/8 and `::`: 0.0.0.0 reaches local services on Linux.
    Unspecified,
    /// The clouds' instance metadata services.
    Metadata,
    /// 169.254.0.0/16 and fe80::/10.
    LinkLocal,
    /// 224.0.0.0/4, 255.255.255.255 and ff00::/8.
    Multicast,
    /// Salsa's own listener: its port, with its IP or any loopback IP, or, behind an
    /// unspecified listener, any of the host's interface addresses.
    Salsa,
    /// 127.0.0.0/8 and `::1`, except with `--dev`.
    Loopback,
    /// A sandbox target's private address under a listed domain.
    Private,
    /// A sandbox target's address that `[sandboxes]` doesn't list.
    Unlisted,
}

impl Rule {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Metadata => "metadata",
            Self::LinkLocal => "link-local",
            Self::Multicast => "multicast",
            Self::Salsa => "salsa",
            Self::Loopback => "loopback",
            Self::Private => "private",
            Self::Unlisted => "unlisted",
        }
    }
}

/// The metadata services:
/// - 169.254.169.254: AWS, GCP, Azure, OCI, DigitalOcean and OpenStack;
/// - 169.254.170.2: ECS task metadata;
/// - 100.100.100.200: Alibaba Cloud;
/// - 168.63.129.16: Azure's WireServer.
const METADATA_V4: [Ipv4Addr; 4] = [
    Ipv4Addr::new(169, 254, 169, 254),
    Ipv4Addr::new(169, 254, 170, 2),
    Ipv4Addr::new(100, 100, 100, 200),
    Ipv4Addr::new(168, 63, 129, 16),
];
/// AWS's IPv6 IMDS, fd00:ec2::254.
const METADATA_V6: [Ipv6Addr; 1] = [Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)];

/// Reads the host's interface addresses.
pub type InterfaceReader = Arc<dyn Fn() -> Result<Vec<IpAddr>, String> + Send + Sync>;

/// The dialer's policy: its own listener's addresses, whether loopback is allowed, and how the
/// host's interface addresses are read.
#[derive(Clone)]
pub struct Policy {
    own: Vec<SocketAddr>,
    dev: bool,
    interfaces: InterfaceReader,
    /// `[sandboxes]`: sandbox targets' allow-list.
    sandboxes: Arc<Sandboxes>,
    /// `[guacamole_json]`'s `domains` and `cidrs`: a JSON sign-in's targets' allow-list,
    /// by the same four rules.
    guacamole_json: Arc<Sandboxes>,
}

impl std::fmt::Debug for Policy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Policy")
            .field("own", &self.own)
            .field("dev", &self.dev)
            .field("sandboxes", &self.sandboxes)
            .field("guacamole_json", &self.guacamole_json)
            .finish_non_exhaustive()
    }
}

/// The host's interface addresses, from `getifaddrs`.
pub fn interface_addresses() -> Result<Vec<IpAddr>, String> {
    let addrs = nix::ifaddrs::getifaddrs().map_err(|e| e.to_string())?;
    Ok(addrs
        .filter_map(|i| i.address)
        .filter_map(|a| {
            a.as_sockaddr_in()
                .map(|v4| IpAddr::V4(v4.ip()))
                .or_else(|| a.as_sockaddr_in6().map(|v6| IpAddr::V6(v6.ip())))
        })
        .collect())
}

impl Policy {
    /// `own` are Salsa's listeners (`--own`); `dev` allows loopback destinations. The host's
    /// interface addresses come from `getifaddrs`.
    pub fn new(own: Vec<SocketAddr>, dev: bool) -> Self {
        Self::with_interfaces(own, dev, Arc::new(interface_addresses))
    }

    /// [`Policy::new`], with the host's interface addresses from `interfaces`.
    pub fn with_interfaces(own: Vec<SocketAddr>, dev: bool, interfaces: InterfaceReader) -> Self {
        Self {
            own,
            dev,
            interfaces,
            sandboxes: Arc::new(Sandboxes::default()),
            guacamole_json: Arc::new(Sandboxes::default()),
        }
    }

    /// The policy with `[sandboxes]`' allow-list.
    pub fn with_sandboxes(mut self, sandboxes: Sandboxes) -> Self {
        self.sandboxes = Arc::new(sandboxes);
        self
    }

    /// The policy with `[guacamole_json]`'s lists.
    pub fn with_guacamole_json(mut self, lists: Sandboxes) -> Self {
        self.guacamole_json = Arc::new(lists);
        self
    }

    /// A sandbox target's addresses, resolved from `host`: each passes the six rules and then the
    /// allow-list's four, or the first denied address and its rule. One
    /// denied address denies them all.
    #[cfg(test)]
    pub fn check_sandbox_all_with(
        &self,
        name: &str,
        addrs: &[SocketAddr],
        host: &[IpAddr],
    ) -> Result<Vec<SocketAddr>, (IpAddr, Rule)> {
        Self::check_listed(self, &self.sandboxes, name, addrs, host)
    }

    /// A target with an owner, its addresses resolved from `host`: each passes the six rules and
    /// then its allow-list's four (an agent's by `[sandboxes]`, a JSON sign-in's, its owner `gj-…`,
    /// by `[guacamole_json]`'s lists), or the first denied address and its rule. One denied address
    /// denies them all.
    pub fn check_owned_all_with(
        &self,
        owner: &str,
        name: &str,
        addrs: &[SocketAddr],
        host: &[IpAddr],
    ) -> Result<Vec<SocketAddr>, (IpAddr, Rule)> {
        let lists = if salsa_control::guacamole::json::is_sign_in(owner) {
            &self.guacamole_json
        } else {
            &self.sandboxes
        };
        Self::check_listed(self, lists, name, addrs, host)
    }

    fn check_listed(
        &self,
        lists: &Sandboxes,
        name: &str,
        addrs: &[SocketAddr],
        host: &[IpAddr],
    ) -> Result<Vec<SocketAddr>, (IpAddr, Rule)> {
        let checked = self.check_all_with(addrs, host)?;
        for addr in &checked {
            lists
                .check(name, addr.ip())
                .map_err(|rule| (addr.ip(), rule))?;
        }
        Ok(checked)
    }

    /// The edge's check of a sandbox target's HOST and PORT at registration,
    /// which resolves nothing: an IP literal against the six rules (`salsa` included) and the
    /// CIDRs, and a name against the domains when no CIDR is listed. `host` are the host's
    /// interface addresses. The refusal names the address and the rule. The dialer checks again
    /// at every binding's first resolution.
    pub fn check_registration(
        &self,
        name_or_ip: &str,
        port: u16,
        host: &[IpAddr],
    ) -> Result<(), String> {
        if !self.sandboxes.allows_any() {
            return Err(super::allow::NO_SANDBOXES.to_owned());
        }
        match name_or_ip.parse::<IpAddr>() {
            Ok(ip) => {
                let deny = |rule: Rule| {
                    format!(
                        "the destination policy denies {} ({})",
                        ip.to_canonical(),
                        rule.as_str()
                    )
                };
                self.check_with(SocketAddr::new(ip, port), host)
                    .map_err(deny)?;
                let ip = ip.to_canonical();
                if !self.sandboxes.cidrs.iter().any(|c| c.contains(ip)) {
                    return Err(deny(Rule::Unlisted));
                }
                Ok(())
            }
            Err(_) => {
                if self.sandboxes.cidrs.is_empty() && !self.sandboxes.lists_domain(name_or_ip) {
                    return Err(format!(
                        "the destination policy denies {name_or_ip} ({}): [sandboxes] lists no \
                         domain that matches it",
                        Rule::Unlisted.as_str()
                    ));
                }
                Ok(())
            }
        }
    }

    /// The host's interface addresses, as the `salsa` rule needs them: read now when a listener
    /// is unspecified, else none, and nothing is read.
    pub fn host_addresses(&self) -> Result<Vec<IpAddr>, String> {
        if !self
            .own
            .iter()
            .any(|own| own.ip().to_canonical().is_unspecified())
        {
            return Ok(Vec::new());
        }
        Ok((self.interfaces)()?
            .into_iter()
            .map(|ip| ip.to_canonical())
            .collect())
    }

    /// The address to connect to, with an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) as the
    /// IPv4 address it is; or the rule that denies it. `host` are the host's interface addresses
    /// ([`Policy::host_addresses`]).
    pub fn check_with(&self, addr: SocketAddr, host: &[IpAddr]) -> Result<SocketAddr, Rule> {
        let ip = addr.ip().to_canonical();
        let addr = SocketAddr::new(ip, addr.port());
        match rule(ip) {
            Some(rule) => Err(rule),
            None if self.is_salsa(addr, host) => Err(Rule::Salsa),
            None if !self.dev && ip.is_loopback() => Err(Rule::Loopback),
            None => Ok(addr),
        }
    }

    /// The `salsa` rule: whether `addr` is Salsa's own listener, by its IP or any loopback IP on
    /// its port, or, behind an unspecified listener, any of `host`'s interface addresses on it.
    /// The egress applies it too.
    pub fn is_salsa(&self, addr: SocketAddr, host: &[IpAddr]) -> bool {
        let ip = addr.ip().to_canonical();
        self.own.iter().any(|own| {
            let own_ip = own.ip().to_canonical();
            own.port() == addr.port()
                && (own_ip == ip
                    || ip.is_loopback()
                    || own_ip.is_unspecified() && host.contains(&ip))
        })
    }

    /// Checks every address with the host's interface addresses `host`: all of them as
    /// [`Policy::check_with`] returns them, or the first denied address and its rule. One denied
    /// address denies them all.
    pub fn check_all_with(
        &self,
        addrs: &[SocketAddr],
        host: &[IpAddr],
    ) -> Result<Vec<SocketAddr>, (IpAddr, Rule)> {
        addrs
            .iter()
            .map(|&a| {
                self.check_with(a, host)
                    .map_err(|rule| (a.ip().to_canonical(), rule))
            })
            .collect()
    }

    /// [`Policy::check_with`], reading the host's addresses first.
    #[cfg(test)]
    pub fn check(&self, addr: SocketAddr) -> Result<SocketAddr, Rule> {
        self.check_with(addr, &self.host_addresses().expect("readable addresses"))
    }

    /// [`Policy::check_all_with`], reading the host's addresses first.
    #[cfg(test)]
    pub fn check_all(&self, addrs: &[SocketAddr]) -> Result<Vec<SocketAddr>, (IpAddr, Rule)> {
        self.check_all_with(addrs, &self.host_addresses().expect("readable addresses"))
    }
}

/// Whether `ip` (IPv4-mapped as the IPv4 address it is) is a cloud's metadata service: the
/// `metadata` rule, which the egress applies too.
pub fn is_metadata(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => METADATA_V4.contains(&v4),
        IpAddr::V6(v6) => METADATA_V6.contains(&v6),
    }
}

/// The rules that depend on the address alone, before `salsa` and `loopback`.
fn rule(ip: IpAddr) -> Option<Rule> {
    match ip {
        IpAddr::V4(v4) => {
            if v4.octets()[0] == 0 {
                Some(Rule::Unspecified)
            } else if METADATA_V4.contains(&v4) {
                Some(Rule::Metadata)
            } else if v4.is_link_local() {
                Some(Rule::LinkLocal)
            } else if v4.is_multicast() || v4.is_broadcast() {
                Some(Rule::Multicast)
            } else {
                None
            }
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified() {
                Some(Rule::Unspecified)
            } else if METADATA_V6.contains(&v6) {
                Some(Rule::Metadata)
            } else if v6.is_unicast_link_local() {
                Some(Rule::LinkLocal)
            } else if v6.is_multicast() {
                Some(Rule::Multicast)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn dialer_policy_table() {
        let own = addr("127.0.0.1:8443");
        let policy = Policy::new(vec![own], false);
        let dev = Policy::new(vec![own], true);
        // Every rule, for IPv4, IPv6 and IPv4-mapped addresses, with and without --dev.
        for (a, rule) in [
            ("0.0.0.0:22", Rule::Unspecified),
            ("0.1.2.3:22", Rule::Unspecified),
            ("[::]:22", Rule::Unspecified),
            ("[::ffff:0.0.0.0]:22", Rule::Unspecified),
            ("169.254.169.254:80", Rule::Metadata),
            ("169.254.170.2:80", Rule::Metadata),
            ("100.100.100.200:80", Rule::Metadata),
            ("168.63.129.16:80", Rule::Metadata),
            ("[fd00:ec2::254]:80", Rule::Metadata),
            ("[::ffff:169.254.169.254]:80", Rule::Metadata),
            ("[::ffff:168.63.129.16]:80", Rule::Metadata),
            ("169.254.0.1:22", Rule::LinkLocal),
            ("169.254.255.254:22", Rule::LinkLocal),
            ("[fe80::1]:22", Rule::LinkLocal),
            ("[febf:ffff::1]:22", Rule::LinkLocal),
            ("[::ffff:169.254.10.1]:22", Rule::LinkLocal),
            ("224.0.0.1:22", Rule::Multicast),
            ("239.255.255.250:22", Rule::Multicast),
            ("255.255.255.255:22", Rule::Multicast),
            ("[ff02::1]:22", Rule::Multicast),
            ("[::ffff:224.0.0.1]:22", Rule::Multicast),
            // The salsa rule: by the listener's IP, and by any loopback IP.
            ("127.0.0.1:8443", Rule::Salsa),
            ("127.0.0.2:8443", Rule::Salsa),
            ("127.255.0.1:8443", Rule::Salsa),
            ("[::1]:8443", Rule::Salsa),
            ("[::ffff:127.0.0.1]:8443", Rule::Salsa),
        ] {
            assert_eq!(policy.check(addr(a)), Err(rule), "{a}");
            assert_eq!(dev.check(addr(a)), Err(rule), "{a} with --dev");
        }
        // The order: metadata and link-local overlap, and metadata names the denial.
        assert_eq!(
            Policy::new(vec![addr("169.254.169.254:80")], true).check(addr("169.254.169.254:80")),
            Err(Rule::Metadata)
        );
        // Loopback: denied without --dev, allowed with it, on another port than the listener's.
        for a in [
            "127.0.0.1:22",
            "127.0.0.2:2222",
            "[::1]:22",
            "[::ffff:127.0.0.1]:22",
        ] {
            assert_eq!(policy.check(addr(a)), Err(Rule::Loopback), "{a}");
            assert_eq!(
                dev.check(addr(a)).map(|a| a.ip()),
                Ok(addr(a).ip().to_canonical()),
                "{a} with --dev"
            );
        }
        // Private and public addresses are allowed, and mapped ones become IPv4.
        for a in [
            "10.0.0.1:22",
            "172.16.5.4:22",
            "192.168.1.1:22",
            "100.64.0.1:22",
            "8.8.8.8:22",
            "1.1.1.1:443",
            "169.253.255.255:22",
            "[2001:db8::1]:22",
            "[fd00:ec2::253]:22",
            "[fec0::1]:22",
            "10.0.0.1:8443",
        ] {
            assert_eq!(policy.check(addr(a)), Ok(addr(a)), "{a}");
        }
        assert_eq!(
            policy.check(addr("[::ffff:10.1.2.3]:22")),
            Ok(addr("10.1.2.3:22"))
        );
        // A listener on another address: its own IP on its port, and loopback on its port.
        let other = Policy::new(vec![addr("192.168.7.7:9000")], false);
        assert_eq!(other.check(addr("192.168.7.7:9000")), Err(Rule::Salsa));
        assert_eq!(other.check(addr("127.0.0.1:9000")), Err(Rule::Salsa));
        assert_eq!(
            other.check(addr("192.168.7.8:9000")),
            Ok(addr("192.168.7.8:9000"))
        );
        assert_eq!(
            other.check(addr("192.168.7.7:9001")),
            Ok(addr("192.168.7.7:9001"))
        );
        // One denied address among allowed ones denies them all, naming the first denied.
        assert_eq!(
            policy.check_all(&[
                addr("10.0.0.1:22"),
                addr("[::ffff:169.254.169.254]:22"),
                addr("8.8.8.8:22"),
                addr("[fe80::1]:22"),
            ]),
            Err(("169.254.169.254".parse().unwrap(), Rule::Metadata))
        );
        assert_eq!(
            policy.check_all(&[addr("10.0.0.1:22"), addr("[::ffff:8.8.8.8]:22")]),
            Ok(vec![addr("10.0.0.1:22"), addr("8.8.8.8:22")])
        );
        for (rule, name) in [
            (Rule::Unspecified, "unspecified"),
            (Rule::Metadata, "metadata"),
            (Rule::LinkLocal, "link-local"),
            (Rule::Multicast, "multicast"),
            (Rule::Salsa, "salsa"),
            (Rule::Loopback, "loopback"),
        ] {
            assert_eq!(rule.as_str(), name);
        }
    }

    #[test]
    fn dialer_salsa_rule_covers_interface_addresses() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let host: Vec<IpAddr> = [
            "127.0.0.1",
            "10.200.0.1",
            "10.200.0.2",
            "fd00:5a15::1",
            "::1",
        ]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
        let reads = Arc::new(AtomicUsize::new(0));
        let reader = |host: Vec<IpAddr>, reads: Arc<AtomicUsize>| -> InterfaceReader {
            Arc::new(move || {
                reads.fetch_add(1, Ordering::SeqCst);
                Ok(host.clone())
            })
        };
        // Unspecified listeners, of either family: the listener's port on each interface
        // address (IPv4, IPv6 and IPv4-mapped) is Salsa's; other ports aren't.
        for listener in ["0.0.0.0:8445", "[::]:8445", "[::ffff:0.0.0.0]:8445"] {
            let policy = Policy::with_interfaces(
                vec![addr(listener)],
                false,
                reader(host.clone(), reads.clone()),
            );
            for a in [
                "10.200.0.1:8445",
                "10.200.0.2:8445",
                "[fd00:5a15::1]:8445",
                "[::ffff:10.200.0.1]:8445",
                "127.0.0.1:8445",
                "127.0.0.9:8445",
            ] {
                assert_eq!(policy.check(addr(a)), Err(Rule::Salsa), "{listener}: {a}");
            }
            for a in ["10.200.0.1:8446", "[fd00:5a15::1]:22", "10.200.0.3:8445"] {
                assert_eq!(policy.check(addr(a)), Ok(addr(a)), "{listener}: {a}");
            }
            // The rule order holds: rules on the address alone come first, loopback after.
            assert_eq!(policy.check(addr("0.0.0.0:8445")), Err(Rule::Unspecified));
            assert_eq!(policy.check(addr("127.0.0.1:22")), Err(Rule::Loopback));
            assert_eq!(
                policy.check_all(&[addr("10.0.0.9:22"), addr("[::ffff:10.200.0.2]:8445")]),
                Err(("10.200.0.2".parse().unwrap(), Rule::Salsa))
            );
        }
        assert!(reads.load(Ordering::SeqCst) > 0);
        // Each check reads the addresses again: one the host gains later counts.
        let gained = Arc::new(std::sync::Mutex::new(host.clone()));
        let policy = Policy::with_interfaces(vec![addr("0.0.0.0:8445")], false, {
            let gained = gained.clone();
            Arc::new(move || Ok(gained.lock().unwrap().clone()))
        });
        assert_eq!(
            policy.check(addr("192.168.1.20:8445")),
            Ok(addr("192.168.1.20:8445"))
        );
        gained.lock().unwrap().push("192.168.1.20".parse().unwrap());
        assert_eq!(policy.check(addr("192.168.1.20:8445")), Err(Rule::Salsa));

        // A specific listener: other interface addresses on its port are allowed, and nothing
        // is read.
        let policy = Policy::with_interfaces(
            vec![addr("10.200.0.1:8445")],
            false,
            reader(host.clone(), reads.clone()),
        );
        let before_specific = reads.load(Ordering::SeqCst);
        assert_eq!(policy.check(addr("10.200.0.1:8445")), Err(Rule::Salsa));
        assert_eq!(policy.check(addr("127.0.0.1:8445")), Err(Rule::Salsa));
        assert_eq!(
            policy.check(addr("10.200.0.2:8445")),
            Ok(addr("10.200.0.2:8445"))
        );
        assert_eq!(
            policy.check(addr("[fd00:5a15::1]:8445")),
            Ok(addr("[fd00:5a15::1]:8445"))
        );
        assert_eq!(policy.host_addresses(), Ok(Vec::new()));
        assert_eq!(reads.load(Ordering::SeqCst), before_specific);

        // A failed read is an error for the dialer, which denies.
        let broken = Policy::with_interfaces(
            vec![addr("0.0.0.0:8445")],
            false,
            Arc::new(|| Err("getifaddrs: EPERM".into())),
        );
        assert_eq!(broken.host_addresses(), Err("getifaddrs: EPERM".into()));

        // The real read finds loopback, at least.
        let real = interface_addresses().unwrap();
        assert!(real.iter().any(|ip| ip.is_loopback()), "{real:?}");
    }
}
