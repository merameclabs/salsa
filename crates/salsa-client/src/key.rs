//! Enrolling with a key: `salsa-client enrol URL --key KEY`, the same command on
//! every computer, fit for a script or a software-distribution tool. Nothing is asked, and each
//! way it can fail has an exit code of its own ([`exit_code`]).
//!
//! - **The computer's name** is its host name's first part, lowercased ([`computer_name`], the
//!   server's rule): one that can't be a target's name is refused here, before anything is sent,
//!   and `--name` gives another.
//! - **Its shell:** the pin of its sshd's host key ([`host_key_pin`]), from `--host-key` (a pin,
//!   or a `.pub` file) or the sshd's own ed25519 key ([`default_host_key_file`]), is sent with the
//!   key, which needs it when it offers the shell. With `--principals FILE` the client writes the
//!   shell target's principal (`TARGET/USER`) into that `AuthorizedPrincipalsFile`
//!   ([`add_principal`]).
//! - **A key's rate:** a refusal for its rate (`rate_limited`) is waited out, its `retry_after`
//!   and a random part of it more, for up to `--wait` seconds in all ([`retry_wait`]); so is a
//!   server whose store couldn't do it now (`store_away`: busy or away).

use std::path::Path;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};

/// The exit status for each of the server's reasons, and the client's own refusals.
pub const EXIT_KEY_UNKNOWN: u8 = 10;
pub const EXIT_KEY_REVOKED: u8 = 11;
pub const EXIT_KEY_EXPIRED: u8 = 12;
pub const EXIT_KEY_FULL: u8 = 13;
pub const EXIT_RATE_LIMITED: u8 = 14;
pub const EXIT_HOSTNAME: u8 = 15;
pub const EXIT_HOST_KEY: u8 = 16;

/// How long the client waits out a key's rate unless `--wait` says otherwise, in seconds.
pub const DEFAULT_WAIT_S: u64 = 300;

/// A refusal with an exit status of its own: the server's, or the client's before it sent anything.
#[derive(Debug)]
pub struct Refused {
    pub code: u8,
    pub message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

/// The exit status of the server's refusal `reason`: none for one it doesn't name.
pub fn exit_code(reason: &str) -> Option<u8> {
    Some(match reason {
        "key_unknown" => EXIT_KEY_UNKNOWN,
        "key_revoked" => EXIT_KEY_REVOKED,
        "key_expired" => EXIT_KEY_EXPIRED,
        "key_full" => EXIT_KEY_FULL,
        "rate_limited" => EXIT_RATE_LIMITED,
        "hostname" => EXIT_HOSTNAME,
        "host_key" => EXIT_HOST_KEY,
        _ => return None,
    })
}

/// The target name `hostname` gives: its first part (up to the first `.`), lowercased, which must
/// be 1 to 63 letters, digits and dashes, starting with a letter or a digit, and not `sbx-…` (the
/// server's own rule, `salsa_control::client_keys::computer_name`).
pub fn computer_name(hostname: &str) -> Result<String, Refused> {
    let first = hostname.trim().split('.').next().unwrap_or_default();
    let name = first.to_ascii_lowercase();
    let ok = (1..=63).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with("sbx-")
        // A sign-in by Guacamole's encrypted JSON's targets'.
        && !name.starts_with("gj-");
    if !ok {
        return Err(Refused {
            code: EXIT_HOSTNAME,
            message: format!(
                "this computer's host name {hostname:?} can't name a target in Salsa: its first \
                 part, lowercased, must be 1 to 63 letters, digits and dashes, starting with a \
                 letter or a digit, and not sbx-… or gj-…; give it a name with --name NAME"
            ),
        });
    }
    Ok(name)
}

/// The pin of an OpenSSH public key's text (`ssh-ed25519 AAAA… comment`, as a `.pub` file
/// holds it): `SHA256:` and the unpadded base64 of the SHA-256 of its key blob, as `ssh-keygen
/// -lf` prints it.
pub fn host_key_pin(text: &str) -> Result<String> {
    let mut fields = text.split_whitespace();
    let (Some(kind), Some(blob)) = (fields.next(), fields.next()) else {
        bail!("it isn't an OpenSSH public key (TYPE BASE64 [COMMENT])");
    };
    let bytes = STANDARD
        .decode(blob)
        .with_context(|| format!("its {kind} key isn't base64"))?;
    // The blob starts with its type's name, as a string of its own.
    let named = bytes
        .get(..4)
        .map(|n| u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize)
        .and_then(|n| bytes.get(4..4 + n));
    if named != Some(kind.as_bytes()) {
        bail!("it isn't an OpenSSH public key: its blob isn't a {kind} key");
    }
    Ok(format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(Sha256::digest(&bytes))
    ))
}

