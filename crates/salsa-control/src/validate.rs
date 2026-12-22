//! The checks a target, a role and an email pass, shared by the config file (`[[target]]`) and
//! the CLIs (`salsa target`, `salsa user`). Each check names its field with the label its caller
//! gives: a config key (`host_key_sha256`) or a CLI flag (`--host-key`).

use base64::Engine;
use salsa_ipc::HostTrust;
/// The most bytes in an rdp target's user.
pub use salsa_ipc::rdp_user::MAX_RDP_USER;

/// The longest target or role name; names match `^[a-z0-9][a-z0-9-]{0,62}$`.
pub const MAX_NAME: usize = 63;

/// The most `osc8_schemes` a target may list.
pub const MAX_SCHEMES: usize = 16;

/// Link schemes that are never allowed, even when listed: they run code or read local data.
pub const FORBIDDEN_SCHEMES: [&str; 5] = ["javascript", "vbscript", "data", "file", "blob"];

/// The default and the range of a target's `max_sessions` (OpenSSH's default `MaxSessions`).
pub const DEFAULT_MAX_SESSIONS: u16 = 10;
pub const MAX_SESSIONS_RANGE: std::ops::RangeInclusive<i64> = 2..=256;

/// A target's sudo when none is named.
pub const DEFAULT_SUDO_PATH: &str = "/usr/bin/sudo";

/// The longest `sudo_path`, and the API's longest path.
pub const MAX_PATH: usize = 4096;

/// An email's length range, in bytes.
pub const EMAIL_LEN: std::ops::RangeInclusive<usize> = 3..=254;

/// `^[a-z0-9][a-z0-9-]{0,62}$`: a target name, the same rule the supervisor checks a spawn's
/// target against.
pub fn valid_name(name: &str) -> bool {
    salsa_ipc::control::valid_target_name(name)
}

/// `^[a-z][a-z0-9+.-]{0,31}$`
pub fn valid_scheme(scheme: &str) -> bool {
    let b = scheme.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"+.-".contains(&c))
}

/// `SHA256:` and an unpadded base64 SHA-256 digest (43 characters).
pub fn valid_sha256_fingerprint(s: &str) -> bool {
    s.strip_prefix("SHA256:").is_some_and(|b64| {
        b64.len() == 43
            && b64
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

/// A target's name.
pub fn check_name(name: &str) -> Result<(), String> {
    check_role("target name", name)
}

/// `host` or `user`: not empty.
pub fn check_not_empty(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("{label} is empty"));
    }
    Ok(())
}

/// A port: 1–65535.
pub fn check_port(label: &str, port: i64) -> Result<u16, String> {
    match u16::try_from(port) {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(format!("{label} is {port}; it must be from 1 to 65535")),
    }
}

/// An SSH user: 1–255 bytes, with no ASCII whitespace or control
/// character. The principal `TARGET/USER` is a line of the host's `AuthorizedPrincipalsFile`.
pub fn check_ssh_user(label: &str, user: &str) -> Result<(), String> {
    if salsa_ipc::keys::valid_ssh_user(user) {
        return Ok(());
    }
    Err(format!(
        "{label} is {user:?}; it must be 1 to {} bytes, with no whitespace or control character",
        salsa_ipc::keys::MAX_USER
    ))
}

/// The algorithms a host CA may have.
pub const HOST_CA_ALGORITHMS: [&str; 4] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
];

/// A host CA: exactly one OpenSSH public key line in `text`, skipping blank lines and `#` lines,
/// whose algorithm is one of [`HOST_CA_ALGORITHMS`] and whose base64 decodes to a key of that
/// algorithm. Returns it as `ALGO BASE64`, without its comment.
pub fn check_host_ca(label: &str, text: &str) -> Result<String, String> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let (Some(line), None) = (lines.next(), lines.next()) else {
        return Err(format!(
            "{label} must hold exactly one OpenSSH public key line, such as \
             `ssh-ed25519 AAAA… host-ca`"
        ));
    };
    let mut fields = line.split_ascii_whitespace();
    let (algorithm, b64) = (fields.next().unwrap_or_default(), fields.next());
    if !HOST_CA_ALGORITHMS.contains(&algorithm) {
        let what = if algorithm.contains("-cert-") {
            "a certificate".to_owned()
        } else {
            format!("{algorithm:?}")
        };
        return Err(format!(
            "{label} is {what}; a host CA's public key must be one of {}",
            HOST_CA_ALGORITHMS.join(", ")
        ));
    }
    let blob = b64
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .ok_or_else(|| format!("{label}: the {algorithm} key's base64 doesn't decode"))?;
    if !key_blob_is(algorithm, &blob) {
        return Err(format!(
            "{label}: the base64 isn't an {algorithm} public key"
        ));
    }
    Ok(format!("{algorithm} {}", b64.unwrap_or_default()))
}

