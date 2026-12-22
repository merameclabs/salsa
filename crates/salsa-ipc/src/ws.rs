//! WebSocket targets' addresses and headers, shared by the inventory, which
//! checks them, and the adapter, which connects to them.
//!
//! - A WebSocket target's `url` is `wss://HOST[:PORT][/PATH][?QUERY]`, at most [`MAX_URL`] bytes:
//!   the scheme exactly `wss`; HOST a DNS name (letters, digits, `-` and `.`, 1–253 bytes, stored
//!   lowercase), an IPv4 literal or a bracketed IPv6 literal; PORT 1–65,535, 443 by default; no
//!   userinfo and no fragment; PATH `/` by default; QUERY kept as given.
//! - A sandbox target may instead be at `tcp://HOST:PORT`: the same HOST,
//!   the port required, nothing after it.
//! - A WebSocket target whose `url` is a Proxmox VE guest's console, the API's
//!   `/api2/json/nodes/NODE/qemu|lxc/VMID/vncwebsocket` with no query, is a Proxmox console
//!   ([`ProxmoxConsole`]): the adapter asks the API for a ticket at each open, and the WebSocket
//!   is that ticket's. A target's `url` elsewhere under `/api2/json/nodes/` is refused
//!   ([`ProxmoxConsole::of_target`]): a WebSocket there takes a ticket, which only a console's
//!   flow fetches.
//! - A target's headers: at most [`MAX_HEADERS`], each name an HTTP token of 1–64 characters,
//!   unique ignoring case, and none that the upgrade itself sends ([`reserved_header`]). A value is
//!   1–1,024 bytes of 0x20–0x7E.

use std::net::{Ipv4Addr, Ipv6Addr};

/// The longest `url`, in bytes.
pub const MAX_URL: usize = 2048;
/// The most headers a target may have.
pub const MAX_HEADERS: usize = 8;
/// The longest header name.
pub const MAX_HEADER_NAME: usize = 64;
/// The longest header value, in bytes.
pub const MAX_HEADER_VALUE: usize = 1024;
/// The longest DNS name HOST may be.
pub const MAX_HOST_NAME: usize = 253;
/// WebSocket's default port: `wss`'s.
pub const DEFAULT_PORT: u16 = 443;

/// A `wss://` URL, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsUrl {
    /// A DNS name in lowercase, or an IP literal without brackets.
    pub host: String,
    pub port: u16,
    /// Whether the URL named the port: it is kept as given.
    pub port_given: bool,
    /// Starts with `/`.
    pub path: String,
    /// After the `?`, as given.
    pub query: Option<String>,
}

impl WsUrl {
    /// HOST as a URL writes it: an IPv6 literal in brackets.
    pub fn host_in_url(&self) -> String {
        bracket(&self.host)
    }

    /// The URL as stored: `wss://HOST[:PORT]PATH[?QUERY]`, with HOST lowercase.
    pub fn url(&self) -> String {
        let mut url = self.without_query();
        if let Some(query) = &self.query {
            url.push('?');
            url.push_str(query);
        }
        url
    }

    /// The URL without its query, as the target list's table shows it.
    pub fn without_query(&self) -> String {
        let port = if self.port_given {
            format!(":{}", self.port)
        } else {
            String::new()
        };
        format!("wss://{}{port}{}", self.host_in_url(), self.path)
    }

    /// The `Host` header's value: HOST, with `:PORT` only when it isn't 443.
    pub fn host_header(&self) -> String {
        if self.port == DEFAULT_PORT {
            self.host_in_url()
        } else {
            format!("{}:{}", self.host_in_url(), self.port)
        }
    }

    /// The request line's target: PATH and `?QUERY`.
    pub fn request_target(&self) -> String {
        match &self.query {
            Some(query) => format!("{}?{query}", self.path),
            None => self.path.clone(),
        }
    }
}

/// A Proxmox VE guest's console (`display-and-media.md` §6): a WebSocket target at the API's
/// `vncwebsocket` of a VM or a container. Its WebSocket takes a ticket made for one connection,
/// which the adapter asks the API for at each open ([`ProxmoxConsole::ticket_path`]), with the
/// target's headers: its `Authorization`, an API token. A vnc target's is `vncproxy`'s (RFB
/// inside the WebSocket, the ticket its VNC password); an ssh target's is `termproxy`'s (a
/// terminal's bytes inside it), which has no SSH in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxmoxConsole {
    /// The cluster node the guest is on.
    pub node: String,
    pub guest: ProxmoxGuest,
    /// The guest's id, from 100.
    pub vmid: u32,
}

