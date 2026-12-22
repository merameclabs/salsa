//! The allow-list for agents' sandbox targets: `[sandboxes]`, its checks,
//! and its four rules.
//!
//! The server is Salsa's one tenant until Phase 2, so one list serves every agent. A sandbox
//! target's address A, resolved from its HOST, passes today's six deny rules first
//! ([`super::policy`]), then:
//! 1. A is in a listed CIDR: allowed.
//! 2. HOST is a name a listed domain matches, and A is public: allowed.
//! 3. HOST is a name a listed domain matches, and A is private ([`is_private`]): denied `private`.
//! 4. Otherwise: denied `unlisted`.
//!
//! The dialer applies them at each binding's first resolution; the edge applies what it can
//! without resolving at registration ([`Sandboxes::check_at_registration`]), which never stands in
//! for the dialer's.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{Result, bail};

use super::policy::Rule;

/// The most `domains`, and the most `cidrs`.
pub const MAX_ENTRIES: usize = 64;
/// `max_ttl_s`' default and range.
pub const DEFAULT_MAX_TTL_S: u32 = 86_400;
pub const MAX_TTL_S: std::ops::RangeInclusive<u32> = 60..=604_800;

/// The refusal of a registration on a server without `[sandboxes]`.
pub const NO_SANDBOXES: &str =
    "this server allows agents no sandboxes: its [sandboxes] lists no domains or cidrs";

/// `[sandboxes]`, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandboxes {
    /// Lowercase names, each exact or `*.` and a suffix.
    pub domains: Vec<String>,
    pub cidrs: Vec<Cidr>,
    /// The longest TTL an agent may ask, in seconds.
    pub max_ttl_s: u32,
}

impl Default for Sandboxes {
    fn default() -> Self {
        Self {
            domains: Vec::new(),
            cidrs: Vec::new(),
            max_ttl_s: DEFAULT_MAX_TTL_S,
        }
    }
}

/// An address range: its first address (host bits zero) and its prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl Cidr {
    /// `A.B.C.D/N` (N 0–32) or `X:…/N` (N 0–128), with its host bits zero.
    pub fn parse(text: &str) -> Result<Cidr, String> {
        let (addr, prefix) = text
            .split_once('/')
            .ok_or_else(|| "it must be ADDRESS/PREFIX".to_owned())?;
        let addr: IpAddr = addr
            .parse()
            .map_err(|_| format!("{addr:?} isn't an IP address"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = Some(prefix)
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|p| p.parse::<u8>().ok())
            .filter(|&p| p <= max)
            .ok_or_else(|| format!("the prefix must be from 0 to {max}"))?;
        let cidr = Cidr { addr, prefix };
        if cidr.network(addr) != addr {
            return Err(format!(
                "its host bits must be zero (the network is {}/{prefix})",
                cidr.network(addr)
            ));
        }
        Ok(cidr)
    }

    /// `ip` with the host bits of this range's prefix cleared.
    fn network(&self, ip: IpAddr) -> IpAddr {
        match ip {
            IpAddr::V4(v4) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                IpAddr::V4(Ipv4Addr::from(u32::from(v4) & mask))
            }
            IpAddr::V6(v6) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask))
            }
        }
    }

    /// Whether `ip` (IPv4-mapped as the IPv4 address it is) is in the range.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        ip.is_ipv4() == self.addr.is_ipv4() && self.network(ip) == self.addr
    }
}