/// Whether `pin` is a host key's pin: `SHA256:` and 43 base64 characters.
pub fn is_pin(pin: &str) -> bool {
    pin.strip_prefix("SHA256:").is_some_and(|b64| {
        b64.len() == 43
            && b64
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    })
}

/// `--host-key`: a pin, or the path of a `.pub` file whose pin it is.
pub fn host_key_of(given: &str) -> Result<String, Refused> {
    if is_pin(given) {
        return Ok(given.to_owned());
    }
    let refused = |why: String| Refused {
        code: EXIT_HOST_KEY,
        message: format!("--host-key {given}: {why}"),
    };
    let text = std::fs::read_to_string(given).map_err(|e| {
        refused(format!(
            "give the sshd's host key pin (SHA256:…) or its .pub file ({e})"
        ))
    })?;
    host_key_pin(&text).map_err(|e| refused(format!("{e:#}")))
}

/// Where the computer's sshd keeps its ed25519 host key's public half: `/etc/ssh`, or on Windows
/// OpenSSH's `%ProgramData%\ssh`.
pub fn default_host_key_file(windows: bool, program_data: Option<&str>) -> std::path::PathBuf {
    if windows {
        Path::new(program_data.unwrap_or(r"C:\ProgramData"))
            .join("ssh")
            .join("ssh_host_ed25519_key.pub")
    } else {
        Path::new("/etc/ssh").join("ssh_host_ed25519_key.pub")
    }
}

/// The pin of the sshd's own host key, when this computer has one that can be read.
pub fn default_host_key() -> Option<String> {
    let file = default_host_key_file(cfg!(windows), std::env::var("ProgramData").ok().as_deref());
    host_key_pin(&std::fs::read_to_string(file).ok()?).ok()
}

/// Adds the line `principal` to the `AuthorizedPrincipalsFile` `file` unless it has it (made, as
/// sshd reads it, when it isn't there). Whether it added it.
pub fn add_principal(file: &Path, principal: &str) -> Result<bool> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    if text.lines().any(|line| line.trim() == principal) {
        return Ok(false);
    }
    let mut out = text;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(principal);
    out.push('\n');
    std::fs::write(file, out).with_context(|| format!("writing {}", file.display()))?;
    Ok(true)
}

/// Whether the server's refusal `reason` passes, so that the same enrolment is sent again after
/// its `retry_after` ([`retry_wait`]): the key's rate, or a store that couldn't do it now.
pub fn passes(reason: &str) -> bool {
    matches!(reason, "rate_limited" | "store_away")
}