/// A Proxmox console's URL, as an admin is told it.
pub const PROXMOX_CONSOLE_URL: &str =
    "wss://HOST:8006/api2/json/nodes/NODE/qemu|lxc/VMID/vncwebsocket, with no query";

/// What a Proxmox console's guest is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxmoxGuest {
    /// A virtual machine.
    Qemu,
    /// A container.
    Lxc,
}

impl ProxmoxGuest {
    /// The guest's kind as the API's paths name it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Qemu => "qemu",
            Self::Lxc => "lxc",
        }
    }
}

impl ProxmoxConsole {
    /// The console `url` names, when it is exactly a guest's `vncwebsocket` with no query: NODE a
    /// host name's label, VMID 100 to 999,999,999.
    pub fn of(url: &WsUrl) -> Option<Self> {
        if url.query.is_some() {
            return None;
        }
        let mut parts = url.path.strip_prefix("/api2/json/nodes/")?.split('/');
        let (node, guest, vmid, last) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || last != "vncwebsocket" {
            return None;
        }
        let label = (1..=63).contains(&node.len())
            && node.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !node.starts_with('-')
            && !node.ends_with('-');
        let guest = match guest {
            "qemu" => ProxmoxGuest::Qemu,
            "lxc" => ProxmoxGuest::Lxc,
            _ => return None,
        };
        let digits = (3..=9).contains(&vmid.len()) && vmid.bytes().all(|b| b.is_ascii_digit());
        let vmid = vmid
            .parse()
            .ok()
            .filter(|_| digits && !vmid.starts_with('0'))?;
        label.then(|| Self {
            node: node.to_owned(),
            guest,
            vmid,
        })
    }

    /// The console a target's `url` names ([`ProxmoxConsole::of`]), or `None` when it is outside
    /// the API's nodes; anything else under `/api2/json/nodes/` (a trailing `/`, a VMID that
    /// isn't one, a query) is refused, which a plain WebSocket target there would only be at
    /// its first open.
    pub fn of_target(url: &WsUrl) -> Result<Option<Self>, String> {
        match Self::of(url) {
            Some(console) => Ok(Some(console)),
            None if url.path.starts_with("/api2/json/nodes/") => Err(format!(
                "{} is in the Proxmox API but isn't a guest's console, which is \
                 {PROXMOX_CONSOLE_URL} (NODE a host name's label, VMID 100 to 999999999)",
                url.url()
            )),
            None => Ok(None),
        }
    }

    /// The guest's path in the API.
    fn guest_path(&self) -> String {
        format!(
            "/api2/json/nodes/{}/{}/{}",
            self.node,
            self.guest.as_str(),
            self.vmid
        )
    }

    /// What a `POST` asks a ticket of: `termproxy` for a terminal, else `vncproxy`.
    pub fn ticket_path(&self, terminal: bool) -> String {
        let proxy = if terminal { "termproxy" } else { "vncproxy" };
        format!("{}/{proxy}", self.guest_path())
    }

    /// What a `GET` reads the guest's state from: its `status` is `running`, or the console has
    /// nothing to show.
    pub fn status_path(&self) -> String {
        format!("{}/status/current", self.guest_path())
    }

    /// The WebSocket's query for a ticket: the `port` its proxy listens on, and the ticket.
    pub fn socket_query(&self, port: u16, ticket: &str) -> String {
        format!("port={port}&vncticket={}", percent_encode(ticket))
    }

    /// The guest in words: "VM 100", "container 101".
    pub fn guest_name(&self) -> String {
        match self.guest {
            ProxmoxGuest::Qemu => format!("VM {}", self.vmid),
            ProxmoxGuest::Lxc => format!("container {}", self.vmid),
        }
    }
}

