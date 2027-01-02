//! An rdp target's login: how it authenticates (Kerberos by default, NTLM
//! by opt-in, or TLS alone for a host without NLA, by opt-in too), with whose credentials (the vault's, or the person who opens it), and what the
//! host receives (Restricted Admin or the delegated password).
//!
//! The CLI's flags, `--dev`'s config keys and the API's members share these checks: [`Style`]
//! names each field as each of them does.

use std::net::IpAddr;

pub use salsa_ipc::rdp_user::kerberos_user;
use serde_json::{Value, json};

use crate::validate;

/// How the target authenticates: `rdp_auth`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    /// The default: CredSSP negotiates Kerberos and nothing else.
    Kerberos,
    /// The opt-in, never a fallback.
    Ntlm,
    /// A host without NLA (xrdp): TLS alone, the account in the Client Info PDU once the
    /// certificate matched the pin. An opt-in too, never a fallback.
    Tls,
}

/// Whose credentials: `rdp_credentials`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credentials {
    /// The vault secret `password_ref` names, for the target's `user`.
    Vault,
    /// The person who opens the target types their own account.
    Prompt,
}

/// What the host receives: `rdp_logon`. The session's own type, so the edge passes it on as is.
pub use salsa_ipc::RdpLogon as Logon;

impl Auth {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kerberos => "kerberos",
            Self::Ntlm => "ntlm",
            Self::Tls => "tls",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "kerberos" => Some(Self::Kerberos),
            "ntlm" => Some(Self::Ntlm),
            "tls" => Some(Self::Tls),
            _ => None,
        }
    }
}

impl Credentials {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vault => "vault",
            Self::Prompt => "prompt",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "vault" => Some(Self::Vault),
            "prompt" => Some(Self::Prompt),
            _ => None,
        }
    }
}

/// The logon a target gets when none is given: Restricted Admin for a vaulted Kerberos account,
/// whose password stays on the gateway; delegation otherwise (a person's own password, as mstsc
/// does, or the legacy NTLM opt-in).
pub fn default_logon(auth: Auth, credentials: Credentials) -> Logon {
    match (auth, credentials) {
        (Auth::Kerberos, Credentials::Vault) => Logon::RestrictedAdmin,
        _ => Logon::Delegate,
    }
}

/// An rdp target's login as the inventory holds it. The empty string stands for none. An ssh
/// or vnc target holds [`RdpLogin::default`], unused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdpLogin {
    pub auth: Auth,
    /// Uppercased; `''` for ntlm.
    pub realm: String,
    /// `tcp://HOST[:PORT]` or `https://HOST[:PORT]/PATH`, as the `url` crate serializes it.
    pub kdc: String,
    /// The KDC proxy's certificate pin, 64 lowercase hex digits; `''` for a tcp kdc.
    pub kdc_cert_sha256: String,
    /// The DNS name of the service principal `TERMSRV/<spn_host>`; `''` for the host.
    pub spn_host: String,
    pub credentials: Credentials,
    pub logon: Logon,
}

impl Default for RdpLogin {
    /// NTLM, vaulted and delegated: what a row that isn't an rdp target's holds.
    fn default() -> Self {
        Self {
            auth: Auth::Ntlm,
            realm: String::new(),
            kdc: String::new(),
            kdc_cert_sha256: String::new(),
            spn_host: String::new(),
            credentials: Credentials::Vault,
            logon: Logon::Delegate,
        }
    }
}

impl RdpLogin {
    /// The seven keys `salsa target list --json` and the audit's `target.added.rdp` show: each
    /// empty one `null`.
    pub fn json(&self) -> Value {
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        json!({
            "auth": self.auth.as_str(),
            "realm": opt(&self.realm),
            "kdc": opt(&self.kdc),
            "kdc_cert_sha256": opt(&self.kdc_cert_sha256),
            "spn_host": opt(&self.spn_host),
            "credentials": self.credentials.as_str(),
            "logon": self.logon.as_str(),
        })
    }

    /// The list's seven keys for an ssh or vnc row: all `null`.
    pub fn json_none() -> Value {
        json!({
            "auth": null, "realm": null, "kdc": null, "kdc_cert_sha256": null,
            "spn_host": null, "credentials": null, "logon": null,
        })
    }

    /// The service principal's host: `spn_host`, else the target's host.
    pub fn spn_host_or<'a>(&'a self, host: &'a str) -> &'a str {
        if self.spn_host.is_empty() {
            host
        } else {
            &self.spn_host
        }
    }
}

