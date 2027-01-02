//! The target inventory: the targets and their roles, in the store.
//!
//! - `salsa target` adds, replaces and removes targets (`source = 'cli'`), and so does the admin
//!   API (`source = 'api'`).
//! - In `--dev`, the edge provisions the config's `[[target]]` tables (`source = 'config'`).
//! - An agent registers its sandbox targets (`source = 'agent'`), and a sign-in by Guacamole's
//!   encrypted JSON brings its connections (`source = 'guacamole_json'`).
//! - The edge reads it for every request, and the dialer for every `Dial`.
//!
//! A target's terminal policy lives in its row: there is no inventory-wide default. Its host trust
//! is exactly one of a pin (`host_key_sha256`) and a host CA (`host_ca`); the other column is the
//! empty string. A target holds no key: sessions log in with certificates,
//! and with the vault secret its `password_ref` names, if any (the empty
//! string stands for none in its row).
//!
//! A `vnc` target is a row of kind `vnc` whose `user` is the user Apple
//! Remote Desktop or VeNCrypt's Plain sends (`''` for none), and whose server's TLS certificate,
//! for VeNCrypt, is trusted by at most one of `host_key_sha256`, its pin, as an rdp target's, and
//! `host_ca`, its CA's PEM or `webpki` (`''` for none). Its other SSH columns hold their defaults,
//! unused, and its `password_ref` names the vault secret for VNC authentication.
//!
//! An `rdp` target is a row of kind `rdp` whose `user` holds its user as
//! given, `host_key_sha256` the SHA-256 of its server's TLS certificate (64 lowercase hex digits),
//! `host_ca` `''`, and `password_ref` the vault secret for its password. Its other SSH columns
//! hold their defaults, unused.
//!
//! An ssh or vnc target may be reached over WebSocket ([`WebSocket`], the
//! `ws_*` columns): its `host` and `port` are its URL's, which the dialer dials as any target's.
//! An agent's sandbox target ([`Sandbox`], `source = 'agent'`) has an `owner` and an `expires_at`;
//! every other row has `''` and 0.
//!
//! An rdp target also has a login ([`RdpLogin`], the seven `rdp_*`
//! columns): Kerberos unless it opts in to NTLM, the vault's credentials or the person's who opens
//! it, and Restricted Admin or delegation. A prompt target's `user` and `password_ref` are `''`.
//! An ssh or vnc row holds the defaults, unused.

use crate::db::{OptionalExtension, Value, params};
use anyhow::{Context as _, Result};
use salsa_ipc::keys::{Precondition, Unbound};
use salsa_ipc::{ClipboardPolicy, HostTrust, SshTarget, TerminalPolicy};
use serde::Deserialize;

use crate::Principal;
use crate::rdp_login::{Credentials, Field, Style, refuse_vault_fields};
pub use crate::rdp_login::{RdpLogin, RdpLoginInput, Refusal};
use crate::rdp_session_hosts::SessionHost;
use crate::store::Store;
use crate::validate;

/// A target someone may use, as the lists of the targets they may use show it
/// ([`Store::usable_targets_shown`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsableTarget {
    pub name: String,
    pub kind: TargetKind,
    /// Its host, which whoever may use it sees beside its name, as Guacamole shows a
    /// connection's: a TCP address's host, or a WebSocket URL's (never its
    /// path or query); none for a computer reached through a Salsa client, which has no address.
    pub host: Option<String>,
    /// The folder it is in.
    pub group: Option<String>,
}

/// A page of a list of targets, as the API asks for one (`GET /targets`, `GET /admin/targets`):
/// the targets whose name holds `q` (ASCII case aside) and of `kind`, after the name `after` in
/// byte order, at most `limit`. The filter, the search and the order are SQL, so a page is read
/// by the names' index (or `targets_kind`'s) and is at most `limit` rows from the store, whatever
/// the inventory's size.
///
/// With `group`, only the targets in that folder, read by the folder's index
/// (`target_group_members_path`) in the names' order; with `deep` too, those in its subfolders
/// as well.
///
/// With `role`, only the targets that admit that role: the names'
/// index walked, each target's role looked up by its key, as a search does.
#[derive(Debug, Clone, Copy, Default)]
pub struct TargetQuery<'a> {
    pub q: Option<&'a str>,
    pub kind: Option<TargetKind>,
    pub after: Option<&'a str>,
    pub limit: usize,
    pub group: Option<&'a str>,
    pub deep: bool,
    pub role: Option<&'a str>,
}

impl TargetQuery<'_> {
    /// Whether the page is read by its folder's index: a folder's own targets.
    fn by_folder(&self) -> bool {
        self.group.is_some() && !self.deep
    }

    /// The statement's `FROM`: the targets `t`, or a folder's members `tm` and their targets.
    fn from(&self) -> &'static str {
        if self.by_folder() {
            "target_group_members tm JOIN targets t ON t.name = tm.target"
        } else {
            "targets t"
        }
    }

    /// The column the page is in the order of, which a cursor's name is after.
    fn order_column(&self) -> &'static str {
        if self.by_folder() {
            "tm.target"
        } else {
            "t.name"
        }
    }

    /// Appends the query's conditions on target `t` to `sql`, and their values to `args`,
    /// numbered after those it holds.
    fn push_filters(&self, sql: &mut String, args: &mut Vec<Value>) {
        let order = self.order_column();
        let mut arg = |text: &str, value: Value| {
            args.push(value);
            sql.push_str(&text.replace('?', &format!("?{}", args.len())));
        };
        match self.group {
            Some(group) if self.deep => arg(
                &format!(
                    " AND EXISTS (SELECT 1 FROM target_group_members tm \
                     WHERE tm.target = t.name AND {})",
                    crate::groups::at_or_under("tm.path", "?")
                ),
                group.into(),
            ),
            Some(group) => arg(" AND tm.path = ?", group.into()),
            None => {}
        }
        if let Some(kind) = self.kind {
            arg(" AND t.kind = ?", kind.as_str().into());
        }
        if let Some(role) = self.role {
            arg(
                " AND EXISTS (SELECT 1 FROM target_roles tr WHERE tr.target = t.name AND tr.role = ?)",
                role.into(),
            );
        }
        if let Some(q) = self.q {
            arg(
                " AND t.name LIKE ? ESCAPE '\\'",
                crate::people::like(q).into(),
            );
        }
        if let Some(after) = self.after {
            arg(&format!(" AND {order} > ?"), after.into());
        }
    }

    /// The statement's `ORDER BY`.
    fn order_sql(&self) -> String {
        format!(" ORDER BY {}", self.order_column())
    }

    /// The statement's `LIMIT`, its value appended to `args`.
    fn limit_sql(&self, args: &mut Vec<Value>) -> String {
        args.push(Value::Integer(self.limit.min(i64::MAX as usize) as i64));
        format!(" LIMIT ?{}", args.len())
    }
}

/// One target. Whoever may use it is shown only what [`UsableTarget`] holds; an admin reads all
/// of it ([`crate::settings::document`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub kind: TargetKind,
    /// The target's address. For an ssh target also its user and host trust; a vnc target's has
    /// an empty user and an empty pin, which no host key matches; an rdp target's has its user as
    /// given and its certificate pin as 64 hex digits, which no host key matches either: only ssh
    /// targets open SSH sessions.
    pub ssh: SshTarget,
    /// The side-effect policy: the target's `osc52` and `osc8_schemes`.
    pub terminal: TerminalPolicy,
    /// The SSH channels an agent session may hold open at once on its connection: the target
    /// sshd's `MaxSessions`. Terminal sessions ignore it.
    pub max_sessions: u16,
    /// The target's sudo, for agent sessions' sudo jobs. Terminal sessions ignore it.
    pub sudo_path: String,
    /// The vault secret that holds the target account's password, tried after the certificate;
    /// for a vnc target, the VNC password.
    pub password_ref: Option<String>,
    /// Its tags, which policies read: sorted, once each.
    pub tags: Vec<String>,
    /// A vnc or rdp target's clipboard policy: which directions carry
    /// text, and the most bytes of one transfer. An ssh target's holds the default, unused.
    pub clipboard: ClipboardPolicy,
    /// An rdp target's login. Another kind's holds the default, unused.
    pub rdp: RdpLogin,
    /// An ssh or vnc target reached over WebSocket: RFB or SSH inside it.
    pub websocket: Option<WebSocket>,
    /// An agent's sandbox target: its owner and its end.
    pub sandbox: Option<Sandbox>,
    /// A vnc target reached through the Salsa client on the computer itself:
    /// the client dials out to the edge, and the dialer gets the target's stream from the edge
    /// rather than connecting to an address. Its `ssh.host` is empty and its port 0. A row of
    /// `clients` marks it ([`crate::salsa_client`]). Or an ssh target reached through such a
    /// target's client: its `ssh.host` names that vnc target, the computer's,
    /// and its port is 0; the client relays the computer's own sshd. A row of `client_shells`
    /// marks it. [`Target::client_computer`] tells the two apart.
    pub client: bool,
    /// Which directions a person's sessions may move files in, whatever way they go.
    pub files: Files,
    /// An rdp or vnc target's files connection: the ssh target of the inventory whose SFTP moves
    /// its files. `None` for none, and for an ssh target, which has its own.
    pub files_via: Option<String>,
    /// An rdp target's class: whether a person's passthrough session runs its
    /// adapter alone. Another kind's holds the default, unused.
    pub rdp_class: RdpClass,
    /// An rdp target's session hosts: the target is an RDS broker, and its
    /// redirect is followed only to one of these. Empty for none, and for another kind.
    pub rdp_session_hosts: Vec<crate::rdp_session_hosts::SessionHost>,
    /// An rdp target's sound: whether a person's session takes the host's.
    /// Another kind's holds the default, unused.
    pub rdp_audio: RdpAudio,
}

/// An rdp target's class: kept in the store's `target_rdp_class`, whose row a target has only
/// when it is `Lean`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RdpClass {
    /// Every session runs `salsa frame` and `salsa encode`. The default.
    #[default]
    Full,
    /// A person's session whose `Open` asks for passthrough runs its adapter alone: no server
    /// pixel work, and only its opener views it. It lingers when the opener's connection drops,
    /// and the opener may resume it. Agents' sessions are `Full` whatever the target's.
    Lean,
}

impl RdpClass {
    /// The classes, as the CLI, the config and the API name them.
    pub const NAMES: [&'static str; 2] = ["full", "lean"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "full" => Some(Self::Full),
            "lean" => Some(Self::Lean),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Lean => "lean",
        }
    }
}

/// An rdp target's sound: Guacamole's `disable-audio`. Kept in the store's
/// `target_rdp_audio_off`, whose row a target has only when it is `Off`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RdpAudio {
    /// A person's session plays the host's sound. The default.
    #[default]
    On,
    /// No session takes the host's sound: the adapter joins no RDPSND channel, so whoever opens
    /// it hears nothing, whatever their Mute.
    Off,
}

impl RdpAudio {
    /// The settings, as the CLI, the config and the API name them.
    pub const NAMES: [&'static str; 2] = ["on", "off"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// Which file transfers a person may make in a target's sessions: Guacamole's
/// `sftp-disable-upload` and `sftp-disable-download`, as one setting. Kept in the store's
/// `target_files`. An ssh target has a row there only when it isn't `Both`. A desktop target
/// always has one, but for those written before they had the setting: no row follows the
/// clipboard's directions ([`Files::following`]), as an admin who closed a target's clipboard
/// didn't mean to open its files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Files {
    #[default]
    Both,
    Upload,
    Download,
    Off,
}

impl Files {
    /// The modes, as the CLI, the config and the API name them.
    pub const MODES: [&'static str; 4] = ["both", "upload", "download", "off"];

    pub fn from_mode(mode: &str) -> Option<Self> {
        Some(match mode {
            "both" => Self::Both,
            "upload" => Self::Upload,
            "download" => Self::Download,
            "off" => Self::Off,
            _ => return None,
        })
    }

    pub fn mode(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Off => "off",
        }
    }

    /// A desktop target's when nothing says otherwise: the directions its clipboard has.
    pub fn following(clipboard: &ClipboardPolicy) -> Self {
        match (clipboard.to_remote, clipboard.from_remote) {
            (true, true) => Self::Both,
            (true, false) => Self::Upload,
            (false, true) => Self::Download,
            (false, false) => Self::Off,
        }
    }

    /// The mode given as the field `label`, or its refusal.
    pub fn check(label: &str, mode: &str) -> Result<Self, String> {
        Self::from_mode(mode).ok_or_else(|| {
            format!(
                "{label} must be one of {}; got {mode:?}",
                Self::MODES.join(", ")
            )
        })
    }

    /// Whether a person may upload a file to the target.
    pub fn uploads(self) -> bool {
        matches!(self, Self::Both | Self::Upload)
    }

    /// Whether a person may download a file from the target.
    pub fn downloads(self) -> bool {
        matches!(self, Self::Both | Self::Download)
    }
}

/// A WebSocket target's transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSocket {
    /// `wss://HOST[:PORT]PATH[?QUERY]`, as [`salsa_ipc::ws::WsUrl::url`] prints it.
    pub url: String,
    /// Its headers, in the order given.
    pub headers: Vec<HeaderRef>,
    /// The server certificate's SHA-256 (64 lowercase hex digits); `None` trusts the web PKI and
    /// the URL's host name.
    pub cert_sha256: Option<String>,
}

/// One of a WebSocket target's headers: its name and where its value comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderRef {
    pub name: String,
    /// The vault secret that holds its value; `None` for a value the edge holds in memory (an
    /// agent's sandbox target's, given at registration).
    pub secret: Option<String>,
}

/// An agent's sandbox target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    /// The principal that registered it: `dev`, `sp-…` or `mc-…/for:u-…`.
    pub owner: String,
    /// When it ends, in unix seconds.
    pub expires_at: i64,
}

/// Which sandbox target a removal takes: [`Store::remove_sandbox_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxRow {
    /// The one of that name, whoever's: a restart's.
    Any,
    /// The one of that name if this principal owns it: its owner's removal.
    Owners(String),
    /// That registration alone (its owner and `expires_at`): an expiry, and the end of the
    /// session it was opened for. The name registered again since, by anyone, is another.
    Exactly(Sandbox),
}

/// The prefix of agents' sandbox targets' names: no other target may take
/// it.
pub const SANDBOX_PREFIX: &str = "sbx-";

/// The refusal of a name with [`SANDBOX_PREFIX`] for a CLI or config target.
pub const SANDBOX_NAME_RESERVED: &str = "names that start sbx- are agents' sandbox targets";

/// The refusal of an ssh or rdp target enrolled by a Salsa client of its own:
/// a client enrols a vnc target, and an ssh target reaches the same computer through that one.
pub const CLIENT_VNC_ONLY: &str = "a Salsa client enrols a vnc target alone: an ssh target \
    reaches its computer through that vnc target's client";

/// The refusal of a host CA for an ssh target reached through a Salsa client:
/// it has no host name for a host certificate to name.
pub const CLIENT_SHELL_PIN_ONLY: &str = "an ssh target reached through a Salsa client is \
    trusted by its host key's pin: it has no host name for a host certificate to name";

/// Why a Proxmox console's ssh target takes no field of an SSH account: its terminal is the
/// guest's console, over the Proxmox API's `termproxy`.
pub const PROXMOX_NO_SSH: &str = "a Proxmox console's terminal is the guest's own console, with \
    no SSH in it";

/// A vnc target that is a Proxmox console: a VM's, whose VNC password is its ticket's. `url` and
/// `password_ref` name those fields.
pub fn check_proxmox_desktop(
    url: &str,
    password_ref: &str,
    console: &salsa_ipc::ws::ProxmoxConsole,
    has_password_ref: bool,
) -> Result<(), String> {
    if console.guest == salsa_ipc::ws::ProxmoxGuest::Lxc {
        return Err(format!(
            "{url} is a Proxmox container's console, which opens as a terminal: make it an ssh \
             target (Proxmox serves a container's screen over VNC with a sign-in Salsa doesn't \
             speak)"
        ));
    }
    if has_password_ref {
        return Err(format!(
            "{password_ref} is for a VNC server's own password: a Proxmox console's is the \
             ticket Salsa asks the Proxmox API for at each open"
        ));
    }
    Ok(())
}

/// A vnc target's trust in its VNC server's certificate, for VeNCrypt, each field named by its
/// label: its pin, its CA (PEM or [`validate::WEB_PKI`]), or neither (an empty pin); never both.
pub fn check_vnc_cert(
    (pin_label, pin): (&str, Option<&str>),
    (ca_label, ca): (&str, Option<&str>),
) -> Result<HostTrust, String> {
    match (pin, ca) {
        (Some(_), Some(_)) => Err(format!(
            "{ca_label} is in place of {pin_label}: give one, not both (the VNC server's \
             certificate is trusted by its pin or by its CA)"
        )),
        (Some(pin), None) => Ok(HostTrust::Pin(validate::check_cert_sha256(pin_label, pin)?)),
        (None, Some(ca)) => Ok(HostTrust::Ca(validate::check_cert_ca(ca_label, ca)?)),
        (None, None) => Ok(HostTrust::Pin(String::new())),
    }
}

/// The refusal of an rdp target with a URL.
pub const RDP_NOT_WEBSOCKET: &str = "an rdp target can't be reached over WebSocket";

impl WebSocket {
    /// Checks a CLI or config target's WebSocket fields, with `label` naming
    /// each field: the URL parsed and the transport. Each header's value is a vault secret ref.
    pub fn check(
        label: impl Fn(&str) -> String,
        url: &str,
        headers: &[(String, String)],
        cert_sha256: Option<&str>,
    ) -> Result<(salsa_ipc::ws::WsUrl, WebSocket), String> {
        let parsed = salsa_ipc::ws::parse_wss(url).map_err(|e| format!("{}: {e}", label("url")))?;
        salsa_ipc::ws::ProxmoxConsole::of_target(&parsed)
            .map_err(|e| format!("{}: {e}", label("url")))?;
        let header_label = label("headers");
        salsa_ipc::ws::check_header_names(&header_label, headers.iter().map(|(n, _)| n.as_str()))?;
        for (name, secret) in headers {
            validate::check_password_ref(
                &format!("{header_label}: {name}'s value"),
                Some(secret),
                &format!("{secret:?}"),
            )?;
        }
        let cert_sha256 = cert_sha256
            .map(|pin| validate::check_cert_sha256(&label("cert_sha256"), pin))
            .transpose()?;
        let websocket = WebSocket {
            url: parsed.url(),
            headers: headers
                .iter()
                .map(|(name, secret)| HeaderRef {
                    name: name.clone(),
                    secret: Some(secret.clone()),
                })
                .collect(),
            cert_sha256,
        };
        Ok((parsed, websocket))
    }

    /// The Proxmox VE console the URL names, if it is a guest's `vncwebsocket`
    /// ([`salsa_ipc::ws::ProxmoxConsole`]): the adapter asks the API for its ticket at each open.
    pub fn proxmox_console(&self) -> Option<salsa_ipc::ws::ProxmoxConsole> {
        let url = salsa_ipc::ws::parse_wss(&self.url).ok()?;
        salsa_ipc::ws::ProxmoxConsole::of(&url)
    }

    /// The headers as `ws_headers` stores them: `[{"name", "secret"}]`, `''` for a held value.
    fn headers_json(&self) -> String {
        serde_json::Value::Array(
            self.headers
                .iter()
                .map(|h| {
                    serde_json::json!({"name": h.name, "secret": h.secret.as_deref().unwrap_or("")})
                })
                .collect(),
        )
        .to_string()
    }

    /// The headers from `ws_headers`.
    fn headers_of(json: &str) -> Option<Vec<HeaderRef>> {
        #[derive(Deserialize)]
        struct Stored {
            name: String,
            secret: String,
        }
        let stored: Vec<Stored> = serde_json::from_str(json).ok()?;
        Some(
            stored
                .into_iter()
                .map(|h| HeaderRef {
                    name: h.name,
                    secret: Some(h.secret).filter(|s| !s.is_empty()),
                })
                .collect(),
        )
    }
}

/// A CLI or config target's name: not one of agents' sandbox names, nor of a JSON sign-in's
/// targets.
pub fn check_not_sandbox_name(name: &str) -> Result<(), String> {
    if name.starts_with(SANDBOX_PREFIX) {
        return Err(SANDBOX_NAME_RESERVED.into());
    }
    if name.starts_with(crate::guacamole::json::TARGET_PREFIX) {
        return Err(GUACAMOLE_JSON_NAME_RESERVED.into());
    }
    Ok(())
}

/// The refusal of a name with [`crate::guacamole::json::TARGET_PREFIX`] for a CLI or config
/// target.
pub const GUACAMOLE_JSON_NAME_RESERVED: &str =
    "names that start gj- are the targets of sign-ins by Guacamole's encrypted JSON";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Ssh,
    /// A VNC desktop.
    Vnc,
    /// An RDP desktop.
    Rdp,
}

impl TargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Vnc => "vnc",
            Self::Rdp => "rdp",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ssh" => Some(Self::Ssh),
            "vnc" => Some(Self::Vnc),
            "rdp" => Some(Self::Rdp),
            _ => None,
        }
    }
}

/// A vnc target's address: no user, and an empty pin.
fn vnc_address(host: String, port: u16) -> SshTarget {
    SshTarget {
        host,
        port,
        user: String::new(),
        host_trust: HostTrust::Pin(String::new()),
    }
}

/// Who added a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `salsa target add`.
    Cli,
    /// `--dev`'s config file.
    Config,
    /// An agent's registration.
    Agent,
    /// The admin API: `admin_target_put`.
    Api,
    /// A connection of a sign-in by Guacamole's encrypted JSON.
    GuacamoleJson,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Config => "config",
            Self::Agent => "agent",
            Self::Api => "api",
            Self::GuacamoleJson => "guacamole_json",
        }
    }
}

/// A target as the inventory holds it: with its roles (sorted), its folder and its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub target: Target,
    pub roles: Vec<String>,
    /// The folder it is in, whose roles it inherits with its parents'.
    pub group: Option<String>,
    pub source: Source,
}

/// `osc52`: whether OSC 52 writes reach the controller's clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Osc52 {
    Deny,
    AllowWrite,
}

impl Osc52 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::AllowWrite => "allow-write",
        }
    }

    pub fn of(policy: &TerminalPolicy) -> Self {
        if policy.clipboard_write {
            Self::AllowWrite
        } else {
            Self::Deny
        }
    }
}

/// A target's fields as `salsa target add` takes them, before the checks.
#[derive(Debug, Clone)]
pub struct TargetInput {
    pub name: String,
    /// `--kind`: `ssh` unless given.
    pub kind: TargetKind,
    /// `--host` and `--port`: required unless `--url` is given, refused with it.
    pub host: Option<String>,
    pub port: Option<i64>,
    /// `--url`: an ssh or vnc target's `wss://` URL.
    pub url: Option<String>,
    /// `--client`: a vnc target reached through the Salsa client, with no
    /// `--host`, `--port` or `--url`.
    pub client: bool,
    /// `--client-of`: an ssh target reached through the Salsa client of that vnc target, the
    /// computer's, with no `--host`, `--port` or `--url`.
    pub client_of: Option<String>,
    /// `--header NAME=REF`, as given: a `--url` target's headers, each value a vault secret ref.
    pub headers: Vec<String>,
    pub user: String,
    /// `--host-key`: the host key's pin.
    pub host_key_sha256: Option<String>,
    /// `--host-ca`: the text of the file that holds the host CA's public key.
    pub host_ca: Option<String>,
    pub max_sessions: Option<i64>,
    pub sudo_path: Option<String>,
    /// `--password-ref`: a vault secret's name.
    pub password_ref: Option<String>,
    pub osc52: Option<Osc52>,
    /// Replaces the default list when given.
    pub osc8_schemes: Option<Vec<String>>,
    pub roles: Vec<String>,
    /// `--tag`.
    pub tags: Vec<String>,
    /// `--cert-sha256`: an rdp target's certificate pin, a vnc target's for VeNCrypt, or
    /// a `--url` target's.
    pub cert_sha256: Option<String>,
    /// `--cert-ca`: the text of the file that holds a vnc target's CA for VeNCrypt, or `webpki`.
    pub cert_ca: Option<String>,
    /// `--clipboard`: a vnc or rdp target's policy, one of [`ClipboardPolicy::MODES`].
    pub clipboard: Option<String>,
    /// `--clipboard-max-bytes`: 1 to 1,048,576.
    pub clipboard_max_bytes: Option<i64>,
    /// `--clipboard-formats`: the formats that cross (the rich clipboard), one of
    /// [`ClipboardPolicy::FORMAT_SETS`].
    pub clipboard_formats: Option<String>,
    /// `--clipboard-max-image-bytes`: 1 to 8,388,608.
    pub clipboard_max_image_bytes: Option<i64>,
    /// `--files`: a target's file transfers for people, one of [`Files::MODES`].
    pub files: Option<String>,
    /// `--files-via`: the ssh target whose SFTP moves a vnc or rdp target's files.
    pub files_via: Option<String>,
    /// `--class`: an rdp target's class, one of [`RdpClass::NAMES`].
    pub class: Option<String>,
    /// `--audio`: an rdp target's sound, one of [`RdpAudio::NAMES`].
    pub audio: Option<String>,
    /// `--session-host`: an rdp target's session hosts behind its broker, each
    /// `HOST[:PORT]=SHA256`.
    pub session_hosts: Vec<String>,
    /// An rdp target's login flags: `--auth`, `--realm`, `--kdc`, `--kdc-cert-sha256`,
    /// `--spn-host`, `--credentials` and `--logon`.
    pub rdp_login: RdpLoginInput,
    /// `--group`: the folder it is in, made if it isn't there.
    pub group: Option<String>,
}