/// `text` for a URL's query: every byte but RFC 3986's unreserved as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// HOST as `HOST:PORT` and URLs write it: an IPv6 literal in brackets.
pub fn bracket(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

/// Whether `host` (as stored) is a DNS name rather than an IP literal.
pub fn is_name(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_err()
}

/// The refusal of a bad `wss://` URL.
fn bad_wss(why: &str) -> String {
    format!("the url must be wss://HOST[:PORT]/PATH: {why}")
}

/// The refusal of a bad `tcp://` URL.
fn bad_tcp(why: &str) -> String {
    format!("the url must be wss://HOST[:PORT]/PATH or tcp://HOST:PORT: {why}")
}

/// Parses a WebSocket target's `url`.
pub fn parse_wss(url: &str) -> Result<WsUrl, String> {
    if url.len() > MAX_URL {
        return Err(bad_wss(&format!(
            "it is {} bytes, more than {MAX_URL}",
            url.len()
        )));
    }
    let Some(rest) = url.strip_prefix("wss://") else {
        return Err(bad_wss(
            "its scheme must be wss (ws://, http:// and the like are refused)",
        ));
    };
    if url.contains('#') {
        return Err(bad_wss("a fragment (#) isn't allowed"));
    }
    if let Some(c) = url.chars().find(|c| !matches!(c, '!'..='~')) {
        return Err(bad_wss(&format!("it has the character {c:?}")));
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let (host, port) = parse_authority(authority, false).map_err(|e| bad_wss(&e))?;
    let (path, query) = match tail.split_once('?') {
        Some((path, query)) => (path, Some(query.to_owned())),
        None => (tail, None),
    };
    let path = if path.is_empty() { "/" } else { path };
    Ok(WsUrl {
        host,
        port: port.unwrap_or(DEFAULT_PORT),
        port_given: port.is_some(),
        path: path.to_owned(),
        query,
    })
}

/// Parses a sandbox target's `tcp://HOST:PORT`: its host (lowercase, an IP
/// literal without brackets) and port.
pub fn parse_tcp(url: &str) -> Result<(String, u16), String> {
    let Some(rest) = url.strip_prefix("tcp://") else {
        return Err(bad_tcp("its scheme must be wss or tcp"));
    };
    if let Some(c) = rest.chars().find(|c| !matches!(c, '!'..='~')) {
        return Err(bad_tcp(&format!("it has the character {c:?}")));
    }
    if rest.contains(['/', '?', '#']) {
        return Err(bad_tcp("nothing may follow tcp://HOST:PORT"));
    }
    let (host, port) = parse_authority(rest, true).map_err(|e| bad_tcp(&e))?;
    Ok((host, port.expect("a required port")))
}

/// HOST[:PORT]: the host as stored and the port, if given (required with `port_required`).
fn parse_authority(authority: &str, port_required: bool) -> Result<(String, Option<u16>), String> {
    if authority.contains('@') {
        return Err("a user or password (user@) isn't allowed".into());
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let Some((literal, after)) = v6.split_once(']') else {
            return Err("an IPv6 literal must end with ]".into());
        };
        let ip: Ipv6Addr = literal
            .parse()
            .map_err(|_| format!("[{literal}] isn't an IPv6 address"))?;
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':').ok_or("only :PORT may follow ]")?),
        };
        (ip.to_string(), port)
    } else {
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        (check_host(host)?, port)
    };
    let port = match port {
        None if port_required => return Err("the port is required".into()),
        None => None,
        Some(p) => Some(
            Some(p)
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|p| p.parse::<u16>().ok())
                .filter(|&p| p != 0)
                .ok_or_else(|| format!("the port {p:?} must be from 1 to 65535"))?,
        ),
    };
    Ok((host, port))
}

/// A HOST that isn't bracketed: an IPv4 literal, or a DNS name, lowercased.
fn check_host(host: &str) -> Result<String, String> {
    if host.is_empty() {
        return Err("the host is empty".into());
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip.to_string());
    }
    if host.len() > MAX_HOST_NAME {
        return Err(format!("the host is more than {MAX_HOST_NAME} bytes"));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err(format!(
            "the host {host:?} must be a DNS name (letters, digits, - and .), an IPv4 address \
             or a bracketed IPv6 address"
        ));
    }
    let trimmed = host.strip_suffix('.').unwrap_or(host);
    if trimmed.split('.').any(str::is_empty) {
        return Err(format!("the host {host:?} has an empty label"));
    }
    // A name that ends in a number reads as an IPv4 address to some resolvers (1.2.3, 0x7f.1).
    let last = trimmed.rsplit('.').next().unwrap_or_default();
    if last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x") {
        return Err(format!(
            "the host {host:?} isn't an IPv4 address, and a name's last label can't be a number"
        ));
    }
    Ok(host.to_ascii_lowercase())
}

/// Whether `name` is one the upgrade sends itself, so a target may not set it: `Host`,
/// `Connection`, `Upgrade`, `Origin`, `Content-Length`, `Transfer-Encoding` and `Sec-WebSocket-*`.
pub fn reserved_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "host" | "connection" | "upgrade" | "origin" | "content-length" | "transfer-encoding"
    ) || lower.starts_with("sec-websocket-")
}

