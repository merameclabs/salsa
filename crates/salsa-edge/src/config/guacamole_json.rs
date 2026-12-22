//! `[guacamole_json]`: sign-ins by Guacamole's encrypted JSON, login mode
//! only.
//!
//! ```toml
//! [guacamole_json]
//! secret_key_file = "guacamole-json-key"  # 32 hex digits, as Guacamole's json-secret-key;
//!                                         # relative to the config; no group or other access
//! trusted_networks = ["10.0.0.0/8"]       # optional: where a blob may be posted from; absent,
//!                                         # anywhere, as Guacamole's json-trusted-networks
//! domains = ["*.hosts.example.com"]       # where its connections may go, as [sandboxes]' are
//! cidrs = ["10.20.0.0/16"]                # for a sandbox; with neither, nowhere
//! allow_no_expiry = false                 # optional: take a blob with no expires
//! ```
//!
//! The dialer reads `domains` and `cidrs` alone: it holds no secret.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use salsa_control::guacamole::json::Key;

use super::Mode;
use crate::dialer::allow::{Cidr, Sandboxes};

/// `[guacamole_json]`, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuacamoleJson {
    /// The key, read from `secret_key_file`; `None` in the dialer's parse.
    pub key: Option<SharedKey>,
    /// Where a blob may be posted from; empty for anywhere.
    pub trusted_networks: Vec<Cidr>,
    /// Where its connections may go: `domains` and `cidrs`, by `[sandboxes]`' four rules.
    pub destinations: Sandboxes,
    pub allow_no_expiry: bool,
}

/// The key: compared by where it was read, never shown.
#[derive(Clone)]
pub struct SharedKey(pub Arc<Key>);

impl PartialEq for SharedKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SharedKey {}

impl std::fmt::Debug for SharedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SharedKey({})", self.0.id())
    }
}

impl GuacamoleJson {
    /// Whether `address` may post a blob.
    pub fn trusts(&self, address: std::net::IpAddr) -> bool {
        self.trusted_networks.is_empty()
            || self.trusted_networks.iter().any(|c| c.contains(address))
    }
}