/// The CLI flags each field's message names.
pub mod flag {
    pub const HOST: &str = "--host";
    pub const PORT: &str = "--port";
    pub const USER: &str = "--user";
    pub const HOST_KEY: &str = "--host-key";
    pub const HOST_CA: &str = "--host-ca";
    pub const MAX_SESSIONS: &str = "--max-sessions";
    pub const SUDO_PATH: &str = "--sudo-path";
    pub const PASSWORD_REF: &str = "--password-ref";
    pub const OSC8_SCHEME: &str = "--osc8-scheme";
    pub const OSC52: &str = "--osc52";
    pub const ROLE: &str = "--role";
    pub const TAG: &str = "--tag";
    pub const CERT_SHA256: &str = "--cert-sha256";
    pub const CERT_CA: &str = "--cert-ca";
    pub const CLIPBOARD: &str = "--clipboard";
    pub const CLIPBOARD_MAX_BYTES: &str = "--clipboard-max-bytes";
    pub const CLIPBOARD_FORMATS: &str = "--clipboard-formats";
    pub const CLIPBOARD_MAX_IMAGE_BYTES: &str = "--clipboard-max-image-bytes";
    pub const FILES: &str = "--files";
    pub const FILES_VIA: &str = "--files-via";
    pub const CLASS: &str = "--class";
    pub const AUDIO: &str = "--audio";
    pub const SESSION_HOST: &str = "--session-host";
    pub const URL: &str = "--url";
    pub const HEADER: &str = "--header";
    pub const CLIENT: &str = "--client";
    pub const CLIENT_OF: &str = "--client-of";
    pub const GROUP: &str = "--group";

    /// A vnc or rdp target's refusal of a flag that is for ssh targets.
    pub fn ssh_only(flag: &str, kind: super::TargetKind) -> String {
        match kind {
            super::TargetKind::Rdp => format!(
                "{flag} is for ssh targets; an rdp target takes {HOST}, {PORT}, {USER}, \
                 {PASSWORD_REF}, {CERT_SHA256}, {ROLE} and {TAG}"
            ),
            _ => format!(
                "{flag} is for ssh targets; a vnc target takes {HOST}, {PORT}, {USER}, \
                 {PASSWORD_REF}, {CERT_SHA256}, {ROLE} and {TAG}"
            ),
        }
    }

    /// An ssh target's refusal of `--cert-sha256` without `--url`.
    pub fn rdp_only() -> String {
        format!("{CERT_SHA256} is for rdp and vnc targets, and {URL} targets")
    }

    /// An ssh or rdp target's refusal of `--cert-ca`, or of the config's key.
    pub fn vnc_only(flag: &str) -> String {
        format!("{flag} is for vnc targets")
    }

    /// An ssh or vnc target's refusal of an rdp login flag, or of the config's key.
    pub fn rdp_login_only(flag: &str) -> String {
        format!("{flag} is for rdp targets")
    }

    /// A prompt target's refusal of `--user` or `--password-ref`, or of the config's key.
    pub fn vault_only(flag: &str) -> String {
        format!("{flag} is for vaulted credentials; a prompt target asks the person who opens it")
    }

    /// An ssh target's refusal of a clipboard flag, or of the config's key.
    pub fn desktop_only(flag: &str) -> String {
        format!("{flag} is for vnc and rdp targets")
    }
}

/// How a target's checks name each field: `salsa target add`'s flags, or
/// the API's JSON Pointers into a `TargetSettings` document. An rdp login's fields, and an rdp
/// target's user and password ref, are named by [`Style`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Labels {
    pub host: &'static str,
    pub port: &'static str,
    pub url: &'static str,
    pub header: &'static str,
    /// A WebSocket target's certificate pin.
    pub ws_cert_sha256: &'static str,
    pub user: &'static str,
    pub host_key: &'static str,
    pub host_ca: &'static str,
    pub max_sessions: &'static str,
    pub sudo_path: &'static str,
    pub password_ref: &'static str,
    pub osc8_scheme: &'static str,
    pub osc52: &'static str,
    pub role: &'static str,
    pub tag: &'static str,
    /// An rdp target's certificate pin, or a vnc target's (VeNCrypt).
    pub cert_sha256: &'static str,
    /// A vnc target's CA (VeNCrypt).
    pub cert_ca: &'static str,
    pub clipboard: &'static str,
    pub clipboard_max_bytes: &'static str,
    pub clipboard_formats: &'static str,
    pub clipboard_max_image_bytes: &'static str,
    pub files: &'static str,
    /// The ssh target whose SFTP moves a desktop's files.
    pub files_via: &'static str,
    /// An rdp target's class.
    pub class: &'static str,
    /// An rdp target's sound.
    pub audio: &'static str,
    /// An rdp target's session hosts.
    pub session_host: &'static str,
    /// The client target whose Salsa client an ssh target is reached through.
    pub client_of: &'static str,
    /// The folder it is in.
    pub group: &'static str,
    pub style: Style,
}

impl Labels {
    /// The CLI's flags.
    pub const CLI: Labels = Labels {
        host: flag::HOST,
        port: flag::PORT,
        url: flag::URL,
        header: flag::HEADER,
        ws_cert_sha256: flag::CERT_SHA256,
        user: flag::USER,
        host_key: flag::HOST_KEY,
        host_ca: flag::HOST_CA,
        max_sessions: flag::MAX_SESSIONS,
        sudo_path: flag::SUDO_PATH,
        password_ref: flag::PASSWORD_REF,
        osc8_scheme: flag::OSC8_SCHEME,
        osc52: flag::OSC52,
        role: flag::ROLE,
        tag: flag::TAG,
        cert_sha256: flag::CERT_SHA256,
        cert_ca: flag::CERT_CA,
        clipboard: flag::CLIPBOARD,
        clipboard_max_bytes: flag::CLIPBOARD_MAX_BYTES,
        clipboard_formats: flag::CLIPBOARD_FORMATS,
        clipboard_max_image_bytes: flag::CLIPBOARD_MAX_IMAGE_BYTES,
        files: flag::FILES,
        files_via: flag::FILES_VIA,
        class: flag::CLASS,
        audio: flag::AUDIO,
        session_host: flag::SESSION_HOST,
        client_of: flag::CLIENT_OF,
        group: flag::GROUP,
        style: Style::Cli,
    };

    /// The API's JSON Pointers into a `TargetSettings` document.
    pub const API: Labels = Labels {
        host: "/address/host",
        port: "/address/port",
        url: "/address/url",
        header: "/address/headers",
        ws_cert_sha256: "/address/cert_sha256",
        user: "/user",
        host_key: "/host_trust/sha256",
        host_ca: "/host_trust/public_key",
        max_sessions: "/max_sessions",
        sudo_path: "/sudo_path",
        password_ref: "/password_ref",
        osc8_scheme: "/osc8_schemes",
        osc52: "/osc52",
        role: "/roles",
        tag: "/tags",
        cert_sha256: "/cert_sha256",
        cert_ca: "/cert_ca",
        clipboard: "/clipboard/mode",
        clipboard_max_bytes: "/clipboard/max_bytes",
        clipboard_formats: "/clipboard/formats",
        clipboard_max_image_bytes: "/clipboard/max_image_bytes",
        files: "/files",
        files_via: "/files_via",
        class: "/class",
        audio: "/audio",
        session_host: "/session_hosts",
        client_of: "/address/computer",
        group: "/group",
        style: Style::Api,
    };

    /// Every label, for finding the field a message begins with.
    pub fn all(&self) -> [&'static str; 28] {
        [
            self.host,
            self.port,
            self.url,
            self.header,
            self.ws_cert_sha256,
            self.user,
            self.host_key,
            self.host_ca,
            self.max_sessions,
            self.sudo_path,
            self.password_ref,
            self.osc8_scheme,
            self.osc52,
            self.role,
            self.tag,
            self.cert_sha256,
            self.cert_ca,
            self.clipboard,
            self.clipboard_max_bytes,
            self.clipboard_formats,
            self.clipboard_max_image_bytes,
            self.files,
            self.files_via,
            self.class,
            self.audio,
            self.session_host,
            self.client_of,
            self.group,
        ]
    }
}

/// A desktop target's clipboard policy from its two values, each named `mode_name` and
/// `size_name` in a message (the CLI's flags, or the config's keys): the default where one is
/// absent.
pub fn check_clipboard(
    mode_name: &str,
    mode: Option<&str>,
    size_name: &str,
    max_bytes: Option<i64>,
) -> Result<ClipboardPolicy, String> {
    let mut policy = match mode {
        None => ClipboardPolicy::default(),
        Some(mode) => ClipboardPolicy::from_mode(mode).ok_or_else(|| {
            format!(
                "{mode_name} must be one of {}; got {mode:?}",
                ClipboardPolicy::MODES.join(", ")
            )
        })?,
    };
    if let Some(n) = max_bytes {
        policy.max_bytes = u32::try_from(n)
            .ok()
            .filter(|n| (1..=salsa_ipc::MAX_CLIPBOARD_TEXT).contains(n))
            .ok_or_else(|| {
                format!(
                    "{size_name} must be 1 to {}; got {n}",
                    salsa_ipc::MAX_CLIPBOARD_TEXT
                )
            })?;
    }
    Ok(policy)
}

/// A desktop target's rich clipboard, on the policy of [`check_clipboard`]: its
/// formats, one of [`ClipboardPolicy::FORMAT_SETS`], and its image limit, each named
/// `formats_name` and `image_name` in a message; the default where one is absent.
pub fn check_clipboard_formats(
    policy: &mut ClipboardPolicy,
    formats_name: &str,
    formats: Option<&str>,
    image_name: &str,
    max_image_bytes: Option<i64>,
) -> Result<(), String> {
    if let Some(formats) = formats {
        policy.set_formats(formats).ok_or_else(|| {
            format!(
                "{formats_name} must be one of {}; got {formats:?}",
                ClipboardPolicy::FORMAT_SETS.join(", ")
            )
        })?;
    }
    if let Some(n) = max_image_bytes {
        policy.max_image_bytes = u32::try_from(n)
            .ok()
            .filter(|n| (1..=salsa_ipc::MAX_CLIPBOARD_IMAGE).contains(n))
            .ok_or_else(|| {
                format!(
                    "{image_name} must be 1 to {}; got {n}",
                    salsa_ipc::MAX_CLIPBOARD_IMAGE
                )
            })?;
    }
    Ok(())
}

/// A target's clipboard policy from its four fields, named as `l` names them.
fn clipboard_of(
    l: &Labels,
    mode: Option<&str>,
    max_bytes: Option<i64>,
    formats: Option<&str>,
    max_image_bytes: Option<i64>,
) -> Result<ClipboardPolicy, String> {
    let mut policy = check_clipboard(l.clipboard, mode, l.clipboard_max_bytes, max_bytes)?;
    check_clipboard_formats(
        &mut policy,
        l.clipboard_formats,
        formats,
        l.clipboard_max_image_bytes,
        max_image_bytes,
    )?;
    Ok(policy)
}

/// The files of the desktop target `name` from its two fields, named as `l` names them: the
/// directions, its `clipboard`'s where none are given, and the ssh target whose SFTP moves them,
/// which the store checks is one.
fn desktop_files(
    l: &Labels,
    name: &str,
    clipboard: &ClipboardPolicy,
    mode: Option<&str>,
    via: Option<String>,
) -> Result<(Files, Option<String>), String> {
    let files = match mode {
        None => Files::following(clipboard),
        Some(mode) => Files::check(l.files, mode)?,
    };
    if let Some(via) = &via {
        check_files_via(l.files_via, name, via)?;
    }
    Ok((files, via))
}

/// The form of the field `label`, the ssh target `via` whose SFTP moves the files of `name`.
pub fn check_files_via(label: &str, name: &str, via: &str) -> Result<(), String> {
    validate::check_name(via).map_err(|e| format!("{label}: {e}"))?;
    if via == name {
        return Err(format!(
            "{label} names this target: it names the ssh target whose SFTP moves its files"
        ));
    }
    Ok(())
}

impl TargetInput {
    /// An ssh target named `name` with nothing else given: no address, user or trust (a key's
    /// enrolment fills in what its targets need).
    pub fn empty(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            kind: TargetKind::Ssh,
            host: None,
            port: None,
            url: None,
            client: false,
            client_of: None,
            headers: Vec::new(),
            user: String::new(),
            host_key_sha256: None,
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
            cert_sha256: None,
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
            rdp_login: Default::default(),
            group: None,
        }
    }

    /// Checks every field, with messages that name the CLI flag: the
    /// inventory entry, with `source = 'cli'`.
    pub fn check(self) -> Result<Entry, String> {
        self.check_cli().map_err(|r| r.message)
    }

    /// [`TargetInput::check`], with whether a refusal is a usage error: a required flag missing,
    /// which the CLI exits 2 for.
    pub fn check_cli(self) -> Result<Entry, Refusal> {
        self.check_as(&Labels::CLI)
    }

    /// [`TargetInput::check_cli`]'s checks, with `l` naming each field: the CLI's flags, or the
    /// API's JSON Pointers. Every entry point shares them.
    pub fn check_as(mut self, l: &Labels) -> Result<Entry, Refusal> {
        let group = self.group.take();
        if let Some(group) = &group {
            crate::groups::check_path(l.group, group)?;
        }
        let mut entry = self.check_target(l)?;
        entry.group = group;
        Ok(entry)
    }

    /// [`Self::check_as`]'s checks of all but the folder.
    fn check_target(mut self, l: &Labels) -> Result<Entry, Refusal> {
        if self.client && self.kind != TargetKind::Vnc {
            return Err(CLIENT_VNC_ONLY.to_owned().into());
        }
        if self.client_of.is_some() && self.kind != TargetKind::Ssh {
            return Err(format!("{} is for ssh targets", l.client_of).into());
        }
        if self.kind == TargetKind::Rdp && self.url.is_some() {
            return Err(RDP_NOT_WEBSOCKET.to_owned().into());
        }
        match self.kind {
            TargetKind::Vnc => return self.check_vnc(l),
            TargetKind::Rdp => return self.check_rdp(l),
            TargetKind::Ssh => {}
        }
        if self.cert_sha256.is_some() && self.url.is_none() {
            return Err(flag::rdp_only().into());
        }
        if self.cert_ca.is_some() {
            return Err(flag::vnc_only(l.cert_ca).into());
        }
        if let Some(field) = self.rdp_login.first_given() {
            return Err(flag::rdp_login_only(l.style.name(field)).into());
        }
        if self.clipboard.is_some() {
            return Err(flag::desktop_only(flag::CLIPBOARD).into());
        }
        if self.clipboard_max_bytes.is_some() {
            return Err(flag::desktop_only(flag::CLIPBOARD_MAX_BYTES).into());
        }
        if self.clipboard_formats.is_some() {
            return Err(flag::desktop_only(flag::CLIPBOARD_FORMATS).into());
        }
        if self.clipboard_max_image_bytes.is_some() {
            return Err(flag::desktop_only(flag::CLIPBOARD_MAX_IMAGE_BYTES).into());
        }
        if self.files_via.is_some() {
            return Err(flag::desktop_only(l.files_via).into());
        }
        if self.class.is_some() {
            return Err(flag::rdp_login_only(l.class).into());
        }
        if self.audio.is_some() {
            return Err(flag::rdp_login_only(l.audio).into());
        }
        if !self.session_hosts.is_empty() {
            return Err(flag::rdp_login_only(l.session_host).into());
        }
        self.check_name()?;
        let (host, port, websocket) = self.address(l)?;
        // A Proxmox console's terminal has no SSH in it: no account, no host key, no jobs, no
        // files.
        let console = websocket
            .as_ref()
            .is_some_and(|ws| ws.proxmox_console().is_some());
        let host_trust = if console {
            let given = [
                (!self.user.is_empty(), l.user),
                (self.host_key_sha256.is_some(), l.host_key),
                (self.host_ca.is_some(), l.host_ca),
                (self.max_sessions.is_some(), l.max_sessions),
                (self.sudo_path.is_some(), l.sudo_path),
                (self.password_ref.is_some(), l.password_ref),
                (self.files.is_some(), l.files),
            ];
            if let Some((_, label)) = given.into_iter().find(|(given, _)| *given) {
                return Err(format!("{label} is for a target with SSH: {PROXMOX_NO_SSH}").into());
            }
            HostTrust::Pin(String::new())
        } else {
            validate::check_ssh_user(l.user, &self.user)?;
            if self.client_of.is_some() && self.host_ca.is_some() {
                return Err(format!("{}: {CLIENT_SHELL_PIN_ONLY}", l.host_ca).into());
            }
            validate::check_host_trust(l.host_key, l.host_ca, self.host_key_sha256, self.host_ca)?
                .ok_or_else(|| {
                Refusal::usage(format!(
                    "exactly one of {} and {} is required",
                    l.host_key, l.host_ca
                ))
            })?
        };
        let max_sessions = match self.max_sessions {
            None => validate::DEFAULT_MAX_SESSIONS,
            Some(n) => validate::check_max_sessions(l.max_sessions, Some(n), &n.to_string())?,
        };
        let sudo_path = match self.sudo_path {
            None => validate::DEFAULT_SUDO_PATH.to_owned(),
            Some(p) => {
                validate::check_sudo_path(l.sudo_path, Some(&p), &format!("{p:?}"))?;
                p
            }
        };
        if let Some(name) = &self.password_ref {
            validate::check_password_ref(l.password_ref, Some(name), &format!("{name:?}"))?;
        }
        let schemes = self
            .osc8_schemes
            .unwrap_or_else(|| TerminalPolicy::default().hyperlink_schemes);
        validate::check_schemes(l.osc8_scheme, &schemes)?;
        let mut roles = self.roles;
        for role in &roles {
            validate::check_role(l.role, role)?;
        }
        roles.sort();
        roles.dedup();
        let tags = validate::check_tags(l.tag, &self.tags)?;
        let files = match &self.files {
            None if console => Files::Off,
            None => Files::Both,
            Some(mode) => Files::check(l.files, mode)?,
        };
        Ok(Entry {
            target: Target {
                name: self.name,
                kind: TargetKind::Ssh,
                ssh: SshTarget {
                    host,
                    port,
                    user: self.user,
                    host_trust,
                },
                terminal: TerminalPolicy {
                    clipboard_write: self.osc52 == Some(Osc52::AllowWrite),
                    hyperlink_schemes: schemes,
                },
                max_sessions,
                sudo_path,
                password_ref: self.password_ref,
                tags,
                clipboard: ClipboardPolicy::default(),
                rdp: RdpLogin::default(),
                websocket,
                sandbox: None,
                client: self.client_of.is_some(),
                files,
                files_via: None,
                rdp_class: RdpClass::Full,
                rdp_session_hosts: Vec::new(),
                rdp_audio: RdpAudio::On,
            },
            roles,
            group: None,
            source: Source::Cli,
        })
    }

    /// The name's checks: the rule, and not an agent's sandbox name.
    fn check_name(&self) -> Result<(), String> {
        validate::check_name(&self.name)?;
        check_not_sandbox_name(&self.name)
    }

    /// The target's address: `--host` and `--port`, or `--url`'s host and
    /// port with the WebSocket transport (`--header` and `--cert-sha256`), exactly one of the two.
    /// Takes the fields it reads.
    fn address(&mut self, l: &Labels) -> Result<(String, u16, Option<WebSocket>), Refusal> {
        let headers = std::mem::take(&mut self.headers);
        if self.client {
            // The client dials out: the target has no address of its own.
            if self.kind != TargetKind::Vnc {
                return Err(CLIENT_VNC_ONLY.to_owned().into());
            }
            if self.host.is_some() || self.port.is_some() || self.url.is_some() {
                return Err(Refusal::usage(format!(
                    "a Salsa client target has no address: give none of {}, {} and {}",
                    l.host, l.port, l.url
                )));
            }
            if !headers.is_empty() || self.cert_sha256.is_some() {
                return Err(format!("{} is for {} targets", l.header, l.url).into());
            }
            return Ok((String::new(), 0, None));
        }
        if let Some(computer) = &self.client_of {
            // Through the Salsa client of the vnc target `computer`: its
            // name is the address, with port 0, and the store checks that it is a client's.
            if self.host.is_some() || self.port.is_some() || self.url.is_some() {
                return Err(Refusal::usage(format!(
                    "{} has no address of its own: give none of {}, {} and {}",
                    l.client_of, l.host, l.port, l.url
                )));
            }
            if !headers.is_empty() || self.cert_sha256.is_some() {
                return Err(format!("{} is for {} targets", l.header, l.url).into());
            }
            validate::check_name(computer).map_err(|e| format!("{}: {e}", l.client_of))?;
            if *computer == self.name {
                return Err(format!(
                    "{} names this target: it names the vnc target whose Salsa client carries it",
                    l.client_of
                )
                .into());
            }
            return Ok((computer.clone(), 0, None));
        }
        let Some(url) = self.url.take() else {
            if !headers.is_empty() {
                return Err(format!("{} is for {} targets", l.header, l.url).into());
            }
            let (Some(host), Some(port)) = (self.host.take(), self.port) else {
                return Err(Refusal::usage(format!(
                    "{} and {} are required, or {}",
                    l.host, l.port, l.url
                )));
            };
            validate::check_not_empty(l.host, &host)?;
            let port = validate::check_port(l.port, port)?;
            return Ok((host, port, None));
        };
        if self.host.is_some() || self.port.is_some() {
            return Err(Refusal::usage(format!(
                "give {} or {} and {}, not both",
                l.url, l.host, l.port
            )));
        }
        let headers = headers
            .iter()
            .map(|h| {
                h.split_once('=')
                    .map(|(name, secret)| (name.to_owned(), secret.to_owned()))
                    .ok_or_else(|| format!("{} {h:?} must be NAME=SECRET_REF", l.header))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let pin = self.cert_sha256.take();
        let (parsed, websocket) = WebSocket::check(
            |field| {
                match field {
                    "url" => l.url,
                    "headers" => l.header,
                    _ => l.ws_cert_sha256,
                }
                .to_owned()
            },
            &url,
            &headers,
            pin.as_deref(),
        )?;
        Ok((parsed.host, parsed.port, Some(websocket)))
    }
}

impl TargetInput {
    /// The first flag given that is for ssh targets only, in the order `salsa target add`'s help
    /// lists them.
    pub fn ssh_only_flag(&self) -> Option<&'static str> {
        [
            // An rdp target has a user of its own, and so does a vnc target, for ARD.
            (
                self.kind == TargetKind::Ssh && !self.user.is_empty(),
                flag::USER,
            ),
            (self.host_key_sha256.is_some(), flag::HOST_KEY),
            (self.host_ca.is_some(), flag::HOST_CA),
            (self.max_sessions.is_some(), flag::MAX_SESSIONS),
            (self.sudo_path.is_some(), flag::SUDO_PATH),
            (self.osc52.is_some(), flag::OSC52),
            (self.osc8_schemes.is_some(), flag::OSC8_SCHEME),
            (self.client_of.is_some(), flag::CLIENT_OF),
        ]
        .into_iter()
        .find_map(|(given, flag)| given.then_some(flag))
    }

    /// A vnc target's checks: no flag that is for ssh targets, then the fields it shares with
    /// them, by the same rules.
    fn check_vnc(mut self, l: &Labels) -> Result<Entry, Refusal> {
        if let Some(given) = self.ssh_only_flag() {
            return Err(flag::ssh_only(given, TargetKind::Vnc).into());
        }
        if let Some(field) = self.rdp_login.first_given() {
            return Err(flag::rdp_login_only(l.style.name(field)).into());
        }
        if self.class.is_some() {
            return Err(flag::rdp_login_only(l.class).into());
        }
        if self.audio.is_some() {
            return Err(flag::rdp_login_only(l.audio).into());
        }
        if !self.session_hosts.is_empty() {
            return Err(flag::rdp_login_only(l.session_host).into());
        }
        self.check_name()?;
        // Without --url, --cert-sha256 is the VNC server's own certificate's, for VeNCrypt; with
        // it, the WebSocket's, which `address` takes. A Salsa client target refuses it there.
        let pin = match (&self.url, self.client) {
            (None, false) => self.cert_sha256.take(),
            _ => None,
        };
        // A CA is the VNC server's own certificate's alone: what a WebSocket's is checked by is
        // its pin or the web PKI, and a Salsa client's stream has no host for a CA to name.
        if self.cert_ca.is_some() && (self.url.is_some() || self.client) {
            return Err(format!(
                "{} is for a vnc target at {} and {}: the VNC server's own certificate",
                l.cert_ca, l.host, l.port
            )
            .into());
        }
        let (host, port, websocket) = self.address(l)?;
        let trust = check_vnc_cert(
            (l.cert_sha256, pin.as_deref()),
            (l.cert_ca, self.cert_ca.as_deref()),
        )?;
        if let Some(name) = &self.password_ref {
            validate::check_password_ref(l.password_ref, Some(name), &format!("{name:?}"))?;
        }
        if let Some(console) = websocket.as_ref().and_then(WebSocket::proxmox_console) {
            check_proxmox_desktop(l.url, l.password_ref, &console, self.password_ref.is_some())?;
        }
        // A user is for Apple Remote Desktop authentication, or VeNCrypt's Plain, which send it
        // with the password.
        if !self.user.is_empty() {
            validate::check_vnc_user(l.user, &self.user)?;
            if self.password_ref.is_none() {
                return Err(format!(
                    "{} needs {}: Apple Remote Desktop authentication sends the user with its \
                     password",
                    l.user, l.password_ref
                )
                .into());
            }
        }
        let clipboard = clipboard_of(
            l,
            self.clipboard.as_deref(),
            self.clipboard_max_bytes,
            self.clipboard_formats.as_deref(),
            self.clipboard_max_image_bytes,
        )?;
        let mut roles = self.roles;
        for role in &roles {
            validate::check_role(l.role, role)?;
        }
        roles.sort();
        roles.dedup();
        let tags = validate::check_tags(l.tag, &self.tags)?;
        let (files, files_via) = desktop_files(
            l,
            &self.name,
            &clipboard,
            self.files.as_deref(),
            self.files_via,
        )?;
        let mut target = Target::vnc(self.name, host, port, self.password_ref, tags)
            .with_vnc_user(self.user)
            .with_vnc_cert(trust)
            .with_clipboard(clipboard)
            .with_websocket(websocket);
        target.client = self.client;
        target.files = files;
        target.files_via = files_via;
        Ok(Entry {
            target,
            roles,
            group: None,
            source: Source::Cli,
        })
    }

    /// An rdp target's checks, in order: no flag that
    /// is for ssh targets; the login's three choices as values; the fields it shares with them;
    /// its user and vaulted password (required with vault credentials, refused with prompt); its
    /// certificate pin, required; the clipboard, roles and tags; then the login's own fields.
    fn check_rdp(mut self, l: &Labels) -> Result<Entry, Refusal> {
        if let Some(given) = self.ssh_only_flag() {
            return Err(flag::ssh_only(given, TargetKind::Rdp).into());
        }
        if self.cert_ca.is_some() {
            return Err(flag::vnc_only(l.cert_ca).into());
        }
        let modes = self.rdp_login.modes(l.style)?;
        self.check_name()?;
        let (host, port, _) = self.address(l)?;
        let password_ref = match modes.credentials {
            Credentials::Vault => {
                // A missing --user is the CLI's usage error before these checks; an empty one
                // fails the user's form.
                validate::check_rdp_user(l.style.name(Field::User), &self.user)?;
                let password_ref = self.password_ref.ok_or_else(|| {
                    Refusal::usage(format!(
                        "{} is required for an rdp target",
                        l.style.name(Field::PasswordRef)
                    ))
                })?;
                validate::check_password_ref(
                    l.style.name(Field::PasswordRef),
                    Some(&password_ref),
                    &format!("{password_ref:?}"),
                )?;
                Some(password_ref)
            }
            Credentials::Prompt => {
                refuse_vault_fields(l.style, !self.user.is_empty(), self.password_ref.is_some())?;
                None
            }
        };
        let pin = self.cert_sha256.ok_or_else(|| {
            Refusal::usage(format!("{} is required for an rdp target", l.cert_sha256))
        })?;
        let pin = validate::check_cert_sha256(l.cert_sha256, &pin)?;
        let clipboard = clipboard_of(
            l,
            self.clipboard.as_deref(),
            self.clipboard_max_bytes,
            self.clipboard_formats.as_deref(),
            self.clipboard_max_image_bytes,
        )?;
        let mut roles = self.roles;
        for role in &roles {
            validate::check_role(l.role, role)?;
        }
        roles.sort();
        roles.dedup();
        let tags = validate::check_tags(l.tag, &self.tags)?;
        let class = match &self.class {
            None => RdpClass::Full,
            Some(name) => RdpClass::from_name(name).ok_or_else(|| {
                format!(
                    "{} must be one of {}; got {name:?}",
                    l.class,
                    RdpClass::NAMES.join(", ")
                )
            })?,
        };
        let audio = match &self.audio {
            None => RdpAudio::On,
            Some(name) => RdpAudio::from_name(name).ok_or_else(|| {
                format!(
                    "{} must be one of {}; got {name:?}",
                    l.audio,
                    RdpAudio::NAMES.join(", ")
                )
            })?,
        };
        let login = self.rdp_login.check(l.style, modes, &host, &self.user)?;
        let session_hosts = self
            .session_hosts
            .iter()
            .map(|spec| SessionHost::parse(l.session_host, spec, port))
            .collect::<Result<Vec<_>, _>>()?;
        let session_hosts = crate::rdp_session_hosts::check_all(l.session_host, session_hosts)?;
        let (files, files_via) = desktop_files(
            l,
            &self.name,
            &clipboard,
            self.files.as_deref(),
            self.files_via,
        )?;
        Ok(Entry {
            target: Target {
                files,
                files_via,
                rdp_class: class,
                rdp_session_hosts: session_hosts,
                rdp_audio: audio,
                ..Target::rdp(
                    self.name,
                    host,
                    port,
                    self.user,
                    password_ref,
                    pin,
                    tags,
                    login,
                )
            }
            .with_clipboard(clipboard),
            roles,
            group: None,
            source: Source::Cli,
        })
    }
}

