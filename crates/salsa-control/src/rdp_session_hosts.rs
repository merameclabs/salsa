//! An rdp target's session hosts: the target is an RDS farm's broker, and a
//! broker's redirect is followed only to one of these (`design/display-and-media.md` §2.6).
//!
//! - **By FQDN:** Kerberos builds the service principal from the host's name, and an address
//!   would force NTLM, so a host is a DNS name, never an IP address, and the adapter follows a
//!   redirect only by the name the broker gave (its `TargetFQDN`).
//! - **Each with its own pin:** every session host presents a certificate of its own, and the
//!   pin is the trust, as the target's is: nothing is sent to a host until its certificate
//!   matches.
//! - **The dialer checks it too:** the adapter asks for a session host by name, and the dialer
//!   dials it only when the target's row lists it, under the destination policy.
//!
//! The CLI and the config give each as `HOST[:PORT]=SHA256`, the port the target's without one;
//! the API as an object. Kept in the store's `target_rdp_session_hosts`, a JSON array, whose row a
//! target has only when it has any.

use serde::{Deserialize, Serialize};

use crate::rdp_login::valid_dns_name;
use crate::validate;

/// The most session hosts of one target.
pub const MAX_SESSION_HOSTS: usize = 64;

/// One session host: its DNS name in lowercase, its port, and its certificate's pin as 64
/// lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHost {
    pub host: String,
    pub port: u16,
    pub cert_sha256: String,
}

impl SessionHost {
    /// `HOST[:PORT]=SHA256`, the port `default_port` without one, checked; `label` names the
    /// field in a refusal.
    pub fn parse(label: &str, spec: &str, default_port: u16) -> Result<Self, String> {
        let Some((address, pin)) = spec.split_once('=') else {
            return Err(format!(
                "{label} is HOST[:PORT]=SHA256, the session host's DNS name and its certificate's \
                 SHA-256, not \"{}\"",
                spec.escape_default()
            ));
        };
        let (host, port) = match address.rsplit_once(':') {
            Some((host, port)) => {
                let port: i64 = port.parse().map_err(|_| {
                    format!(
                        "{label}: the port of \"{}\" isn't a number",
                        address.escape_default()
                    )
                })?;
                (host, port)
            }
            None => (address, i64::from(default_port)),
        };
        Self::check(label, host, port, pin)
    }

    /// A session host from its three values, checked: a DNS name (never an address: a redirect
    /// is followed by name), a port, and a pin.
    pub fn check(label: &str, host: &str, port: i64, pin: &str) -> Result<Self, String> {
        let host = host.strip_suffix('.').unwrap_or(host);
        if !host_name(host) {
            return Err(format!(
                "{label}: a session host is named by its DNS name, as the broker's redirect names \
                 it, not \"{}\"",
                host.escape_default()
            ));
        }
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port: validate::check_port(label, port)?,
            cert_sha256: validate::check_cert_sha256(label, pin)?,
        })
    }

    /// `HOST:PORT=SHA256`, as `salsa target list` and the config show it.
    pub fn spec(&self) -> String {
        format!("{}:{}={}", self.host, self.port, self.cert_sha256)
    }

    /// Whether the broker's name `fqdn` is this host's: DNS names are matched without case, and
    /// a final `.` is no difference.
    pub fn is(&self, fqdn: &str) -> bool {
        let fqdn = fqdn.strip_suffix('.').unwrap_or(fqdn);
        self.host.eq_ignore_ascii_case(fqdn)
    }
}

/// A target's session hosts, checked as a set: at most [`MAX_SESSION_HOSTS`], each name once,
/// sorted by name.
pub fn check_all(label: &str, mut hosts: Vec<SessionHost>) -> Result<Vec<SessionHost>, String> {
    if hosts.len() > MAX_SESSION_HOSTS {
        return Err(format!(
            "{label}: at most {MAX_SESSION_HOSTS} session hosts, not {}",
            hosts.len()
        ));
    }
    hosts.sort_by(|a, b| a.host.cmp(&b.host));
    if let Some(twice) = hosts.windows(2).find(|w| w[0].host == w[1].host) {
        return Err(format!(
            "{label}: the session host {} is given twice",
            twice[0].host
        ));
    }
    Ok(hosts)
}

/// The store's text of `hosts`.
pub fn to_json(hosts: &[SessionHost]) -> String {
    serde_json::to_string(hosts).unwrap_or_else(|_| "[]".to_owned())
}