/// Whether `blob` is an SSH public key blob of `algorithm`: its name, then an Ed25519 key's 32
/// bytes, or an ECDSA key's curve and uncompressed point.
fn key_blob_is(algorithm: &str, blob: &[u8]) -> bool {
    fn string<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
        let len = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let s = rest.get(4..4 + len)?;
        *rest = &rest[4 + len..];
        Some(s)
    }
    let mut rest = blob;
    if string(&mut rest) != Some(algorithm.as_bytes()) {
        return false;
    }
    let ok = match algorithm {
        "ssh-ed25519" => string(&mut rest).is_some_and(|k| k.len() == 32),
        _ => {
            let curve = algorithm.trim_start_matches("ecdsa-sha2-");
            let point_len = match curve {
                "nistp256" => 65,
                "nistp384" => 97,
                _ => 133,
            };
            string(&mut rest) == Some(curve.as_bytes())
                && string(&mut rest).is_some_and(|q| q.len() == point_len && q[0] == 4)
        }
    };
    ok && rest.is_empty()
}

/// `SHA256:<43 base64 characters>`.
pub fn check_host_key(label: &str, pin: &str) -> Result<(), String> {
    if valid_sha256_fingerprint(pin) {
        return Ok(());
    }
    Err(format!(
        "{label} must be SHA256:<43 base64 characters>, as `ssh-keygen -lf` prints it, not {pin:?}"
    ))
}