impl Target {
    /// A sandbox target's owner, or empty for any other target.
    pub fn owner(&self) -> &str {
        self.sandbox.as_ref().map_or("", |s| s.owner.as_str())
    }

    /// An rdp target, with its fields checked: the user as given (`''` for
    /// a prompt target), the pin as 64 lowercase hex digits, and its login. The SSH-only
    /// fields hold their defaults, unused.
    #[allow(clippy::too_many_arguments)]
    pub fn rdp(
        name: String,
        host: String,
        port: u16,
        user: String,
        password_ref: Option<String>,
        cert_sha256: String,
        tags: Vec<String>,
        rdp: RdpLogin,
    ) -> Target {
        Target {
            name,
            kind: TargetKind::Rdp,
            ssh: SshTarget {
                host,
                port,
                user,
                host_trust: HostTrust::Pin(cert_sha256),
            },
            terminal: TerminalPolicy::default(),
            max_sessions: validate::DEFAULT_MAX_SESSIONS,
            sudo_path: validate::DEFAULT_SUDO_PATH.to_owned(),
            password_ref,
            tags,
            clipboard: ClipboardPolicy::default(),
            rdp,
            websocket: None,
            sandbox: None,
            client: false,
            files: Files::Both,
            files_via: None,
            rdp_class: RdpClass::Full,
            rdp_session_hosts: Vec::new(),
            rdp_audio: RdpAudio::On,
        }
    }

    /// The target with this clipboard policy: for a vnc or rdp target.
    pub fn with_clipboard(mut self, clipboard: ClipboardPolicy) -> Target {
        self.clipboard = clipboard;
        self
    }

    /// A vnc or rdp target's clipboard policy; `None` for an ssh target, which has none.
    pub fn clipboard_policy(&self) -> Option<ClipboardPolicy> {
        (self.kind != TargetKind::Ssh).then_some(self.clipboard)
    }

    /// An rdp target's certificate pin, or a vnc target's for VeNCrypt: 64 lowercase hex digits.
    /// `None` for an ssh target, and a vnc target without one.
    pub fn cert_sha256(&self) -> Option<&str> {
        match (&self.kind, &self.ssh.host_trust) {
            (TargetKind::Rdp | TargetKind::Vnc, HostTrust::Pin(pin)) if !pin.is_empty() => {
                Some(pin)
            }
            _ => None,
        }
    }

    /// A vnc target: the SSH-only fields hold their defaults, unused.
    pub fn vnc(
        name: String,
        host: String,
        port: u16,
        password_ref: Option<String>,
        tags: Vec<String>,
    ) -> Target {
        Target {
            name,
            kind: TargetKind::Vnc,
            ssh: vnc_address(host, port),
            terminal: TerminalPolicy::default(),
            max_sessions: validate::DEFAULT_MAX_SESSIONS,
            sudo_path: validate::DEFAULT_SUDO_PATH.to_owned(),
            password_ref,
            tags,
            clipboard: ClipboardPolicy::default(),
            rdp: RdpLogin::default(),
            websocket: None,
            sandbox: None,
            client: false,
            files: Files::Both,
            files_via: None,
            rdp_class: RdpClass::Full,
            rdp_session_hosts: Vec::new(),
            rdp_audio: RdpAudio::On,
        }
    }

    /// A vnc target with the user Apple Remote Desktop authentication sends ("" for none).
    pub fn with_vnc_user(mut self, user: String) -> Target {
        debug_assert_eq!(self.kind, TargetKind::Vnc);
        self.ssh.user = user;
        self
    }

    /// A vnc target with its trust in its server's certificate, for VeNCrypt, as
    /// [`check_vnc_cert`] returns it: its pin, its CA, or an empty pin for neither.
    pub fn with_vnc_cert(mut self, trust: HostTrust) -> Target {
        debug_assert_eq!(self.kind, TargetKind::Vnc);
        self.ssh.host_trust = trust;
        self
    }

    /// A vnc target's CA for its server's certificate (VeNCrypt): its PEM, or
    /// [`validate::WEB_PKI`]. `None` for any other target.
    pub fn cert_ca(&self) -> Option<&str> {
        match (&self.kind, &self.ssh.host_trust) {
            (TargetKind::Vnc, HostTrust::Ca(ca)) => Some(ca),
            _ => None,
        }
    }

    /// The target with this WebSocket transport: for an ssh or vnc target.
    pub fn with_websocket(mut self, websocket: Option<WebSocket>) -> Target {
        self.websocket = websocket;
        self
    }

    /// A vnc target enrolled by a Salsa client of its own: removing it, or
    /// giving it an address, stops that client.
    pub fn enrolled_client(&self) -> bool {
        self.client && self.kind == TargetKind::Vnc
    }

    /// An ssh target reached through a Salsa client: the vnc target whose
    /// enrolled client carries it.
    pub fn client_computer(&self) -> Option<&str> {
        (self.client && self.kind == TargetKind::Ssh).then_some(self.ssh.host.as_str())
    }

    /// The Proxmox VE console the target is, if its URL is one ([`WebSocket::proxmox_console`]):
    /// a vnc target's is the guest's screen, an ssh target's its terminal, with no SSH in it.
    pub fn proxmox_console(&self) -> Option<salsa_ipc::ws::ProxmoxConsole> {
        self.websocket.as_ref()?.proxmox_console()
    }

    /// A WebSocket target's pin, or an rdp target's: 64 lowercase hex digits, for `target list`.
    pub fn listed_cert_sha256(&self) -> Option<&str> {
        self.cert_sha256().or_else(|| {
            self.websocket
                .as_ref()
                .and_then(|ws| ws.cert_sha256.as_deref())
        })
    }
}

/// A target's address as the dialer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
    /// Reached through the Salsa client: the dialer asks the edge for its
    /// stream. With an empty `host`, the target's own client's, from the computer's VNC server;
    /// otherwise the client of the vnc target `host` names, from its computer's sshd (an ssh
    /// target). `port` is 0.
    pub client: bool,
    /// A sandbox target's owner and expiry: the allow-list's business.
    pub sandbox: Option<Sandbox>,
}

/// The most sandbox targets one principal may hold at once.
pub const MAX_SANDBOX_TARGETS: usize = 16;

/// Why `register_sandbox_target` refused.
#[derive(Debug)]
pub enum RegisterError {
    /// Another target, or another principal's sandbox target, has the name.
    Exists(String),
    /// The owner already holds [`MAX_SANDBOX_TARGETS`].
    Cap,
    Store(anyhow::Error),
}

impl From<crate::db::Error> for RegisterError {
    fn from(e: crate::db::Error) -> Self {
        Self::Store(e.into())
    }
}

/// What `add_target` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    Added,
    Replaced,
}

/// Why `add_target` refused.
#[derive(Debug)]
pub enum AddError {
    /// A target with this name exists, and `replace` wasn't asked.
    Exists(String),
    Store(anyhow::Error),
}

impl std::fmt::Display for AddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists(name) => write!(
                f,
                "a target named {name} exists (use --replace to change it)"
            ),
            Self::Store(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for AddError {}

impl From<crate::db::Error> for AddError {
    fn from(e: crate::db::Error) -> Self {
        Self::Store(e.into())
    }
}

/// The SQL condition on target `t` that `principal` may use it, which reads `?1` as the id whose
/// roles count (`NULL` for the dev user) and `?3` as the principal's own id, with that `?1`: a
/// sandbox target (one with an owner) only by its owner, whatever the roles;
/// another target by the dev user, or when it has one of the id's roles.
fn may_use(principal: &Principal) -> (Option<&str>, String) {
    match roles_may_use(principal) {
        None => (None, "(t.owner = '' OR t.owner = ?3)".to_owned()),
        Some((id, roles)) => (
            Some(id),
            format!("(CASE WHEN t.owner != '' THEN t.owner = ?3 ELSE {roles} END)"),
        ),
    }
}

/// For a user, a service principal or a hosted client (its user's): an id, and the SQL condition
/// on target `t` that it may use it, which reads the id as `?1`: the target has one of its roles.
/// `None` for the dev user, who may use every target but others' sandboxes.
fn roles_may_use(principal: &Principal) -> Option<(&str, String)> {
    let (id, roles) = roles_of(principal)?;
    Some((
        id,
        // A role of the target's own, or of its folder's or a parent's.
        format!(
            "(EXISTS (SELECT 1 FROM target_roles tr WHERE tr.target = t.name AND tr.role IN ({roles})) \
             OR {})",
            crate::groups::granted_sql(roles)
        ),
    ))
}

/// The id whose roles `principal` has, and the statement of those roles, which reads the id as
/// `?1`. `None` for the dev user, who has every one.
fn roles_of(principal: &Principal) -> Option<(&str, &'static str)> {
    Some(match principal {
        Principal::Dev => return None,
        Principal::User(id) => (id.as_str(), crate::users::USER_ROLES),
        Principal::Service(id) => (id.as_str(), crate::principals::PRINCIPAL_ROLES),
        // A hosted client or a connector token has its user's roles,
        // narrowed by `target_limit`.
        Principal::Client(client) => (client.subject.user.as_str(), crate::users::USER_ROLES),
        Principal::Connector(connector) => (connector.user.as_str(), crate::users::USER_ROLES),
        // A run has its user's roles (Agents in the app), narrowed to its target; `--dev`'s run the dev
        // user's.
        Principal::Run(run) if run.user == "dev" => return None,
        // An embedder's run has its service principal's roles (the embed kit).
        Principal::Run(run) if run.for_service() => {
            (run.user.as_str(), crate::principals::PRINCIPAL_ROLES)
        }
        Principal::Run(run) => (run.user.as_str(), crate::users::USER_ROLES),
    })
}

/// A usable target's host as the lists show it ([`UsableTarget::host`]): a WebSocket target's is its
/// URL's, and a client target's is empty; an ssh target through a client names its computer's
/// target, not a host.
const USABLE_HOST: &str = "CASE WHEN EXISTS (SELECT 1 FROM client_shells cs WHERE cs.target = t.name) \
     THEN NULL ELSE NULLIF(t.host, '') END";

/// A target's folder ([`UsableTarget::group`]), or NULL.
const TARGET_GROUP: &str = "(SELECT gp.path FROM target_group_members gp WHERE gp.target = t.name)";

/// Appends the condition that target `t` is one of `names` (a hosted client's, a connector
/// token's or a run's targets: [`Principal::target_limit`]) to `sql`, and the names to `args`.
fn push_names(sql: &mut String, args: &mut Vec<Value>, names: &[String]) {
    if names.is_empty() {
        sql.push_str(" AND 1 = 0");
        return;
    }
    sql.push_str(" AND t.name IN (");
    for (i, name) in names.iter().enumerate() {
        args.push(name.as_str().into());
        if i > 0 {
            sql.push_str(", ");
        }
        sql.push_str(&format!("?{}", args.len()));
    }
    sql.push(')');
}

/// `principal`'s condition on target `t` that it may use it ([`may_use`]), narrowed to its
/// [`Principal::target_limit`], and its parameters: `?1` the id whose roles count (`NULL` for the
/// dev user), `?2` unused (`usable_target`'s name), `?3` the principal's own id, the limit's
/// names after them.
pub(crate) fn usable_condition(principal: &Principal) -> (String, Vec<Value>) {
    let (id, mut sql) = may_use(principal);
    let mut args = vec![
        id.map_or(Value::Null, Value::from),
        Value::Null,
        principal.id().into(),
    ];
    if let Some(limit) = principal.target_limit() {
        push_names(&mut sql, &mut args, limit);
    }
    (sql, args)
}

/// The statement of the page `query` asks for of the targets `principal` may use, in
/// [`usable_columns`]' columns, and its parameters.
pub(crate) fn usable_page_sql(
    principal: &Principal,
    query: &TargetQuery<'_>,
) -> (String, Vec<Value>) {
    let (condition, mut args) = usable_condition(principal);
    let mut sql = format!(
        "SELECT {} FROM {} WHERE {condition}",
        usable_columns(),
        query.from()
    );
    query.push_filters(&mut sql, &mut args);
    sql.push_str(&query.order_sql());
    sql.push_str(&query.limit_sql(&mut args));
    (sql, args)
}

/// The columns of a [`UsableTarget`] of target `t`: its name, kind, [`USABLE_HOST`] and
/// [`TARGET_GROUP`].
fn usable_columns() -> String {
    format!("t.name, t.kind, {USABLE_HOST}, {TARGET_GROUP}")
}

/// The statement of `principal`'s `limit` recent targets that it may use, newest first, in
/// [`usable_columns`] and the open's `at`, and its parameters.
fn recent_sql(principal: &Principal, limit: usize) -> (String, Vec<Value>) {
    let (condition, mut args) = usable_condition(principal);
    args.push(Value::Integer(limit.min(i64::MAX as usize) as i64));
    let sql = format!(
        "SELECT {}, r.at FROM recent_targets r \
         JOIN targets t ON t.name = r.target WHERE r.actor = ?3 AND {condition} \
         ORDER BY r.seq DESC LIMIT ?{}",
        usable_columns(),
        args.len()
    );
    (sql, args)
}

/// The statement of the page `query` asks for of the admin API's targets (every one but agents'
/// sandbox targets), an [`entries_statement`], and its parameters.
pub(crate) fn admin_page_sql(query: &TargetQuery<'_>) -> (String, Vec<Value>) {
    let mut condition = "t.owner = ''".to_owned();
    let mut args = Vec::new();
    query.push_filters(&mut condition, &mut args);
    let tail = query.limit_sql(&mut args);
    (
        entries_statement_from(query.from(), &condition, &query.order_sql(), &tail),
        args,
    )
}

const TARGET_COLUMNS: &str = "t.name, t.kind, t.host, t.port, t.user, t.host_key_sha256, \
    t.host_ca, t.max_sessions, t.sudo_path, t.osc52, t.osc8_schemes, t.password_ref, t.tags, \
    t.clipboard, t.clipboard_max_bytes, t.rdp_auth, t.rdp_realm, t.rdp_kdc, \
    t.rdp_kdc_cert_sha256, t.rdp_spn_host, t.rdp_credentials, t.rdp_logon, t.ws_url, \
    t.ws_headers, t.ws_cert_sha256, t.owner, t.expires_at, \
    (EXISTS (SELECT 1 FROM clients c WHERE c.target = t.name) \
      OR EXISTS (SELECT 1 FROM client_shells cs WHERE cs.target = t.name)), \
    (SELECT f.mode FROM target_files f WHERE f.target = t.name), \
    (SELECT c.class FROM target_rdp_class c WHERE c.target = t.name), \
    (SELECT c.formats FROM target_clipboard c WHERE c.target = t.name), \
    (SELECT c.max_image_bytes FROM target_clipboard c WHERE c.target = t.name), \
    (SELECT h.hosts FROM target_rdp_session_hosts h WHERE h.target = t.name), \
    EXISTS (SELECT 1 FROM target_rdp_audio_off a WHERE a.target = t.name), \
    (SELECT v.via FROM target_files_via v JOIN targets s ON s.name = v.via \
      WHERE v.target = t.name AND s.kind = 'ssh')";

/// The number of [`TARGET_COLUMNS`].
const TARGET_COLUMN_COUNT: usize = 35;

/// A target from a row of [`TARGET_COLUMNS`].
fn target_of(row: &crate::db::Row<'_>) -> crate::db::Result<Target> {
    let bad = |i: usize, what: &str| {
        crate::db::Error::FromSqlConversionFailure(
            i,
            crate::db::types::Type::Text,
            format!("an unknown {what}").into(),
        )
    };
    let kind: String = row.get(1)?;
    let kind = TargetKind::parse(&kind).ok_or_else(|| bad(1, "kind"))?;
    let port: i64 = row.get(3)?;
    let max_sessions: i64 = row.get(7)?;
    let osc52: String = row.get(9)?;
    let schemes: String = row.get(10)?;
    let hyperlink_schemes: Vec<String> =
        serde_json::from_str(&schemes).map_err(|_| bad(10, "osc8_schemes"))?;
    let tags: String = row.get(12)?;
    let tags: Vec<String> = serde_json::from_str(&tags).map_err(|_| bad(12, "tags"))?;
    let clipboard: String = row.get(13)?;
    let mut clipboard = check_clipboard("clipboard", Some(&clipboard), "clipboard_max_bytes", {
        Some(row.get::<_, i64>(14)?)
    })
    .map_err(|_| bad(13, "clipboard policy"))?;
    // The rich clipboard's row, if the target has one (version 32).
    let formats: Option<String> = row.get(30)?;
    check_clipboard_formats(
        &mut clipboard,
        "formats",
        formats.as_deref(),
        "max_image_bytes",
        row.get::<_, Option<i64>>(31)?,
    )
    .map_err(|_| bad(30, "clipboard formats"))?;
    let rdp = RdpLogin {
        auth: crate::rdp_login::Auth::parse(&row.get::<_, String>(15)?)
            .ok_or_else(|| bad(15, "rdp_auth"))?,
        realm: row.get(16)?,
        kdc: row.get(17)?,
        kdc_cert_sha256: row.get(18)?,
        spn_host: row.get(19)?,
        credentials: Credentials::parse(&row.get::<_, String>(20)?)
            .ok_or_else(|| bad(20, "rdp_credentials"))?,
        logon: crate::rdp_login::Logon::parse(&row.get::<_, String>(21)?)
            .ok_or_else(|| bad(21, "rdp_logon"))?,
    };
    let ws_url: String = row.get(22)?;
    let websocket = if ws_url.is_empty() {
        None
    } else {
        let pin: String = row.get(24)?;
        Some(WebSocket {
            url: ws_url,
            headers: WebSocket::headers_of(&row.get::<_, String>(23)?)
                .ok_or_else(|| bad(23, "ws_headers"))?,
            cert_sha256: Some(pin).filter(|p| !p.is_empty()),
        })
    };
    let owner: String = row.get(25)?;
    let sandbox = if owner.is_empty() {
        None
    } else {
        Some(Sandbox {
            owner,
            expires_at: row.get(26)?,
        })
    };
    let (pin, ca): (String, String) = (row.get(5)?, row.get(6)?);
    let user: String = row.get(4)?;
    let console = websocket
        .as_ref()
        .is_some_and(|ws| ws.proxmox_console().is_some());
    let host_trust = match (kind, pin.is_empty(), ca.is_empty()) {
        // A Proxmox console's terminal has no SSH: no user, and no host key to trust.
        (TargetKind::Ssh, true, true) if console && user.is_empty() => HostTrust::Pin(pin),
        (TargetKind::Ssh, false, true) => HostTrust::Pin(pin),
        (TargetKind::Ssh, true, false) => HostTrust::Ca(ca),
        // A vnc row has no host trust but its certificate's pin or CA, for VeNCrypt, and a user
        // only for ARD and VeNCrypt's Plain.
        (TargetKind::Vnc, true, true) => HostTrust::Pin(pin),
        (TargetKind::Vnc, false, true) if validate::cert_sha256_bytes(&pin).is_some() => {
            HostTrust::Pin(pin)
        }
        (TargetKind::Vnc, true, false) if validate::check_cert_ca("host_ca", &ca).is_ok() => {
            HostTrust::Ca(ca)
        }
        // An rdp row has a user (but a prompt target's), and its certificate's pin.
        (TargetKind::Rdp, false, true)
            if (!user.is_empty() || rdp.credentials == Credentials::Prompt)
                && validate::cert_sha256_bytes(&pin).is_some() =>
        {
            HostTrust::Pin(pin)
        }
        _ => return Err(bad(5, "host trust")),
    };
    Ok(Target {
        name: row.get(0)?,
        kind,
        ssh: SshTarget {
            host: row.get(2)?,
            port: u16::try_from(port).map_err(|_| bad(3, "port"))?,
            user,
            host_trust,
        },
        terminal: TerminalPolicy {
            clipboard_write: osc52 == Osc52::AllowWrite.as_str(),
            hyperlink_schemes,
        },
        max_sessions: u16::try_from(max_sessions).map_err(|_| bad(7, "max_sessions"))?,
        sudo_path: row.get(8)?,
        password_ref: Some(row.get::<_, String>(11)?).filter(|r| !r.is_empty()),
        tags,
        clipboard,
        rdp,
        websocket,
        sandbox,
        client: row.get(27)?,
        files: match row.get::<_, Option<String>>(28)? {
            None if kind == TargetKind::Ssh => Files::Both,
            None => Files::following(&clipboard),
            Some(mode) => Files::from_mode(&mode).ok_or_else(|| bad(28, "files mode"))?,
        },
        files_via: row
            .get::<_, Option<String>>(34)?
            .filter(|_| kind != TargetKind::Ssh),
        rdp_class: match row.get::<_, Option<String>>(29)? {
            None => RdpClass::Full,
            Some(class) => RdpClass::from_name(&class).ok_or_else(|| bad(29, "rdp class"))?,
        },
        rdp_session_hosts: match row.get::<_, Option<String>>(32)? {
            None => Vec::new(),
            Some(hosts) => crate::rdp_session_hosts::from_json(&hosts)
                .ok_or_else(|| bad(32, "session host list"))?,
        },
        rdp_audio: if row.get(33)? {
            RdpAudio::Off
        } else {
            RdpAudio::On
        },
    })
}

/// The `target.added` entry for `t` with `roles`: a WebSocket target's URL and header names (not
/// their values), and a sandbox target's owner and expiry.
fn target_added(
    t: &Target,
    roles: &[String],
    group: Option<&str>,
    replaced: bool,
) -> crate::audit::Event {
    crate::audit::Event::TargetAdded {
        replaced,
        host: t.ssh.host.clone(),
        port: t.ssh.port,
        user: t.ssh.user.clone(),
        roles: roles.to_vec(),
        tags: t.tags.clone(),
        clipboard: t.clipboard_policy(),
        rdp: (t.kind == TargetKind::Rdp).then(|| t.rdp.clone()),
        websocket: t.websocket.as_ref().map(|ws| crate::audit::AddedWebSocket {
            url: ws.url.clone(),
            headers: ws.headers.iter().map(|h| h.name.clone()).collect(),
        }),
        sandbox: t.sandbox.as_ref().map(|s| (s.owner.clone(), s.expires_at)),
        group: group.map(str::to_owned),
        files_via: t.files_via.clone(),
    }
}

/// A target as the admin API shows it: its entry, and when it was last written (unix
/// seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminEntry {
    pub entry: Entry,
    pub updated_at: i64,
}