/// A host's DNS name ([`valid_dns_name`]) whose labels are each a host name's: 1 to 63 bytes, not
/// starting or ending with `-` (RFC 1123), so that the broker can name it.
fn host_name(name: &str) -> bool {
    valid_dns_name(name)
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len()) && !label.starts_with('-') && !label.ends_with('-')
        })
}

/// The store's text read back: `None` when it isn't a valid list.
pub fn from_json(text: &str) -> Option<Vec<SessionHost>> {
    let hosts: Vec<SessionHost> = serde_json::from_str(text).ok()?;
    let valid = hosts.iter().all(|h| {
        host_name(&h.host) && h.port != 0 && validate::cert_sha256_bytes(&h.cert_sha256).is_some()
    });
    valid.then_some(hosts)
}

/// The host that a broker's redirect to `fqdn` reaches: the listed one with that name.
pub fn find<'a>(hosts: &'a [SessionHost], fqdn: &str) -> Option<&'a SessionHost> {
    hosts.iter().find(|h| h.is(fqdn))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: &str = "ab00000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn session_hosts_are_dns_names_with_a_port_and_a_pin() {
        let h = SessionHost::parse(
            "--session-host",
            &format!("RDSH1.Corp.Example.={PIN}"),
            3389,
        )
        .unwrap();
        assert_eq!(
            h,
            SessionHost {
                host: "rdsh1.corp.example".into(),
                port: 3389,
                cert_sha256: PIN.into(),
            }
        );
        assert_eq!(h.spec(), format!("rdsh1.corp.example:3389={PIN}"));
        let colons = PIN
            .as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap().to_ascii_uppercase())
            .collect::<Vec<_>>()
            .join(":");
        let h =
            SessionHost::parse("--session-host", &format!("localhost:3390={colons}"), 1).unwrap();
        assert_eq!((h.host.as_str(), h.port), ("localhost", 3390));
        assert_eq!(h.cert_sha256, PIN);
        assert!(h.is("LOCALHOST.") && !h.is("localhost2"));

        let refused = |spec: &str| SessionHost::parse("--session-host", spec, 3389).unwrap_err();
        assert!(refused("rdsh1.corp.example").contains("HOST[:PORT]=SHA256"));
        assert!(refused(&format!("10.0.0.5={PIN}")).contains("by its DNS name"));
        assert!(refused(&format!("[::1]:3389={PIN}")).contains("by its DNS name"));
        assert!(refused(&format!("rdsh_1.corp={PIN}")).contains("by its DNS name"));
        for name in [
            "-bad-.example",
            "bad-.example",
            "a..example",
            ".example",
            "x.-y",
        ] {
            assert!(
                refused(&format!("{name}={PIN}")).contains("by its DNS name"),
                "{name}"
            );
        }
        let long = "a".repeat(64);
        assert!(refused(&format!("{long}.example={PIN}")).contains("by its DNS name"));
        assert!(SessionHost::parse("-", &format!("{}.example={PIN}", &long[1..]), 1).is_ok());
        assert!(refused(&format!("rdsh1:x={PIN}")).contains("isn't a number"));
        assert!(refused(&format!("rdsh1:0={PIN}")).contains("--session-host"));
        assert!(refused("rdsh1=abc").contains("SHA-256"));
    }

    #[test]
    fn a_target_s_session_hosts_are_a_set_kept_as_json() {
        let h = |name: &str| SessionHost::check("l", name, 3389, PIN).unwrap();
        let hosts = check_all("l", vec![h("b.corp"), h("a.corp")]).unwrap();
        assert_eq!(hosts, vec![h("a.corp"), h("b.corp")]);
        assert_eq!(from_json(&to_json(&hosts)).unwrap(), hosts);
        assert_eq!(find(&hosts, "B.CORP"), Some(&hosts[1]));
        assert_eq!(find(&hosts, "c.corp"), None);
        assert!(
            check_all("l", vec![h("a.corp"), h("A.corp")])
                .unwrap_err()
                .contains("a.corp is given twice")
        );
        let many = (0..=MAX_SESSION_HOSTS)
            .map(|i| h(&format!("h{i}.corp")))
            .collect();
        assert!(check_all("l", many).unwrap_err().contains("at most 64"));
        assert_eq!(
            from_json(r#"[{"host":"10.0.0.1","port":1,"cert_sha256":"x"}]"#),
            None
        );
        assert_eq!(from_json("nonsense"), None);
    }
}