/// `value` for an error message: as given, with control characters escaped.
fn shown(value: &str) -> String {
    let mut shown = String::with_capacity(value.len());
    for c in value.chars() {
        if c.is_control() {
            shown.extend(c.escape_default());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// The longest user a vnc target takes: Apple Remote Desktop's field holds 63 bytes and a NUL.
pub const MAX_VNC_USER: usize = 63;

/// A vnc target's user, which Apple Remote Desktop authentication sends with the password: 1–63
/// bytes with no control character. macOS takes an account's short name or its full name, which
/// may have spaces.
pub fn check_vnc_user(label: &str, user: &str) -> Result<(), String> {
    if (1..=MAX_VNC_USER).contains(&user.len()) && !user.chars().any(char::is_control) {
        return Ok(());
    }
    Err(format!(
        "{label} is \"{}\"; it must be 1 to {MAX_VNC_USER} bytes, with no control character",
        shown(user)
    ))
}

/// An rdp target's user: `USER`, `DOMAIN\USER` or `USER@DOMAIN`, 1–256
/// bytes with no control character; with a `\`, exactly one, and both sides non-empty.
pub fn check_rdp_user(label: &str, user: &str) -> Result<(), String> {
    if salsa_ipc::rdp_user::ntlm_user(user).is_some() {
        return Ok(());
    }
    Err(format!(
        "{label} must be USER, DOMAIN\\USER or USER@DOMAIN: 1–{MAX_RDP_USER} bytes without control \
         characters, not \"{}\"",
        shown(user)
    ))
}

/// An rdp target's user, as CredSSP takes it: the user and the domain, "" for none. `DOMAIN\USER`
/// splits at its `\`; `USER` and `USER@DOMAIN` go as the user, with no domain.
pub fn rdp_user_domain(user: &str) -> (String, String) {
    match user.split_once('\\') {
        Some((domain, name)) => (name.to_owned(), domain.to_owned()),
        None => (user.to_owned(), String::new()),
    }
}

/// An rdp target's certificate pin: the SHA-256 of the RDP server's TLS
/// certificate, 64 hex digits in either case, optionally with a `:` between each pair, as
/// FreeRDP prints it. Returns it as 64 lowercase digits.
pub fn check_cert_sha256(label: &str, pin: &str) -> Result<String, String> {
    let digits: Option<String> = if pin.contains(':') {
        let pairs: Vec<&str> = pin.split(':').collect();
        (pairs.len() == 32 && pairs.iter().all(|p| p.len() == 2)).then(|| pairs.concat())
    } else {
        Some(pin.to_owned())
    };
    match digits {
        Some(d) if d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(d.to_ascii_lowercase())
        }
        _ => Err(format!(
            "{label} must be the certificate's SHA-256: 64 hex digits, optionally colon-separated, \
             not \"{}\"",
            shown(pin)
        )),
    }
}

/// A stored pin (64 lowercase hex digits) as bytes.
pub fn cert_sha256_bytes(pin: &str) -> Option<[u8; 32]> {
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&pin[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// A vnc target's `cert_ca` that trusts the web PKI's roots, compiled into the adapter, rather
/// than a CA's PEM.
pub const WEB_PKI: &str = "webpki";

/// A vnc target's CA for its VNC server's certificate (VeNCrypt): [`WEB_PKI`], or PEM that holds
/// one or more CA certificates and nothing else of PEM (a key pasted by mistake), at most
/// [`crate::providers::MAX_CA`] bytes, as a provider's `ca_certificates` (text around the blocks
/// is kept as it is). Returns it trimmed.
pub fn check_cert_ca(label: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text == WEB_PKI {
        return Ok(WEB_PKI.to_owned());
    }
    let max = crate::providers::MAX_CA;
    if text.len() > max {
        return Err(format!(
            "{label} must be at most {max} bytes of PEM: the CA's certificate, or {WEB_PKI:?}"
        ));
    }
    crate::providers::parse_ca(text)
        .map_err(|e| format!("{label}: {e}, or {WEB_PKI:?} for the web PKI's roots"))?;
    Ok(text.to_owned())
}

/// A target's host trust from its pin and its host CA, checked, when exactly one is given; else
/// `None`, for the caller to say that one of the two is required.
pub fn check_host_trust(
    pin_label: &str,
    ca_label: &str,
    pin: Option<String>,
    ca: Option<String>,
) -> Result<Option<HostTrust>, String> {
    match (pin, ca) {
        (Some(pin), None) => {
            check_host_key(pin_label, &pin)?;
            Ok(Some(HostTrust::Pin(pin)))
        }
        (None, Some(text)) => Ok(Some(HostTrust::Ca(check_host_ca(ca_label, &text)?))),
        _ => Ok(None),
    }
}

/// `max_sessions`: 2–256. `shown` is the value as the caller received it.
pub fn check_max_sessions(label: &str, n: Option<i64>, shown: &str) -> Result<u16, String> {
    match n {
        Some(n) if MAX_SESSIONS_RANGE.contains(&n) => Ok(n as u16),
        _ => Err(format!(
            "{label} is {shown}; it must be an integer from {} to {}",
            MAX_SESSIONS_RANGE.start(),
            MAX_SESSIONS_RANGE.end()
        )),
    }
}

/// `sudo_path`: absolute, at most [`MAX_PATH`] bytes, no NUL. `shown` is the value as the
/// caller received it.
pub fn check_sudo_path(label: &str, path: Option<&str>, shown: &str) -> Result<(), String> {
    match path {
        Some(p) if p.starts_with('/') && p.len() <= MAX_PATH && !p.contains('\0') => Ok(()),
        _ => Err(format!(
            "{label} is {shown}; it must be an absolute path of at most {MAX_PATH} bytes, such \
             as \"{DEFAULT_SUDO_PATH}\""
        )),
    }
}

/// A target's `password_ref`: a vault secret's name,
/// `^[a-z0-9][a-z0-9._-]{0,62}$`. It isn't checked against the vault.
/// `shown` is the value as the error shows it.
pub fn check_password_ref(label: &str, name: Option<&str>, shown: &str) -> Result<(), String> {
    match name {
        Some(name) if salsa_ipc::control::valid_secret_name(name) => Ok(()),
        _ => Err(format!(
            "{label} is {shown}; it must be a vault secret's name, ^[a-z0-9][a-z0-9._-]{{0,62}}$"
        )),
    }
}

/// `osc8_schemes`: at most [`MAX_SCHEMES`], each `^[a-z][a-z0-9+.-]{0,31}$`, none forbidden.
pub fn check_schemes(label: &str, schemes: &[String]) -> Result<(), String> {
    if schemes.len() > MAX_SCHEMES {
        return Err(format!(
            "{label} lists {} schemes; at most {MAX_SCHEMES} are allowed",
            schemes.len()
        ));
    }
    for scheme in schemes {
        if !valid_scheme(scheme) {
            return Err(format!(
                "{label} entry {scheme:?} must match ^[a-z][a-z0-9+.-]{{0,31}}$"
            ));
        }
        if FORBIDDEN_SCHEMES.contains(&scheme.as_str()) {
            return Err(format!("{label} may not allow {scheme:?} links"));
        }
    }
    Ok(())
}

/// A role: `^[a-z0-9][a-z0-9-]{0,62}$`.
pub fn check_role(label: &str, role: &str) -> Result<(), String> {
    if valid_name(role) {
        return Ok(());
    }
    Err(format!(
        "{label} {role:?} must match ^[a-z0-9][a-z0-9-]{{0,62}}$"
    ))
}

/// The most tags a target has.
pub const MAX_TAGS: usize = 16;

/// A target's tags: each `^[a-z0-9][a-z0-9-]{0,62}$`, at most [`MAX_TAGS`] once each. Returns
/// them sorted, once each.
pub fn check_tags(label: &str, tags: &[String]) -> Result<Vec<String>, String> {
    for tag in tags {
        check_role(label, tag)?;
    }
    let mut tags = tags.to_vec();
    tags.sort();
    tags.dedup();
    if tags.len() > MAX_TAGS {
        return Err(format!(
            "a target has at most {MAX_TAGS} tags ({label}); {} were given",
            tags.len()
        ));
    }
    Ok(tags)
}

/// An email for a grant: 3–254 bytes, exactly one `@`, no whitespace or control characters.
/// Returns it lowercased (ASCII).
pub fn check_email(email: &str) -> Result<String, String> {
    let ok = EMAIL_LEN.contains(&email.len())
        && email.matches('@').count() == 1
        && !email.chars().any(|c| c.is_whitespace() || c.is_control());
    if !ok {
        return Err(format!(
            "{email:?} isn't an email: it must be {} to {} bytes, with exactly one @ and no \
             spaces or control characters",
            EMAIL_LEN.start(),
            EMAIL_LEN.end()
        ));
    }
    Ok(email.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_schemes() {
        assert!(valid_name("a"));
        assert!(valid_name(&"a".repeat(63)));
        assert!(!valid_name(&"a".repeat(64)));
        assert!(valid_name("0-x-9"));
        assert!(!valid_name("-a") && !valid_name("A") && !valid_name(""));
        assert!(valid_scheme("git+ssh") && !valid_scheme("1http") && !valid_scheme("HTTP"));
        assert!(valid_sha256_fingerprint(
            "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"
        ));
        assert!(!valid_sha256_fingerprint("SHA256:short"));
    }

    #[test]
    fn ssh_users_and_host_cas() {
        assert!(check_ssh_user("--user", "alice").is_ok());
        for bad in ["", "al ice", "al\tice", "a\u{1}", &"u".repeat(256)] {
            let e = check_ssh_user("--user", bad).unwrap_err();
            assert!(e.starts_with("--user is "), "{e}");
        }
        // Real keys: ed25519 and the three ECDSA curves, with a comment, blank lines and # lines.
        let ed = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj";
        assert_eq!(
            check_host_ca("--host-ca", &format!("# lab CA\n\n{ed} host-ca\n")).unwrap(),
            ed
        );
        let dir = tempfile::tempdir().unwrap();
        for (t, b) in [("ecdsa", "256"), ("ecdsa", "384"), ("ecdsa", "521")] {
            let path = dir.path().join(format!("k{b}"));
            let ok = std::process::Command::new("ssh-keygen")
                .args(["-q", "-N", "", "-t", t, "-b", b, "-f"])
                .arg(&path)
                .status()
                .unwrap()
                .success();
            assert!(ok);
            let line = std::fs::read_to_string(path.with_extension("pub")).unwrap();
            let got = check_host_ca("host_ca", &line).unwrap();
            assert!(got.starts_with(&format!("ecdsa-sha2-nistp{b} ")), "{got}");
            assert_eq!(got.split(' ').count(), 2);
        }
        // Refused: none, two, RSA, a certificate, bad base64, and a blob of another algorithm.
        let rsa = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC7";
        let cert =
            "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29t";
        let mislabeled = ed.replace("ssh-ed25519 ", "ecdsa-sha2-nistp256 ");
        for (bad, why) in [
            ("", "exactly one"),
            ("# only a comment\n", "exactly one"),
            (&format!("{ed}\n{ed}\n") as &str, "exactly one"),
            (rsa, "\"ssh-rsa\""),
            (cert, "a certificate"),
            ("ssh-ed25519 not-base64!", "doesn't decode"),
            ("ssh-ed25519", "doesn't decode"),
            (&mislabeled, "isn't an ecdsa-sha2-nistp256 public key"),
            (
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ",
                "doesn't decode",
            ),
            (
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAEDvJ7zBHQ/WZUNvyK40kqkA=",
                "isn't an ssh-ed25519",
            ),
        ] {
            let e = check_host_ca("--host-ca", bad).expect_err(bad);
            assert!(e.starts_with("--host-ca"), "{e}");
            assert!(e.contains(why), "{why}: {e}");
        }
    }

    #[test]
    fn emails() {
        assert_eq!(
            check_email("Alice@Example.Test").unwrap(),
            "alice@example.test"
        );
        assert_eq!(check_email("a@b").unwrap(), "a@b");
        let long = format!("{}@e.st", "x".repeat(250));
        for bad in ["noat", "a@b@c", "with space@x", "tab\t@x", "@", "", &long] {
            assert!(check_email(bad).is_err(), "{bad:?}");
        }
        assert!(check_email(&format!("{}@e.st", "x".repeat(249))).is_ok());
    }
}