/// The refusal of an ssh target through a Salsa client whose computer isn't a client target:
/// the vnc target it names doesn't exist, or has an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoComputer(pub String);

impl std::fmt::Display for NoComputer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} isn't a Salsa client target: an ssh target is reached through the client of a vnc \
             target whose address is the Salsa client",
            self.0
        )
    }
}

impl std::error::Error for NoComputer {}

/// A refusal about a files connection: what one names must be an ssh target, and stays one while
/// it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesViaRefusal {
    /// The target named isn't there, or isn't one that could move files.
    NotSsh(String),
    /// The target `name` moves the files of the desktops `of`.
    Used { name: String, of: Vec<String> },
}

impl std::fmt::Display for FilesViaRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSsh(name) => write!(
                f,
                "{name} isn't an ssh target of the inventory with an SSH login: files go over the \
                 SFTP of one"
            ),
            Self::Used { name, of } => {
                write!(
                    f,
                    "{name} moves the files of {}",
                    of[..of.len().min(5)].join(", ")
                )?;
                if of.len() > 5 {
                    write!(f, " and {} more", of.len() - 5)?;
                }
                f.write_str(": give them another files connection, or none, first")
            }
        }
    }
}

impl std::error::Error for FilesViaRefusal {}

/// The refusal if the target `name` moves another's files: it may neither go nor become
/// something else than an ssh target.
fn check_no_files_via(tx: &crate::db::Transaction<'_>, name: &str) -> Result<()> {
    let of: Vec<String> = tx
        .prepare(
            "SELECT target FROM target_files_via WHERE via = ?1 AND target != ?1 ORDER BY target",
        )?
        .query_map(params![name], |r| r.get(0))?
        .collect::<crate::db::Result<_>>()?;
    if of.is_empty() {
        return Ok(());
    }
    let name = name.to_owned();
    Err(FilesViaRefusal::Used { name, of }.into())
}

/// Writes the files connection of `target`, whose row is there.
fn set_files_via(tx: &crate::db::Transaction<'_>, target: &Target) -> Result<()> {
    if target.kind != TargetKind::Ssh || target.proxmox_console().is_some() {
        check_no_files_via(tx, &target.name)?;
    }
    tx.execute(
        "DELETE FROM target_files_via WHERE target = ?1",
        params![target.name],
    )?;
    let Some(via) = &target.files_via else {
        return Ok(());
    };
    let found = tx
        .query_row(
            &format!("SELECT {TARGET_COLUMNS} FROM targets t WHERE t.name = ?1"),
            params![via],
            target_of,
        )
        .optional()?;
    if !found.is_some_and(|t| {
        t.kind == TargetKind::Ssh && t.sandbox.is_none() && t.proxmox_console().is_none()
    }) {
        return Err(FilesViaRefusal::NotSsh(via.clone()).into());
    }
    tx.execute(
        "INSERT INTO target_files_via (target, via) VALUES (?1, ?2)",
        params![target.name, via],
    )?;
    Ok(())
}

/// Why an admin's write or delete was refused.
#[derive(Debug)]
pub enum AdminRefusal {
    /// `If-None-Match: *`, and the name is taken: by any target, a config or sandbox one too.
    Exists,
    /// `If-Match`, and there is no such target (an agent's sandbox target counts as none).
    NotFound,
    /// The target comes from `--dev`'s config file, which `provision` writes at each start.
    Config,
    /// `If-Match` with a tag that isn't the target's.
    Stale,
    /// An ssh target through a Salsa client names no client target.
    NoComputer(NoComputer),
    /// The files connection it names, or the ones that name it.
    FilesVia(FilesViaRefusal),
    /// A rename of a Salsa client's target: its computer's client and the ssh
    /// targets reached through it know it by its name.
    Computer,
    Store(anyhow::Error),
}

fn store_error(e: crate::db::Error) -> AdminRefusal {
    AdminRefusal::Store(e.into())
}

/// The refusal a write's checks inside the transaction gave, or its failure.
fn write_error(e: anyhow::Error) -> AdminRefusal {
    match e.downcast::<NoComputer>() {
        Ok(no) => AdminRefusal::NoComputer(no),
        Err(e) => match e.downcast::<FilesViaRefusal>() {
            Ok(refusal) => AdminRefusal::FilesVia(refusal),
            Err(e) => AdminRefusal::Store(e),
        },
    }
}

/// [`Store::rename_target`]'s writes, once its checks pass.
fn rename_in(
    tx: &crate::db::Transaction<'_>,
    name: &str,
    to: &str,
    actor: &str,
    now: i64,
) -> Result<()> {
    // Its roles, folder, settings' tables and field templates follow by their keys (`ON UPDATE
    // CASCADE`).
    tx.execute(
        "UPDATE targets SET name = ?2, updated_at = ?3 WHERE name = ?1",
        params![name, to, now],
    )?;
    // A recent target of `to`'s is a removed target's of that name, which lists nowhere.
    tx.execute("DELETE FROM recent_targets WHERE target = ?1", params![to])?;
    tx.execute(
        "UPDATE recent_targets SET target = ?2 WHERE target = ?1",
        params![name, to],
    )?;
    // The JSON lists of targets that name it: a skill's (in its order), a consent's (sorted, or
    // NULL for every target) and a connector token's.
    for (table, key, sorted) in [
        ("skills", "name", false),
        ("oauth_grants", "id", true),
        ("connector_tokens", "id", true),
    ] {
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {key}, targets FROM {table} WHERE targets LIKE ?1"
            ))?;
            let rows = stmt.query_map(params![format!("%\"{name}\"%")], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        for (id, targets) in rows {
            let mut list: Vec<String> = serde_json::from_str(&targets)
                .with_context(|| format!("{table} {id}'s targets"))?;
            if !list.iter().any(|t| t == name) {
                continue;
            }
            for t in &mut list {
                if t == name {
                    to.clone_into(t);
                }
            }
            if sorted {
                list.sort();
            }
            let mut seen = std::collections::HashSet::new();
            list.retain(|t| seen.insert(t.clone()));
            let list = serde_json::to_string(&list)?;
            if table == "skills" {
                // A skill's tag is its version's: an edit read before the rename is stale.
                tx.execute(
                    "UPDATE skills SET targets = ?2, version = version + 1, updated_at = ?3 \
                     WHERE name = ?1",
                    params![id, list, now],
                )?;
            } else {
                tx.execute(
                    &format!("UPDATE {table} SET targets = ?2 WHERE {key} = ?1"),
                    params![id, list],
                )?;
            }
        }
    }
    crate::policy::rename_target(tx, name, to, actor, now)?;
    tx.execute(
        "INSERT INTO target_renames (name, renamed_to, at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (renamed_to, name) DO UPDATE SET at = excluded.at",
        params![name, to, now],
    )?;
    Ok(())
}

/// The names the target `name` had before its renames, and itself first: what
/// was recorded under any of them (its recordings, its audit entries) is the target's now. A
/// name a target was renamed from is its, whatever later had that name too, as a name is all a
/// record keeps.
pub fn former_names(conn: &crate::db::Connection, name: &str) -> Result<Vec<String>> {
    let mut names = vec![name.to_owned()];
    let mut i = 0;
    let mut stmt =
        conn.prepare("SELECT name FROM target_renames WHERE renamed_to = ?1 ORDER BY name")?;
    while i < names.len() {
        let earlier: Vec<String> = stmt
            .query_map(params![names[i]], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for e in earlier {
            if !names.contains(&e) {
                names.push(e);
            }
        }
        i += 1;
    }
    Ok(names)
}

/// The precondition's check for the target `name`, inside the write's transaction: whether it
/// exists, if `precondition` admits the write.
fn admit(
    tx: &crate::db::Transaction<'_>,
    name: &str,
    precondition: &Precondition,
) -> Result<bool, AdminRefusal> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT source, owner FROM targets WHERE name = ?1",
            params![name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(store_error)?;
    let tag = match (precondition, row) {
        (Precondition::Absent, None) => return Ok(false),
        (Precondition::Absent, Some(_)) => return Err(AdminRefusal::Exists),
        (_, None) => return Err(AdminRefusal::NotFound),
        (_, Some((_, owner))) if !owner.is_empty() => return Err(AdminRefusal::NotFound),
        (_, Some((source, _))) if source == Source::Config.as_str() => {
            return Err(AdminRefusal::Config);
        }
        (Precondition::Exists, Some(_)) => return Ok(true),
        (Precondition::Etag(tag), Some(_)) => tag,
    };
    let current = entries_where(tx, "t.name = ?1", Some(name))
        .map_err(AdminRefusal::Store)?
        .pop()
        .ok_or(AdminRefusal::NotFound)?;
    if crate::settings::entry_etag(&current.entry) != *tag {
        return Err(AdminRefusal::Stale);
    }
    Ok(true)
}

/// The entries of the targets `t` that `condition` holds for (it may read `?1` as `name`),
/// sorted by name in byte order, with their `updated_at`.
fn entries_where(
    conn: &crate::db::Connection,
    condition: &str,
    name: Option<&str>,
) -> Result<Vec<AdminEntry>> {
    let args = name.map(Value::from).into_iter().collect();
    entries_sql(conn, &entries_statement(condition, ""), args)
}

/// The statement of [`entries_where`], with `tail` after its order (a `LIMIT`).
fn entries_statement(condition: &str, tail: &str) -> String {
    entries_statement_from("targets t", condition, " ORDER BY t.name", tail)
}

/// [`entries_statement`] from `from` (which names the targets `t`), in `order`.
fn entries_statement_from(from: &str, condition: &str, order: &str, tail: &str) -> String {
    format!(
        "SELECT {TARGET_COLUMNS}, t.source, \
           (SELECT json_group_array(role) FROM \
             (SELECT role FROM target_roles WHERE target = t.name ORDER BY role)), \
           t.updated_at, {TARGET_GROUP} \
         FROM {from} WHERE {condition}{order}{tail}"
    )
}

/// The entries `sql`, an [`entries_statement`], reads with `args`.
fn entries_sql(
    conn: &crate::db::Connection,
    sql: &str,
    args: Vec<Value>,
) -> Result<Vec<AdminEntry>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let read = |row: &crate::db::Row<'_>| {
        let source: String = row.get(TARGET_COLUMN_COUNT)?;
        let roles: String = row.get(TARGET_COLUMN_COUNT + 1)?;
        let updated_at: i64 = row.get(TARGET_COLUMN_COUNT + 2)?;
        let group: Option<String> = row.get(TARGET_COLUMN_COUNT + 3)?;
        Ok((target_of(row)?, source, roles, updated_at, group))
    };
    let rows = stmt
        .query_map(crate::db::params_from_iter(args), read)?
        .collect::<crate::db::Result<Vec<_>>>()?;
    let mut entries = Vec::with_capacity(rows.len());
    for (target, source, roles, updated_at, group) in rows {
        entries.push(AdminEntry {
            entry: Entry {
                target,
                roles: serde_json::from_str(&roles)?,
                group,
                source: match source.as_str() {
                    "config" => Source::Config,
                    "agent" => Source::Agent,
                    "api" => Source::Api,
                    "guacamole_json" => Source::GuacamoleJson,
                    _ => Source::Cli,
                },
            },
            updated_at,
        });
    }
    Ok(entries)
}

/// Writes `target` (replacing a row of the same name), its roles and its files connection.
pub(crate) fn upsert(
    tx: &crate::db::Transaction<'_>,
    target: &Target,
    roles: &[String],
    group: Option<&str>,
    source: Source,
    now: i64,
) -> Result<()> {
    upsert_row(tx, target, roles, group, source, now)?;
    set_files_via(tx, target)
}

/// [`upsert`] but for the files connection, which names another target.
fn upsert_row(
    tx: &crate::db::Transaction<'_>,
    target: &Target,
    roles: &[String],
    group: Option<&str>,
    source: Source,
    now: i64,
) -> Result<()> {
    let (pin, ca) = match &target.ssh.host_trust {
        HostTrust::Pin(pin) => (pin.as_str(), ""),
        HostTrust::Ca(ca) => ("", ca.as_str()),
    };
    let schemes = serde_json::to_string(&target.terminal.hyperlink_schemes)?;
    let tags = serde_json::to_string(&target.tags)?;
    let source = match (&target.sandbox, source) {
        // A JSON sign-in's target has an owner too.
        (Some(_), Source::GuacamoleJson) => Source::GuacamoleJson,
        (None, Source::GuacamoleJson) => {
            anyhow::bail!("a JSON sign-in's target must have its owner")
        }
        // A sandbox row is an agent's, whoever writes it.
        (Some(_), _) => Source::Agent,
        (None, Source::Agent) => anyhow::bail!("a target from an agent must be a sandbox"),
        (None, source) => source,
    };
    tx.execute(
        "INSERT INTO targets (name, kind, host, port, user, host_key_sha256, host_ca, \
           max_sessions, sudo_path, osc52, osc8_schemes, source, created_at, updated_at, \
           password_ref, tags, clipboard, clipboard_max_bytes, rdp_auth, rdp_realm, rdp_kdc, \
           rdp_kdc_cert_sha256, rdp_spn_host, rdp_credentials, rdp_logon, ws_url, ws_headers, \
           ws_cert_sha256, owner, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15, ?16, ?17, \
           ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29) \
         ON CONFLICT (name) DO UPDATE SET kind = excluded.kind, host = excluded.host, \
           port = excluded.port, user = excluded.user, \
           host_key_sha256 = excluded.host_key_sha256, host_ca = excluded.host_ca, \
           max_sessions = excluded.max_sessions, \
           sudo_path = excluded.sudo_path, osc52 = excluded.osc52, \
           osc8_schemes = excluded.osc8_schemes, source = excluded.source, \
           updated_at = excluded.updated_at, password_ref = excluded.password_ref, \
           tags = excluded.tags, clipboard = excluded.clipboard, \
           clipboard_max_bytes = excluded.clipboard_max_bytes, rdp_auth = excluded.rdp_auth, \
           rdp_realm = excluded.rdp_realm, rdp_kdc = excluded.rdp_kdc, \
           rdp_kdc_cert_sha256 = excluded.rdp_kdc_cert_sha256, \
           rdp_spn_host = excluded.rdp_spn_host, rdp_credentials = excluded.rdp_credentials, \
           rdp_logon = excluded.rdp_logon, ws_url = excluded.ws_url, \
           ws_headers = excluded.ws_headers, ws_cert_sha256 = excluded.ws_cert_sha256, \
           owner = excluded.owner, expires_at = excluded.expires_at",
        params![
            target.name,
            target.kind.as_str(),
            target.ssh.host,
            target.ssh.port,
            target.ssh.user,
            pin,
            ca,
            target.max_sessions,
            target.sudo_path,
            Osc52::of(&target.terminal).as_str(),
            schemes,
            source.as_str(),
            now,
            target.password_ref.as_deref().unwrap_or_default(),
            tags,
            target.clipboard.mode(),
            target.clipboard.max_bytes,
            target.rdp.auth.as_str(),
            target.rdp.realm,
            target.rdp.kdc,
            target.rdp.kdc_cert_sha256,
            target.rdp.spn_host,
            target.rdp.credentials.as_str(),
            target.rdp.logon.as_str(),
            target.websocket.as_ref().map_or("", |ws| ws.url.as_str()),
            target
                .websocket
                .as_ref()
                .map_or_else(|| "[]".to_owned(), WebSocket::headers_json),
            target
                .websocket
                .as_ref()
                .and_then(|ws| ws.cert_sha256.as_deref())
                .unwrap_or_default(),
            target.sandbox.as_ref().map_or("", |s| s.owner.as_str()),
            target.sandbox.as_ref().map_or(0, |s| s.expires_at)
        ],
    )?;
    // A client target keeps its enrolment across an edit; any other has none.
    if target.enrolled_client() {
        tx.execute(
            "INSERT OR IGNORE INTO clients (target) VALUES (?1)",
            params![target.name],
        )?;
    } else {
        // Its client's link ends, on whichever node holds it.
        crate::salsa_client::client_removed(tx, &target.name, "", now)?;
        tx.execute(
            "DELETE FROM clients WHERE target = ?1",
            params![target.name],
        )?;
    }
    // An ssh target through a computer's client names a client target.
    tx.execute(
        "DELETE FROM client_shells WHERE target = ?1",
        params![target.name],
    )?;
    if let Some(computer) = target.client_computer() {
        let is_client: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM targets t JOIN clients c ON c.target = t.name \
               WHERE t.name = ?1 AND t.kind = 'vnc' AND t.owner = '')",
            params![computer],
            |r| r.get(0),
        )?;
        if !is_client {
            return Err(NoComputer(computer.to_owned()).into());
        }
        tx.execute(
            "INSERT INTO client_shells (target) VALUES (?1)",
            params![target.name],
        )?;
    }
    // Its file transfers: an ssh target's row only when not both, a desktop's always.
    tx.execute(
        "DELETE FROM target_files WHERE target = ?1",
        params![target.name],
    )?;
    if target.kind != TargetKind::Ssh || target.files != Files::Both {
        tx.execute(
            "INSERT INTO target_files (target, mode) VALUES (?1, ?2)",
            params![target.name, target.files.mode()],
        )?;
    }
    // A desktop target's rich clipboard: a row only when it isn't the default.
    tx.execute(
        "DELETE FROM target_clipboard WHERE target = ?1",
        params![target.name],
    )?;
    let default = ClipboardPolicy::default();
    if (
        target.clipboard.html,
        target.clipboard.image,
        target.clipboard.max_image_bytes,
    ) != (default.html, default.image, default.max_image_bytes)
    {
        tx.execute(
            "INSERT INTO target_clipboard (target, formats, max_image_bytes) VALUES (?1, ?2, ?3)",
            params![
                target.name,
                target.clipboard.formats(),
                target.clipboard.max_image_bytes
            ],
        )?;
    }
    // An rdp target's class: a row only when lean.
    tx.execute(
        "DELETE FROM target_rdp_class WHERE target = ?1",
        params![target.name],
    )?;
    if target.rdp_class != RdpClass::Full {
        tx.execute(
            "INSERT INTO target_rdp_class (target, class) VALUES (?1, ?2)",
            params![target.name, target.rdp_class.as_str()],
        )?;
    }
    // An rdp target's sound: a row only when off.
    tx.execute(
        "DELETE FROM target_rdp_audio_off WHERE target = ?1",
        params![target.name],
    )?;
    if target.rdp_audio == RdpAudio::Off {
        tx.execute(
            "INSERT INTO target_rdp_audio_off (target) VALUES (?1)",
            params![target.name],
        )?;
    }
    // An rdp target's session hosts: a row only when it has any.
    tx.execute(
        "DELETE FROM target_rdp_session_hosts WHERE target = ?1",
        params![target.name],
    )?;
    if !target.rdp_session_hosts.is_empty() {
        tx.execute(
            "INSERT INTO target_rdp_session_hosts (target, hosts) VALUES (?1, ?2)",
            params![
                target.name,
                crate::rdp_session_hosts::to_json(&target.rdp_session_hosts)
            ],
        )?;
    }
    tx.execute(
        "DELETE FROM target_roles WHERE target = ?1",
        params![target.name],
    )?;
    for role in roles {
        tx.execute(
            "INSERT OR IGNORE INTO target_roles (target, role) VALUES (?1, ?2)",
            params![target.name, role],
        )?;
    }
    crate::groups::set_member(tx, &target.name, group, now)?;
    Ok(())
}

impl Store {
    /// `salsa target add`: adds `entry`, or with `replace` replaces every field and the roles
    /// of a target with its name. Nothing is written on an error.
    pub fn add_target(
        &mut self,
        entry: &Entry,
        replace: bool,
        now: i64,
    ) -> Result<Added, AddError> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let exists = tx
            .query_row(
                "SELECT 1 FROM targets WHERE name = ?1",
                params![entry.target.name],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if exists && !replace {
            return Err(AddError::Exists(entry.target.name.clone()));
        }
        upsert(
            &tx,
            &entry.target,
            &entry.roles,
            entry.group.as_deref(),
            entry.source,
            now,
        )
        .map_err(AddError::Store)?;
        let event = target_added(&entry.target, &entry.roles, entry.group.as_deref(), exists);
        crate::audit::append_as(self.actor.as_deref(), &tx, &entry.target.name, &event, now)
            .map_err(AddError::Store)?;
        tx.commit()?;
        Ok(if exists {
            Added::Replaced
        } else {
            Added::Added
        })
    }