impl std::fmt::Display for Cidr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// Whether `domain` is a lowercase name of LDH labels, optionally `*.` and at least two labels.
fn valid_domain(domain: &str) -> bool {
    let (wild, name) = match domain.strip_prefix("*.") {
        Some(rest) => (true, rest),
        None => (false, domain),
    };
    let labels: Vec<&str> = name.split('.').collect();
    name.len() <= salsa_ipc::ws::MAX_HOST_NAME
        && (!wild || labels.len() >= 2)
        && labels.iter().all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Whether the listed `domain` matches the name `host`, ignoring case and a trailing dot:
/// `*.example.com` matches `a.example.com` and `a.b.example.com`, not `example.com`.
pub fn domain_matches(domain: &str, host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    match domain.strip_prefix("*.") {
        Some(suffix) => host
            .strip_suffix(suffix)
            .is_some_and(|label| label.len() > 1 && label.ends_with('.')),
        None => host == domain,
    }
}

/// The private ranges of rule 3: 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10,
/// 127.0.0.0/8, fc00::/7 and ::1, and their IPv4-mapped forms.
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 10
                || a == 127
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v6) => v6 == Ipv6Addr::LOCALHOST || (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

impl Sandboxes {
    /// `[sandboxes]` from the config: absent, the default (no lists). A bad entry is an error
    /// naming it.
    pub fn parse(table: Option<toml::Table>) -> Result<Sandboxes> {
        let Some(table) = table else {
            return Ok(Sandboxes::default());
        };
        let mut out = Sandboxes::default();
        for (key, value) in table {
            match key.as_str() {
                "domains" | "cidrs" => out.push_list("[sandboxes]", &key, &value)?,
                "max_ttl_s" => match value.as_integer() {
                    Some(n)
                        if (i64::from(*MAX_TTL_S.start())..=i64::from(*MAX_TTL_S.end()))
                            .contains(&n) =>
                    {
                        out.max_ttl_s = n as u32;
                    }
                    _ => bail!(
                        "[sandboxes] max_ttl_s is {value:?}; it must be an integer from {} to {}",
                        MAX_TTL_S.start(),
                        MAX_TTL_S.end()
                    ),
                },
                other => {
                    bail!("[sandboxes] has no key {other}: it takes domains, cidrs and max_ttl_s")
                }
            }
        }
        Ok(out)
    }

    /// `table`'s `domains` or `cidrs` (`key`), `value`, checked into these lists: `[sandboxes]`'
    /// and `[guacamole_json]`'s are the same lists, with the same rules.
    pub fn push_list(&mut self, table: &str, key: &str, value: &toml::Value) -> Result<()> {
        let Some(items) = value.as_array() else {
            bail!("{table} {key} must be an array of strings");
        };
        if items.len() > MAX_ENTRIES {
            bail!(
                "{table} {key} lists {} entries; at most {MAX_ENTRIES}",
                items.len()
            );
        }
        for item in items {
            let Some(text) = item.as_str() else {
                bail!("{table} {key}: {item:?} isn't a string");
            };
            if key == "domains" {
                if !valid_domain(text) {
                    bail!(
                        "{table} domains: {text:?} must be a lowercase DNS name (letters, digits \
                         and -), optionally *. and at least two labels, such as \"*.e2b.app\""
                    );
                }
                self.domains.push(text.to_owned());
            } else {
                let cidr = Cidr::parse(text)
                    .map_err(|e| anyhow::anyhow!("{table} cidrs: {text:?}: {e}"))?;
                self.cidrs.push(cidr);
            }
        }
        Ok(())
    }

    /// Whether agents may register sandboxes at all: a domain or a CIDR is listed.
    pub fn allows_any(&self) -> bool {
        !self.domains.is_empty() || !self.cidrs.is_empty()
    }

    /// Whether a listed domain matches the name `host`.
    pub fn lists_domain(&self, host: &str) -> bool {
        salsa_ipc::ws::is_name(host) && self.domains.iter().any(|d| domain_matches(d, host))
    }

    /// The four rules for address `ip` resolved from `host` (after the six, which the caller
    /// applies first): allowed, or the rule that denies it.
    pub fn check(&self, host: &str, ip: IpAddr) -> Result<(), Rule> {
        let ip = ip.to_canonical();
        if self.cidrs.iter().any(|c| c.contains(ip)) {
            return Ok(());
        }
        if self.lists_domain(host) {
            return if is_private(ip) {
                Err(Rule::Private)
            } else {
                Ok(())
            };
        }
        Err(Rule::Unlisted)
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::Path;

    use super::*;
    use crate::config::Config;
    use crate::dialer::policy::Policy;

    fn sandboxes(toml: &str) -> Result<Sandboxes, String> {
        Config::parse(toml, Path::new("."))
            .map(|c| c.sandboxes)
            .map_err(|e| format!("{e:#}"))
    }

    /// `[sandboxes]`' domains, CIDRs, counts and `max_ttl_s`, and each
    /// message, in both modes' parse.
    #[test]
    fn sandboxes_config_validates_its_lists() {
        // Absent, or both lists empty: no sandboxes.
        let none = sandboxes("").unwrap();
        assert_eq!(none, Sandboxes::default());
        assert!(!none.allows_any());
        assert_eq!(none.max_ttl_s, 86_400);
        let empty = sandboxes("[sandboxes]\ndomains = []\ncidrs = []\n").unwrap();
        assert!(!empty.allows_any());
        // A good table.
        let good = sandboxes(
            "[sandboxes]\ndomains = [\"*.e2b.app\", \"sbx.example.com\", \"localhost\"]\n\
             cidrs = [\"192.0.2.0/24\", \"2001:db8::/48\", \"0.0.0.0/0\", \"10.1.2.3/32\"]\n\
             max_ttl_s = 60\n",
        )
        .unwrap();
        assert!(good.allows_any());
        assert_eq!(good.domains, ["*.e2b.app", "sbx.example.com", "localhost"]);
        assert_eq!(
            good.cidrs.iter().map(Cidr::to_string).collect::<Vec<_>>(),
            ["192.0.2.0/24", "2001:db8::/48", "0.0.0.0/0", "10.1.2.3/32"]
        );
        assert_eq!(good.max_ttl_s, 60);
        assert_eq!(
            sandboxes("[sandboxes]\ncidrs = [\"::/0\"]\nmax_ttl_s = 604800\n")
                .unwrap()
                .max_ttl_s,
            604_800
        );
        // Each bad entry stops the parse, with a message naming it.
        let sixty_five = format!(
            "[sandboxes]\ndomains = [{}]\n",
            (0..65)
                .map(|i| format!("\"h{i}.test\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let sixty_five_cidrs = format!(
            "[sandboxes]\ncidrs = [{}]\n",
            (0..65)
                .map(|i| format!("\"10.0.{i}.0/24\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        for (toml, want) in [
            (
                "[sandboxes]\ndomains = [\"*.App\"]\n".to_owned(),
                "[sandboxes] domains: \"*.App\" must be a lowercase DNS name",
            ),
            (
                "[sandboxes]\ndomains = [\"*.app\"]\n".into(),
                "[sandboxes] domains: \"*.app\" must be",
            ),
            (
                "[sandboxes]\ndomains = [\"a..b\"]\n".into(),
                "[sandboxes] domains: \"a..b\"",
            ),
            (
                "[sandboxes]\ndomains = [\"-a.b\"]\n".into(),
                "[sandboxes] domains: \"-a.b\"",
            ),
            (
                "[sandboxes]\ndomains = [\"a_b.test\"]\n".into(),
                "[sandboxes] domains: \"a_b.test\"",
            ),
            (
                "[sandboxes]\ndomains = [\"*.*.b.c\"]\n".into(),
                "[sandboxes] domains: \"*.*.b.c\"",
            ),
            (
                "[sandboxes]\ndomains = [1]\n".into(),
                "[sandboxes] domains: Integer(1) isn't a string",
            ),
            (
                "[sandboxes]\ndomains = \"a.b\"\n".into(),
                "[sandboxes] domains must be an array of strings",
            ),
            (
                sixty_five,
                "[sandboxes] domains lists 65 entries; at most 64",
            ),
            (
                sixty_five_cidrs,
                "[sandboxes] cidrs lists 65 entries; at most 64",
            ),
            (
                "[sandboxes]\ncidrs = [\"192.0.2.1/24\"]\n".into(),
                "[sandboxes] cidrs: \"192.0.2.1/24\": its host bits must be zero (the network \
                 is 192.0.2.0/24)",
            ),
            (
                "[sandboxes]\ncidrs = [\"192.0.2.0/33\"]\n".into(),
                "[sandboxes] cidrs: \"192.0.2.0/33\": the prefix must be from 0 to 32",
            ),
            (
                "[sandboxes]\ncidrs = [\"2001:db8::/129\"]\n".into(),
                "[sandboxes] cidrs: \"2001:db8::/129\": the prefix must be from 0 to 128",
            ),
            (
                "[sandboxes]\ncidrs = [\"2001:db8::1/64\"]\n".into(),
                "[sandboxes] cidrs: \"2001:db8::1/64\": its host bits must be zero",
            ),
            (
                "[sandboxes]\ncidrs = [\"192.0.2.0\"]\n".into(),
                "[sandboxes] cidrs: \"192.0.2.0\": it must be ADDRESS/PREFIX",
            ),
            (
                "[sandboxes]\ncidrs = [\"host/8\"]\n".into(),
                "[sandboxes] cidrs: \"host/8\": \"host\" isn't an IP address",
            ),
            (
                "[sandboxes]\nmax_ttl_s = 59\n".into(),
                "[sandboxes] max_ttl_s is Integer(59); it must be an integer from 60 to 604800",
            ),
            (
                "[sandboxes]\nmax_ttl_s = 604801\n".into(),
                "[sandboxes] max_ttl_s is Integer(604801)",
            ),
            (
                "[sandboxes]\nmax_ttl_s = \"1h\"\n".into(),
                "[sandboxes] max_ttl_s is String(\"1h\")",
            ),
            (
                "[sandboxes]\nroles = []\n".into(),
                "[sandboxes] has no key roles: it takes domains, cidrs and max_ttl_s",
            ),
        ] {
            let e = sandboxes(&toml).unwrap_err();
            assert!(e.contains(want), "{toml}: {e}");
        }
        // The dialer's parse (no mode) reads it too.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("salsa.toml");
        std::fs::write(&path, "[sandboxes]\ndomains = [\"*.e2b.app\"]\n").unwrap();
        assert_eq!(
            Config::load_targets(&path).unwrap().sandboxes.domains,
            ["*.e2b.app"]
        );
    }

    /// The four rules in order after the six, for IPv4, IPv6 and
    /// IPv4-mapped addresses; domain matching; one denied address denying them all; and the
    /// edge's check at registration.
    #[test]
    fn sandbox_destinations_follow_the_allow_list() {
        let list = sandboxes(
            "[sandboxes]\ndomains = [\"*.sbx.test\", \"exact.test\"]\n\
             cidrs = [\"11.0.1.0/24\", \"169.254.169.254/32\", \"127.0.0.0/8\", \"2001:db8::/48\", \
             \"10.200.0.0/16\"]\n",
        )
        .unwrap();
        let own: SocketAddr = "127.0.0.1:8443".parse().unwrap();
        let policy = Policy::new(vec![own], true).with_sandboxes(list.clone());
        let prod = Policy::new(vec![own], false).with_sandboxes(list.clone());
        let check = |p: &Policy, host: &str, a: &str| {
            p.check_sandbox_all_with(host, &[a.parse().unwrap()], &[])
                .map(|_| ())
                .map_err(|(_, rule)| rule)
        };
        for (host, a, want) in [
            // Rule 1: a listed CIDR, whatever the name.
            ("other.test", "11.0.1.5:443", Ok(())),
            ("11.0.1.5", "11.0.1.5:443", Ok(())),
            ("x.sbx.test", "10.200.3.4:443", Ok(())),
            ("[2001:db8::5]", "[2001:db8::5]:443", Ok(())),
            ("other.test", "[::ffff:11.0.1.9]:443", Ok(())),
            // Rule 2: a listed domain's public address.
            ("a.sbx.test", "11.0.0.5:443", Ok(())),
            ("a.b.sbx.test", "8.8.8.8:443", Ok(())),
            ("A.SBX.Test.", "11.0.0.5:443", Ok(())),
            ("exact.test", "[2001:db9::1]:443", Ok(())),
            // Rule 3: a listed domain's private address, IPv4, IPv6 and IPv4-mapped.
            ("p.sbx.test", "10.0.0.7:443", Err(Rule::Private)),
            ("p.sbx.test", "172.16.0.1:443", Err(Rule::Private)),
            ("p.sbx.test", "172.31.255.1:443", Err(Rule::Private)),
            ("p.sbx.test", "192.168.1.1:443", Err(Rule::Private)),
            ("p.sbx.test", "100.64.0.1:443", Err(Rule::Private)),
            ("p.sbx.test", "[fd00::1]:443", Err(Rule::Private)),
            ("p.sbx.test", "[fc00::1]:443", Err(Rule::Private)),
            ("p.sbx.test", "[::ffff:10.1.1.1]:443", Err(Rule::Private)),
            ("p.sbx.test", "[::1]:443", Err(Rule::Private)),
            // 172.32/12's neighbour is public.
            ("p.sbx.test", "172.32.0.1:443", Ok(())),
            // Rule 4: unlisted.
            ("other.test", "11.0.0.6:443", Err(Rule::Unlisted)),
            ("sbx.test", "11.0.0.6:443", Err(Rule::Unlisted)),
            ("exact.test.evil", "11.0.0.6:443", Err(Rule::Unlisted)),
            ("xsbx.test", "11.0.0.6:443", Err(Rule::Unlisted)),
            ("11.0.0.6", "11.0.0.6:443", Err(Rule::Unlisted)),
            // The six come first, a listed CIDR notwithstanding.
            ("m.sbx.test", "169.254.169.254:80", Err(Rule::Metadata)),
            ("l.sbx.test", "169.254.1.1:443", Err(Rule::LinkLocal)),
            ("u.sbx.test", "0.0.0.0:443", Err(Rule::Unspecified)),
            ("c.sbx.test", "224.0.0.1:443", Err(Rule::Multicast)),
            ("s.sbx.test", "127.0.0.1:8443", Err(Rule::Salsa)),
            // Loopback with --dev: listed (127/8) is allowed.
            ("other.test", "127.0.0.1:22", Ok(())),
        ] {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            assert_eq!(check(&policy, host, a), want, "{host} at {a}");
        }
        // Without --dev, loopback's rule comes first.
        assert_eq!(
            check(&prod, "other.test", "127.0.0.1:22"),
            Err(Rule::Loopback)
        );
        // The private rule's own loopback, under a listed domain with --dev.
        let dev_domain = Policy::new(vec![own], true)
            .with_sandboxes(sandboxes("[sandboxes]\ndomains = [\"localhost\"]\n").unwrap());
        assert_eq!(
            check(&dev_domain, "localhost", "127.0.0.1:9"),
            Err(Rule::Private)
        );
        // One denied address denies them all, and names the first.
        let mixed: Vec<SocketAddr> = vec![
            "11.0.0.5:443".parse().unwrap(),
            "10.0.0.7:443".parse().unwrap(),
            "11.0.0.6:443".parse().unwrap(),
        ];
        assert_eq!(
            policy.check_sandbox_all_with("mixed.sbx.test", &mixed, &[]),
            Err(("10.0.0.7".parse().unwrap(), Rule::Private))
        );
        // Every allowed address is returned, IPv4-mapped as IPv4.
        let ok: Vec<SocketAddr> = vec![
            "11.0.0.5:443".parse().unwrap(),
            "[::ffff:11.0.0.6]:443".parse().unwrap(),
        ];
        assert_eq!(
            policy
                .check_sandbox_all_with("a.sbx.test", &ok, &[])
                .unwrap(),
            vec![
                "11.0.0.5:443".parse::<SocketAddr>().unwrap(),
                "11.0.0.6:443".parse().unwrap()
            ]
        );
        // Domain matching.
        for (domain, host, want) in [
            ("*.example.com", "a.example.com", true),
            ("*.example.com", "a.b.example.com", true),
            ("*.example.com", "A.Example.COM.", true),
            ("*.example.com", "example.com", false),
            ("*.example.com", ".example.com", false),
            ("*.example.com", "aexample.com", false),
            ("example.com", "example.com", true),
            ("example.com", "EXAMPLE.com.", true),
            ("example.com", "a.example.com", false),
        ] {
            assert_eq!(domain_matches(domain, host), want, "{domain} {host}");
        }

        // The edge's check at registration: a literal against the six and the CIDRs, a name
        // against the domains when no CIDR is listed. Nothing resolves.
        let reg = |p: &Policy, host: &str, port: u16| p.check_registration(host, port, &[]);
        assert_eq!(reg(&policy, "11.0.1.5", 443), Ok(()));
        assert_eq!(
            reg(&policy, "11.0.0.6", 443).unwrap_err(),
            "the destination policy denies 11.0.0.6 (unlisted)"
        );
        assert_eq!(
            reg(&policy, "169.254.169.254", 443).unwrap_err(),
            "the destination policy denies 169.254.169.254 (metadata)"
        );
        assert_eq!(
            reg(&policy, "127.0.0.1", 8443).unwrap_err(),
            "the destination policy denies 127.0.0.1 (salsa)"
        );
        assert_eq!(reg(&policy, "::ffff:11.0.1.5", 443), Ok(()), "IPv4-mapped");
        // A name passes while CIDRs are listed: the dialer decides at the dial.
        assert_eq!(reg(&policy, "other.test", 443), Ok(()));
        let domains_only = Policy::new(vec![own], true)
            .with_sandboxes(sandboxes("[sandboxes]\ndomains = [\"*.e2b.app\"]\n").unwrap());
        assert_eq!(reg(&domains_only, "6080-abc.e2b.app", 443), Ok(()));
        assert_eq!(
            reg(&domains_only, "evil.test", 443).unwrap_err(),
            "the destination policy denies evil.test (unlisted): [sandboxes] lists no domain \
             that matches it"
        );
        // No [sandboxes]: nothing registers.
        let bare = Policy::new(vec![own], true);
        assert_eq!(reg(&bare, "11.0.1.5", 443).unwrap_err(), NO_SANDBOXES);
    }
}