/// `[guacamole_json]`: `None` without the table. With `read` (not the dialer's parse), its key
/// file is read, as `[oidc]`'s secret is: no group or other access.
pub(crate) fn parse(
    table: Option<toml::Table>,
    resolve: &dyn Fn(PathBuf) -> PathBuf,
    mode: Option<Mode>,
) -> Result<Option<GuacamoleJson>> {
    let Some(table) = table else {
        return Ok(None);
    };
    if mode == Some(Mode::Dev) {
        bail!("[guacamole_json] signs people in: it needs login mode, not --dev");
    }
    let mut key_file = None;
    let mut out = GuacamoleJson {
        key: None,
        trusted_networks: Vec::new(),
        destinations: Sandboxes::default(),
        allow_no_expiry: false,
    };
    for (name, value) in table {
        match name.as_str() {
            "secret_key_file" => match value.as_str() {
                Some(path) if !path.is_empty() => key_file = Some(PathBuf::from(path)),
                _ => bail!("[guacamole_json] secret_key_file must be a path"),
            },
            "trusted_networks" => {
                // The same rules as a list of CIDRs, kept apart from the destinations'.
                let mut nets = Sandboxes::default();
                nets.push_list("[guacamole_json] trusted_networks:", "cidrs", &value)
                    .map_err(|e| {
                        anyhow!(
                            "{}",
                            format!("{e:#}").replace(
                                "[guacamole_json] trusted_networks: cidrs",
                                "[guacamole_json] trusted_networks"
                            )
                        )
                    })?;
                out.trusted_networks = nets.cidrs;
            }
            "domains" | "cidrs" => out
                .destinations
                .push_list("[guacamole_json]", &name, &value)?,
            "allow_no_expiry" => match value.as_bool() {
                Some(b) => out.allow_no_expiry = b,
                None => bail!("[guacamole_json] allow_no_expiry must be true or false"),
            },
            other => bail!(
                "[guacamole_json] has no key {other}: it takes secret_key_file, \
                 trusted_networks, domains, cidrs and allow_no_expiry"
            ),
        }
    }
    let Some(key_file) = key_file else {
        bail!(
            "[guacamole_json] needs secret_key_file: the file that holds the key's 32 hex digits"
        );
    };
    if mode.is_some() {
        let path = resolve(key_file);
        let secret = salsa_control::oidc::read_client_secret(&path).map_err(|e| {
            anyhow!(
                "{}",
                e.replace(
                    "[oidc] client_secret_file",
                    "[guacamole_json] secret_key_file"
                )
            )
        })?;
        let text = std::str::from_utf8(secret.expose()).map_err(|_| {
            anyhow!(
                "[guacamole_json] secret_key_file {}: not text",
                path.display()
            )
        })?;
        let key = Key::from_hex(text)
            .map_err(|e| anyhow!("[guacamole_json] secret_key_file {}: {e}", path.display()))?;
        out.key = Some(SharedKey(Arc::new(key)));
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::super::{Config, Mode};

    /// `[guacamole_json]`: its key read from its file as `[oidc]`'s secret is, its lists checked
    /// as `[sandboxes]`' are, login mode's alone; the dialer reads its lists and no file.
    #[test]
    fn the_table_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, "4c0b569e4c96df157eee1b65dd0e4d41\n").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let parse = |mode: Option<Mode>, table: &str| {
            let text = format!("[guacamole_json]\n{table}");
            match mode {
                Some(mode) => Config::parse_mode(&text, dir.path(), mode),
                None => Config::parse_with(&text, dir.path(), None),
            }
            .map_err(|e| format!("{e:#}"))
        };
        let good = "secret_key_file = \"key\"\ntrusted_networks = [\"192.0.2.0/24\"]\n\
                    domains = [\"*.hosts.example\"]\ncidrs = [\"10.0.0.0/8\"]\n";
        let c = parse(Some(Mode::Login), good).unwrap();
        let j = c.guacamole_json.unwrap();
        assert!(j.key.is_some());
        assert_eq!(j.trusted_networks[0].to_string(), "192.0.2.0/24");
        assert!(j.trusts("192.0.2.9".parse().unwrap()));
        assert!(!j.trusts("198.51.100.1".parse().unwrap()));
        assert_eq!(j.destinations.domains, ["*.hosts.example"]);
        assert!(!j.allow_no_expiry);
        // Without trusted_networks, any address.
        let any = parse(
            Some(Mode::Login),
            "secret_key_file = \"key\"\nallow_no_expiry = true\n",
        )
        .unwrap()
        .guacamole_json
        .unwrap();
        assert!(any.trusts("198.51.100.1".parse().unwrap()) && any.allow_no_expiry);
        assert!(!any.destinations.allows_any());
        // The dialer's parse reads no file.
        let dialer = parse(
            None,
            "secret_key_file = \"nowhere\"\ncidrs = [\"10.0.0.0/8\"]\n",
        )
        .unwrap()
        .guacamole_json
        .unwrap();
        assert!(dialer.key.is_none());
        assert_eq!(dialer.destinations.cidrs.len(), 1);
        // Each mistake, by name.
        std::fs::write(dir.path().join("short"), "4c0b\n").unwrap();
        std::fs::set_permissions(
            dir.path().join("short"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("open"),
            "4c0b569e4c96df157eee1b65dd0e4d41\n",
        )
        .unwrap();
        std::fs::set_permissions(
            dir.path().join("open"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        for (mode, table, want) in [
            (Some(Mode::Dev), good, "needs login mode"),
            (Some(Mode::Login), "cidrs = []\n", "needs secret_key_file"),
            (
                Some(Mode::Login),
                "secret_key_file = \"short\"\n",
                "32 hex digits",
            ),
            (
                Some(Mode::Login),
                "secret_key_file = \"open\"\n",
                "chmod 600",
            ),
            (
                Some(Mode::Login),
                "secret_key_file = \"missing\"\n",
                "secret_key_file",
            ),
            (
                Some(Mode::Login),
                "secret_key_file = \"key\"\ntrusted_networks = [\"10.0.0.1/8\"]\n",
                "[guacamole_json] trusted_networks: \"10.0.0.1/8\": its host bits",
            ),
            (
                Some(Mode::Login),
                "secret_key_file = \"key\"\ndomains = [\"*.App\"]\n",
                "[guacamole_json] domains: \"*.App\"",
            ),
            (
                Some(Mode::Login),
                "secret_key_file = \"key\"\nallow_no_expiry = 1\n",
                "true or false",
            ),
            (
                Some(Mode::Login),
                "secret_key_file = \"key\"\nusers = 1\n",
                "has no key users",
            ),
        ] {
            let e = parse(mode, table).unwrap_err();
            assert!(e.contains(want), "{table}: {e}");
        }
    }
}