    /// [`Self::add_target`] of each of `entries`, adding or replacing, in one transaction: an
    /// instance of thousands made at once (`salsa-dev seed`). Nothing is written on an error.
    pub fn add_targets(&mut self, entries: &[Entry], now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        for entry in entries {
            let exists = tx
                .query_row(
                    "SELECT 1 FROM targets WHERE name = ?1",
                    params![entry.target.name],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            upsert(
                &tx,
                &entry.target,
                &entry.roles,
                entry.group.as_deref(),
                entry.source,
                now,
            )?;
            let event = target_added(&entry.target, &entry.roles, entry.group.as_deref(), exists);
            crate::audit::append_as(self.actor.as_deref(), &tx, &entry.target.name, &event, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Registers an agent's sandbox target, audited as its owner: adds
    /// it, or replaces a sandbox target of the same name and owner. A name another target has
    /// (anyone's, or another kind of row) is [`RegisterError::Exists`]; an owner who already holds
    /// [`MAX_SANDBOX_TARGETS`] others, [`RegisterError::Cap`]. Nothing is written on an error.
    pub fn register_sandbox_target(
        &mut self,
        target: &Target,
        now: i64,
    ) -> Result<Added, RegisterError> {
        let Some(sandbox) = &target.sandbox else {
            return Err(RegisterError::Store(anyhow::anyhow!(
                "{} isn't a sandbox target",
                target.name
            )));
        };
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let owner_of: Option<String> = tx
            .query_row(
                "SELECT owner FROM targets WHERE name = ?1",
                params![target.name],
                |r| r.get(0),
            )
            .optional()?;
        let replaced = match owner_of {
            Some(owner) if owner == sandbox.owner => true,
            Some(_) => return Err(RegisterError::Exists(target.name.clone())),
            None => {
                let held: i64 = tx.query_row(
                    "SELECT count(*) FROM targets WHERE owner = ?1",
                    params![sandbox.owner],
                    |r| r.get(0),
                )?;
                if held >= MAX_SANDBOX_TARGETS as i64 {
                    return Err(RegisterError::Cap);
                }
                false
            }
        };
        upsert(&tx, target, &[], None, Source::Agent, now).map_err(RegisterError::Store)?;
        // The node whose agent registered it: a registration again, through
        // another node, makes it that node's.
        if let Some(node) = &self.node {
            tx.execute(
                "INSERT INTO sandbox_nodes (target, node) VALUES (?1, ?2) \
                 ON CONFLICT (target) DO UPDATE SET node = excluded.node",
                params![target.name, node],
            )?;
        }
        let event = target_added(target, &[], None, replaced);
        crate::audit::append(&tx, &sandbox.owner, &target.name, &event, now)
            .map_err(RegisterError::Store)?;
        tx.commit()?;
        Ok(if replaced {
            Added::Replaced
        } else {
            Added::Added
        })
    }

    /// Removes the sandbox target `name`, audited as its owner with
    /// `reason`, if it is `which`: whoever's, its owner's, or exactly one registration (its owner
    /// and `expires_at`, so a row registered again since, by anyone, stays). Its owner and
    /// expiry, or `None` if there is no such sandbox target (another kind of target is never
    /// removed here).
    pub fn remove_sandbox_target(
        &mut self,
        name: &str,
        which: &SandboxRow,
        reason: &str,
        now: i64,
    ) -> Result<Option<Sandbox>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let found: Option<Sandbox> = tx
            .query_row(
                "SELECT owner, expires_at FROM targets WHERE name = ?1 AND owner != '' \
                 AND source = 'agent'",
                params![name],
                |r| {
                    Ok(Sandbox {
                        owner: r.get(0)?,
                        expires_at: r.get(1)?,
                    })
                },
            )
            .optional()?;
        let Some(found) = found.filter(|found| match which {
            SandboxRow::Any => true,
            SandboxRow::Owners(owner) => found.owner == *owner,
            SandboxRow::Exactly(registered) => found == registered,
        }) else {
            return Ok(None);
        };
        tx.execute("DELETE FROM targets WHERE name = ?1", params![name])?;
        // A sandbox target's secrets are never sent (its name is sbx-…): there are none to unbind.
        let event = crate::audit::Event::TargetRemoved {
            reason: Some(reason.to_owned()),
            secrets: Default::default(),
        };
        crate::audit::append(&tx, &found.owner, name, &event, now)?;
        tx.commit()?;
        Ok(Some(found))
    }

    /// Every sandbox target's name and its owner and expiry, sorted by name.
    pub fn sandbox_targets(&self) -> Result<Vec<(String, Sandbox)>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT name, owner, expires_at FROM targets WHERE owner != '' AND source = 'agent' \
                 ORDER BY name",
            )?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Sandbox {
                        owner: r.get(1)?,
                        expires_at: r.get(2)?,
                    },
                ))
            })?
            .collect::<crate::db::Result<Vec<_>>>()?)
    }

    /// The sandbox targets that are `node`'s, or no node's (registered before the
    /// store knew its nodes), with their owner and expiry, sorted by name.
    pub fn sandbox_targets_of(&self, node: &str) -> Result<Vec<(String, Sandbox)>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT t.name, t.owner, t.expires_at FROM targets t \
                 LEFT JOIN sandbox_nodes n ON n.target = t.name \
                 WHERE t.owner != '' AND t.source = 'agent' AND (n.node IS NULL OR n.node = ?1) \
                 ORDER BY t.name",
            )?
            .query_map(params![node], |r| {
                Ok((
                    r.get(0)?,
                    Sandbox {
                        owner: r.get(1)?,
                        expires_at: r.get(2)?,
                    },
                ))
            })?
            .collect::<crate::db::Result<Vec<_>>>()?)
    }

    /// The sandbox targets registered through the node `node` alone (what the
    /// node that gave it up removes), sorted by name.
    pub fn sandbox_targets_on(&self, node: &str) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT t.name FROM targets t JOIN sandbox_nodes n ON n.target = t.name \
                 WHERE t.owner != '' AND t.source = 'agent' AND n.node = ?1 ORDER BY t.name",
            )?
            .query_map(params![node], |r| r.get(0))?
            .collect::<crate::db::Result<Vec<_>>>()?)
    }

    /// Removes the target `name`, unbinding no vault secret: false if there is no target named
    /// `name`. For a test's store, with no vault beside it; `salsa target remove` and the admin
    /// API call [`Store::remove_target_with`].
    #[cfg(any(test, feature = "test-support"))]
    pub fn remove_target(&mut self, name: &str) -> Result<bool> {
        Ok(self
            .remove_target_with(name, || Ok(Unbound::default()))?
            .is_some())
    }

    /// `salsa target remove`: removes the target `name`, `unbind` unbinding its vault secrets
    /// inside the transaction, after the target is
    /// found and before it is deleted, and the audit entry naming what it unbound. Secrets are
    /// bound to targets by name: a new target of that name must not get them. An `unbind` that
    /// fails leaves the target as it was. `None` if there is no target named `name` (nothing is
    /// unbound then).
    pub fn remove_target_with(
        &mut self,
        name: &str,
        unbind: impl FnOnce() -> Result<Unbound>,
    ) -> Result<Option<Unbound>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let exists = tx
            .query_row(
                "SELECT 1 FROM targets WHERE name = ?1",
                params![name],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            return Ok(None);
        }
        check_no_files_via(&tx, name)?;
        let secrets = unbind()?;
        let node = self.node.clone().unwrap_or_default();
        crate::salsa_client::client_removed(&tx, name, &node, crate::store::now())?;
        tx.execute("DELETE FROM targets WHERE name = ?1", params![name])?;
        let event = crate::audit::Event::TargetRemoved {
            reason: None,
            secrets: secrets.clone(),
        };
        crate::audit::append_as(
            self.actor.as_deref(),
            &tx,
            name,
            &event,
            crate::store::now(),
        )?;
        tx.commit()?;
        Ok(Some(secrets))
    }

    /// Every target, sorted by name, each with its roles sorted.
    pub fn list_targets(&self) -> Result<Vec<Entry>> {
        Ok(entries_where(&self.conn, "TRUE", None)?
            .into_iter()
            .map(|a| a.entry)
            .collect())
    }

    /// The admin API's target `name`: `None` for none, and for an agent's sandbox target.
    pub fn admin_target(&self, name: &str) -> Result<Option<AdminEntry>> {
        Ok(entries_where(&self.conn, "t.owner = '' AND t.name = ?1", Some(name))?.pop())
    }

    /// `admin_target_put`: writes `entry` (source `api`)
    /// if `precondition` holds, audited as `actor`, in one transaction with the check. What it
    /// wrote, as read back.
    pub fn put_target_if(
        &mut self,
        entry: &Entry,
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<(Added, AdminEntry), AdminRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)
            .map_err(store_error)?;
        let name = &entry.target.name;
        let exists = admit(&tx, name, precondition)?;
        // A target's folder isn't one of its settings: an edit keeps it.
        let kept: Option<String> = tx
            .query_row(
                "SELECT path FROM target_group_members WHERE target = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()
            .map_err(store_error)?;
        let group = entry.group.clone().or(kept);
        upsert(
            &tx,
            &entry.target,
            &entry.roles,
            group.as_deref(),
            Source::Api,
            now,
        )
        .map_err(write_error)?;
        let event = target_added(&entry.target, &entry.roles, group.as_deref(), exists);
        crate::audit::append(&tx, actor, name, &event, now).map_err(AdminRefusal::Store)?;
        let written = entries_where(&tx, "t.name = ?1", Some(name))
            .map_err(AdminRefusal::Store)?
            .pop()
            .ok_or_else(|| AdminRefusal::Store(anyhow::anyhow!("{name} wasn't written")))?;
        tx.commit().map_err(store_error)?;
        let added = if exists {
            Added::Replaced
        } else {
            Added::Added
        };
        Ok((added, written))
    }

    /// `admin_target_delete`: removes the target `name` if `precondition` holds, audited as
    /// `actor`, in one transaction with the check. `unbind` unbinds its vault secrets once the
    /// precondition holds, as [`Store::remove_target_with`]'s does: what it unbound.
    pub fn delete_target_if(
        &mut self,
        name: &str,
        precondition: &Precondition,
        actor: &str,
        now: i64,
        unbind: impl FnOnce() -> Result<Unbound>,
    ) -> Result<Unbound, AdminRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)
            .map_err(store_error)?;
        if !admit(&tx, name, precondition)? {
            return Err(AdminRefusal::NotFound);
        }
        check_no_files_via(&tx, name).map_err(write_error)?;
        let secrets = unbind().map_err(AdminRefusal::Store)?;
        let node = self.node.clone().unwrap_or_default();
        crate::salsa_client::client_removed(&tx, name, &node, now).map_err(AdminRefusal::Store)?;
        tx.execute("DELETE FROM targets WHERE name = ?1", params![name])
            .map_err(store_error)?;
        let event = crate::audit::Event::TargetRemoved {
            reason: None,
            secrets: secrets.clone(),
        };
        crate::audit::append(&tx, actor, name, &event, now).map_err(AdminRefusal::Store)?;
        tx.commit().map_err(store_error)?;
        Ok(secrets)
    }

    /// `admin_target_rename`: gives the target `name` the name `to`, audited as
    /// `actor` (`target.renamed`), in one transaction with its checks, with everything that names it: its roles, its folder, its settings' own tables and
    /// field templates (by their keys), the people's recent targets, the skills, consents and
    /// connector tokens that name it, and the policy in force ([`crate::policy::rename_target`]).
    /// `rebind` binds its vault secrets to `to` once the checks pass: the secrets it bound. Its
    /// field templates, sealed by the edge for their target and name, are sealed again for `to` by
    /// `reseal` (a template's name and its body as sealed: the body sealed for `to`, `None` for one
    /// that doesn't open, which stays as it was). Its earlier name is kept ([`former_names`]), so that what was recorded under it is found under
    /// `to`. `to` is a name no target has (any target: a config or sandbox one too), checked by
    /// the caller as a name. A Salsa client's target is refused. What it wrote, as read back.
    pub fn rename_target(
        &mut self,
        name: &str,
        to: &str,
        actor: &str,
        now: i64,
        rebind: impl FnOnce() -> Result<Vec<String>>,
        reseal: impl Fn(&str, &[u8]) -> Option<Vec<u8>>,
    ) -> Result<AdminEntry, AdminRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)
            .map_err(store_error)?;
        admit(&tx, name, &Precondition::Exists)?;
        let one = |sql: &str, key: &str| {
            tx.query_row(sql, params![key], |_| Ok(()))
                .optional()
                .map(|found| found.is_some())
                .map_err(store_error)
        };
        if one("SELECT 1 FROM clients WHERE target = ?1", name)? {
            return Err(AdminRefusal::Computer);
        }
        if one("SELECT 1 FROM targets WHERE name = ?1", to)? {
            return Err(AdminRefusal::Exists);
        }
        let secrets = rebind().map_err(AdminRefusal::Store)?;
        rename_in(&tx, name, to, actor, now).map_err(AdminRefusal::Store)?;
        let templates: Vec<(String, Vec<u8>)> = {
            let mut stmt = tx
                .prepare("SELECT name, body FROM field_templates WHERE target = ?1")
                .map_err(store_error)?;
            stmt.query_map(params![to], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(store_error)?
                .collect::<Result<_, _>>()
                .map_err(store_error)?
        };
        for (template, sealed) in templates {
            if let Some(body) = reseal(&template, &sealed) {
                tx.execute(
                    "UPDATE field_templates SET body = ?3 WHERE target = ?1 AND name = ?2",
                    params![to, template, body],
                )
                .map_err(store_error)?;
            }
        }
        let event = crate::audit::Event::TargetRenamed {
            to: to.to_owned(),
            secrets,
        };
        crate::audit::append(&tx, actor, name, &event, now).map_err(AdminRefusal::Store)?;
        let written = entries_where(&tx, "t.name = ?1", Some(to))
            .map_err(AdminRefusal::Store)?
            .pop()
            .ok_or_else(|| AdminRefusal::Store(anyhow::anyhow!("{to} wasn't written")))?;
        tx.commit().map_err(store_error)?;
        Ok(written)
    }

    /// `admin_target_group_set`: puts the target `name` in the folder `group`
    /// (made with its parents if it isn't there), or in none, audited as `actor`
    /// (`target.moved`). Its settings don't change. A sandbox target counts as none, and a
    /// config target's is the config file's.
    pub fn set_target_group(
        &mut self,
        name: &str,
        group: Option<&str>,
        actor: &str,
        now: i64,
    ) -> Result<AdminEntry, AdminRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)
            .map_err(store_error)?;
        admit(&tx, name, &Precondition::Exists)?;
        crate::groups::set_member(&tx, name, group, now).map_err(AdminRefusal::Store)?;
        let event = crate::audit::Event::TargetMoved {
            group: group.map(str::to_owned),
        };
        crate::audit::append(&tx, actor, name, &event, now).map_err(AdminRefusal::Store)?;
        let written = entries_where(&tx, "t.name = ?1", Some(name))
            .map_err(AdminRefusal::Store)?
            .pop()
            .ok_or(AdminRefusal::NotFound)?;
        tx.commit().map_err(store_error)?;
        Ok(written)
    }

    /// Whether a secret bound to `targets` may be shorter than
    /// [`salsa_ipc::control::MASKED_SECRET_MIN`]: each is in the inventory as a vnc or rdp target,
    /// whose sessions mask nothing. An ssh target's agent sessions mask every secret bound to it
    /// in their jobs' output, and a target that doesn't exist yet may become one.
    pub fn only_desktops(&self, targets: &[String]) -> Result<bool> {
        for name in targets {
            match self.target(name)? {
                Some(t) if matches!(t.kind, TargetKind::Vnc | TargetKind::Rdp) => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// The target named `name`, whoever may use it.
    pub fn target(&self, name: &str) -> Result<Option<Target>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {TARGET_COLUMNS} FROM targets t WHERE t.name = ?1"
            ))?
            .query_row(params![name], target_of)
            .optional()?)
    }

    /// The target named `name` if `principal` may use it: the dev user may use every target, a
    /// user or a service principal one that has one of their roles, and a hosted client or a
    /// connector token one of its user's that its grant or token names too:
    /// the intersection.
    pub fn usable_target(&self, principal: &Principal, name: &str) -> Result<Option<Target>> {
        if principal
            .target_limit()
            .is_some_and(|limit| !limit.iter().any(|t| t == name))
        {
            return Ok(None);
        }
        let (id, may_use) = may_use(principal);
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {TARGET_COLUMNS} FROM targets t WHERE t.name = ?2 AND {may_use}"
            ))?
            .query_row(params![id, name, principal.id()], target_of)
            .optional()?)
    }

    /// How many changes to who may use which target the store has had (`access_changes`, which
    /// its triggers count): the access sweep reads its sessions' access again when it moved.
    pub fn access_changes(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT n FROM access_changes WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(0))
    }

    /// What of the provider `provider` and the targets `targets` `principal` may not use now, in
    /// one statement: a run's rights, read before its calls.
    /// Each target there is that it may not use, by name, after `None` for the provider when it
    /// may not run on it (it has none of the provider's roles; the dev user has every one). A
    /// provider or a target there isn't is none of them.
    pub fn lost_rights(
        &self,
        principal: &Principal,
        provider: &str,
        targets: &[String],
    ) -> Result<Vec<Option<String>>> {
        let (condition, mut args) = usable_condition(principal);
        // `?2`, which the condition leaves unused, is the provider's name.
        args[1] = provider.into();
        let mut sql = String::new();
        if let Some((_, roles)) = roles_of(principal) {
            sql = format!(
                "SELECT NULL FROM providers p WHERE p.name = ?2 AND NOT EXISTS (SELECT 1 FROM \
                   provider_roles pr WHERE pr.provider = p.name AND pr.role IN ({roles})) UNION ALL "
            );
        }
        sql.push_str(&format!(
            "SELECT t.name FROM targets t WHERE NOT ({condition})"
        ));
        push_names(&mut sql, &mut args, targets);
        Ok(self
            .conn
            .prepare_cached(&sql)?
            .query_map(crate::db::params_from_iter(args), |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Whether target `name` has `role`, its own or its folder's or a parent's
    /// (what an embedder's user with that role may reach).
    pub fn target_has_role(&self, name: &str, role: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT 1 FROM targets t WHERE t.name = ?1 AND (EXISTS (SELECT 1 FROM target_roles \
                   WHERE target = ?1 AND role = ?2) OR {})",
                crate::groups::granted_sql("?2")
            ))?
            .query_row(params![name, role], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// The names and kinds of the targets `principal` may use, sorted by name: for a hosted
    /// client or a connector token, the intersection of its user's and its grant's or token's.
    pub fn usable_targets(&self, principal: &Principal) -> Result<Vec<(String, TargetKind)>> {
        Ok(self
            .usable_targets_shown(principal)?
            .into_iter()
            .map(|t| (t.name, t.kind))
            .collect())
    }

    /// [`Self::usable_targets`], each with its host ([`UsableTarget::host`]):
    /// every one, where [`Self::usable_targets_page`] reads a page.
    pub fn usable_targets_shown(&self, principal: &Principal) -> Result<Vec<UsableTarget>> {
        let every = TargetQuery {
            limit: usize::MAX,
            ..TargetQuery::default()
        };
        let (sql, args) = usable_page_sql(principal, &every);
        self.usable_rows(&sql, args)
    }

    /// A page of [`Self::usable_targets_shown`]: those `query` asks for, by name in byte order
    /// (`GET /targets`). At most `query.limit` rows are read.
    pub fn usable_targets_page(
        &self,
        principal: &Principal,
        query: &TargetQuery<'_>,
    ) -> Result<Vec<UsableTarget>> {
        let (sql, args) = usable_page_sql(principal, query);
        self.usable_rows(&sql, args)
    }

    /// The targets `principal` opened last that it may use now, newest
    /// first, at most `limit`, each with its newest open's `at`: its rows of `recent_targets`, read
    /// by their index, and never the audit log.
    pub fn recent_usable_targets(
        &self,
        principal: &Principal,
        limit: usize,
    ) -> Result<Vec<(UsableTarget, String)>> {
        let (sql, args) = recent_sql(principal, limit);
        let rows = self
            .conn
            .prepare_cached(&sql)?
            .query_map(crate::db::params_from_iter(args), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<crate::db::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(name, kind, host, group, at)| {
                let kind = TargetKind::parse(&kind)?;
                Some((
                    UsableTarget {
                        name,
                        kind,
                        host,
                        group,
                    },
                    at,
                ))
            })
            .collect())
    }

    /// The rows of `sql`, a statement of [`usable_columns`].
    fn usable_rows(&self, sql: &str, args: Vec<Value>) -> Result<Vec<UsableTarget>> {
        let rows = self
            .conn
            .prepare_cached(sql)?
            .query_map(crate::db::params_from_iter(args), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<crate::db::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(name, kind, host, group)| {
                Some(UsableTarget {
                    name,
                    kind: TargetKind::parse(&kind)?,
                    host,
                    group,
                })
            })
            .collect())
    }

    /// A page of the admin API's targets (`GET /admin/targets`): every one
    /// but agents' sandbox targets, those `query` asks for, by name in byte order, each with when
    /// it was last written. At most `query.limit` rows are read.
    pub fn admin_targets_page(&self, query: &TargetQuery<'_>) -> Result<Vec<AdminEntry>> {
        let (sql, args) = admin_page_sql(query);
        entries_sql(&self.conn, &sql, args)
    }

    /// Dev provisioning, in one transaction: upserts every target of `--dev`'s config (with
    /// `source = 'config'` and no roles), deletes the `config` targets it no longer lists, and
    /// touches no other target.
    pub fn provision(&mut self, targets: &[Target], now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        for target in targets {
            upsert_row(&tx, target, &[], None, Source::Config, now)?;
        }
        let stale: Vec<String> = tx
            .prepare("SELECT name FROM targets WHERE source = 'config'")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<crate::db::Result<Vec<_>>>()?
            .into_iter()
            .filter(|name| !targets.iter().any(|t| t.name == *name))
            .collect();
        for name in stale {
            crate::salsa_client::client_removed(&tx, &name, "", now)?;
            tx.execute("DELETE FROM targets WHERE name = ?1", params![name])?;
        }
        // One may name a target further down the file.
        for target in targets {
            set_files_via(&tx, target)
                .with_context(|| format!("target {:?}'s files_via", target.name))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The KDC of the target `name`: its `rdp_kdc`, `''` for none; `None`
    /// for no such target. The dialer's read for a `Kdc` dial.
    pub fn target_kdc(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT rdp_kdc FROM targets WHERE name = ?1")?
            .query_row(params![name], |r| r.get(0))
            .optional()?)
    }

    /// The session hosts of the target `name`: none for a target without
    /// any; `None` for no such target. The dialer's read for a `SessionHost` dial.
    pub fn target_session_hosts(&self, name: &str) -> Result<Option<Vec<SessionHost>>> {
        let row: Option<Option<String>> = self
            .conn
            .prepare_cached(
                "SELECT (SELECT h.hosts FROM target_rdp_session_hosts h WHERE h.target = t.name) \
                 FROM targets t WHERE t.name = ?1",
            )?
            .query_row(params![name], |r| r.get(0))
            .optional()?;
        row.map(|hosts| match hosts {
            None => Ok(Vec::new()),
            Some(text) => crate::rdp_session_hosts::from_json(&text)
                .ok_or_else(|| anyhow::anyhow!("the target {name}'s session hosts are unreadable")),
        })
        .transpose()
    }

    /// The host and port of the target `name`, with its owner and expiry if it is a sandbox
    /// target: what the dialer reads for every `Dial`.
    pub fn target_address(&self, name: &str) -> Result<Option<Address>> {
        let row: Option<(String, i64, String, i64, bool)> = self
            .conn
            .prepare_cached(
                "SELECT host, port, owner, expires_at, \
                   EXISTS (SELECT 1 FROM clients c WHERE c.target = t.name) \
                     OR EXISTS (SELECT 1 FROM client_shells cs WHERE cs.target = t.name) \
                 FROM targets t WHERE name = ?1",
            )?
            .query_row(params![name], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        Ok(row.and_then(|(host, port, owner, expires_at, client)| {
            Some(Address {
                host,
                port: u16::try_from(port).ok()?,
                client,
                sandbox: (!owner.is_empty()).then_some(Sandbox { owner, expires_at }),
            })
        }))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
    const CA: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj";

    pub(crate) fn input(name: &str) -> TargetInput {
        TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: name.into(),
            kind: TargetKind::Ssh,
            host: Some("10.9.8.7".into()),
            port: Some(22),
            url: None,
            headers: Vec::new(),
            user: "alice".into(),
            host_key_sha256: Some(PIN.into()),
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
            cert_sha256: None,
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
            rdp_login: Default::default(),
        }
    }

    #[test]
    fn inventory_validates_targets() {
        // The defaults.
        let entry = input("a").check().unwrap();
        assert_eq!(entry.target.max_sessions, 10);
        assert_eq!(entry.target.sudo_path, "/usr/bin/sudo");
        assert_eq!(entry.target.password_ref, None);
        assert_eq!(entry.target.terminal, TerminalPolicy::default());
        assert_eq!(entry.source, Source::Cli);
        assert!(entry.roles.is_empty());
        assert_eq!(entry.target.ssh.host_trust, HostTrust::Pin(PIN.into()));

        // Every rule, each with a message that names its flag (the name names itself).
        let with = |f: &dyn Fn(&mut TargetInput)| {
            let mut i = input("a");
            f(&mut i);
            i.check()
        };
        let schemes = |n: usize| Some((0..n).map(|i| format!("s{i}")).collect::<Vec<_>>());
        type Change = Box<dyn Fn(&mut TargetInput)>;
        let cases: Vec<(&str, Change)> = vec![
            ("Bad_Name", Box::new(|i| i.name = "Bad_Name".into())),
            ("-a", Box::new(|i| i.name = "-a".into())),
            ("aaaa", Box::new(|i| i.name = "a".repeat(64))),
            ("--host", Box::new(|i| i.host = Some(String::new()))),
            ("--port", Box::new(|i| i.port = Some(0))),
            ("--port", Box::new(|i| i.port = Some(65_536))),
            ("--port", Box::new(|i| i.port = Some(-1))),
            ("--user", Box::new(|i| i.user = String::new())),
            ("--user", Box::new(|i| i.user = "al ice".into())),
            ("--user", Box::new(|i| i.user = "al\tice".into())),
            ("--user", Box::new(|i| i.user = "a".repeat(256))),
            (
                "--host-key",
                Box::new(|i| i.host_key_sha256 = Some("SHA256:short".into())),
            ),
            (
                "--host-key",
                Box::new(|i| i.host_key_sha256 = Some("MD5:aa:bb".into())),
            ),
            (
                "--host-ca",
                Box::new(|i| {
                    i.host_key_sha256 = None;
                    i.host_ca = Some("ssh-rsa AAAAB3NzaC1yc2E".into());
                }),
            ),
            (
                "--host-ca",
                Box::new(|i| {
                    i.host_key_sha256 = None;
                    i.host_ca = Some(String::new());
                }),
            ),
            (
                "exactly one of --host-key and --host-ca",
                Box::new(|i| i.host_ca = Some(CA.into())),
            ),
            (
                "exactly one of --host-key and --host-ca",
                Box::new(|i| i.host_key_sha256 = None),
            ),
            (
                "--password-ref",
                Box::new(|i| i.password_ref = Some("Bad".into())),
            ),
            (
                "--password-ref",
                Box::new(|i| i.password_ref = Some(String::new())),
            ),
            (
                "--password-ref",
                Box::new(|i| i.password_ref = Some("x".repeat(64))),
            ),
            ("--max-sessions", Box::new(|i| i.max_sessions = Some(1))),
            ("--max-sessions", Box::new(|i| i.max_sessions = Some(257))),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some("sudo".into())),
            ),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some(String::new())),
            ),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some("/a\0b".into())),
            ),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some(format!("/{}", "s".repeat(4096)))),
            ),
            (
                "--osc8-scheme",
                Box::new(move |i| i.osc8_schemes = schemes(17)),
            ),
            (
                "--osc8-scheme",
                Box::new(|i| i.osc8_schemes = Some(vec!["HTTP".into()])),
            ),
            (
                "--osc8-scheme",
                Box::new(|i| i.osc8_schemes = Some(vec!["1http".into()])),
            ),
            (
                "--osc8-scheme",
                Box::new(|i| i.osc8_schemes = Some(vec![format!("a{}", "b".repeat(32))])),
            ),
            ("--role", Box::new(|i| i.roles = vec!["Bad_Role".into()])),
            ("--role", Box::new(|i| i.roles = vec![String::new()])),
        ];
        for (mention, change) in &cases {
            let err = with(change.as_ref()).expect_err(mention);
            assert!(err.contains(mention), "{mention}: {err}");
        }
        for forbidden in ["javascript", "vbscript", "data", "file", "blob"] {
            let err = with(&|i| i.osc8_schemes = Some(vec!["https".into(), forbidden.into()]))
                .unwrap_err();
            assert!(
                err.contains("--osc8-scheme") && err.contains(forbidden),
                "{err}"
            );
        }

        // The limits that pass.
        let entry = with(&|i| {
            i.name = "a".repeat(63);
            i.port = Some(65_535);
            i.max_sessions = Some(256);
            i.sudo_path = Some("/run/wrappers/bin/sudo".into());
            i.password_ref = Some(format!("a.b_c-{}", "d".repeat(57)));
            i.osc52 = Some(Osc52::AllowWrite);
            i.osc8_schemes = schemes(16);
            i.roles = vec!["ops".into(), "0-dev".into(), "ops".into()];
        })
        .unwrap();
        assert_eq!(entry.target.ssh.port, 65_535);
        assert_eq!(
            entry.target.password_ref,
            Some(format!("a.b_c-{}", "d".repeat(57)))
        );
        let ca = with(&|i| {
            i.host_key_sha256 = None;
            i.host_ca = Some(format!("# the lab's host CA\n{CA} lab-host-ca\n"));
            i.user = "u".repeat(255);
        })
        .unwrap();
        assert_eq!(ca.target.ssh.host_trust, HostTrust::Ca(CA.into()));
        assert_eq!(entry.target.max_sessions, 256);
        assert!(entry.target.terminal.clipboard_write);
        assert_eq!(entry.target.terminal.hyperlink_schemes.len(), 16);
        assert_eq!(entry.roles, ["0-dev", "ops"], "sorted, once each");
        assert_eq!(
            with(&|i| i.max_sessions = Some(2))
                .unwrap()
                .target
                .max_sessions,
            2
        );
        assert!(
            with(&|i| i.osc8_schemes = Some(Vec::new()))
                .unwrap()
                .target
                .terminal
                .hyperlink_schemes
                .is_empty(),
            "an empty list allows no links"
        );
    }

    /// A test CA's certificate, in PEM.
    fn test_ca_pem() -> String {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.self_signed(&key).unwrap().pem()
    }

    fn vnc_input(name: &str) -> TargetInput {
        TargetInput {
            client: false,
            client_of: None,
            kind: TargetKind::Vnc,
            port: Some(5901),
            url: None,
            headers: Vec::new(),
            user: String::new(),
            host_key_sha256: None,
            password_ref: Some("v-pw".into()),
            roles: vec!["ops".into(), "lab".into(), "ops".into()],
            tags: vec!["lab".into()],
            ..input(name)
        }
    }

    /// The CLI input's checks for vnc, the rows, and roles.
    /// Proxmox consoles: an ssh target at a guest's vncwebsocket is the guest's terminal, with no
    /// SSH account; a vnc target's is a VM's screen, whose VNC password is its ticket's.
    #[test]
    fn a_proxmox_consoles_terminal_takes_no_ssh_account() {
        const CT: &str = "wss://pve.test:8006/api2/json/nodes/pve1/lxc/101/vncwebsocket";
        const VM: &str = "wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncwebsocket";
        let console = |name: &str, kind: TargetKind, url: &str| TargetInput {
            kind,
            host: None,
            port: None,
            url: Some(url.into()),
            headers: vec!["Authorization=pve-token".into()],
            user: String::new(),
            host_key_sha256: None,
            ..input(name)
        };
        // A container's terminal, and a VM's serial port: no user, no host key, no files.
        for url in [CT, VM] {
            let entry = console("ct", TargetKind::Ssh, url).check().unwrap();
            let t = &entry.target;
            assert_eq!(t.kind, TargetKind::Ssh);
            assert_eq!(
                (t.ssh.host.as_str(), t.ssh.port, t.ssh.user.as_str()),
                ("pve.test", 8006, "")
            );
            assert_eq!(t.ssh.host_trust, HostTrust::Pin(String::new()));
            assert_eq!(t.files, Files::Off);
            assert!(t.proxmox_console().is_some());
            // The row round-trips, with '' for the SSH columns.
            let dir = tempfile::tempdir().unwrap();
            let mut store = Store::open(dir.path()).unwrap();
            assert_eq!(store.add_target(&entry, false, 1).unwrap(), Added::Added);
            assert_eq!(store.target("ct").unwrap().unwrap(), entry.target);
            assert_eq!(store.list_targets().unwrap()[0].target, entry.target);
        }
        // Each field of an SSH account is refused, naming it.
        type Change = Box<dyn Fn(&mut TargetInput)>;
        let refused: Vec<(&str, Change)> = vec![
            ("--user", Box::new(|i| i.user = "root".into())),
            (
                "--host-key",
                Box::new(|i| i.host_key_sha256 = Some(PIN.into())),
            ),
            ("--host-ca", Box::new(|i| i.host_ca = Some(CA.into()))),
            ("--max-sessions", Box::new(|i| i.max_sessions = Some(4))),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some("/usr/bin/sudo".into())),
            ),
            (
                "--password-ref",
                Box::new(|i| i.password_ref = Some("pw".into())),
            ),
            ("--files", Box::new(|i| i.files = Some("both".into()))),
        ];
        for (flag, change) in refused {
            let mut i = console("ct", TargetKind::Ssh, CT);
            change(&mut i);
            assert_eq!(
                i.check().unwrap_err(),
                format!(
                    "{flag} is for a target with SSH: a Proxmox console's terminal is the \
                     guest's own console, with no SSH in it"
                )
            );
        }
        // Any other WebSocket target of the kind is SSH inside it, and still needs its account.
        let refusal = console("ct", TargetKind::Ssh, "wss://pve.test:8006/websockify")
            .check_cli()
            .unwrap_err();
        assert!(
            refusal.message.starts_with("--user is \"\""),
            "{}",
            refusal.message
        );
        // A URL in the API's nodes that isn't quite a console's is refused as one, of either
        // kind, rather than taken as a plain WebSocket that only fails at its first open.
        let ticketed = format!("{CT}?port=5900&vncticket=t");
        let slashed = format!("{CT}/");
        let named = "wss://pve.test:8006/api2/json/nodes/pve1/qemu/vm1/vncwebsocket";
        for url in [ticketed.as_str(), slashed.as_str(), named] {
            for kind in [TargetKind::Ssh, TargetKind::Vnc] {
                let refusal = console("ct", kind, url).check_cli().unwrap_err();
                assert!(
                    refusal.message.starts_with("--url: ")
                        && refusal.message.contains("isn't a guest's console"),
                    "{url}: {}",
                    refusal.message
                );
            }
        }
        // A row with no host trust that isn't a console's is still a bad row.
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let entry = console("ct", TargetKind::Ssh, CT).check().unwrap();
        store.add_target(&entry, false, 1).unwrap();
        store
            .conn
            .execute("UPDATE targets SET ws_url = 'wss://pve.test:8006/x'", [])
            .unwrap();
        assert!(store.target("ct").is_err());

        // A VM's screen is a vnc target, with no password secret; a container's isn't one.
        let vm = console("vm", TargetKind::Vnc, VM).check().unwrap().target;
        assert_eq!((vm.kind, vm.password_ref), (TargetKind::Vnc, None));
        let mut with_password = console("vm", TargetKind::Vnc, VM);
        with_password.password_ref = Some("vnc-pw".into());
        assert_eq!(
            with_password.check().unwrap_err(),
            "--password-ref is for a VNC server's own password: a Proxmox console's is the \
             ticket Salsa asks the Proxmox API for at each open"
        );
        assert_eq!(
            console("ct", TargetKind::Vnc, CT).check().unwrap_err(),
            "--url is a Proxmox container's console, which opens as a terminal: make it an ssh \
             target (Proxmox serves a container's screen over VNC with a sign-in Salsa doesn't \
             speak)"
        );
    }

    #[test]
    fn inventory_validates_vnc_targets() {
        let entry = vnc_input("v").check().unwrap();
        let t = &entry.target;
        assert_eq!(t.kind, TargetKind::Vnc);
        assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("10.9.8.7", 5901));
        assert_eq!(t.ssh.user, "");
        assert_eq!(t.password_ref.as_deref(), Some("v-pw"));
        assert_eq!(entry.roles, ["lab", "ops"]);
        assert_eq!(t.tags, ["lab"]);
        assert_eq!(
            (t.max_sessions, t.sudo_path.as_str()),
            (10, "/usr/bin/sudo")
        );

        // Each flag that is for ssh targets is refused, naming it.
        type Change = Box<dyn Fn(&mut TargetInput)>;
        let refused: Vec<(&str, Change)> = vec![
            (
                "--host-key",
                Box::new(|i| i.host_key_sha256 = Some(PIN.into())),
            ),
            ("--host-ca", Box::new(|i| i.host_ca = Some(CA.into()))),
            ("--max-sessions", Box::new(|i| i.max_sessions = Some(4))),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some("/usr/bin/sudo".into())),
            ),
            ("--osc52", Box::new(|i| i.osc52 = Some(Osc52::Deny))),
            (
                "--osc8-scheme",
                Box::new(|i| i.osc8_schemes = Some(vec!["https".into()])),
            ),
        ];
        for (flag, change) in refused {
            let mut i = vnc_input("v");
            change(&mut i);
            assert_eq!(
                i.check().unwrap_err(),
                format!(
                    "{flag} is for ssh targets; a vnc target takes --host, --port, --user, \
                     --password-ref, --cert-sha256, --role and --tag"
                )
            );
        }
        // The checks it shares with an ssh target.
        let shared: Vec<(&str, Change)> = vec![
            ("Bad_Name", Box::new(|i| i.name = "Bad_Name".into())),
            ("--host", Box::new(|i| i.host = Some(String::new()))),
            ("--port", Box::new(|i| i.port = Some(0))),
            ("--port", Box::new(|i| i.port = Some(65_536))),
            (
                "--password-ref",
                Box::new(|i| i.password_ref = Some("Bad_Ref".into())),
            ),
            ("--role", Box::new(|i| i.roles = vec!["Ops!".into()])),
            ("--tag", Box::new(|i| i.tags = vec!["Prod".into()])),
        ];
        for (want, change) in shared {
            let mut i = vnc_input("v");
            change(&mut i);
            let err = i.check().unwrap_err();
            assert!(err.contains(want), "{want}: {err}");
        }

        // The row round-trips, with '' for the SSH columns that a vnc target lacks.
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.add_target(&entry, false, 1).unwrap(), Added::Added);
        assert_eq!(store.target("v").unwrap().unwrap(), entry.target);
        let row: (String, String, String, String) = store
            .conn
            .query_row(
                "SELECT kind, user, host_key_sha256, host_ca FROM targets WHERE name = 'v'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            ("vnc".into(), String::new(), String::new(), String::new())
        );
        let listed = store.list_targets().unwrap();
        assert_eq!(listed[0].target, entry.target);
        assert_eq!(listed[0].roles, ["lab", "ops"]);
        // An ssh target replaced by a vnc one, and back.
        store
            .add_target(&input("a").check().unwrap(), false, 1)
            .unwrap();
        let mut a = vnc_input("a").check().unwrap();
        a.roles = vec!["lab".into()];
        assert_eq!(store.add_target(&a, true, 2).unwrap(), Added::Replaced);
        assert_eq!(store.target("a").unwrap().unwrap().kind, TargetKind::Vnc);

        // A vnc target's user, for Apple Remote Desktop: 1–63 bytes with no control character,
        // and only with a password, as ARD sends both. It is stored and read back.
        let mut ard = vnc_input("mac");
        ard.user = "Ada Example".into();
        let ard = ard.check().unwrap();
        assert_eq!(ard.target.ssh.user, "Ada Example");
        assert_eq!(store.add_target(&ard, false, 1).unwrap(), Added::Added);
        assert_eq!(store.target("mac").unwrap().unwrap(), ard.target);
        assert!(store.remove_target("mac").unwrap());
        for (user, want) in [
            ("u".repeat(64), "--user is \"uuuu"),
            (
                "a\tb".into(),
                "--user is \"a\\tb\"; it must be 1 to 63 bytes",
            ),
        ] {
            let mut i = vnc_input("v");
            i.user = user;
            let err = i.check().unwrap_err();
            assert!(err.starts_with(want), "{err}");
        }
        let mut i = vnc_input("v");
        i.user = "ec2-user".into();
        i.password_ref = None;
        assert_eq!(
            i.check().unwrap_err(),
            "--user needs --password-ref: Apple Remote Desktop authentication sends the user \
             with its password"
        );

        // A vnc target's certificate pin, for VeNCrypt: an rdp pin's form, lowercased, stored in
        // host_key_sha256 and read back; refused when it isn't one, or for a Salsa client target.
        let mut tls = vnc_input("tls");
        tls.cert_sha256 = Some(CERT.to_uppercase());
        let tls = tls.check().unwrap();
        assert_eq!(tls.target.cert_sha256(), Some(CERT));
        assert_eq!(tls.target.listed_cert_sha256(), Some(CERT));
        assert_eq!(store.add_target(&tls, false, 1).unwrap(), Added::Added);
        assert_eq!(store.target("tls").unwrap().unwrap(), tls.target);
        let pin: String = store
            .conn
            .query_row(
                "SELECT host_key_sha256 FROM targets WHERE name = 'tls'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pin, CERT);
        assert!(store.remove_target("tls").unwrap());
        let mut i = vnc_input("v");
        i.cert_sha256 = Some("abc".into());
        assert!(
            i.check()
                .unwrap_err()
                .starts_with("--cert-sha256 must be the certificate's SHA-256"),
        );
        assert_eq!(vnc_input("v").check().unwrap().target.cert_sha256(), None);

        // Its CA in place of the pin: PEM, trimmed, or webpki; stored in
        // host_ca and read back. Never both, never at a url or a Salsa client, never a key's PEM
        // or text that isn't PEM, and never for an ssh or rdp target.
        let ca_pem = test_ca_pem();
        let mut by_ca = vnc_input("by-ca");
        by_ca.cert_ca = Some(format!("\n{ca_pem}\n\n"));
        let by_ca = by_ca.check().unwrap();
        assert_eq!(by_ca.target.cert_ca(), Some(ca_pem.trim()));
        assert_eq!(by_ca.target.cert_sha256(), None);
        assert_eq!(store.add_target(&by_ca, false, 1).unwrap(), Added::Added);
        assert_eq!(store.target("by-ca").unwrap().unwrap(), by_ca.target);
        let (pin, ca): (String, String) = store
            .conn
            .query_row(
                "SELECT host_key_sha256, host_ca FROM targets WHERE name = 'by-ca'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((pin.as_str(), ca.as_str()), ("", ca_pem.trim()));
        assert!(store.remove_target("by-ca").unwrap());
        let mut web = vnc_input("v");
        web.cert_ca = Some("webpki".into());
        assert_eq!(web.check().unwrap().target.cert_ca(), Some("webpki"));
        let refused = |edit: &dyn Fn(&mut TargetInput)| {
            let mut i = vnc_input("v");
            i.cert_ca = Some(ca_pem.clone());
            edit(&mut i);
            i.check().unwrap_err()
        };
        assert_eq!(
            refused(&|i| i.cert_sha256 = Some(CERT.into())),
            "--cert-ca is in place of --cert-sha256: give one, not both (the VNC server's \
             certificate is trusted by its pin or by its CA)"
        );
        let elsewhere = "--cert-ca is for a vnc target at --host and --port: the VNC server's own \
                         certificate";
        assert_eq!(
            refused(&|i| {
                (i.host, i.port) = (None, None);
                i.url = Some("wss://gw.test/vnc".into());
            }),
            elsewhere
        );
        assert_eq!(
            refused(&|i| {
                (i.host, i.port) = (None, None);
                i.client = true;
            }),
            elsewhere
        );
        let key = rcgen::KeyPair::generate().unwrap().serialize_pem();
        for (text, want) in [
            ("not pem", "--cert-ca: the CA certificates must be PEM"),
            (
                key.as_str(),
                "--cert-ca: the CA certificates hold a PRIVATE KEY block",
            ),
            (
                "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
                "--cert-ca: the CA certificates' block 1 isn't a CA's certificate",
            ),
        ] {
            let err = refused(&|i| i.cert_ca = Some(text.into()));
            assert!(err.starts_with(want), "{text}: {err}");
            assert!(
                err.ends_with("or \"webpki\" for the web PKI's roots"),
                "{err}"
            );
        }
        let big = format!("{ca_pem}{}", "#".repeat(crate::providers::MAX_CA));
        assert!(
            refused(&|i| i.cert_ca = Some(big.clone())).starts_with("--cert-ca must be at most")
        );
        let mut ssh = input("s");
        ssh.cert_ca = Some(ca_pem.clone());
        assert_eq!(ssh.check().unwrap_err(), "--cert-ca is for vnc targets");
        let mut rdp = rdp_input("r");
        rdp.cert_ca = Some(ca_pem.clone());
        assert_eq!(rdp.check().unwrap_err(), "--cert-ca is for vnc targets");

        // A bad vnc row is refused, as a bad row is: with an ssh host key's pin, or an ssh host
        // CA's key where its certificate's CA belongs.
        for (column, value) in [("host_key_sha256", PIN), ("host_ca", CA)] {
            store
                .conn
                .execute(
                    &format!("UPDATE targets SET {column} = ?1 WHERE name = 'v'"),
                    params![value],
                )
                .unwrap();
            assert!(store.target("v").is_err(), "a vnc row with {column}");
            store
                .conn
                .execute(
                    &format!("UPDATE targets SET {column} = '' WHERE name = 'v'"),
                    [],
                )
                .unwrap();
        }
        assert!(store.target("v").unwrap().is_some());

        // usable_targets lists both kinds, by role.
        store
            .add_target(&input("s").check().unwrap(), false, 1)
            .unwrap();
        let mut s = input("s");
        s.roles = vec!["ops".into()];
        store.add_target(&s.check().unwrap(), true, 1).unwrap();
        store.grant("alice@example.test", "ops", 1).unwrap();
        let alice = store
            .upsert_user(
                &crate::users::Identity {
                    issuer: "https://idp.example".into(),
                    subject: "a".into(),
                    email: Some("alice@example.test".into()),
                    email_verified: true,
                    name: None,
                },
                10,
            )
            .unwrap();
        let alice = Principal::User(alice);
        assert_eq!(
            store.usable_targets(&alice).unwrap(),
            [
                ("s".to_owned(), TargetKind::Ssh),
                ("v".to_owned(), TargetKind::Vnc)
            ]
        );
        assert!(store.usable_target(&alice, "v").unwrap().is_some());
        assert!(store.usable_target(&alice, "a").unwrap().is_none(), "lab");
        assert_eq!(
            store.usable_targets(&Principal::Dev).unwrap(),
            [
                ("a".to_owned(), TargetKind::Vnc),
                ("s".to_owned(), TargetKind::Ssh),
                ("v".to_owned(), TargetKind::Vnc)
            ]
        );
    }

    const CERT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn rdp_input(name: &str) -> TargetInput {
        TargetInput {
            client: false,
            client_of: None,
            kind: TargetKind::Rdp,
            port: Some(3389),
            url: None,
            headers: Vec::new(),
            user: "CORP\\alice".into(),
            host_key_sha256: None,
            password_ref: Some("r-pw".into()),
            roles: vec!["ops".into()],
            tags: vec!["lab".into()],
            cert_sha256: Some(CERT.into()),
            // This target logs in with NTLM, which is an opt-in.
            rdp_login: RdpLoginInput {
                auth: Some("ntlm".into()),
                ..RdpLoginInput::default()
            },
            ..input(name)
        }
    }

    /// What a person sees of a target's address beside its name: a TCP
    /// address's host, a WebSocket URL's host alone, and none for a client target.
    #[test]
    fn usable_targets_shown_give_the_host_a_person_may_see() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let ws = TargetInput {
            host: None,
            port: None,
            url: Some("wss://ws.example:8443/ssh?token=x".into()),
            ..input("w")
        };
        let client = TargetInput {
            client: true,
            host: None,
            port: None,
            ..vnc_input("c")
        };
        // An ssh target through c's client names c as its host, not a host.
        let shell = TargetInput {
            client_of: Some("c".into()),
            host: None,
            port: None,
            ..input("c-sh")
        };
        for t in [input("s"), ws, client, shell] {
            store.add_target(&t.check().unwrap(), false, 1).unwrap();
        }
        let shown = |name: &str, kind, host: Option<&str>| UsableTarget {
            group: None,
            name: name.into(),
            kind,
            host: host.map(str::to_owned),
        };
        assert_eq!(
            store.usable_targets_shown(&Principal::Dev).unwrap(),
            [
                shown("c", TargetKind::Vnc, None),
                shown("c-sh", TargetKind::Ssh, None),
                shown("s", TargetKind::Ssh, Some("10.9.8.7")),
                shown("w", TargetKind::Ssh, Some("ws.example")),
            ]
        );
    }

    /// With 5,000 targets, 50 roles and alice able to use 3,000, a page of
    /// either list, with and without `q` and `kind`, after a cursor or not, is at most the rows
    /// asked for, read in the names' order by an index (no sort of every row), and the pages
    /// walked one after another are the whole list, once each.
    #[test]
    fn a_page_of_targets_reads_a_page_from_the_store() {
        const TARGETS: usize = 5_000;
        const ROLES: usize = 50;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        // Target i has role i % 50, and every tenth is a vnc target.
        let entries: Vec<Entry> = (0..TARGETS)
            .map(|i| {
                let base = if i % 10 == 7 {
                    vnc_input(&format!("zz-{i:04}"))
                } else {
                    input(&format!("zz-{i:04}"))
                };
                TargetInput {
                    roles: vec![format!("role-{:02}", i % ROLES)],
                    ..base
                }
                .check()
                .unwrap()
            })
            .collect();
        store.add_targets(&entries, 1).unwrap();
        // A sandbox target of another's is in neither list.
        let mut sandbox = Target::vnc(
            "sbx-other".into(),
            "sbx.invalid".into(),
            443,
            None,
            Vec::new(),
        );
        sandbox.sandbox = Some(Sandbox {
            owner: "sp-other".into(),
            expires_at: i64::MAX,
        });
        store.register_sandbox_target(&sandbox, 1).unwrap();
        let roles: Vec<String> = (0..30).map(|r| format!("role-{r:02}")).collect();
        store.grant_roles("alice@example.test", &roles, 1).unwrap();
        let alice = store
            .upsert_user(
                &crate::users::Identity {
                    issuer: "https://idp.example".into(),
                    subject: "a".into(),
                    email: Some("alice@example.test".into()),
                    email_verified: true,
                    name: None,
                },
                10,
            )
            .unwrap();
        let alice = Principal::User(alice);
        let names = |page: Vec<UsableTarget>| page.into_iter().map(|t| t.name).collect::<Vec<_>>();
        fn page<'a>(
            q: Option<&'a str>,
            kind: Option<TargetKind>,
            after: Option<&'a str>,
            limit: usize,
        ) -> TargetQuery<'a> {
            TargetQuery {
                q,
                kind,
                after,
                limit,
                ..TargetQuery::default()
            }
        }

        // The first page: 51 rows asked, 51 read, by name.
        let first = store
            .usable_targets_page(&alice, &page(None, None, None, 51))
            .unwrap();
        assert_eq!(first.len(), 51);
        assert_eq!(first[0].name, "zz-0000");
        assert_eq!(first[1].name, "zz-0001");
        // role-30 and above aren't alice's: zz-0030 isn't hers, zz-0050 is.
        assert!(!first.iter().any(|t| t.name == "zz-0030"));
        assert_eq!(first[30].name, "zz-0050");
        assert_eq!(first[0].host.as_deref(), Some("10.9.8.7"));
        // Walked page by page, the whole list: 3,000 of hers, once each, in order.
        let mut seen = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let rows = store
                .usable_targets_page(&alice, &page(None, None, after.as_deref(), 200))
                .unwrap();
            assert!(rows.len() <= 200);
            let Some(last) = rows.last() else { break };
            after = Some(last.name.clone());
            seen.extend(names(rows));
        }
        assert_eq!(seen.len(), 3_000);
        assert!(seen.windows(2).all(|w| w[0] < w[1]));
        // A search finds the one target, of either case, and a page of the dev user's is 50 too.
        let found = store
            .usable_targets_page(&alice, &page(Some("ZZ-4029"), None, None, 51))
            .unwrap();
        assert_eq!(names(found), ["zz-4029"]);
        assert!(
            store
                .usable_targets_page(&alice, &page(Some("zz-4998"), None, None, 51))
                .unwrap()
                .is_empty(),
            "role-48 isn't alice's"
        );
        // `%` and `_` in a search are themselves.
        assert!(
            store
                .usable_targets_page(&alice, &page(Some("zz_"), None, None, 51))
                .unwrap()
                .is_empty()
        );
        let vnc = store
            .usable_targets_page(
                &alice,
                &page(None, Some(TargetKind::Vnc), Some("zz-0100"), 3),
            )
            .unwrap();
        assert!(vnc.iter().all(|t| t.kind == TargetKind::Vnc));
        assert_eq!(names(vnc), ["zz-0107", "zz-0117", "zz-0127"]);
        let dev = store
            .usable_targets_page(&Principal::Dev, &page(Some("zz-49"), None, None, 51))
            .unwrap();
        assert_eq!(dev.len(), 51);
        assert_eq!(dev[0].name, "zz-4900");

        // A token's or a run's targets narrow it, in the same read.
        let run = Principal::Run(Box::new(crate::RunPrincipal::new(
            "ru-1",
            alice.id(),
            &["zz-0001".into(), "zz-0030".into(), "zz-0002".into()],
        )));
        assert_eq!(
            names(
                store
                    .usable_targets_page(&run, &page(None, None, None, 51))
                    .unwrap()
            ),
            ["zz-0001", "zz-0002"]
        );

        // The admin's list: every target but sandboxes, filtered and paged alike.
        let admin = store
            .admin_targets_page(&page(None, None, Some("zz-4997"), 51))
            .unwrap();
        let admin: Vec<&str> = admin.iter().map(|a| a.entry.target.name.as_str()).collect();
        assert_eq!(admin, ["zz-4998", "zz-4999"]);
        let admin = store
            .admin_targets_page(&page(Some("4999"), Some(TargetKind::Ssh), None, 51))
            .unwrap();
        assert_eq!(admin.len(), 1);
        assert_eq!(admin[0].entry.roles, ["role-49"]);
        assert_eq!(
            store
                .admin_targets_page(&page(None, None, None, 51))
                .unwrap()
                .len(),
            51
        );

        // The reads' plans, on SQLite: by the names' index or `targets_kind`'s, in their order,
        // with no sort of every row and no scan of another table.
        if store.backend() == crate::db::Backend::Sqlite {
            let plan = |sql: &str, args: Vec<Value>| -> String {
                let rows: Vec<String> = store
                    .conn
                    .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                    .unwrap()
                    .query_map(crate::db::params_from_iter(args), |r| r.get::<_, String>(3))
                    .unwrap()
                    .collect::<crate::db::Result<_>>()
                    .unwrap();
                rows.join("\n")
            };
            for (q, kind, after) in [
                (None, None, None),
                (Some("zz-4999"), None, None),
                (None, Some(TargetKind::Rdp), None),
                (Some("49"), Some(TargetKind::Vnc), Some("zz-1000")),
            ] {
                let query = page(q, kind, after, 51);
                let (sql, args) = usable_page_sql(&alice, &query);
                let usable = plan(&sql, args);
                assert!(!usable.contains("TEMP B-TREE"), "{usable}");
                assert!(!usable.contains("SCAN tr"), "{usable}");
                let (sql, args) = admin_page_sql(&query);
                let admin = plan(&sql, args);
                assert!(!admin.contains("TEMP B-TREE"), "{admin}");
                if kind.is_some() {
                    assert!(usable.contains("USING INDEX targets_kind"), "{usable}");
                    assert!(admin.contains("USING INDEX targets_kind"), "{admin}");
                }
            }
        }
    }

    /// The store counts each change to who may use what
    /// (`access_changes`), whatever writes it, and the access sweep reads every session's access
    /// again only when the count moved: a target, its roles, its folder and a folder's roles, a
    /// person's grants and their account turned off, a service principal's roles, a provider, its
    /// roles and its settings. A change that says nothing of who may use what, a target's address,
    /// isn't counted.
    #[test]
    fn each_change_to_who_may_use_what_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let last = std::cell::Cell::new(store.access_changes().unwrap());
        let moved = |store: &mut Store, what: &str| {
            let now = store.access_changes().unwrap();
            assert!(
                now > last.get(),
                "{what} isn't counted ({}, then {now})",
                last.get()
            );
            last.set(now);
        };
        store
            .add_target(&input("s").check().unwrap(), false, 1)
            .unwrap();
        moved(&mut store, "a target added");
        let alice = alice(&mut store, &["ops"]);
        moved(&mut store, "a grant");
        let id = alice.id().to_owned();
        for (what, sql) in [
            (
                "a target's roles",
                "INSERT INTO target_roles (target, role) VALUES ('s', 'lab')".to_owned(),
            ),
            (
                "a target's owner",
                "UPDATE targets SET owner = 'u-x' WHERE name = 's'".to_owned(),
            ),
            (
                "a folder's roles",
                "INSERT INTO target_groups (path, parent, created_at) VALUES ('lab', '', 1); \
                 INSERT INTO target_group_roles (path, role) VALUES ('lab', 'ops')"
                    .to_owned(),
            ),
            (
                "a target put in a folder",
                "INSERT INTO target_group_members (target, path) VALUES ('s', 'lab')".to_owned(),
            ),
            (
                "an account turned off",
                format!(
                    "INSERT INTO disabled_users (user_id, disabled_at, disabled_by) \
                     VALUES ('{id}', 1, 'dev')"
                ),
            ),
            (
                "an email",
                format!("UPDATE users SET email = 'alice2@example.test' WHERE id = '{id}'"),
            ),
        ] {
            store.execute_batch(&sql).unwrap();
            moved(&mut store, what);
        }
        store
            .revoke_roles("alice@example.test", &["ops".to_owned()], 2)
            .unwrap();
        moved(&mut store, "a revoke");
        let key = crate::oauth::client::ClientKey::from_pkcs8(
            &crate::oauth::client::ClientKey::generate_pkcs8(),
        )
        .unwrap()
        .jwk()
        .clone();
        store
            .add_principal("ci", &key, &["ops".to_owned()], 1)
            .unwrap();
        moved(&mut store, "a service principal's roles");
        // A provider, its roles and its settings: a run's rights, and the provider it asks.
        let mut settings = crate::providers::Settings {
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            base_url: "http://127.0.0.1:9".into(),
            roles: vec!["lab".into()],
            run_tokens: 1000,
            ca_certificates: String::new(),
        };
        for what in [
            "a provider added",
            "a provider's roles",
            "a provider's settings",
        ] {
            match what {
                "a provider's roles" => settings.roles = vec!["ops".into()],
                "a provider's settings" => settings.model = "claude-sonnet-5-5".into(),
                _ => {}
            }
            let precondition = if what == "a provider added" {
                salsa_ipc::keys::Precondition::Absent
            } else {
                salsa_ipc::keys::Precondition::Exists
            };
            store
                .put_provider("claude", &settings, false, &precondition, "dev", 1)
                .unwrap()
                .unwrap();
            moved(&mut store, what);
        }
        store
            .execute_batch("UPDATE targets SET host = '10.0.0.9' WHERE name = 's'")
            .unwrap();
        assert_eq!(
            store.access_changes().unwrap(),
            last.get(),
            "an address is counted"
        );
        assert!(store.remove_target("s").unwrap());
        moved(&mut store, "a target removed");
    }

    fn alice(store: &mut Store, roles: &[&str]) -> Principal {
        let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
        store.grant_roles("alice@example.test", &roles, 1).unwrap();
        Principal::User(
            store
                .upsert_user(
                    &crate::users::Identity {
                        issuer: "https://idp.example".into(),
                        subject: "a".into(),
                        email: Some("alice@example.test".into()),
                        email_verified: true,
                        name: None,
                    },
                    10,
                )
                .unwrap(),
        )
    }

    fn opened(target: &str, kind: &'static str) -> crate::audit::Event {
        crate::audit::Event::SessionOpened {
            kind,
            target: target.into(),
            ssh_user: "dev".into(),
            handle: None,
            user: None,
        }
    }

    /// A person's recent targets are their own opens
    /// (terminals and desktops, not an agent's), newest first, each once, of the targets they may
    /// use now; the upgrade to version 42 fills them from the log, as the opens since keep them.
    #[test]
    fn recent_targets_are_kept_beside_the_log_and_filled_from_it_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for (name, roles) in [
            ("a", ["ops"]),
            ("b", ["ops"]),
            ("c", ["lab"]),
            ("d", ["ops"]),
        ] {
            let entry = TargetInput {
                roles: roles.iter().map(|r| (*r).to_owned()).collect(),
                ..input(name)
            };
            store.add_target(&entry.check().unwrap(), false, 1).unwrap();
        }
        let alice = alice(&mut store, &["ops"]);
        let u = alice.id().to_owned();
        let open = |store: &mut Store, actor: &str, target: &str, kind, at| {
            store
                .audit_append(actor, "s-0", &opened(target, kind), at)
                .unwrap();
        };
        open(&mut store, &u, "a", "terminal", 1_000);
        open(&mut store, &u, "b", "desktop", 2_000);
        open(&mut store, &u, "c", "terminal", 3_000);
        open(&mut store, "u-other", "d", "terminal", 4_000);
        open(&mut store, &u, "d", "agent", 5_000);
        open(&mut store, &u, "a", "terminal", 6_000);
        let recent = |store: &Store, limit| -> Vec<(String, String)> {
            store
                .recent_usable_targets(&alice, limit)
                .unwrap()
                .into_iter()
                .map(|(t, at)| (t.name, at))
                .collect()
        };
        let at = crate::store::rfc3339;
        // c (lab) isn't hers to use; d she opened only as an agent; a once, at its newest.
        let want = vec![("a".to_owned(), at(6_000)), ("b".to_owned(), at(2_000))];
        assert_eq!(recent(&store, 6), want);
        assert_eq!(recent(&store, 1), want[..1]);
        assert!(recent(&store, 0).is_empty());

        // A store from before version 42 gets them from its log at the upgrade.
        store
            .execute_batch("DROP TABLE recent_targets; DROP INDEX targets_kind")
            .unwrap();
        store.set_version(41).unwrap();
        drop(store);
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
        assert_eq!(recent(&store, 6), want);
        open(&mut store, &u, "b", "terminal", 7_000);
        assert_eq!(
            recent(&store, 6),
            [("b".to_owned(), at(7_000)), ("a".to_owned(), at(6_000))]
        );
    }

    /// A person who opened one target, and an audit log of a million entries
    /// (ten thousand on Postgres) after it: their recent targets are read from their own rows, by
    /// their index, and the log isn't read at all.
    #[test]
    fn recent_targets_read_no_log() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let entry = TargetInput {
            roles: vec!["ops".into()],
            ..input("only")
        };
        store.add_target(&entry.check().unwrap(), false, 1).unwrap();
        let alice = alice(&mut store, &["ops"]);
        store
            .audit_append(alice.id(), "s-0", &opened("only", "terminal"), 1_000)
            .unwrap();
        let many = match store.backend() {
            crate::db::Backend::Sqlite => 1_000_000,
            crate::db::Backend::Postgres => 10_000,
        };
        store
            .execute_batch(&format!(
                "INSERT INTO audit (seq, entry, hash) \
                 WITH RECURSIVE n (i) AS (SELECT 2 UNION ALL SELECT i + 1 FROM n WHERE i < {}) \
                 SELECT i, '{{}}', x'00' FROM n",
                many + 1
            ))
            .unwrap();
        let count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, many + 1);
        let recent = store.recent_usable_targets(&alice, 6).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].0.name, "only");
        if store.backend() == crate::db::Backend::Sqlite {
            let (sql, args) = recent_sql(&alice, 6);
            let plan: Vec<String> = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(crate::db::params_from_iter(args), |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            let plan = plan.join("\n");
            assert!(
                plan.contains("SEARCH r USING INDEX recent_targets_actor"),
                "{plan}"
            );
            assert!(!plan.contains("audit"), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }

    /// `--class` is an rdp target's, `full` without it; any other name and any other
    /// kind refused by the flag; the store keeps it, and an edit back to `full` reads as `full`.
    #[test]
    fn rdp_class_is_a_target_s_own_and_its_edit_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let with = |class: Option<&str>| TargetInput {
            class: class.map(str::to_owned),
            ..rdp_input("r")
        };
        assert_eq!(with(None).check().unwrap().target.rdp_class, RdpClass::Full);
        store
            .add_target(&with(Some("lean")).check().unwrap(), false, 1)
            .unwrap();
        store
            .add_target(&rdp_input("f").check().unwrap(), false, 1)
            .unwrap();
        let class = |name: &str| store.target(name).unwrap().unwrap().rdp_class;
        assert_eq!((class("r"), class("f")), (RdpClass::Lean, RdpClass::Full));
        store
            .add_target(&with(Some("full")).check().unwrap(), true, 2)
            .unwrap();
        let class = |name: &str| store.target(name).unwrap().unwrap().rdp_class;
        assert_eq!(class("r"), RdpClass::Full);
        assert_eq!(
            with(Some("Lean")).check().unwrap_err(),
            "--class must be one of full, lean; got \"Lean\""
        );
        for other in [input("s"), vnc_input("v")] {
            let i = TargetInput {
                class: Some("lean".into()),
                ..other
            };
            assert_eq!(i.check().unwrap_err(), "--class is for rdp targets");
        }
    }

    /// `--audio` is an rdp target's, `on` without it; any other name and any
    /// other kind refused by the flag; the store keeps `off` (a row only then), an edit back to
    /// `on` reads as `on`, and a rename keeps it.
    #[test]
    fn rdp_audio_is_a_target_s_own_and_its_edit_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let with = |audio: Option<&str>| TargetInput {
            audio: audio.map(str::to_owned),
            ..rdp_input("r")
        };
        assert_eq!(with(None).check().unwrap().target.rdp_audio, RdpAudio::On);
        store
            .add_target(&with(Some("off")).check().unwrap(), false, 1)
            .unwrap();
        store
            .add_target(&rdp_input("f").check().unwrap(), false, 1)
            .unwrap();
        let audio = |store: &Store, name: &str| store.target(name).unwrap().unwrap().rdp_audio;
        assert_eq!(
            (audio(&store, "r"), audio(&store, "f")),
            (RdpAudio::Off, RdpAudio::On)
        );
        let rows = |store: &Store| {
            store
                .conn
                .query_row("SELECT COUNT(*) FROM target_rdp_audio_off", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(rows(&store), 1);
        store
            .rename_target(
                "r",
                "r2",
                "u-admin",
                2,
                || Ok(Vec::new()),
                |_, sealed| Some(sealed.to_vec()),
            )
            .unwrap();
        assert_eq!(audio(&store, "r2"), RdpAudio::Off);
        store
            .add_target(
                &TargetInput {
                    name: "r2".into(),
                    ..with(Some("on"))
                }
                .check()
                .unwrap(),
                true,
                3,
            )
            .unwrap();
        assert_eq!(audio(&store, "r2"), RdpAudio::On);
        assert_eq!(rows(&store), 0);
        assert_eq!(
            with(Some("Off")).check().unwrap_err(),
            "--audio must be one of on, off; got \"Off\""
        );
        for other in [input("s"), vnc_input("v")] {
            let i = TargetInput {
                audio: Some("off".into()),
                ..other
            };
            assert_eq!(i.check().unwrap_err(), "--audio is for rdp targets");
        }
    }

    /// `--session-host` is an rdp target's, each `HOST[:PORT]=SHA256` with
    /// the target's port without one; the store keeps them (a row only when there are any), a
    /// replacement without them has none, and any other kind refuses the flag.
    #[test]
    fn rdp_session_hosts_are_a_target_s_own_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let pin = "cd".repeat(32);
        let with = |hosts: &[String]| TargetInput {
            session_hosts: hosts.to_vec(),
            ..rdp_input("r")
        };
        let hosts = [
            format!("RDSH2.corp.example={pin}"),
            format!("rdsh1.corp.example:3390={pin}"),
        ];
        let entry = with(&hosts).check().unwrap();
        let port = entry.target.ssh.port;
        store.add_target(&entry, false, 1).unwrap();
        let read = store.target("r").unwrap().unwrap().rdp_session_hosts;
        let specs: Vec<String> = read.iter().map(SessionHost::spec).collect();
        assert_eq!(
            specs,
            [
                format!("rdsh1.corp.example:3390={pin}"),
                format!("rdsh2.corp.example:{port}={pin}"),
            ]
        );
        store
            .add_target(&with(&[]).check().unwrap(), true, 2)
            .unwrap();
        assert!(
            store
                .target("r")
                .unwrap()
                .unwrap()
                .rdp_session_hosts
                .is_empty()
        );
        assert!(
            with(&[format!("10.1.2.3={pin}")])
                .check()
                .unwrap_err()
                .starts_with("--session-host: a session host is named by its DNS name")
        );
        for other in [input("s"), vnc_input("v")] {
            let i = TargetInput {
                session_hosts: vec![format!("h.corp={pin}")],
                ..other
            };
            assert_eq!(i.check().unwrap_err(), "--session-host is for rdp targets");
        }
    }

    /// The rich clipboard: `--clipboard-formats` and `--clipboard-max-image-bytes`
    /// are a desktop target's; the formats always include text and name each once; the image
    /// limit is 1 to 8 MiB; the store keeps them (a row of `target_clipboard` only when they
    /// aren't the defaults), and a replacement without them has the defaults again.
    #[test]
    fn target_clipboard_formats_and_image_limit() {
        for make in [vnc_input, rdp_input] {
            let t = make("d").check().unwrap().target;
            assert_eq!(t.clipboard.formats(), "text-html-image");
            assert_eq!(t.clipboard.max_image_bytes, 8 * 1024 * 1024);
            let mut i = make("d");
            i.clipboard_formats = Some("text".into());
            i.clipboard_max_image_bytes = Some(1);
            let t = i.check().unwrap().target;
            assert_eq!(t.clipboard.formats(), "text");
            assert_eq!(t.clipboard.max_image_bytes, 1);
            for bad in ["html", "text-text", "image-text", "text,html", "text-rtf"] {
                let mut i = make("d");
                i.clipboard_formats = Some(bad.into());
                assert_eq!(
                    i.check().unwrap_err(),
                    format!(
                        "--clipboard-formats must be one of text, text-html, text-image, \
                         text-html-image; got {bad:?}"
                    )
                );
            }
            for n in [0, 8 * 1024 * 1024 + 1, -1] {
                let mut i = make("d");
                i.clipboard_max_image_bytes = Some(n);
                assert!(
                    i.check()
                        .unwrap_err()
                        .contains("--clipboard-max-image-bytes must be 1 to 8388608"),
                    "{n}"
                );
            }
        }
        let mut i = input("s");
        i.clipboard_formats = Some("text".into());
        assert_eq!(
            i.check().unwrap_err(),
            "--clipboard-formats is for vnc and rdp targets"
        );
        let mut i = input("s");
        i.clipboard_max_image_bytes = Some(5);
        assert_eq!(
            i.check().unwrap_err(),
            "--clipboard-max-image-bytes is for vnc and rdp targets"
        );

        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut text_only = rdp_input("r");
        text_only.clipboard_formats = Some("text-image".into());
        text_only.clipboard_max_image_bytes = Some(4096);
        store
            .add_target(&text_only.check().unwrap(), false, 1)
            .unwrap();
        store
            .add_target(&vnc_input("v").check().unwrap(), false, 1)
            .unwrap();
        let rows = |store: &Store| -> i64 {
            store
                .conn
                .query_row("SELECT COUNT(*) FROM target_clipboard", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(rows(&store), 1, "the default has no row");
        let policy = |store: &Store, name: &str| {
            let listed = store.list_targets().unwrap();
            let t = &listed
                .iter()
                .find(|e| e.target.name == name)
                .unwrap()
                .target;
            (t.clipboard.formats(), t.clipboard.max_image_bytes)
        };
        assert_eq!(policy(&store, "r"), ("text-image", 4096));
        assert_eq!(policy(&store, "v"), ("text-html-image", 8 << 20));
        store
            .add_target(&rdp_input("r").check().unwrap(), true, 2)
            .unwrap();
        assert_eq!(policy(&store, "r"), ("text-html-image", 8 << 20));
        assert_eq!(rows(&store), 0);
    }

    /// The clipboard flags are a vnc or rdp target's; an ssh target refuses
    /// each; the size is 1 to 1 MiB; the row keeps the policy, and an ssh target's reads as none.
    #[test]
    fn target_clipboard_flags_are_for_desktop_targets() {
        // The default, for both kinds: both directions, and 1 MiB.
        for entry in [vnc_input("v").check(), rdp_input("r").check()] {
            let t = entry.unwrap().target;
            assert_eq!(t.clipboard, ClipboardPolicy::default());
            assert_eq!(t.clipboard.mode(), "both");
            assert_eq!(t.clipboard.max_bytes, 1_048_576);
        }
        // Each of the four values, with a size, on each kind.
        for make in [vnc_input, rdp_input] {
            for mode in ClipboardPolicy::MODES {
                let mut i = make("d");
                i.clipboard = Some(mode.into());
                i.clipboard_max_bytes = Some(4096);
                let t = i.check().unwrap().target;
                assert_eq!((t.clipboard.mode(), t.clipboard.max_bytes), (mode, 4096));
                assert_eq!(t.clipboard_policy(), Some(t.clipboard));
            }
            // The size's range, at its edges.
            for (n, ok) in [(1, true), (1_048_576, true), (0, false), (1_048_577, false)] {
                let mut i = make("d");
                i.clipboard_max_bytes = Some(n);
                match i.check() {
                    Ok(e) => {
                        assert!(ok, "{n} was accepted");
                        assert_eq!(i64::from(e.target.clipboard.max_bytes), n);
                        assert_eq!(e.target.clipboard.mode(), "both");
                    }
                    Err(e) => {
                        assert!(!ok, "{n} was refused: {e}");
                        assert!(e.contains("--clipboard-max-bytes"), "{e}");
                    }
                }
            }
            for n in [-1, i64::from(u32::MAX) + 1, i64::MAX] {
                let mut i = make("d");
                i.clipboard_max_bytes = Some(n);
                assert!(i.check().unwrap_err().contains("--clipboard-max-bytes"));
            }
            let mut i = make("d");
            i.clipboard = Some("sideways".into());
            let err = i.check().unwrap_err();
            assert!(
                err.contains("--clipboard ") && err.contains("sideways"),
                "{err}"
            );
        }
        // An ssh target refuses each flag by name, and has no policy.
        let mut i = input("s");
        i.clipboard = Some("both".into());
        assert_eq!(
            i.check().unwrap_err(),
            "--clipboard is for vnc and rdp targets"
        );
        let mut i = input("s");
        i.clipboard_max_bytes = Some(4096);
        assert_eq!(
            i.check().unwrap_err(),
            "--clipboard-max-bytes is for vnc and rdp targets"
        );
        assert_eq!(input("s").check().unwrap().target.clipboard_policy(), None);

        // The row keeps the policy, a replacement changes it, and the audit entry carries it.
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path())
            .unwrap()
            .audited_as("local:admin".into());
        let mut narrow = vnc_input("v");
        narrow.clipboard = Some("to-remote".into());
        narrow.clipboard_max_bytes = Some(4096);
        store
            .add_target(&narrow.check().unwrap(), false, 1)
            .unwrap();
        let mut off = rdp_input("r");
        off.clipboard = Some("off".into());
        store.add_target(&off.check().unwrap(), false, 1).unwrap();
        store
            .add_target(&input("s").check().unwrap(), false, 1)
            .unwrap();
        let policy = |store: &Store, name: &str| {
            let listed = store.list_targets().unwrap();
            let t = &listed
                .iter()
                .find(|e| e.target.name == name)
                .unwrap()
                .target;
            t.clipboard_policy().map(|p| (p.mode(), p.max_bytes))
        };
        assert_eq!(policy(&store, "v"), Some(("to-remote", 4096)));
        assert_eq!(policy(&store, "r"), Some(("off", 1_048_576)));
        assert_eq!(policy(&store, "s"), None);
        let mut from = vnc_input("v");
        from.clipboard = Some("from-remote".into());
        store.add_target(&from.check().unwrap(), true, 2).unwrap();
        assert_eq!(policy(&store, "v"), Some(("from-remote", 1_048_576)));
        let entries = store.audit_entries(0).unwrap();
        let detail = |subject: &str, nth: usize| -> serde_json::Value {
            let found: Vec<_> = entries
                .iter()
                .filter(|e| e.subject == subject && e.action == "target.added")
                .collect();
            found[nth].detail.clone()
        };
        assert_eq!(detail("v", 0)["clipboard"], "to-remote");
        assert_eq!(detail("v", 0)["clipboard_max_bytes"], 4096);
        assert_eq!(detail("v", 0)["clipboard_formats"], "text-html-image");
        assert_eq!(detail("v", 1)["clipboard"], "from-remote");
        assert_eq!(detail("r", 0)["clipboard"], "off");
        assert!(detail("s", 0).get("clipboard").is_none());
        assert!(detail("s", 0).get("clipboard_max_bytes").is_none());
    }

    /// The CLI input's checks for rdp (its user and pin in each form, each
    /// refusal and its message), the SSH-only refusals, storage in the existing columns, and the
    /// rows read back with their pins.
    #[test]
    fn inventory_validates_rdp_targets() {
        let entry = rdp_input("r").check().unwrap();
        let t = &entry.target;
        assert_eq!(t.kind, TargetKind::Rdp);
        assert_eq!((t.ssh.host.as_str(), t.ssh.port), ("10.9.8.7", 3389));
        assert_eq!(t.ssh.user, "CORP\\alice");
        assert_eq!(t.password_ref.as_deref(), Some("r-pw"));
        assert_eq!(t.cert_sha256(), Some(CERT));
        assert_eq!(entry.roles, ["ops"]);
        assert_eq!(t.tags, ["lab"]);

        // --user: USER, DOMAIN\USER and USER@DOMAIN, 1–256 bytes, as given.
        let upper_colons = CERT
            .to_ascii_uppercase()
            .as_bytes()
            .chunks(2)
            .map(|p| std::str::from_utf8(p).unwrap())
            .collect::<Vec<_>>()
            .join(":");
        for user in [
            "alice",
            "CORP\\alice",
            "alice@corp.example",
            &"u".repeat(256),
        ] {
            let mut i = rdp_input("r");
            i.user = user.into();
            assert_eq!(i.check().unwrap().target.ssh.user, user);
        }
        for user in [
            "",
            "a\\b\\c",
            "\\alice",
            "CORP\\",
            "al\nice",
            &"u".repeat(257),
        ] {
            let mut i = rdp_input("r");
            i.user = user.into();
            let err = i.check().unwrap_err();
            assert!(
                err.starts_with(
                    "--user must be USER, DOMAIN\\USER or USER@DOMAIN: 1–256 bytes without \
                     control characters, not \""
                ),
                "{user:?}: {err}"
            );
        }
        // --cert-sha256: 64 hex digits in either case, optionally colon-separated; stored in
        // lower case without colons.
        for pin in [
            CERT.to_owned(),
            CERT.to_ascii_uppercase(),
            upper_colons.clone(),
        ] {
            let mut i = rdp_input("r");
            i.cert_sha256 = Some(pin);
            assert_eq!(i.check().unwrap().target.cert_sha256(), Some(CERT));
        }
        for pin in [
            &CERT[..62],
            &format!("{}g", &CERT[..63]),
            &format!("{CERT}00"),
            &upper_colons.replacen(':', "", 1),
            &format!(":{upper_colons}"),
            "",
        ] {
            let mut i = rdp_input("r");
            i.cert_sha256 = Some(pin.to_owned());
            assert_eq!(
                i.check().unwrap_err(),
                format!(
                    "--cert-sha256 must be the certificate's SHA-256: 64 hex digits, optionally \
                     colon-separated, not \"{pin}\""
                )
            );
        }
        // Its password and pin are required.
        let mut i = rdp_input("r");
        i.password_ref = None;
        assert!(i.check().unwrap_err().contains("--password-ref"));
        let mut i = rdp_input("r");
        i.cert_sha256 = None;
        assert!(i.check().unwrap_err().contains("--cert-sha256"));

        // Each flag that is for ssh targets is refused, naming it.
        type Change = Box<dyn Fn(&mut TargetInput)>;
        let refused: Vec<(&str, Change)> = vec![
            (
                "--host-key",
                Box::new(|i| i.host_key_sha256 = Some(PIN.into())),
            ),
            ("--host-ca", Box::new(|i| i.host_ca = Some(CA.into()))),
            ("--max-sessions", Box::new(|i| i.max_sessions = Some(4))),
            (
                "--sudo-path",
                Box::new(|i| i.sudo_path = Some("/usr/bin/sudo".into())),
            ),
            ("--osc52", Box::new(|i| i.osc52 = Some(Osc52::Deny))),
            (
                "--osc8-scheme",
                Box::new(|i| i.osc8_schemes = Some(vec!["https".into()])),
            ),
        ];
        for (flag, change) in refused {
            let mut i = rdp_input("r");
            change(&mut i);
            assert_eq!(
                i.check().unwrap_err(),
                format!(
                    "{flag} is for ssh targets; an rdp target takes --host, --port, --user, \
                     --password-ref, --cert-sha256, --role and --tag"
                )
            );
        }
        // --cert-sha256 on an ssh target; a vnc target's is its server's, for VeNCrypt
        // (inventory_validates_vnc_targets).
        let mut s = input("s");
        s.cert_sha256 = Some(CERT.into());
        assert_eq!(
            s.check().unwrap_err(),
            "--cert-sha256 is for rdp and vnc targets, and --url targets"
        );

        // Stored in the existing columns: the user as given, the pin in host_key_sha256.
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.add_target(&entry, false, 1).unwrap(), Added::Added);
        assert_eq!(store.target("r").unwrap().unwrap(), entry.target);
        let row: (String, String, String, String, String) = store
            .conn
            .query_row(
                "SELECT kind, user, host_key_sha256, host_ca, password_ref FROM targets \
                 WHERE name = 'r'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "rdp".into(),
                "CORP\\alice".into(),
                CERT.into(),
                String::new(),
                "r-pw".into()
            )
        );
        // The list's rows: the rdp row with its pin, the others with none.
        store
            .add_target(&input("s").check().unwrap(), false, 1)
            .unwrap();
        store
            .add_target(&vnc_input("v").check().unwrap(), false, 1)
            .unwrap();
        let listed = store.list_targets().unwrap();
        let pins: Vec<(&str, Option<&str>)> = listed
            .iter()
            .map(|e| (e.target.name.as_str(), e.target.cert_sha256()))
            .collect();
        assert_eq!(pins, [("r", Some(CERT)), ("s", None), ("v", None)]);
        assert_eq!(listed[0].target, entry.target);
        assert_eq!(
            store.usable_targets(&Principal::Dev).unwrap()[0],
            ("r".to_owned(), TargetKind::Rdp)
        );
        // A bad rdp row is refused: without a user, without a pin, with a pin that isn't 64 hex
        // digits, or with a CA.
        for (column, value) in [
            ("user", ""),
            ("host_key_sha256", ""),
            ("host_key_sha256", PIN),
            ("host_ca", CA),
        ] {
            let before: (String, String, String) = store
                .conn
                .query_row(
                    "SELECT user, host_key_sha256, host_ca FROM targets WHERE name = 'r'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            store
                .conn
                .execute(
                    &format!("UPDATE targets SET {column} = ?1 WHERE name = 'r'"),
                    params![value],
                )
                .unwrap();
            assert!(
                store.target("r").is_err(),
                "an rdp row with {column} {value:?}"
            );
            store
                .conn
                .execute(
                    "UPDATE targets SET user = ?1, host_key_sha256 = ?2, host_ca = ?3 \
                     WHERE name = 'r'",
                    params![before.0, before.1, before.2],
                )
                .unwrap();
        }
        assert_eq!(store.target("r").unwrap().unwrap(), entry.target);
    }

    fn config_target(name: &str, host: &str) -> Target {
        let mut t = input(name).check().unwrap().target;
        t.ssh.host = host.into();
        t
    }

    /// A desktop's files: as given, or its clipboard's directions, also for one written before it
    /// had the setting (no row).
    #[test]
    fn a_desktops_files_follow_its_clipboard_until_they_are_set() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for (clipboard, want) in [
            (None, Files::Both),
            (Some("both"), Files::Both),
            (Some("to-remote"), Files::Upload),
            (Some("from-remote"), Files::Download),
            (Some("off"), Files::Off),
        ] {
            for mut input in [vnc_input("v"), rdp_input("r")] {
                input.clipboard = clipboard.map(str::to_owned);
                let entry = input.clone().check().unwrap();
                assert_eq!(entry.target.files, want, "{clipboard:?}");
                store.add_target(&entry, true, 1).unwrap();
                let name = entry.target.name.as_str();
                // As an older node leaves it.
                store
                    .conn
                    .execute("DELETE FROM target_files WHERE target = ?1", params![name])
                    .unwrap();
                assert_eq!(store.target(name).unwrap().unwrap().files, want);
                // Said, it holds whatever the clipboard does.
                for mode in Files::MODES {
                    input.files = Some(mode.to_owned());
                    let entry = input.clone().check().unwrap();
                    store.add_target(&entry, true, 1).unwrap();
                    assert_eq!(store.target(name).unwrap().unwrap(), entry.target);
                }
            }
        }
    }

    /// A files connection names an ssh target there is, follows its rename, and keeps it from
    /// being removed or made something else; an older node's removal takes the connection along.
    #[test]
    fn a_files_connection_names_an_ssh_target_and_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut desk = vnc_input("desk");
        desk.files_via = Some("host".into());
        let desk = desk.check().unwrap();
        let refusal = |e: AddError| match e {
            AddError::Store(e) => e.downcast::<FilesViaRefusal>().unwrap(),
            AddError::Exists(name) => panic!("{name} exists"),
        };
        let not_ssh = FilesViaRefusal::NotSsh("host".into());
        let none = store.add_target(&desk, false, 1).unwrap_err();
        assert_eq!(refusal(none), not_ssh);
        store
            .add_target(&vnc_input("host").check().unwrap(), false, 1)
            .unwrap();
        let desktop = store.add_target(&desk, false, 1).unwrap_err();
        assert_eq!(refusal(desktop), not_ssh);
        assert!(
            store.target("desk").unwrap().is_none(),
            "nothing is written"
        );

        let host = input("host").check().unwrap();
        store.add_target(&host, true, 1).unwrap();
        store.add_target(&desk, false, 1).unwrap();
        assert_eq!(store.target("desk").unwrap().unwrap(), desk.target);
        let mut other = rdp_input("win");
        other.files_via = Some("host".into());
        store.add_target(&other.check().unwrap(), false, 1).unwrap();

        // Edited, it stays; removed or made a desktop, it doesn't.
        store.add_target(&host, true, 2).unwrap();
        let used = FilesViaRefusal::Used {
            name: "host".into(),
            of: vec!["desk".into(), "win".into()],
        };
        let vnc = vnc_input("host").check().unwrap();
        let replaced = store.add_target(&vnc, true, 2).unwrap_err();
        assert_eq!(refusal(replaced), used);
        let removed = store.remove_target("host").unwrap_err();
        assert_eq!(removed.downcast::<FilesViaRefusal>().unwrap(), used);
        let deleted = store.delete_target_if("host", &Precondition::Exists, "alice", 2, || {
            panic!("its secrets are unbound")
        });
        assert!(
            matches!(&deleted, Err(AdminRefusal::FilesVia(r)) if *r == used),
            "{deleted:?}"
        );

        store
            .rename_target("host", "box", "alice", 3, || Ok(Vec::new()), |_, _| None)
            .unwrap();
        let via = |store: &Store| store.target("desk").unwrap().unwrap().files_via;
        assert_eq!(via(&store).as_deref(), Some("box"));

        // What an older node does, which knows of none of it.
        store
            .conn
            .execute(
                "UPDATE targets SET kind = 'vnc', host_key_sha256 = '' WHERE name = 'box'",
                [],
            )
            .unwrap();
        assert_eq!(via(&store), None, "a desktop moves no one's files");
        store
            .conn
            .execute("DELETE FROM targets WHERE name = 'box'", [])
            .unwrap();
        assert_eq!(via(&store), None);
        store.remove_target("desk").unwrap();
    }

    /// The config's targets name each other in any order, and one it drops goes with the
    /// connections that named it.
    #[test]
    fn a_provisioned_files_connection_may_come_before_its_ssh_target() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut desk = vnc_input("desk");
        desk.files_via = Some("host".into());
        let mut desk = desk.check().unwrap().target;
        let host = input("host").check().unwrap().target;
        store.provision(&[desk.clone(), host.clone()], 1).unwrap();
        assert_eq!(store.target("desk").unwrap().unwrap(), desk);
        let alone = store.provision(&[desk.clone()], 2).unwrap_err();
        assert!(
            format!("{alone:#}")
                .starts_with("target \"desk\"'s files_via: host isn't an ssh target"),
            "{alone:#}"
        );
        assert!(
            store.target("host").unwrap().is_some(),
            "nothing is written"
        );
        desk.files_via = None;
        store.provision(&[desk.clone()], 3).unwrap();
        assert!(store.target("host").unwrap().is_none());
        assert_eq!(store.target("desk").unwrap().unwrap(), desk);
    }

    #[test]
    fn inventory_provisions_dev_targets() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        // A CLI target, with a role, and a CLI target the config will name.
        let mut keep = input("keep");
        keep.roles = vec!["ops".into()];
        store.add_target(&keep.check().unwrap(), false, 1).unwrap();
        let mut taken = input("p2");
        taken.roles = vec!["lab".into()];
        store.add_target(&taken.check().unwrap(), false, 1).unwrap();

        // The config's targets are upserted with their effective policy; p2's roles go.
        let mut p1 = config_target("p1", "10.0.0.1");
        p1.terminal = TerminalPolicy {
            clipboard_write: true,
            hyperlink_schemes: vec!["https".into(), "ssh".into()],
        };
        p1.max_sessions = 4;
        p1.sudo_path = "/opt/sudo".into();
        p1.password_ref = Some("p1-password".into());
        let p2 = config_target("p2", "10.0.0.2");
        store.provision(&[p1.clone(), p2.clone()], 2).unwrap();
        let listed = store.list_targets().unwrap();
        let summary: Vec<(&str, Source, Vec<String>)> = listed
            .iter()
            .map(|e| (e.target.name.as_str(), e.source, e.roles.clone()))
            .collect();
        assert_eq!(
            summary,
            [
                ("keep", Source::Cli, vec!["ops".to_owned()]),
                ("p1", Source::Config, vec![]),
                ("p2", Source::Config, vec![]),
            ]
        );
        assert_eq!(listed[1].target, p1, "the effective policy is stored");
        assert_eq!(listed[2].target.password_ref, None);
        let stored: String = store
            .conn
            .query_row(
                "SELECT password_ref FROM targets WHERE name = 'p2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, "", "none is the empty string");
        assert_eq!(store.target("p2").unwrap().unwrap(), p2);
        // A host CA is stored, and read back.
        let mut p3 = config_target("p3", "10.0.0.3");
        p3.ssh.host_trust = HostTrust::Ca(CA.into());
        store
            .provision(&[p1.clone(), p2.clone(), p3.clone()], 2)
            .unwrap();
        assert_eq!(store.target("p3").unwrap().unwrap(), p3);
        let row: (String, String) = store
            .conn
            .query_row(
                "SELECT host_key_sha256, host_ca FROM targets WHERE name = 'p3'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (String::new(), CA.to_owned()));

        // A config that no longer lists p2: it goes, and keep stays. p1 is updated.
        let mut p1b = p1.clone();
        p1b.ssh.port = 2222;
        store.provision(&[p1b.clone()], 3).unwrap();
        let names: Vec<String> = store
            .list_targets()
            .unwrap()
            .into_iter()
            .map(|e| e.target.name)
            .collect();
        assert_eq!(names, ["keep", "p1"]);
        assert_eq!(store.target("p1").unwrap().unwrap().ssh.port, 2222);
        // No config targets at all: only the CLI's remain.
        store.provision(&[], 4).unwrap();
        assert_eq!(store.list_targets().unwrap().len(), 1);
        assert!(store.target("keep").unwrap().is_some());
    }

    /// A target's rename carries what names it: its roles and folder, the
    /// people's recent targets, the skills, consents and connector tokens that list it, and the
    /// policy in force (a new version naming it, spacing and comments kept); the vault's secrets
    /// are rebound once the checks pass; its recordings and audit entries are found by its new
    /// name, the old ones under the old name too. A taken name, a missing, stale, config or
    /// client target is refused, and nothing changes.
    #[test]
    fn renaming_a_target_carries_what_names_it_and_finds_its_history() {
        use crate::audit::AuditFilter;
        use crate::recordings::{RecordingQuery, RecordingRow};
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap().audited_as("cli".into());
        let web = TargetInput {
            roles: vec!["ops".into()],
            group: Some("floor-3".into()),
            ..input("web-1")
        };
        store.add_target(&web.check().unwrap(), false, 1).unwrap();
        store
            .add_target(&input("db").check().unwrap(), false, 1)
            .unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO recent_targets (actor, target, at, seq) VALUES ('u-a', 'web-1', '', 1);
                 INSERT INTO skills (name, owner, description, instructions, targets, inputs, \
                   version, created_at, updated_at) \
                   VALUES ('deploy', 'u-a', '', '', '[\"web-1\",\"db\"]', '[]', 1, 1, 1);",
            )
            .unwrap();
        let policy = "// web-1 holds the shop\npermit (principal, action, resource)\n  when { resource == Salsa :: Target::\"web-1\" || resource == Salsa::Target::\"db\" };\n";
        store
            .put_policy(policy, None, "u-admin", 1)
            .unwrap()
            .unwrap();
        store
            .put_recording(&RecordingRow {
                id: "s-0123456789abcdef0123".into(),
                node: "n1".into(),
                kind: "terminal".into(),
                target: "web-1".into(),
                principal: "u-a".into(),
                user: None,
                started_at: crate::store::rfc3339(1),
                end: None,
            })
            .unwrap();
        let never = || -> Result<Vec<String>> { panic!("rebound before the checks held") };
        let unsealed = |_: &str, _: &[u8]| -> Option<Vec<u8>> {
            panic!("sealed again before the checks held")
        };

        // Refused, nothing rebound: a taken name, no such target, a config target.
        let taken = store.rename_target("web-1", "db", "u-admin", 2, never, unsealed);
        assert!(matches!(taken, Err(AdminRefusal::Exists)), "{taken:?}");
        let none = store.rename_target("nosuch", "x", "u-admin", 2, never, unsealed);
        assert!(matches!(none, Err(AdminRefusal::NotFound)), "{none:?}");
        store
            .conn
            .execute("UPDATE targets SET source = 'config' WHERE name = 'db'", [])
            .unwrap();
        let config = store.rename_target("db", "x", "u-admin", 2, never, unsealed);
        assert!(matches!(config, Err(AdminRefusal::Config)), "{config:?}");
        // The vault fails: nothing changes.
        let failed = store.rename_target(
            "web-1",
            "app",
            "u-admin",
            2,
            || Err(anyhow::anyhow!("the vault can't be written")),
            unsealed,
        );
        assert!(matches!(failed, Err(AdminRefusal::Store(_))), "{failed:?}");
        assert!(store.target("web-1").unwrap().is_some());

        // Its field templates are sealed again for its new name; one that doesn't open stays.
        let sealed_for = |target: &str, name: &str| format!("{target}/{name}").into_bytes();
        let reseal = |name: &str, sealed: &[u8]| {
            (sealed == sealed_for("web-1", name)).then(|| sealed_for("app", name))
        };
        for (template, body) in [
            ("login", sealed_for("web-1", "login")),
            ("other", b"x".to_vec()),
        ] {
            store
                .conn
                .execute(
                    "INSERT INTO field_templates (target, name, body, created_at) \
                     VALUES ('web-1', ?1, ?2, 1)",
                    params![template, body],
                )
                .unwrap();
        }
        let renamed = store
            .rename_target(
                "web-1",
                "app",
                "u-admin",
                3,
                || Ok(vec!["web-1-password".into()]),
                reseal,
            )
            .unwrap();
        let templates: Vec<(String, Vec<u8>)> = store
            .field_templates("app")
            .unwrap()
            .into_iter()
            .map(|t| (t.name, t.body))
            .collect();
        assert_eq!(
            templates,
            [
                ("login".to_owned(), sealed_for("app", "login")),
                ("other".to_owned(), b"x".to_vec())
            ]
        );
        assert_eq!(renamed.entry.target.name, "app");
        assert_eq!(renamed.entry.roles, ["ops"]);
        assert_eq!(renamed.entry.group.as_deref(), Some("floor-3"));
        assert!(store.target("web-1").unwrap().is_none());
        let str_of = |sql: &str| -> String { store.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            str_of("SELECT target FROM recent_targets WHERE actor = 'u-a'"),
            "app"
        );
        assert_eq!(str_of("SELECT targets FROM skills"), r#"["app","db"]"#);
        let (version, text) = store
            .conn
            .query_row(
                "SELECT version, text FROM policies ORDER BY version DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .unwrap();
        assert_eq!(version, 2);
        assert_eq!(text, policy.replace("Target::\"web-1\"", "Target::\"app\""));

        // Its history, by its new name; the old name's still finds what was kept under it.
        let page = |store: &Store, target| {
            store
                .recording_page(&RecordingQuery {
                    target: Some(target),
                    limit: 10,
                    ..RecordingQuery::default()
                })
                .unwrap()
                .len()
        };
        assert_eq!(
            (
                page(&store, "app"),
                page(&store, "web-1"),
                page(&store, "db")
            ),
            (1, 1, 0)
        );
        let about = |store: &Store, subject: &str| {
            let filter = AuditFilter {
                subject: Some(subject.into()),
                ..AuditFilter::default()
            };
            let found = store.audit_find(&filter, None, true, 100).unwrap();
            assert_eq!(store.audit_count(&filter).unwrap(), found.len() as u64);
            found.into_iter().map(|e| e.action).collect::<Vec<_>>()
        };
        assert_eq!(about(&store, "app"), ["target.added", "target.renamed"]);
        assert_eq!(about(&store, "web-1"), ["target.added", "target.renamed"]);
        let last = store.audit_entries(1).unwrap().pop().unwrap();
        assert_eq!(
            (last.subject.as_str(), &last.detail),
            (
                "web-1",
                &serde_json::json!({"to": "app", "secrets": ["web-1-password"]})
            )
        );

        // And again: a name it had before is its history too.
        store
            .rename_target("app", "shop", "u-admin", 4, || Ok(vec![]), |_, _| None)
            .unwrap();
        assert_eq!(page(&store, "shop"), 1);
        assert_eq!(about(&store, "shop").len(), 3);

        // A Salsa client's target isn't renamed.
        store
            .conn
            .execute("INSERT INTO clients (target) VALUES ('shop')", [])
            .unwrap();
        let client = store.rename_target("shop", "x", "u-admin", 5, never, unsealed);
        assert!(matches!(client, Err(AdminRefusal::Computer)), "{client:?}");
    }

    /// A target's removal unbinds its secrets inside its transaction:
    /// after the target is found, and only then; the
    /// audit entry names what was unbound; an unbinding that fails leaves the target. A new
    /// target of the old name is a new one: the vault holds nothing for it.
    #[test]
    fn removing_a_target_unbinds_its_secrets_in_its_transaction_and_audits_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap().audited_as("cli".into());
        let web = input("web-1").check().unwrap();
        store.add_target(&web, false, 1).unwrap();
        let vault = Unbound {
            unbound: vec!["shared".into()],
            removed: vec!["web-1-password".into()],
        };

        // No such target: nothing is asked of the vault.
        let none = store
            .remove_target_with("nosuch", || panic!("unbound a target that isn't there"))
            .unwrap();
        assert_eq!(none, None);

        // The vault fails: the target stays, and nothing is audited.
        let before = store.audit_entries(0).unwrap().len();
        let err = store
            .remove_target_with("web-1", || {
                Err(anyhow::anyhow!("the vault can't be written"))
            })
            .unwrap_err();
        assert!(
            err.to_string().contains("the vault can't be written"),
            "{err}"
        );
        assert!(store.target("web-1").unwrap().is_some());
        assert_eq!(store.audit_entries(0).unwrap().len(), before);

        let done = store
            .remove_target_with("web-1", || Ok(vault.clone()))
            .unwrap();
        assert_eq!(done.as_ref(), Some(&vault));
        assert!(store.target("web-1").unwrap().is_none());
        let entry = store.audit_entries(1).unwrap().pop().unwrap();
        assert_eq!(
            (entry.action.as_str(), entry.subject.as_str(), &entry.detail),
            (
                "target.removed",
                "web-1",
                &serde_json::json!({"secrets_unbound": ["shared"], "secrets_removed": ["web-1-password"]})
            )
        );

        // The admin API's delete: a stale precondition unbinds nothing; a current one does.
        store.add_target(&web, false, 2).unwrap();
        let stale = store.delete_target_if(
            "web-1",
            &Precondition::Etag("\"0\"".into()),
            "u-admin",
            3,
            || panic!("unbound before the precondition held"),
        );
        assert!(matches!(stale, Err(AdminRefusal::Stale)), "{stale:?}");
        let deleted = store
            .delete_target_if("web-1", &Precondition::Exists, "u-admin", 3, || {
                Ok(Unbound::default())
            })
            .unwrap();
        assert_eq!(deleted, Unbound::default());
        let entry = store.audit_entries(1).unwrap().pop().unwrap();
        assert_eq!(
            (entry.action.as_str(), &entry.detail),
            ("target.removed", &serde_json::json!({}))
        );
    }

    #[test]
    fn targets_add_replace_remove() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let a = input("a").check().unwrap();
        assert_eq!(store.add_target(&a, false, 1).unwrap(), Added::Added);
        let err = store.add_target(&a, false, 1).unwrap_err();
        assert_eq!(
            err.to_string(),
            "a target named a exists (use --replace to change it)"
        );
        let mut changed = input("a");
        changed.host = Some("10.9.8.8".into());
        changed.roles = vec!["lab".into()];
        let changed = changed.check().unwrap();
        assert_eq!(
            store.add_target(&changed, true, 2).unwrap(),
            Added::Replaced
        );
        assert_eq!(
            store.list_targets().unwrap(),
            std::slice::from_ref(&changed)
        );
        let n = input("n").check().unwrap();
        assert_eq!(store.add_target(&n, true, 2).unwrap(), Added::Added);
        assert!(store.remove_target("n").unwrap());
        assert!(!store.remove_target("n").unwrap());
        assert_eq!(
            store.target_address("a").unwrap(),
            Some(Address {
                host: "10.9.8.8".into(),
                port: 22,
                sandbox: None,
                client: false
            })
        );
        assert_eq!(store.target_address("n").unwrap(), None);
        // Removing a target removes its roles.
        assert!(store.remove_target("a").unwrap());
        let roles: i64 = store
            .conn
            .query_row("SELECT count(*) FROM target_roles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(roles, 0);
    }
}