/// Whether `name` is an HTTP token of 1–64 characters: `^[A-Za-z0-9!#$%&'*+.^_`|~-]{1,64}$`.
pub fn valid_header_name(name: &str) -> bool {
    (1..=MAX_HEADER_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b))
}

/// Checks one header name, as `label` names it.
pub fn check_header_name(label: &str, name: &str) -> Result<(), String> {
    if !valid_header_name(name) {
        // Never quote it: a curl-style `NAME: VALUE` or `NAME=VALUE` carries the header's value,
        // often a token, which would then reach the caller's output and the server's log.
        let hint = if name.contains([':', '=']) {
            "; the name is what comes before ':' or '=', and a value never goes here"
        } else {
            ""
        };
        return Err(format!(
            "{label}: a header name ({} bytes) must be an HTTP token of 1 to {MAX_HEADER_NAME} \
             characters, ^[A-Za-z0-9!#$%&'*+.^_`|~-]{{1,64}}${hint}",
            name.len()
        ));
    }
    if reserved_header(name) {
        return Err(format!(
            "{label}: the header {name} is the WebSocket upgrade's own (host, connection, \
             upgrade, origin, content-length, transfer-encoding and sec-websocket-* are)"
        ));
    }
    Ok(())
}

/// Checks a list of header names: at most [`MAX_HEADERS`], each valid, unique ignoring case.
pub fn check_header_names<'a>(
    label: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let mut seen: Vec<String> = Vec::new();
    for name in names {
        check_header_name(label, name)?;
        let lower = name.to_ascii_lowercase();
        if seen.contains(&lower) {
            return Err(format!("{label}: the header {name} is given twice"));
        }
        seen.push(lower);
    }
    if seen.len() > MAX_HEADERS {
        return Err(format!(
            "{label}: {} headers; a target may have at most {MAX_HEADERS}",
            seen.len()
        ));
    }
    Ok(())
}