/// How long to wait before trying again a key's enrolment refused for its rate, `retry_after`
/// seconds asked, `waited` seconds waited so far of `budget`: its `retry_after` and up to half of
/// it more, drawn by `jitter` in `0.0..1.0`, so that the computers refused in one minute don't all
/// come back at once. `None` once the budget is spent.
pub fn retry_wait(retry_after: u64, waited: u64, budget: u64, jitter: f64) -> Option<u64> {
    let wait = retry_after
        .max(1)
        .saturating_add((retry_after as f64 * 0.5 * jitter.clamp(0.0, 1.0)) as u64);
    (waited.saturating_add(wait) <= budget).then_some(wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made with `ssh-keygen -t ed25519`; `ssh-keygen -lf` prints this pin for it.
    const PUB: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj ca";

    #[test]
    fn a_host_name_gives_its_target_s_name_or_is_refused_here() {
        for (hostname, name) in [
            ("pc-01", "pc-01"),
            ("PC-01.corp.example.com", "pc-01"),
            ("DESKTOP-7F3K2\r\n", "desktop-7f3k2"),
        ] {
            assert_eq!(computer_name(hostname).unwrap(), name, "{hostname:?}");
        }
        for bad in [
            "",
            "-pc",
            "pc_01",
            "sbx-1",
            "gj-1",
            "pc 1",
            &"a".repeat(64),
            ".x",
        ] {
            let refused = computer_name(bad).unwrap_err();
            assert_eq!(refused.code, EXIT_HOSTNAME, "{bad:?}");
            assert!(refused.message.contains("--name"), "{}", refused.message);
        }
    }

    #[test]
    fn each_refusal_has_its_own_exit_code() {
        let codes: Vec<u8> = [
            "key_unknown",
            "key_revoked",
            "key_expired",
            "key_full",
            "rate_limited",
            "hostname",
            "host_key",
        ]
        .iter()
        .map(|r| exit_code(r).unwrap())
        .collect();
        let mut distinct = codes.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 7);
        // None is a code the client has for something else: 1, usage's 2, removed 3, replaced 4.
        assert!(codes.iter().all(|c| *c >= 10));
        assert_eq!(exit_code("other"), None);
    }

    /// The key's rate and a busy store are waited out (a computer
    /// enrolled while the server's store was busy was told 500 and gave up); every other
    /// refusal ends the enrolment.
    #[test]
    fn a_rate_or_a_busy_store_is_waited_out_and_nothing_else() {
        assert!(passes("rate_limited"));
        assert!(passes("store_away"));
        for reason in [
            "key_unknown",
            "key_revoked",
            "key_expired",
            "key_full",
            "hostname",
            "host_key",
            "",
        ] {
            assert!(!passes(reason), "{reason:?}");
        }
    }

    #[test]
    fn a_host_key_s_pin_is_ssh_keygen_s() {
        let pin = host_key_pin(PUB).unwrap();
        assert!(is_pin(&pin), "{pin}");
        // The same key's fingerprint, as `ssh-keygen -lf` prints it (checked with OpenSSH 9).
        assert_eq!(pin, "SHA256:PdZW0c7ylv8TARSCQDxGf9au6fzwPeobHyfKJ/4RUZs");
        assert!(host_key_pin("ssh-ed25519").is_err());
        assert!(host_key_pin("ssh-ed25519 !!!").is_err());
        assert!(
            host_key_pin(
                "ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj"
            )
            .is_err()
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("k.pub");
        std::fs::write(&file, format!("{PUB}\n")).unwrap();
        assert_eq!(host_key_of(file.to_str().unwrap()).unwrap(), pin);
        assert_eq!(host_key_of(&pin).unwrap(), pin);
        let missing = host_key_of("/nonexistent/k.pub").unwrap_err();
        assert_eq!(missing.code, EXIT_HOST_KEY);
    }

    #[test]
    fn the_sshd_s_own_key_is_where_each_system_keeps_it() {
        assert_eq!(
            default_host_key_file(false, None),
            Path::new("/etc/ssh/ssh_host_ed25519_key.pub")
        );
        let windows = default_host_key_file(true, Some(r"D:\ProgramData"));
        assert!(windows.starts_with(r"D:\ProgramData"));
        assert!(windows.ends_with("ssh_host_ed25519_key.pub"));
        assert!(default_host_key_file(true, None).starts_with(r"C:\ProgramData"));
    }

    #[test]
    fn a_principal_is_added_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("principals");
        assert!(add_principal(&file, "pc-1-shell/ops").unwrap());
        assert!(!add_principal(&file, "pc-1-shell/ops").unwrap());
        std::fs::write(&file, "other/ops").unwrap();
        assert!(add_principal(&file, "pc-1-shell/ops").unwrap());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "other/ops\npc-1-shell/ops\n"
        );
    }

    #[test]
    fn a_key_s_rate_is_waited_out_within_the_budget() {
        assert_eq!(retry_wait(10, 0, 300, 0.0), Some(10));
        assert_eq!(retry_wait(10, 0, 300, 1.0), Some(15));
        assert_eq!(retry_wait(0, 0, 300, 0.0), Some(1));
        assert_eq!(retry_wait(40, 280, 300, 0.0), None);
        assert_eq!(
            retry_wait(10, 0, 0, 0.0),
            None,
            "--wait 0 waits for nothing"
        );
        // Whatever the server asks, the wait is within the budget, and nothing overflows.
        assert_eq!(retry_wait(u64::MAX, 0, 300, 1.0), None);
        assert_eq!(retry_wait(10, u64::MAX - 5, u64::MAX - 1, 0.0), None);
    }
}