/// The login fields as given, before the checks: the CLI's flags, the config's keys or the
/// API's members.
#[derive(Debug, Clone, Default)]
pub struct RdpLoginInput {
    pub auth: Option<String>,
    pub realm: Option<String>,
    pub kdc: Option<String>,
    pub kdc_cert_sha256: Option<String>,
    pub spn_host: Option<String>,
    pub credentials: Option<String>,
    pub logon: Option<String>,
}

/// A field a message names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Auth,
    Realm,
    Kdc,
    KdcCertSha256,
    SpnHost,
    Credentials,
    Logon,
    Host,
    User,
    PasswordRef,
}

/// How messages name fields: the CLI's flags, the config's keys, or the API's JSON Pointers into
/// a `TargetSettings` document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Cli,
    Config,
    Api,
}

impl Style {
    pub fn name(self, field: Field) -> &'static str {
        let (flag, key, pointer) = match field {
            Field::Auth => ("--auth", "auth", "/login/auth/type"),
            Field::Realm => ("--realm", "realm", "/login/auth/realm"),
            Field::Kdc => ("--kdc", "kdc", "/login/auth/kdc"),
            Field::KdcCertSha256 => (
                "--kdc-cert-sha256",
                "kdc_cert_sha256",
                "/login/auth/kdc_cert_sha256",
            ),
            Field::SpnHost => ("--spn-host", "spn_host", "/login/auth/spn_host"),
            Field::Credentials => ("--credentials", "credentials", "/login/credentials/type"),
            Field::Logon => ("--logon", "logon", "/login/logon"),
            Field::Host => ("--host", "host", "/address/host"),
            Field::User => ("--user", "user", "/login/credentials/user"),
            Field::PasswordRef => (
                "--password-ref",
                "password_ref",
                "/login/credentials/password_ref",
            ),
        };
        match self {
            Self::Cli => flag,
            Self::Config => key,
            Self::Api => pointer,
        }
    }

    /// How the NTLM opt-in is written.
    fn ntlm_opt_in(self) -> &'static str {
        match self {
            Self::Cli => "--auth ntlm",
            Self::Config => "auth = \"ntlm\"",
            Self::Api => "{\"type\": \"ntlm\"} at /login/auth",
        }
    }
}

/// A refusal, and whether it is a usage error: a required field missing (the CLI exits 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub message: String,
    pub usage: bool,
    /// The label of the field it refuses, where the message doesn't begin with it (the
    /// API names that field's pointer). `None` names the label the message begins with.
    pub field: Option<&'static str>,
}

impl Refusal {
    pub fn usage(message: String) -> Self {
        Self {
            message,
            usage: true,
            field: None,
        }
    }

    /// A refusal of the field `label` names.
    pub fn at(self, label: &'static str) -> Self {
        Self {
            field: Some(label),
            ..self
        }
    }
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self {
            message,
            usage: false,
            field: None,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

/// The three choices, as values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modes {
    pub auth: Auth,
    pub credentials: Credentials,
    /// As given; resolved by [`default_logon`] when absent.
    pub logon: Option<Logon>,
}

/// The longest `kdc` taken.
pub const MAX_KDC: usize = 512;
/// A realm's length range.
pub const MAX_REALM: usize = 255;
/// The longest DNS name.
pub const MAX_DNS_NAME: usize = 253;

/// The quoted value in a message: control characters escaped, at most 80 characters.
fn shown(s: &str) -> String {
    let escaped: String = s.chars().flat_map(char::escape_default).collect();
    match escaped.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &escaped[..i]),
        None => escaped,
    }
}

/// Only `A–Z a–z 0–9 . -`, as a DNS name and a realm take.
fn dns_chars(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// `--realm`'s rule: 1–255 of `A–Z a–z 0–9 . -`, not starting or ending with `.`.
pub fn valid_realm(realm: &str) -> bool {
    (1..=MAX_REALM).contains(&realm.len())
        && dns_chars(realm)
        && !realm.starts_with('.')
        && !realm.ends_with('.')
}

/// A DNS name: 1–253 bytes of `a–z A–Z 0–9 . -`, and not an IP address.
pub fn valid_dns_name(name: &str) -> bool {
    (1..=MAX_DNS_NAME).contains(&name.len()) && dns_chars(name) && !is_address(name)
}

/// Whether `host` is an IP address (an IPv6 one with or without brackets).
pub fn is_address(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<IpAddr>().is_ok()
}

/// A KDC's URL, checked: its scheme says how to reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KdcUrl {
    /// As the `url` crate serializes it.
    pub url: String,
    pub https: bool,
    pub host: String,
    /// The port, its scheme's default (88, 443) where none is given.
    pub port: u16,
    /// An https kdc's path, `/` and at least one character; empty for tcp.
    pub path: String,
}