/// Whether `value` may be a header's value: 1–1,024 bytes of 0x20–0x7E.
pub fn valid_header_value(value: &[u8]) -> bool {
    (1..=MAX_HEADER_VALUE).contains(&value.len()) && value.iter().all(|b| (0x20..=0x7e).contains(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wss_urls_parse_and_print() {
        let u = parse_wss("wss://Sbx.Example.COM/websockify").unwrap();
        assert_eq!(
            (u.host.as_str(), u.port, u.port_given, u.path.as_str()),
            ("sbx.example.com", 443, false, "/websockify")
        );
        assert_eq!(u.url(), "wss://sbx.example.com/websockify");
        assert_eq!(u.host_header(), "sbx.example.com");
        let u = parse_wss("wss://localhost:1/x?y=1").unwrap();
        assert_eq!(u.url(), "wss://localhost:1/x?y=1");
        assert_eq!(u.without_query(), "wss://localhost:1/x");
        assert_eq!(u.host_header(), "localhost:1");
        assert_eq!(u.request_target(), "/x?y=1");
        let u = parse_wss("wss://[::1]:8443").unwrap();
        assert_eq!((u.host.as_str(), u.path.as_str()), ("::1", "/"));
        assert_eq!(u.url(), "wss://[::1]:8443/");
        assert!(!is_name(&u.host));
        let u = parse_wss("wss://10.0.0.1?a").unwrap();
        assert_eq!((u.path.as_str(), u.query.as_deref()), ("/", Some("a")));
        for bad in [
            "ws://localhost/",
            "WSS://localhost/",
            "https://localhost/",
            "wss://user@localhost/",
            "wss://localhost/#frag",
            "wss://localhost:0/",
            "wss://localhost:65536/",
            "wss://localhost:+1/",
            "wss:///x",
            "wss://bad_host/",
            "wss://a..b/",
            "wss://1.2.3/",
            "wss://[::1/",
            "wss://[nope]/",
            "wss://localhost/a b",
        ] {
            let e = parse_wss(bad).unwrap_err();
            assert!(
                e.starts_with("the url must be wss://HOST[:PORT]/PATH: "),
                "{bad}: {e}"
            );
        }
        let long = format!("wss://h/{}", "a".repeat(MAX_URL));
        assert!(parse_wss(&long).is_err());
    }

    #[test]
    fn a_proxmox_console_is_a_guests_vncwebsocket_with_no_query() {
        let of = |url: &str| ProxmoxConsole::of(&parse_wss(url).unwrap());
        let vm = of("wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncwebsocket").unwrap();
        assert_eq!(
            (vm.node.as_str(), vm.guest, vm.vmid),
            ("pve1", ProxmoxGuest::Qemu, 100)
        );
        assert_eq!(
            vm.ticket_path(false),
            "/api2/json/nodes/pve1/qemu/100/vncproxy"
        );
        assert_eq!(
            vm.ticket_path(true),
            "/api2/json/nodes/pve1/qemu/100/termproxy"
        );
        assert_eq!(vm.guest_name(), "VM 100");
        assert_eq!(
            vm.status_path(),
            "/api2/json/nodes/pve1/qemu/100/status/current"
        );
        // The ticket goes in whole: `:`, `+`, `/` and `=` are escaped.
        assert_eq!(
            vm.socket_query(5900, "PVEVNC:65A0::a+b/c=="),
            "port=5900&vncticket=PVEVNC%3A65A0%3A%3Aa%2Bb%2Fc%3D%3D"
        );
        let ct = of("wss://10.0.0.1:8006/api2/json/nodes/n-2/lxc/999999999/vncwebsocket").unwrap();
        assert_eq!((ct.guest, ct.vmid), (ProxmoxGuest::Lxc, 999_999_999));
        assert_eq!(ct.guest_name(), "container 999999999");
        for other in [
            "wss://pve.test:8006/",
            "wss://pve.test:8006/websockify",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncwebsocket?port=5900",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncwebsocket/",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncproxy",
            "wss://pve.test:8006/api2/json/nodes/pve1/storage/100/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/99/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/0100/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/1000000000/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/pve1/qemu/1e3/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/-pve/qemu/100/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/a.b/qemu/100/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes//qemu/100/vncwebsocket",
            "wss://pve.test:8006/api2/json/nodes/pve1/vncwebsocket",
        ] {
            assert_eq!(of(other), None, "{other}");
            // A target's url there is refused, with the shape a console's has.
            let refused = ProxmoxConsole::of_target(&parse_wss(other).unwrap());
            match (other.contains("/api2/json/nodes/"), refused) {
                (true, Err(e)) => assert!(
                    e.contains("isn't a guest's console") && e.contains(PROXMOX_CONSOLE_URL),
                    "{other}: {e}"
                ),
                (false, Ok(None)) => {}
                (_, refused) => panic!("{other}: {refused:?}"),
            }
        }
        let vm = "wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncwebsocket";
        assert_eq!(
            ProxmoxConsole::of_target(&parse_wss(vm).unwrap()),
            Ok(of(vm))
        );
    }

    #[test]
    fn tcp_urls_need_a_port_and_nothing_after() {
        assert_eq!(
            parse_tcp("tcp://Host.Test:22").unwrap(),
            ("host.test".into(), 22)
        );
        assert_eq!(parse_tcp("tcp://[::1]:5900").unwrap(), ("::1".into(), 5900));
        for bad in [
            "tcp://h",
            "tcp://h:22/",
            "tcp://h:22?x",
            "tcp://u@h:22",
            "udp://h:1",
        ] {
            assert!(parse_tcp(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn header_names_and_values() {
        assert!(check_header_names("h", ["e2b-traffic-access-token", "X-A"]).is_ok());
        for bad in [
            "Host",
            "origin",
            "Sec-WebSocket-Key",
            "a b",
            "",
            "Content-Length",
        ] {
            assert!(check_header_names("h", [bad]).is_err(), "{bad}");
        }
        assert!(check_header_names("h", ["x-a", "X-A"]).is_err());
        // An invalid name is never quoted: it may be `NAME: VALUE` with a token in it.
        for bad in [
            "x-token: s3cr3t-v4lue",
            "x-token:s3cr3t-v4lue",
            "x-token=s3cr3t-v4lue",
        ] {
            let err = check_header_names("h", [bad]).unwrap_err();
            assert!(err.contains("must be an HTTP token"), "{err}");
            assert!(err.contains("a value never goes here"), "{err}");
            assert!(!err.contains("s3cr3t"), "{err}");
        }
        let err = check_header_names("h", ["has s3cr3t space"]).unwrap_err();
        assert!(
            !err.contains("s3cr3t") && !err.contains("value never"),
            "{err}"
        );
        let nine: Vec<String> = (0..9).map(|i| format!("x-{i}")).collect();
        assert!(check_header_names("h", nine.iter().map(String::as_str)).is_err());
        assert!(valid_header_value(b"a ~"));
        assert!(!valid_header_value(b""));
        assert!(!valid_header_value(b"a\nb"));
        assert!(!valid_header_value(&[b'a'; 1025]));
    }
}