/// Parses `kdc`, or `None`.
pub fn parse_kdc(kdc: &str) -> Option<KdcUrl> {
    if kdc.len() > MAX_KDC {
        return None;
    }
    let url = url::Url::parse(kdc).ok()?;
    let https = match url.scheme() {
        "tcp" => false,
        "https" => true,
        _ => return None,
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = match url.host()? {
        url::Host::Domain(d) => d.to_owned(),
        url::Host::Ipv4(a) => a.to_string(),
        url::Host::Ipv6(_) => return None,
    };
    if !(1..=MAX_DNS_NAME).contains(&host.len()) || !dns_chars(&host) {
        return None;
    }
    let port = match url.port() {
        Some(0) => return None,
        Some(p) => p,
        None if https => 443,
        None => 88,
    };
    let path = url.path().to_owned();
    if https {
        if path.len() < 2 || !path.starts_with('/') {
            return None;
        }
    } else if !path.is_empty() {
        return None;
    }
    Some(KdcUrl {
        url: url.to_string(),
        https,
        host,
        port,
        path,
    })
}

/// A prompt target's refusal of a vaulted credential given: its user, then its
/// password ref, named as `style` names them.
pub fn refuse_vault_fields(style: Style, user: bool, password_ref: bool) -> Result<(), String> {
    for (given, field) in [(user, Field::User), (password_ref, Field::PasswordRef)] {
        if given {
            return Err(crate::inventory::flag::vault_only(style.name(field)));
        }
    }
    Ok(())
}

impl RdpLoginInput {
    /// The first field given, in the fields' order: an ssh or vnc target refuses each.
    pub fn first_given(&self) -> Option<Field> {
        [
            (self.auth.is_some(), Field::Auth),
            (self.realm.is_some(), Field::Realm),
            (self.kdc.is_some(), Field::Kdc),
            (self.kdc_cert_sha256.is_some(), Field::KdcCertSha256),
            (self.spn_host.is_some(), Field::SpnHost),
            (self.credentials.is_some(), Field::Credentials),
            (self.logon.is_some(), Field::Logon),
        ]
        .into_iter()
        .find_map(|(given, field)| given.then_some(field))
    }

    /// `auth`, `credentials` and `logon` as values.
    pub fn modes(&self, style: Style) -> Result<Modes, String> {
        let auth = match self.auth.as_deref() {
            None => Auth::Kerberos,
            Some(s) => Auth::parse(s).ok_or_else(|| {
                format!(
                    "{} must be kerberos, ntlm or tls, not \"{}\"",
                    style.name(Field::Auth),
                    shown(s)
                )
            })?,
        };
        let credentials = match self.credentials.as_deref() {
            None => Credentials::Vault,
            Some(s) => Credentials::parse(s).ok_or_else(|| {
                format!(
                    "{} must be vault or prompt, not \"{}\"",
                    style.name(Field::Credentials),
                    shown(s)
                )
            })?,
        };
        let logon = match self.logon.as_deref() {
            None => None,
            Some(s) => Some(Logon::parse(s).ok_or_else(|| {
                format!(
                    "{} must be delegate or restricted-admin, not \"{}\"",
                    style.name(Field::Logon),
                    shown(s)
                )
            })?),
        };
        Ok(Modes {
            auth,
            credentials,
            logon,
        })
    }

    /// The login's own checks, after the fields an rdp target shares: for kerberos, the
    /// realm, the kdc, its pin, the SPN host and the host's DNS name, then the vaulted user's
    /// realm; for ntlm, the refusal of those four fields. `user` is the vaulted user (empty for
    /// a prompt target).
    pub fn check(
        self,
        style: Style,
        modes: Modes,
        host: &str,
        user: &str,
    ) -> Result<RdpLogin, Refusal> {
        let n = |f: Field| style.name(f);
        let logon = modes
            .logon
            .unwrap_or_else(|| default_logon(modes.auth, modes.credentials));
        if modes.auth == Auth::Tls && logon == Logon::RestrictedAdmin {
            return Err(Refusal::from(format!(
                "a tls target signs in without NLA, so its host gets the password: {} must be \
                 delegate",
                n(Field::Logon)
            ))
            .at(n(Field::Logon)));
        }
        if matches!(modes.auth, Auth::Ntlm | Auth::Tls) {
            let auth = match modes.auth {
                Auth::Tls => "a tls",
                _ => "an ntlm",
            };
            for (given, field) in [
                (self.realm.is_some(), Field::Realm),
                (self.kdc.is_some(), Field::Kdc),
                (self.kdc_cert_sha256.is_some(), Field::KdcCertSha256),
                (self.spn_host.is_some(), Field::SpnHost),
            ] {
                if given {
                    return Err(format!(
                        "{} is for kerberos targets; {auth} target takes no {}, {}, {} or {}",
                        n(field),
                        n(Field::Realm),
                        n(Field::Kdc),
                        n(Field::KdcCertSha256),
                        n(Field::SpnHost)
                    )
                    .into());
                }
            }
            return Ok(RdpLogin {
                auth: modes.auth,
                credentials: modes.credentials,
                logon,
                ..RdpLogin::default()
            });
        }
        let (Some(realm), Some(kdc)) = (self.realm, self.kdc) else {
            return Err(Refusal::usage(format!(
                "an rdp target logs in with Kerberos unless it opts in to NTLM ({}): it needs {} \
                 and {}",
                style.ntlm_opt_in(),
                n(Field::Realm),
                n(Field::Kdc)
            )));
        };
        if !valid_realm(&realm) {
            return Err(format!(
                "{} must be a Kerberos realm: 1–255 letters, digits, dots and hyphens, not \"{}\"",
                n(Field::Realm),
                shown(&realm)
            )
            .into());
        }
        let realm = realm.to_ascii_uppercase();
        let Some(kdc) = parse_kdc(&kdc) else {
            return Err(format!(
                "{} must be tcp://HOST[:PORT] or https://HOST[:PORT]/PATH, not \"{}\"",
                n(Field::Kdc),
                shown(&kdc)
            )
            .into());
        };
        let kdc_cert_sha256 = match (kdc.https, self.kdc_cert_sha256) {
            (true, None) => {
                return Err(Refusal::usage(format!(
                    "{} https://… needs {}, the KDC proxy's certificate pin",
                    n(Field::Kdc),
                    n(Field::KdcCertSha256)
                ))
                .at(n(Field::KdcCertSha256)));
            }
            (false, Some(_)) => {
                return Err(format!(
                    "{} is for a KDC proxy (an https {})",
                    n(Field::KdcCertSha256),
                    n(Field::Kdc)
                )
                .into());
            }
            (true, Some(pin)) => validate::check_cert_sha256(n(Field::KdcCertSha256), &pin)?,
            (false, None) => String::new(),
        };
        let spn_host = match self.spn_host {
            Some(spn) if !valid_dns_name(&spn) => {
                return Err(format!(
                    "{} must be a DNS name, not \"{}\"",
                    n(Field::SpnHost),
                    shown(&spn)
                )
                .into());
            }
            Some(spn) => spn,
            None if is_address(host) => {
                return Err(Refusal::from(format!(
                    "a kerberos target names its service by a DNS name (TERMSRV/NAME): {} is an \
                     address, so give {}",
                    n(Field::Host),
                    n(Field::SpnHost)
                ))
                .at(n(Field::SpnHost)));
            }
            None => String::new(),
        };
        if modes.credentials == Credentials::Vault && kerberos_user(user, &realm).is_none() {
            return Err(Refusal::from(format!(
                "a kerberos target's {} is USER or USER@REALM, in {}'s realm, not \"{}\"",
                n(Field::User),
                n(Field::Realm),
                shown(user)
            ))
            .at(n(Field::User)));
        }
        Ok(RdpLogin {
            auth: Auth::Kerberos,
            realm,
            kdc: kdc.url,
            kdc_cert_sha256,
            spn_host,
            credentials: modes.credentials,
            logon,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdc_urls_parse_by_decision_2() {
        let ok = |s: &str| parse_kdc(s).unwrap_or_else(|| panic!("{s} refused"));
        let k = ok("tcp://10.0.0.2");
        assert_eq!(
            (k.url.as_str(), k.https, k.port),
            ("tcp://10.0.0.2", false, 88)
        );
        let k = ok("tcp://kdc.corp.example:88");
        assert_eq!(k.url, "tcp://kdc.corp.example:88");
        assert_eq!(k.host, "kdc.corp.example");
        let k = ok("https://kdc.corp.example/KdcProxy");
        assert_eq!(
            (k.url.as_str(), k.https, k.port, k.path.as_str()),
            ("https://kdc.corp.example/KdcProxy", true, 443, "/KdcProxy")
        );
        let k = ok("https://127.0.0.1:8444/KdcProxy");
        assert_eq!((k.host.as_str(), k.port), ("127.0.0.1", 8444));
        for bad in [
            "udp://kdc.corp.example",
            "http://kdc.corp.example/KdcProxy",
            "https://kdc.corp.example",
            "https://kdc.corp.example/",
            "tcp://u@kdc.corp.example",
            "tcp://u:p@kdc.corp.example",
            "tcp://kdc.corp.example:0",
            "tcp://kdc.corp.example:65536",
            "tcp://kdc.corp.example?x=1",
            "tcp://kdc.corp.example#x",
            "tcp://kdc.corp.example/",
            "tcp://kdc.corp.example/path",
            "tcp://[::1]:88",
            "tcp://kdc_corp.example",
            "not a url",
            "",
        ] {
            assert_eq!(parse_kdc(bad), None, "{bad}");
        }
        let long = format!("https://{}.example/KdcProxy", "a".repeat(MAX_KDC));
        assert_eq!(parse_kdc(&long), None);
    }

    #[test]
    fn kerberos_users_are_in_the_realm() {
        assert_eq!(kerberos_user("alice", "CORP.EXAMPLE"), Some("alice"));
        assert_eq!(
            kerberos_user("alice@corp.example", "CORP.EXAMPLE"),
            Some("alice")
        );
        assert_eq!(
            kerberos_user("alice@CORP.EXAMPLE", "CORP.EXAMPLE"),
            Some("alice")
        );
        for bad in [
            "",
            "alice@OTHER.EXAMPLE",
            "CORP\\alice",
            "@CORP.EXAMPLE",
            "a@b@CORP.EXAMPLE",
            "al\nice",
        ] {
            assert_eq!(kerberos_user(bad, "CORP.EXAMPLE"), None, "{bad:?}");
        }
    }
}

/// The CLI input's checks and the store.
#[cfg(test)]
mod target_tests {
    use super::*;
    use crate::inventory::{Entry, TargetInput, TargetKind};
    use crate::store::Store;

    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const KPIN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    /// A vaulted Kerberos target over TCP: everything it needs, and nothing else.
    fn krb(name: &str) -> TargetInput {
        TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: name.into(),
            kind: TargetKind::Rdp,
            host: Some("host9.corp.example".into()),
            port: Some(3389),
            url: None,
            headers: Vec::new(),
            user: "alice".into(),
            host_key_sha256: None,
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: Some("k-pw".into()),
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
            cert_sha256: Some(CERT.into()),
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: RdpLoginInput {
                realm: Some("corp.example".into()),
                kdc: Some("tcp://kdc.corp.example".into()),
                ..RdpLoginInput::default()
            },
        }
    }

    fn with(f: impl FnOnce(&mut TargetInput)) -> Result<Entry, Refusal> {
        let mut i = krb("r");
        f(&mut i);
        i.check_cli()
    }

    fn refused(f: impl FnOnce(&mut TargetInput)) -> Refusal {
        with(f).expect_err("accepted")
    }

    #[test]
    fn rdp_targets_log_in_with_kerberos_unless_they_opt_in_to_ntlm() {
        // The default is Kerberos, its realm uppercased, its kdc as the url crate writes it.
        let t = krb("r").check_cli().unwrap().target;
        assert_eq!(t.rdp.auth, Auth::Kerberos);
        assert_eq!(t.rdp.realm, "CORP.EXAMPLE");
        assert_eq!(t.rdp.kdc, "tcp://kdc.corp.example");
        assert_eq!(t.rdp.kdc_cert_sha256, "");
        assert_eq!(t.rdp.credentials, Credentials::Vault);
        // NTLM by opt-in: no realm, kdc, pin or SPN host.
        let ntlm = |i: &mut TargetInput| {
            i.user = "CORP\\alice".into();
            i.rdp_login = RdpLoginInput {
                auth: Some("ntlm".into()),
                ..RdpLoginInput::default()
            };
        };
        let t = with(ntlm).unwrap().target;
        assert_eq!(t.rdp, RdpLogin::default());
        assert_eq!(t.ssh.user, "CORP\\alice");
        for (flag, set) in [
            (
                "--realm",
                (|l| l.realm = Some("CORP.EXAMPLE".into())) as fn(&mut RdpLoginInput),
            ),
            ("--kdc", |l| l.kdc = Some("tcp://kdc.corp.example".into())),
            ("--kdc-cert-sha256", |l| {
                l.kdc_cert_sha256 = Some(KPIN.into())
            }),
            ("--spn-host", |l| l.spn_host = Some("h.corp.example".into())),
        ] {
            let r = refused(|i| {
                ntlm(i);
                set(&mut i.rdp_login);
            });
            assert_eq!(
                r.message,
                format!(
                    "{flag} is for kerberos targets; an ntlm target takes no --realm, --kdc, \
                     --kdc-cert-sha256 or --spn-host"
                )
            );
            assert!(!r.usage);
        }
        // A Kerberos target without its realm or kdc: a usage error, which names the opt-in.
        for set in [
            (|l| l.realm = None) as fn(&mut RdpLoginInput),
            |l| l.kdc = None,
            |l| {
                l.realm = None;
                l.kdc = None;
            },
        ] {
            let r = refused(|i| set(&mut i.rdp_login));
            assert_eq!(
                r.message,
                "an rdp target logs in with Kerberos unless it opts in to NTLM (--auth ntlm): it \
                 needs --realm and --kdc"
            );
            assert!(r.usage);
        }
        // Explicit kerberos is the default's twin; another value is refused.
        let t = with(|i| i.rdp_login.auth = Some("kerberos".into())).unwrap();
        assert_eq!(t.target.rdp.auth, Auth::Kerberos);
        let r = refused(|i| i.rdp_login.auth = Some("basic".into()));
        assert_eq!(
            r.message,
            "--auth must be kerberos, ntlm or tls, not \"basic\""
        );
        // The config names its keys.
        let modes = RdpLoginInput::default().modes(Style::Config).unwrap();
        let r = RdpLoginInput::default()
            .check(Style::Config, modes, "h.example", "alice")
            .unwrap_err();
        assert_eq!(
            r.message,
            "an rdp target logs in with Kerberos unless it opts in to NTLM (auth = \"ntlm\"): it \
             needs realm and kdc"
        );
        // An ssh or vnc target refuses each of the seven flags.
        for kind in [TargetKind::Ssh, TargetKind::Vnc] {
            let mut i = krb("s");
            i.kind = kind;
            i.user = if kind == TargetKind::Ssh {
                "alice".into()
            } else {
                String::new()
            };
            i.host_key_sha256 = (kind == TargetKind::Ssh)
                .then(|| "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into());
            i.password_ref = None;
            i.cert_sha256 = None;
            i.rdp_login = RdpLoginInput {
                logon: Some("delegate".into()),
                ..RdpLoginInput::default()
            };
            assert_eq!(i.check().unwrap_err(), "--logon is for rdp targets");
        }
    }

    #[test]
    fn rdp_kerberos_targets_need_a_realm_a_kdc_and_a_dns_name() {
        // Realms.
        for (realm, stored) in [
            ("corp.example", "CORP.EXAMPLE"),
            ("CORP-1.EXAMPLE", "CORP-1.EXAMPLE"),
            ("SALSA", "SALSA"),
        ] {
            let t = with(|i| i.rdp_login.realm = Some(realm.into())).unwrap();
            assert_eq!(t.target.rdp.realm, stored);
        }
        let long = "A".repeat(256);
        for bad in [
            "corp example",
            ".corp.example",
            "corp.example.",
            "corp_example",
            "",
            &long,
        ] {
            let r = refused(|i| i.rdp_login.realm = Some(bad.into()));
            assert!(
                r.message.starts_with(
                    "--realm must be a Kerberos realm: 1–255 letters, digits, dots and hyphens, not"
                ),
                "{bad}: {}",
                r.message
            );
        }
        // KDCs: tcp with or without a port, https with a path and a pin.
        for (kdc, stored, pin) in [
            ("tcp://10.0.0.2", "tcp://10.0.0.2", None),
            (
                "tcp://kdc.corp.example:88",
                "tcp://kdc.corp.example:88",
                None,
            ),
            (
                "https://kdc.corp.example/KdcProxy",
                "https://kdc.corp.example/KdcProxy",
                Some(KPIN),
            ),
            (
                "https://KDC.corp.example:8443/KdcProxy",
                "https://kdc.corp.example:8443/KdcProxy",
                Some(KPIN),
            ),
        ] {
            let t = with(|i| {
                i.rdp_login.kdc = Some(kdc.into());
                i.rdp_login.kdc_cert_sha256 = pin.map(str::to_uppercase);
            })
            .unwrap()
            .target;
            assert_eq!(t.rdp.kdc, stored);
            assert_eq!(t.rdp.kdc_cert_sha256, pin.unwrap_or_default());
        }
        for bad in [
            "udp://kdc.corp.example",
            "http://kdc.corp.example/KdcProxy",
            "https://kdc.corp.example",
            "tcp://u@kdc.corp.example",
            "tcp://kdc.corp.example:0",
            "tcp://kdc.corp.example?x=1",
            "not a url",
        ] {
            let r = refused(|i| {
                i.rdp_login.kdc = Some(bad.into());
                i.rdp_login.kdc_cert_sha256 = Some(KPIN.into());
            });
            assert_eq!(
                r.message,
                format!(
                    "--kdc must be tcp://HOST[:PORT] or https://HOST[:PORT]/PATH, not \"{bad}\""
                )
            );
        }
        // An https kdc needs its pin (a usage error); a tcp one refuses it.
        let r = refused(|i| i.rdp_login.kdc = Some("https://kdc.corp.example/KdcProxy".into()));
        assert_eq!(
            r.message,
            "--kdc https://… needs --kdc-cert-sha256, the KDC proxy's certificate pin"
        );
        assert!(r.usage);
        let r = refused(|i| i.rdp_login.kdc_cert_sha256 = Some(KPIN.into()));
        assert_eq!(
            r.message,
            "--kdc-cert-sha256 is for a KDC proxy (an https --kdc)"
        );
        assert!(!r.usage);
        let r = refused(|i| {
            i.rdp_login.kdc = Some("https://kdc.corp.example/KdcProxy".into());
            i.rdp_login.kdc_cert_sha256 = Some("abc".into());
        });
        assert!(
            r.message.starts_with("--kdc-cert-sha256 must be"),
            "{}",
            r.message
        );
        // An address needs a DNS name for the SPN.
        let r = refused(|i| i.host = Some("10.0.0.9".into()));
        assert_eq!(
            r.message,
            "a kerberos target names its service by a DNS name (TERMSRV/NAME): --host is an \
             address, so give --spn-host"
        );
        let t = with(|i| {
            i.host = Some("10.0.0.9".into());
            i.rdp_login.spn_host = Some("host9.corp.example".into());
        })
        .unwrap()
        .target;
        assert_eq!(t.rdp.spn_host, "host9.corp.example");
        assert_eq!(t.rdp.spn_host_or(&t.ssh.host), "host9.corp.example");
        let t = krb("r").check().unwrap().target;
        assert_eq!(t.rdp.spn_host, "");
        assert_eq!(t.rdp.spn_host_or(&t.ssh.host), "host9.corp.example");
        for bad in ["10.0.0.1", "::1", "host_9.example", "", &"a".repeat(254)] {
            let r = refused(|i| i.rdp_login.spn_host = Some(bad.into()));
            assert!(
                r.message.starts_with("--spn-host must be a DNS name, not"),
                "{bad}"
            );
        }
        // The vaulted user is in the realm.
        for user in ["alice", "alice@CORP.EXAMPLE", "alice@corp.example"] {
            let t = with(|i| i.user = user.into()).unwrap().target;
            assert_eq!(t.ssh.user, user, "kept as given");
        }
        for user in ["alice@OTHER.EXAMPLE", "CORP\\alice"] {
            let r = refused(|i| i.user = user.into());
            assert_eq!(
                r.message,
                format!(
                    "a kerberos target's --user is USER or USER@REALM, in --realm's realm, not \
                     \"{}\"",
                    user.replace('\\', "\\\\")
                )
            );
        }
    }

    #[test]
    fn rdp_prompt_targets_take_no_user_or_password_ref() {
        let prompt = |i: &mut TargetInput| {
            i.user = String::new();
            i.password_ref = None;
            i.rdp_login.credentials = Some("prompt".into());
        };
        let t = with(prompt).unwrap().target;
        assert_eq!(t.rdp.credentials, Credentials::Prompt);
        assert_eq!((t.ssh.user.as_str(), t.password_ref.as_deref()), ("", None));
        for (flag, set) in [
            (
                "--user",
                (|i| i.user = "alice".into()) as fn(&mut TargetInput),
            ),
            ("--password-ref", |i| i.password_ref = Some("k-pw".into())),
        ] {
            let r = refused(|i| {
                prompt(i);
                set(i);
            });
            assert_eq!(
                r.message,
                format!(
                    "{flag} is for vaulted credentials; a prompt target asks the person who opens it"
                )
            );
            assert!(!r.usage);
        }
        // An ntlm prompt target too.
        let t = with(|i| {
            prompt(i);
            i.rdp_login = RdpLoginInput {
                auth: Some("ntlm".into()),
                credentials: Some("prompt".into()),
                ..RdpLoginInput::default()
            };
        })
        .unwrap()
        .target;
        assert_eq!(
            (t.rdp.auth, t.rdp.credentials),
            (Auth::Ntlm, Credentials::Prompt)
        );
        // A vault target still needs its password: a usage error.
        let r = refused(|i| i.password_ref = None);
        assert!(
            r.usage && r.message.contains("--password-ref"),
            "{}",
            r.message
        );
        let r = refused(|i| i.rdp_login.credentials = Some("ask".into()));
        assert_eq!(
            r.message,
            "--credentials must be vault or prompt, not \"ask\""
        );
        // The store keeps a prompt target with no user, and reads it back.
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let entry = with(prompt).unwrap();
        store.add_target(&entry, false, 1).unwrap();
        assert_eq!(store.target("r").unwrap().unwrap(), entry.target);
    }

    #[test]
    fn rdp_logon_defaults_to_restricted_admin_for_vaulted_kerberos_and_delegate_otherwise() {
        let logon = |auth: &str, creds: &str, logon: Option<&str>| {
            let mut i = krb("r");
            if creds == "prompt" {
                i.user = String::new();
                i.password_ref = None;
            }
            if auth == "ntlm" {
                i.rdp_login.realm = None;
                i.rdp_login.kdc = None;
            }
            i.rdp_login.auth = Some(auth.into());
            i.rdp_login.credentials = Some(creds.into());
            i.rdp_login.logon = logon.map(str::to_owned);
            i.check_cli().unwrap().target.rdp.logon
        };
        assert_eq!(logon("kerberos", "vault", None), Logon::RestrictedAdmin);
        assert_eq!(logon("kerberos", "prompt", None), Logon::Delegate);
        assert_eq!(logon("ntlm", "vault", None), Logon::Delegate);
        assert_eq!(logon("ntlm", "prompt", None), Logon::Delegate);
        // An explicit value is kept, whichever the default.
        assert_eq!(
            logon("kerberos", "vault", Some("delegate")),
            Logon::Delegate
        );
        assert_eq!(
            logon("ntlm", "vault", Some("restricted-admin")),
            Logon::RestrictedAdmin
        );
        assert_eq!(
            logon("kerberos", "prompt", Some("restricted-admin")),
            Logon::RestrictedAdmin
        );
        let r = refused(|i| i.rdp_login.logon = Some("full".into()));
        assert_eq!(
            r.message,
            "--logon must be delegate or restricted-admin, not \"full\""
        );
    }

    /// xrdp hosts: `--auth tls` is an opt-in like ntlm's, with no Kerberos field, vaulted or
    /// prompted, and only delegated: without NLA there is no Restricted Admin.
    #[test]
    fn a_tls_target_takes_no_kerberos_field_and_only_delegates() {
        let tls = |i: &mut TargetInput| {
            i.rdp_login.realm = None;
            i.rdp_login.kdc = None;
            i.rdp_login.auth = Some("tls".into());
        };
        let t = with(tls).unwrap().target;
        assert_eq!(
            (t.rdp.auth, t.rdp.credentials, t.rdp.logon),
            (Auth::Tls, Credentials::Vault, Logon::Delegate)
        );
        assert_eq!(t.rdp.json()["auth"], "tls");
        let r = refused(|i| {
            tls(i);
            i.rdp_login.realm = Some("CORP.EXAMPLE".into());
        });
        assert!(
            r.message
                .starts_with("--realm is for kerberos targets; a tls target takes no"),
            "{}",
            r.message
        );
        let r = refused(|i| {
            tls(i);
            i.rdp_login.logon = Some("restricted-admin".into());
        });
        assert_eq!(
            r.message,
            "a tls target signs in without NLA, so its host gets the password: --logon must be \
             delegate"
        );
        let t = with(|i| {
            tls(i);
            i.user = String::new();
            i.password_ref = None;
            i.rdp_login.credentials = Some("prompt".into());
        })
        .unwrap()
        .target;
        assert_eq!(
            (t.rdp.auth, t.rdp.credentials),
            (Auth::Tls, Credentials::Prompt)
        );
    }

    #[test]
    fn schema_12_reads_earlier_rdp_targets_as_ntlm_vault_delegate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v11");
        std::fs::create_dir_all(&path).unwrap();
        {
            let conn = crate::db::Connection::open(path.join(crate::store::DB_FILE)).unwrap();
            crate::store::sqlite_at(&conn, 11);
            conn.execute_batch(&format!(
                "INSERT INTO targets (name, kind, host, port, user, host_key_sha256, host_ca, \
                   max_sessions, sudo_path, osc52, osc8_schemes, source, created_at, updated_at, \
                   password_ref, tags) VALUES \
                 ('r', 'rdp', '10.0.0.3', 3389, 'CORP\\bob', '{CERT}', '', 10, '/usr/bin/sudo', \
                   'deny', '[\"http\",\"https\"]', 'cli', 1, 1, 'r-pw', '[]');"
            ))
            .unwrap();
            let v: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(v, 11);
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
        let t = store.target("r").unwrap().unwrap();
        assert_eq!(t.rdp, RdpLogin::default());
        assert_eq!(
            (t.rdp.auth, t.rdp.credentials, t.rdp.logon),
            (Auth::Ntlm, Credentials::Vault, Logon::Delegate)
        );
        assert_eq!(t.ssh.user, "CORP\\bob");
        assert_eq!(t.password_ref.as_deref(), Some("r-pw"));
        assert_eq!(
            t.rdp.json(),
            json!({"auth": "ntlm", "realm": null, "kdc": null, "kdc_cert_sha256": null,
                   "spn_host": null, "credentials": "vault", "logon": "delegate"})
        );
    }
}
