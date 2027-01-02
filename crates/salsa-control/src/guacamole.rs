//! Moving from Apache Guacamole: its connections, users and groups as Salsa's targets, vault
//! secrets and role grants (`salsa import guacamole`).
//!
//! - **What it reads** ([`read`]): a dump of Guacamole's database (`pg_dump`'s or `mysqldump`'s,
//!   [`sql`]) or its `user-mapping.xml` ([`xml`]), into an [`Export`].
//! - **How it maps** ([`plan`]):
//!   - a connection is a target, named after it (`Web 1` is `web-1`), its password a vault secret
//!     bound to it alone (`web-1-password`). SSH, VNC and RDP connections only; a target needs its
//!     host's pin (an SSH `host-key`, an RDP `cert-fingerprints`, or `--pin`), since Salsa trusts
//!     nothing on first use;
//!   - a group is a role, `guac-` and its name, which its connections' targets admit; a user with
//!     connections of their own has a role of their own, `guac-user-` and their name;
//!   - a user is a grant of their roles and their groups' (nested groups too) to their email:
//!     Guacamole's email address, else a user name that is one, else the user name at
//!     `--email-domain`. Nothing gives an admin role: that stays the admin's choice;
//!   - a connection group is a folder ([`Folder`]), its connections' targets in it. A role that
//!     may READ the group and use every connection in it and below it is granted on the topmost
//!     such folder rather than on each target, so its people use there what they could in
//!     Guacamole and no more (READ on an organizational group alone only shows it; on a
//!     balancing group it lets them use its connections). A folder there already gets no grant;
//!   - a parameter Salsa does differently, or doesn't have, is a [`Note`], as is everything
//!     else the import leaves out (disabled users and groups, users whose account expired,
//!     other permissions).
//! - **Nothing is written here** but the folders ([`Plan::make_folders`]): the CLI applies a
//!   [`Plan`] (crates/salsa/src/import.rs).

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::groups::and_above;
use crate::inventory::{Entry, Files, RdpAudio, TargetInput, TargetKind};
use crate::rdp_login::RdpLoginInput;
use crate::validate;

pub mod json;
pub mod sql;
pub mod xml;

#[cfg(test)]
mod tests;

/// What an export came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    UserMapping,
    Postgres,
    Mysql,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserMapping => "user-mapping.xml",
            Self::Postgres => "PostgreSQL dump",
            Self::Mysql => "MySQL dump",
        }
    }
}

/// What a Guacamole holds, as either source gives it.
#[derive(Debug)]
pub struct Export {
    pub source: Source,
    /// What it holds, counted: `7 connections, 6 users, 4 groups`.
    pub summary: String,
    pub connections: Vec<Connection>,
    pub users: Vec<User>,
    pub groups: Vec<Group>,
    /// Its connection groups: the folders the import makes.
    pub connection_groups: Vec<ConnectionGroup>,
    /// What the reader found and leaves out.
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Connection {
    /// Unique in its export: the database's id, or a number in user-mapping.xml.
    pub key: String,
    pub name: String,
    /// The connection groups it is in, outermost first: `Production/Web`.
    pub folder: Option<String>,
    /// The connection group it is in, by key.
    pub group: Option<String>,
    /// Whether its group is a balancing group.
    pub balancing: bool,
    pub protocol: String,
    pub params: BTreeMap<String, String>,
    /// Its settings outside the protocol's parameters (concurrency limits, guacd, attributes).
    pub settings: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub email: Option<String>,
    pub disabled: bool,
    /// The account restrictions set, by column: `valid_until`.
    pub restrictions: String,
    /// The last day the account may sign in on (`YYYY-MM-DD`), if Guacamole has one.
    pub valid_until: Option<String>,
    /// The connections it may use itself, by key.
    pub connections: BTreeSet<String>,
    /// The groups it is a member of.
    pub groups: BTreeSet<String>,
    /// The connection groups it may READ, by key: an organizational one only shows it, a
    /// balancing one lets it use its connections.
    pub connection_groups: BTreeSet<String>,
    /// Its system permissions: `ADMINISTER`, `AUDIT`, `CREATE_USER`…
    pub system: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub disabled: bool,
    pub connections: BTreeSet<String>,
    /// The groups it is a member of.
    pub groups: BTreeSet<String>,
    /// The connection groups it may READ, by key (as [`User::connection_groups`]).
    pub connection_groups: BTreeSet<String>,
    pub system: BTreeSet<String>,
}

/// A connection group: a folder of connections, or a balancing group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionGroup {
    /// Unique in its export: the database's id.
    pub key: String,
    pub name: String,
    /// The connection group it is in, by key.
    pub parent: Option<String>,
    pub balancing: bool,
}

/// How a note bears on the import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Not imported at all: a connection that isn't a target, a user who isn't granted.
    Skipped,
    /// Imported without it: a parameter or a setting Salsa doesn't have.
    LeftOut,
    /// Imported, and Salsa does it its own way.
    Changed,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skipped => "skipped",
            Self::LeftOut => "left out",
            Self::Changed => "changed",
        }
    }
}

/// One line of the import's report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// What it is about: `connection "Web 1" (web-1)`, `user "bob"`.
    pub about: String,
    pub level: Level,
    pub text: String,
}

impl Note {
    pub fn skipped(about: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            about: about.into(),
            level: Level::Skipped,
            text: text.into(),
        }
    }

    pub fn left_out(about: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            about: about.into(),
            level: Level::LeftOut,
            text: text.into(),
        }
    }

    pub fn changed(about: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            about: about.into(),
            level: Level::Changed,
            text: text.into(),
        }
    }
}

/// Reads an export: `user-mapping.xml`, or a database's dump.
pub fn read(bytes: &[u8]) -> Result<Export, String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Err("the file is gzip-compressed: gunzip it first".to_owned());
    }
    if bytes.starts_with(b"PGDMP") {
        return Err(
            "the file is pg_dump's custom format: dump the database as plain SQL (pg_dump with no \
             -F), or make it one with pg_restore -f FILE"
                .to_owned(),
        );
    }
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('<') {
        xml::read(bytes)
    } else {
        sql::to_export(&sql::parse(bytes)?)
    }
}

/// What the CLI's flags add.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Users without an email are granted at `USER@DOMAIN`.
    pub email_domain: Option<String>,
    /// Pins by target name: an ssh target's `SHA256:…`, an rdp target's hex SHA-256.
    pub pins: BTreeMap<String, String>,
    /// The day the import runs on (`YYYY-MM-DD`): a user whose account expired before it is
    /// granted nothing, as one turned off isn't.
    pub today: Option<String>,
    /// The names of the targets Salsa has already: a connection of one of these names is kept as
    /// it is, so it needs no pin, and its roles are still granted (what admits them is the
    /// admin's, `kept` in the report).
    pub existing: BTreeSet<String>,
    /// Salsa's folders, each with the roles granted on it: a connection group's folder that is
    /// there already is given no grant (it may hold what the admin put there), and a grant on it
    /// or above it that the import would make counts as made.
    pub existing_groups: BTreeMap<String, BTreeSet<String>>,
}

/// One connection's target, or why it has none.
#[derive(Debug)]
pub struct Planned {
    /// The connection, with its groups: `Production/Web 1`.
    pub from: String,
    /// The target's name, also when it is skipped (what `--pin` names).
    pub name: String,
    pub protocol: String,
    /// The checked entry, or why there is none.
    pub entry: Result<Entry, String>,
    /// The entry is missing only its host's pin (what `--pin NAME=…` gives).
    pub needs_pin: bool,
    /// The roles that admit it (also when there is no entry): the entry's own, and those granted
    /// on its folder or above it.
    pub roles: Vec<String>,
    /// The folder its connection group is (also when it isn't added).
    pub group: Option<String>,
    /// The vault secret its password goes to, and the password (also when it only needs a pin).
    pub secret: Option<(String, Zeroizing<String>)>,
}

impl Planned {
    pub fn kind(&self) -> Option<TargetKind> {
        self.entry.as_ref().ok().map(|e| e.target.kind)
    }
}

/// A user's roles, granted to their email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The Guacamole user.
    pub from: String,
    pub email: String,
    pub roles: Vec<String>,
}

/// What the import does: the targets, their secrets and the grants, with the report.
#[derive(Debug)]
pub struct Plan {
    pub source: Source,
    pub summary: String,
    pub targets: Vec<Planned>,
    /// The folders of the targets it adds, and their parents, parents first.
    pub folders: Vec<Folder>,
    pub grants: Vec<Grant>,
    pub notes: Vec<Note>,
}

/// A connection group's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// Its path in Salsa: `floor-3/east`.
    pub path: String,
    /// The connection group: `Floor 3/East`.
    pub from: String,
    /// A folder of this path is in Salsa already: the import grants nothing on it.
    pub exists: bool,
    /// The roles on it: a new folder's, which the import grants; one there already, those of
    /// the import's it has.
    pub roles: Vec<String>,
}

impl Plan {
    /// The targets it makes.
    pub fn importable(&self) -> impl Iterator<Item = (&Planned, &Entry)> {
        self.targets
            .iter()
            .filter_map(|t| t.entry.as_ref().ok().map(|e| (t, e)))
    }

    /// Makes its new folders, parents first, each with the roles it grants on it (audited as
    /// `actor`, `target_group.set`): what the import does before it adds the targets in them,
    /// whose own roles leave out what those grants give. A folder made since the plan was read is
    /// left as it is. Returns the folders made.
    pub fn make_folders(
        &self,
        store: &mut crate::store::Store,
        actor: &str,
        now: i64,
    ) -> anyhow::Result<BTreeSet<String>> {
        use crate::groups::GroupRefusal;
        let mut made = BTreeSet::new();
        for f in self.folders.iter().filter(|f| !f.exists) {
            match store.put_group_if(
                &f.path,
                &f.roles,
                &salsa_ipc::keys::Precondition::Absent,
                actor,
                now,
            ) {
                Ok(_) => {
                    made.insert(f.path.clone());
                }
                Err(GroupRefusal::Exists) => {}
                Err(GroupRefusal::Store(e)) => {
                    return Err(e.context(format!("making the folder {}", f.path)));
                }
                Err(other) => anyhow::bail!("making the folder {}: {other:?}", f.path),
            }
        }
        Ok(made)
    }
}

/// The longest name the import gives a target or a role: the store's 63.
const NAME_MAX: usize = 63;

/// `Web 1 (prod)` as a name: `web-1-prod`. Latin letters lose their accents; what else isn't a
/// letter or a digit is a hyphen.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        let folded = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => "a",
            'æ' => "ae",
            'ç' | 'č' | 'ć' => "c",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ě' => "e",
            'ì' | 'í' | 'î' | 'ï' | 'ī' => "i",
            'ñ' | 'ń' | 'ň' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => "o",
            'œ' => "oe",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => "u",
            'ý' | 'ÿ' => "y",
            'ß' => "ss",
            'š' | 'ś' => "s",
            'ž' | 'ź' | 'ż' => "z",
            'ł' => "l",
            'ř' => "r",
            'đ' | 'ð' => "d",
            'þ' => "th",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "-",
        };
        out.push_str(folded);
    }
    let mut collapsed = String::with_capacity(out.len());
    for c in out.chars() {
        if c == '-' && (collapsed.is_empty() || collapsed.ends_with('-')) {
            continue;
        }
        collapsed.push(c);
    }
    collapsed.truncate(NAME_MAX);
    collapsed.trim_end_matches('-').to_owned()
}

/// `base`, or `base-2`, `base-3`… if taken, within [`NAME_MAX`]; then taken.
fn unique(base: &str, taken: &mut BTreeSet<String>) -> String {
    let mut n = 1;
    loop {
        let name = numbered(base, n);
        if taken.insert(name.clone()) {
            return name;
        }
        n += 1;
    }
}

/// `base` (`n` 1), else `base-N`, within [`NAME_MAX`]: the names [`unique`] tries in turn, and
/// those the importer tries for a password's secret when the vault has one of its name.
pub fn numbered(base: &str, n: usize) -> String {
    if n == 1 {
        return base.to_owned();
    }
    let suffix = format!("-{n}");
    let mut b = base.to_owned();
    b.truncate(NAME_MAX - suffix.len());
    format!("{}{suffix}", b.trim_end_matches('-'))
}

/// A connection's target name: its slug, never an agent sandbox's `sbx-` nor a JSON sign-in's
/// `gj-`.
fn target_name(connection: &str, taken: &mut BTreeSet<String>) -> String {
    let mut base = slug(connection);
    if base.is_empty() {
        base = "connection".to_owned();
    }
    if base.starts_with("sbx-") || base.starts_with(json::TARGET_PREFIX) {
        base = format!("guac-{base}");
        base.truncate(NAME_MAX);
    }
    unique(&base, taken)
}

/// A role's name: `guac-` (`guac-user-` for a user's own) and the slug.
fn role_name(prefix: &str, name: &str, taken: &mut BTreeSet<String>) -> String {
    let mut s = slug(name);
    if s.is_empty() {
        s = "unnamed".to_owned();
    }
    let mut base = format!("{prefix}{s}");
    base.truncate(NAME_MAX);
    let base = base.trim_end_matches('-').to_owned();
    unique(&base, taken)
}

/// The vault secret a target's password goes to: `NAME-password`.
fn secret_name(target: &str, taken: &mut BTreeSet<String>) -> String {
    let suffix = "-password";
    let mut base = target.to_owned();
    base.truncate(NAME_MAX - suffix.len());
    let base = format!("{}{suffix}", base.trim_end_matches('-'));
    unique(&base, taken)
}

/// Checks `--pin NAME=PIN` for a connection of `protocol`: an ssh target's `SHA256:…`, an rdp
/// target's certificate SHA-256 in hex. A vnc target takes none: its pin makes its server speak
/// VeNCrypt's TLS, which Guacamole's connection didn't.
pub fn check_pin(name: &str, protocol: &str, pin: &str) -> Result<(), String> {
    let label = format!("--pin {name}");
    match protocol {
        "ssh" => validate::check_host_key(&label, pin),
        "rdp" => validate::check_cert_sha256(&label, pin).map(drop),
        "vnc" => Err(format!(
            "{label}: it is a vnc connection, and --pin is for ssh and rdp ones (a vnc \
             target's pin makes its server speak VeNCrypt's TLS, which Guacamole's connection \
             didn't)"
        )),
        other => Err(format!(
            "{label}: it is a {other} connection, which isn't imported (the report says why), \
             and --pin is for ssh and rdp ones"
        )),
    }
}

/// The `SHA256:…` pin of an OpenSSH public key, as `ssh-keygen -lf` prints it: from Guacamole's
/// `host-key`, a known_hosts line (`[HOST] TYPE BASE64 [COMMENT]`).
pub fn ssh_pin(host_key: &str) -> Option<String> {
    let words: Vec<&str> = host_key.split_whitespace().collect();
    for pair in words.windows(2) {
        let (kind, data) = (pair[0], pair[1]);
        let Ok(blob) = base64::engine::general_purpose::STANDARD.decode(data) else {
            continue;
        };
        // The blob starts with its own type, as a string: it must be the word before it.
        let named = blob
            .get(..4)
            .map(|n| u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize)
            .and_then(|n| blob.get(4..4 + n));
        if named == Some(kind.as_bytes()) {
            let digest = Sha256::digest(&blob);
            return Some(format!(
                "SHA256:{}",
                base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest)
            ));
        }
    }
    None
}

/// The SHA-256 pin of Guacamole's `cert-fingerprints`: the first of its comma-separated
/// fingerprints that is a SHA-256, `sha256:HEX` or bare hex, with or without colons.
pub fn rdp_pin(fingerprints: &str) -> Option<String> {
    fingerprints.split(',').find_map(|f| {
        let f = f.trim();
        let hex = match f.split_once(':') {
            Some((algo, rest)) if algo.eq_ignore_ascii_case("sha256") => rest,
            Some((algo, _))
                if algo.chars().all(|c| c.is_ascii_alphanumeric()) && algo.len() > 2 =>
            {
                return None;
            }
            _ => f,
        };
        validate::check_cert_sha256("", hex).ok()
    })
}

/// What becomes of one parameter.
enum Use {
    /// The import maps it (or reads it with another).
    Mapped,
    /// Salsa does it its own way: imported without it, said why.
    Changed(&'static str),
    /// Salsa doesn't have it: imported without it, said why.
    LeftOut(&'static str),
}

const RECORDED: &str = "Salsa records every session, always, and plays it back in Recordings";
const READ_ONLY: &str = "a target no one may type into isn't planned; a viewer of a session is \
                         read-only";
const WOL: &str = "Wake-on-LAN isn't planned";

fn param_use(protocol: &str, name: &str) -> Use {
    if name.starts_with("recording-")
        || name.starts_with("typescript-")
        || name == "create-recording-path"
        || name == "create-typescript-path"
    {
        return Use::Changed(RECORDED);
    }
    if name.starts_with("wol-") {
        return Use::LeftOut(WOL);
    }
    if name == "timeout" {
        return Use::Changed("the dialer's own timeout applies");
    }
    match (protocol, name) {
        (_, "hostname" | "port" | "username" | "password") => Use::Mapped,
        ("ssh", "host-key" | "enable-sftp" | "sftp-disable-download" | "sftp-disable-upload") => {
            Use::Mapped
        }
        ("ssh", "private-key" | "passphrase" | "public-key") => Use::Changed(
            "Salsa signs a short-lived certificate for each session from its SSH user CA (salsa ca \
             show), so no key is imported",
        ),
        ("ssh", "color-scheme" | "font-name" | "font-size") => {
            Use::Changed("the terminal follows the app's theme and the browser's zoom")
        }
        ("ssh", "scrollback") => {
            Use::Changed("the scrollback is fixed, and the recording keeps every line")
        }
        ("ssh", "disable-copy" | "disable-paste") => Use::LeftOut(
            "a terminal's copy and paste are the browser's; programs' writes to the clipboard \
             (OSC 52) stay denied",
        ),
        ("ssh", "command" | "locale" | "timezone" | "server-alive-interval") => {
            Use::LeftOut("a person's session is the account's shell, as the host sets it up")
        }
        ("ssh", "backspace" | "terminal-type") => {
            Use::Changed("Salsa's terminal is xterm-compatible")
        }
        ("ssh", "sftp-root-directory") => {
            Use::LeftOut("transfers start in the account's home folder")
        }
        ("ssh", "sftp-directory") => Use::Changed("an upload goes to the folder the person is in"),
        ("vnc" | "rdp", "disable-copy" | "disable-paste") => Use::Mapped,
        ("vnc", "color-depth" | "swap-red-blue" | "cursor" | "force-lossless")
        | ("vnc", "compress-level" | "quality-level" | "encodings") => Use::Changed(
            "Salsa chooses the encodings itself, and sends the desktop as video or its exact \
             pixels",
        ),
        ("vnc", "disable-display-resize") => {
            Use::Changed("the desktop follows the window where its server can")
        }
        ("vnc", "clipboard-encoding") => Use::Changed(
            "the clipboard is UTF-8 where the server has the Extended Clipboard, Latin-1 otherwise",
        ),
        ("vnc", "dest-host" | "dest-port") => Use::LeftOut("a VNC repeater isn't planned"),
        ("vnc", "enable-audio" | "audio-servername") => {
            Use::LeftOut("a VNC desktop's sound isn't planned")
        }
        ("vnc", "disable-server-input") => Use::LeftOut(READ_ONLY),
        ("rdp", "domain" | "security" | "disable-auth" | "cert-fingerprints") => Use::Mapped,
        ("rdp", "ignore-cert" | "cert-tofu") => {
            Use::Changed("Salsa pins the certificate's SHA-256, always")
        }
        ("rdp", "server-layout") => {
            Use::Changed("the keyboard layout is detected from the browser, or set in Preferences")
        }
        ("rdp", "width" | "height" | "dpi" | "resize-method" | "color-depth") => {
            Use::Changed("the desktop takes the window's size and the screen's scale")
        }
        ("rdp", "force-lossless" | "disable-gfx" | "enable-wallpaper" | "enable-theming")
        | ("rdp", "enable-font-smoothing" | "enable-full-window-drag")
        | ("rdp", "enable-desktop-composition" | "enable-menu-animations")
        | ("rdp", "disable-bitmap-caching" | "disable-offscreen-caching")
        | ("rdp", "disable-glyph-caching") => Use::Changed(
            "Salsa asks the host for GFX with capabilities of its own, and the host's codecs \
             reach the browser",
        ),
        ("rdp", "normalize-clipboard") => Use::Changed("the clipboard's line endings are kept"),
        ("rdp", "disable-audio") => Use::Mapped,
        ("rdp", "console-audio") => Use::LeftOut(
            "a desktop's sound plays in the browser of the person who opens it, or is off \
             (disable-audio); it isn't kept on the host",
        ),
        ("rdp", "gateway-hostname" | "gateway-port" | "gateway-username")
        | ("rdp", "gateway-password" | "gateway-domain") => {
            Use::LeftOut("RD Gateway isn't there yet")
        }
        ("rdp", "enable-drive" | "disable-download" | "disable-upload") => Use::Mapped,
        ("rdp", "drive-name" | "drive-path" | "create-drive-path") => Use::Changed(
            "a session's drive is named Salsa, and its files go to and from the person's browser: \
             the server keeps none",
        ),
        ("rdp", "enable-audio-input" | "enable-printing" | "printer-name" | "static-channels") => {
            Use::LeftOut("the microphone, printing and static channels aren't there yet")
        }
        ("rdp", "remote-app" | "remote-app-dir" | "remote-app-args") => {
            Use::LeftOut("RemoteApp isn't there yet")
        }
        ("rdp", "preconnection-id" | "preconnection-blob") => {
            Use::LeftOut("Hyper-V's consoles aren't there yet")
        }
        ("rdp", "load-balance-info") => Use::Changed(
            "Salsa follows an RDS connection broker's redirect to the session hosts the \
                 target names (--session-host), with the broker's own routing token",
        ),
        ("rdp", "initial-program" | "client-name" | "timezone" | "enable-touch" | "console") => {
            Use::LeftOut("not planned yet")
        }
        (_, "read-only") => Use::LeftOut(READ_ONLY),
        // Its files connection's ([`with_files_connections`]), and its `files`.
        ("vnc" | "rdp", n) if n == "enable-sftp" || n.starts_with("sftp-") => Use::Mapped,
        _ => Use::LeftOut("not a parameter Salsa knows"),
    }
}

/// Whether a parameter's value sets anything: not empty, not a boolean's `false`.
fn set(value: &str) -> bool {
    !value.is_empty() && !value.eq_ignore_ascii_case("false")
}

fn on(params: &BTreeMap<String, String>, name: &str) -> bool {
    params
        .get(name)
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

/// A parameter's value, trimmed, unless empty.
fn param<'a>(params: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    params.get(name).map(|v| v.trim()).filter(|v| !v.is_empty())
}

/// A clipboard policy from Guacamole's two switches.
fn clipboard(params: &BTreeMap<String, String>) -> Option<String> {
    match (on(params, "disable-copy"), on(params, "disable-paste")) {
        (false, false) => None,
        (true, false) => Some("to-remote".to_owned()),
        (false, true) => Some("from-remote".to_owned()),
        (true, true) => Some("off".to_owned()),
    }
}

/// The directions a connection's people could move files in, by SFTP or RDP's drive, whichever let
/// them; `off` when neither was on.
fn files_allowed(protocol: &str, p: &BTreeMap<String, String>) -> Files {
    let ways = [
        (
            on(p, "enable-sftp"),
            "sftp-disable-upload",
            "sftp-disable-download",
        ),
        (
            protocol == "rdp" && on(p, "enable-drive"),
            "disable-upload",
            "disable-download",
        ),
    ];
    let allowed = |no: fn(&(bool, &'static str, &'static str)) -> &'static str| {
        ways.iter().any(|way| way.0 && !on(p, no(way)))
    };
    match (allowed(|way| way.1), allowed(|way| way.2)) {
        (true, true) => Files::Both,
        (true, false) => Files::Upload,
        (false, true) => Files::Download,
        (false, false) => Files::Off,
    }
}

/// The SSH connection Guacamole moves a desktop's files over (`enable-sftp` and the `sftp-*`
/// parameters), as a connection of its own: what its files connection's target is made from.
fn sftp_connection(c: &Connection) -> Option<Connection> {
    if !matches!(c.protocol.as_str(), "rdp" | "vnc") || !on(&c.params, "enable-sftp") {
        return None;
    }
    let p = &c.params;
    // Files go over it as far as its own setting lets them, so it has the desktop's directions.
    let files = files_allowed(&c.protocol, p);
    let mut params = BTreeMap::from([
        ("enable-sftp".to_owned(), "true".to_owned()),
        (
            "sftp-disable-upload".to_owned(),
            (!files.uploads()).to_string(),
        ),
        (
            "sftp-disable-download".to_owned(),
            (!files.downloads()).to_string(),
        ),
    ]);
    let mut put = |name: &str, value: Option<&str>| {
        if let Some(value) = value {
            params.insert(name.to_owned(), value.to_owned());
        }
    };
    // What it doesn't name is the desktop's own; a password only with the desktop's account.
    put(
        "hostname",
        param(p, "sftp-hostname").or(param(p, "hostname")),
    );
    put("port", param(p, "sftp-port"));
    let user = param(p, "sftp-username").or(param(p, "username"));
    put("username", user);
    let own = (user == param(p, "username"))
        .then(|| p.get("password"))
        .flatten();
    put(
        "password",
        (p.get("sftp-password").filter(|v| !v.is_empty()).or(own)).map(String::as_str),
    );
    for (theirs, ours) in [
        ("sftp-host-key", "host-key"),
        ("sftp-private-key", "private-key"),
        ("sftp-passphrase", "passphrase"),
        ("sftp-public-key", "public-key"),
        ("sftp-root-directory", "sftp-root-directory"),
        ("sftp-directory", "sftp-directory"),
    ] {
        put(ours, param(p, theirs));
    }
    Some(Connection {
        key: format!("{}/sftp", c.key),
        name: format!("{} files", c.name),
        folder: c.folder.clone(),
        group: None,
        balancing: false,
        protocol: "ssh".to_owned(),
        params,
        settings: Vec::new(),
    })
}

/// The files connections of an export's desktops: the SSH connections to add for them, and each
/// desktop's by key. Desktops with the same one share it, and an SSH connection of the export's
/// own to the same account serves too, where its own people may move files in every direction the
/// desktop's may: it isn't opened wider for them.
fn files_connections(connections: &[Connection]) -> (Vec<Connection>, BTreeMap<String, String>) {
    type Login = (Option<String>, Option<String>, Option<String>);
    let login = |c: &Connection| -> Login {
        let get = |name| param(&c.params, name).map(str::to_owned);
        let port = get("port").or(Some("22".to_owned()));
        (get("hostname"), port, get("username"))
    };
    let allowed = |c: &Connection| files_allowed(&c.protocol, &c.params);
    let mut known: BTreeMap<Login, Vec<(String, Files)>> = BTreeMap::new();
    for c in connections.iter().filter(|c| c.protocol == "ssh") {
        let there = known.entry(login(c)).or_default();
        there.push((c.key.clone(), allowed(c)));
    }
    let (mut added, mut of) = (Vec::new(), BTreeMap::new());
    for c in connections {
        let Some(ssh) = sftp_connection(c) else {
            continue;
        };
        let wants = allowed(&ssh);
        let there = known.entry(login(&ssh)).or_default();
        let serves = |has: &Files| {
            (has.uploads() || !wants.uploads()) && (has.downloads() || !wants.downloads())
        };
        let key = match there.iter().find(|(_, has)| serves(has)) {
            Some((key, _)) => key.clone(),
            None => {
                there.push((ssh.key.clone(), wants));
                added.push(ssh.clone());
                ssh.key
            }
        };
        of.insert(c.key.clone(), key);
    }
    (added, of)
}

/// A connection's target input (its roles left to the caller), or why it is skipped, with the
/// notes on its parameters and its password's secret.
struct Built {
    input: TargetInput,
    password: Option<Zeroizing<String>>,
    notes: Vec<(Level, String)>,
    /// Why it has no pin, when that is all it lacks.
    unpinned: Option<String>,
}

fn blank_input(name: &str, kind: TargetKind) -> TargetInput {
    TargetInput {
        group: None,
        name: name.to_owned(),
        kind,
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
        rdp_login: RdpLoginInput::default(),
    }
}

/// Guacamole's parameter tokens (`${GUAC_USERNAME}`), which it fills from the person at connect.
fn token(value: &str) -> bool {
    value.contains("${")
}

fn build(c: &Connection, name: &str, pin: Option<&str>) -> Result<Built, String> {
    let p = &c.params;
    let kind = match c.protocol.as_str() {
        "ssh" => TargetKind::Ssh,
        "vnc" => TargetKind::Vnc,
        "rdp" => TargetKind::Rdp,
        "telnet" => {
            return Err(
                "Salsa doesn't serve telnet, which sends passwords in the clear: reach the host \
                 over SSH"
                    .to_owned(),
            );
        }
        "kubernetes" => {
            return Err("a shell in a Kubernetes pod isn't there yet".to_owned());
        }
        other => return Err(format!("Salsa doesn't serve the protocol {other:?}")),
    };
    let mut input = blank_input(name, kind);
    let mut notes = Vec::new();
    let mut unpinned = None;
    let host = param(p, "hostname").ok_or("it has no hostname")?;
    if token(host) {
        return Err(format!(
            "its hostname {host:?} is a Guacamole parameter token, filled in at connect: a target's \
             host is fixed"
        ));
    }
    input.host = Some(host.to_owned());
    input.port = Some(match param(p, "port") {
        Some(port) => port
            .parse::<i64>()
            .map_err(|_| format!("its port {port:?} isn't a number"))?,
        None => match kind {
            TargetKind::Ssh => 22,
            TargetKind::Vnc => 5900,
            TargetKind::Rdp => 3389,
        },
    });
    let user = param(p, "username");
    let password = p
        .get("password")
        .filter(|v| !v.is_empty())
        .map(|v| Zeroizing::new(v.clone()));
    // A password the vault can keep: 8 bytes or more for ssh (a desktop's may be short).
    let min = match kind {
        TargetKind::Ssh => salsa_ipc::control::MASKED_SECRET_MIN,
        _ => 1,
    };
    let keepable = |pw: &str| {
        !token(pw) && pw.len() >= min && salsa_ipc::control::valid_secret_value(pw.as_bytes())
    };
    let mut keep_password = None;
    if let Some(pw) = &password {
        if keepable(pw) {
            keep_password = Some(pw.clone());
        } else if token(pw) {
            notes.push((
                Level::Changed,
                "password: a Guacamole parameter token (the person's own Guacamole password) \
                 isn't kept"
                    .to_owned(),
            ));
        } else {
            notes.push((
                Level::LeftOut,
                format!(
                    "password: the vault keeps {} to 1024 bytes without a NUL, CR or LF, and this \
                     one isn't: set it yourself with salsa secret set",
                    min
                ),
            ));
        }
    }
    match kind {
        TargetKind::Ssh => {
            let user = user.ok_or(
                "it has no username (Guacamole asks for it at connect): an SSH target logs in as \
                 one account; set one in Guacamole and import again, or add the target in \
                 Connections",
            )?;
            if token(user) {
                return Err(format!(
                    "its username {user:?} is a Guacamole parameter token (each person's own \
                     account): an SSH target logs in as one account"
                ));
            }
            input.user = user.to_owned();
            let pin = pin
                .map(str::to_owned)
                .or_else(|| param(p, "host-key").and_then(ssh_pin));
            match pin {
                Some(pin) => input.host_key_sha256 = Some(pin),
                None if param(p, "host-key").is_some() => {
                    unpinned = Some(format!(
                        "its host-key isn't an OpenSSH public key Salsa can pin: give --pin \
                         {name}=SHA256:… (ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub on the \
                         host) and import again"
                    ));
                }
                None => {
                    unpinned = Some(format!(
                        "it has no host-key, and Salsa trusts a host only by its pin: give --pin \
                         {name}=SHA256:… (ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub on the \
                         host, or Fetch in Connections' form) and import again"
                    ));
                }
            }
            input.files = Some(files_allowed("ssh", p).mode().to_owned());
        }
        TargetKind::Vnc => {
            if pin.is_some() {
                return Err(
                    "--pin is for ssh and rdp targets: a vnc target's pin makes its server speak \
                     VeNCrypt's TLS, which Guacamole's connection didn't"
                        .to_owned(),
                );
            }
            if let Some(user) = user {
                input.user = user.to_owned();
            }
            input.clipboard = clipboard(p);
            input.files = Some(files_allowed("vnc", p).mode().to_owned());
        }
        TargetKind::Rdp => {
            let pin = pin
                .map(str::to_owned)
                .or_else(|| param(p, "cert-fingerprints").and_then(rdp_pin));
            match pin {
                Some(pin) => input.cert_sha256 = Some(pin),
                None => {
                    unpinned = Some(format!(
                        "it has no SHA-256 in cert-fingerprints, and Salsa trusts a host only by \
                         its certificate's pin: give --pin {name}=HEX (its SHA-256, which Fetch in \
                         Connections' form shows) and import again"
                    ));
                }
            }
            // Guacamole logs in with NTLM; Kerberos, Salsa's default, needs a realm and a KDC. A
            // host it reached by TLS alone (xrdp) is a tls target (xrdp hosts).
            let tls = param(p, "security") == Some("tls");
            input.rdp_login.auth = Some(if tls { "tls" } else { "ntlm" }.to_owned());
            let user = user.filter(|u| !token(u));
            match (user, &keep_password) {
                (Some(user), Some(_)) => {
                    let domain = param(p, "domain").filter(|d| !token(d));
                    input.user = match domain {
                        Some(d) if !user.contains('\\') && !user.contains('@') => {
                            format!("{d}\\{user}")
                        }
                        _ => user.to_owned(),
                    };
                }
                _ => {
                    keep_password = None;
                    input.rdp_login.credentials = Some("prompt".to_owned());
                    notes.push((
                        Level::Changed,
                        "Guacamole had no account and password for it (it asked at connect, or \
                         passed on the person's own): the person who opens it types their own \
                         account, and agents can't open it"
                            .to_owned(),
                    ));
                }
            }
            if tls {
                notes.push((
                    Level::Changed,
                    "security \"tls\": Salsa signs in over TLS alone too (auth tls), and sends the \
                     account only once the certificate matches its pin"
                        .to_owned(),
                ));
            } else if let Some(security) = param(p, "security")
                && !matches!(security, "any" | "nla" | "nla-ext")
            {
                notes.push((
                    Level::Changed,
                    format!(
                        "security {security:?}: Salsa logs in with NLA (CredSSP), or TLS alone \
                         (auth tls), so a host that offers neither won't open"
                    ),
                ));
            }
            if on(p, "disable-auth") {
                notes.push((
                    Level::Changed,
                    "disable-auth: Salsa always authenticates, with NLA".to_owned(),
                ));
            }
            input.clipboard = clipboard(p);
            input.files = Some(files_allowed("rdp", p).mode().to_owned());
            if on(p, "disable-audio") {
                input.audio = Some(RdpAudio::Off.as_str().to_owned());
            }
        }
    }
    // The rest of the parameters, by what becomes of them.
    let mut by_reason: BTreeMap<(Level, &'static str), Vec<&str>> = BTreeMap::new();
    for (key, value) in p {
        if !set(value) {
            continue;
        }
        match param_use(&c.protocol, key) {
            Use::Mapped => {}
            Use::Changed(why) => by_reason
                .entry((Level::Changed, why))
                .or_default()
                .push(key),
            Use::LeftOut(why) => by_reason
                .entry((Level::LeftOut, why))
                .or_default()
                .push(key),
        }
    }
    for ((level, why), keys) in by_reason {
        notes.push((level, format!("{}: {why}", keys.join(", "))));
    }
    for (key, value) in &c.settings {
        notes.push((
            Level::LeftOut,
            format!(
                "{key} {value}: Salsa has no per-connection limits, balancing or guacd of its own"
            ),
        ));
    }
    if c.balancing {
        notes.push((
            Level::Changed,
            "its balancing group is a folder, and it a target of its own in it: Salsa \
             doesn't balance"
                .to_owned(),
        ));
    }
    Ok(Built {
        input,
        password: keep_password,
        notes,
        unpinned,
    })
}

/// The groups `start` reaches through membership, itself included, through enabled groups only.
fn reach(start: &BTreeSet<String>, groups: &BTreeMap<&str, &Group>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<String> = start.iter().cloned().collect();
    while let Some(g) = todo.pop() {
        let Some(group) = groups.get(g.as_str()) else {
            continue;
        };
        if group.disabled || !seen.insert(g.clone()) {
            continue;
        }
        todo.extend(group.groups.iter().cloned());
    }
    seen
}

/// Where a connection group is in Salsa.
struct Place {
    /// Its folder: its own, or (deeper than Salsa's folders go) its ancestor's at that depth.
    path: String,
    /// The connection group in Guacamole: `Floor 3/East`.
    from: String,
    /// Whether the folder is its own.
    own: bool,
    /// The connection groups it is in, outermost first, and itself, by key.
    chain: Vec<String>,
}

/// Each connection group's place, by key, and the keys from the top down: each name made a
/// folder's name as a connection's is a target's, unique among its siblings. A group in a cycle
/// of parents has none.
fn places(groups: &[ConnectionGroup]) -> (BTreeMap<String, Place>, Vec<String>) {
    let known: BTreeSet<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    let mut children: BTreeMap<Option<&str>, Vec<&ConnectionGroup>> = BTreeMap::new();
    for g in groups {
        let parent = g.parent.as_deref().filter(|p| known.contains(p));
        children.entry(parent).or_default().push(g);
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| (&a.name, &a.key).cmp(&(&b.name, &b.key)));
    }
    let mut places: BTreeMap<String, Place> = BTreeMap::new();
    let mut order = Vec::new();
    let mut todo = std::collections::VecDeque::from([None::<String>]);
    while let Some(parent) = todo.pop_front() {
        let above = parent.as_ref().map(|k| &places[k]);
        let (path, from, chain) = above.map_or((String::new(), String::new(), Vec::new()), |p| {
            (p.path.clone(), p.from.clone(), p.chain.clone())
        });
        // Below a group whose folder isn't its own, or at the deepest a folder is, a group's
        // connections are in its parent's folder.
        let room =
            above.is_none_or(|p| p.own && crate::groups::depth(&p.path) < crate::groups::MAX_DEPTH);
        let mut taken = BTreeSet::new();
        for g in children.get(&parent.as_deref()).into_iter().flatten() {
            let mut name = slug(&g.name);
            if name.is_empty() {
                name = "folder".to_owned();
            }
            let place = Place {
                path: if !room {
                    path.clone()
                } else if path.is_empty() {
                    unique(&name, &mut taken)
                } else {
                    format!("{path}/{}", unique(&name, &mut taken))
                },
                from: if from.is_empty() {
                    g.name.clone()
                } else {
                    format!("{from}/{}", g.name)
                },
                own: room,
                chain: chain.iter().cloned().chain([g.key.clone()]).collect(),
            };
            places.insert(g.key.clone(), place);
            order.push(g.key.clone());
            todo.push_back(Some(g.key.clone()));
        }
    }
    (places, order)
}

/// Maps an export to what the import does.
pub fn plan(export: &Export, options: &Options) -> Plan {
    let mut names = BTreeSet::new();
    // The SSH connections behind desktops' files come after the export's own, whose names stay.
    let (for_files, files_via) = files_connections(&export.connections);
    let named: Vec<(&Connection, String)> = export
        .connections
        .iter()
        .chain(&for_files)
        .map(|c| (c, target_name(&c.name, &mut names)))
        .collect();
    // The reader's notes on a connection name it as the report does, with its target.
    let mut notes = export.notes.clone();
    for note in &mut notes {
        if let Some((c, name)) = named
            .iter()
            .find(|(c, _)| note.about == format!("connection \"{}\"", c.name))
        {
            note.about = connection_about(c, name);
        }
    }

    // The roles: a group's, and a user's own.
    let groups: BTreeMap<&str, &Group> =
        export.groups.iter().map(|g| (g.name.as_str(), g)).collect();
    let mut role_names = BTreeSet::new();
    let mut group_role: BTreeMap<&str, String> = BTreeMap::new();
    for g in &export.groups {
        if g.disabled {
            if !g.connections.is_empty() {
                notes.push(Note::skipped(
                    format!("group \"{}\"", g.name),
                    "turned off in Guacamole: no role is made for its connections",
                ));
            }
            continue;
        }
        if !g.connections.is_empty() || !g.connection_groups.is_empty() {
            group_role.insert(&g.name, role_name("guac-", &g.name, &mut role_names));
        }
        system_notes(&mut notes, &format!("group \"{}\"", g.name), &g.system);
    }
    // Each person to grant, with their email if they have one.
    let mut people: Vec<(&User, Option<String>)> = Vec::new();
    for u in &export.users {
        let about = format!("user \"{}\"", u.name);
        system_notes(&mut notes, &about, &u.system);
        if u.disabled {
            notes.push(Note::skipped(
                about,
                "turned off in Guacamole: nothing is granted",
            ));
            continue;
        }
        if let Some(until) = expired(u.valid_until.as_deref(), options.today.as_deref()) {
            notes.push(Note::skipped(
                about,
                format!(
                    "the account expired in Guacamole (valid until {until}): nothing is granted"
                ),
            ));
            continue;
        }
        if !u.restrictions.is_empty() {
            notes.push(Note::left_out(
                about.clone(),
                format!(
                    "account restrictions ({}): in Salsa, the identity provider's, and an admin \
                     turns an account off at once",
                    u.restrictions
                ),
            ));
        }
        let email = u
            .email
            .as_deref()
            .and_then(|e| validate::check_email(e).ok())
            .or_else(|| validate::check_email(&u.name).ok())
            .or_else(|| {
                let domain = options.email_domain.as_deref()?;
                validate::check_email(&format!("{}@{domain}", u.name)).ok()
            });
        people.push((u, email));
    }
    let mut user_role: BTreeMap<&str, String> = BTreeMap::new();
    for (u, _) in &people {
        if !u.connections.is_empty() || !u.connection_groups.is_empty() {
            user_role.insert(&u.name, role_name("guac-user-", &u.name, &mut role_names));
        }
    }

    // The targets, with the roles that admit each.
    let mut admits: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for g in &export.groups {
        if let Some(role) = group_role.get(g.name.as_str()) {
            for key in &g.connections {
                admits.entry(key).or_default().insert(role.clone());
            }
        }
    }
    for (u, _) in &people {
        if let Some(role) = user_role.get(u.name.as_str()) {
            for key in &u.connections {
                admits.entry(key).or_default().insert(role.clone());
            }
        }
    }

    // The folders: each connection group's, with who may READ it, and the connections in it
    // and below it.
    let (places, order) = places(&export.connection_groups);
    let mut reads: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for g in &export.groups {
        if let Some(role) = group_role.get(g.name.as_str()) {
            for key in &g.connection_groups {
                reads.entry(key).or_default().insert(role.clone());
            }
        }
    }
    for (u, _) in &people {
        if let Some(role) = user_role.get(u.name.as_str()) {
            for key in &u.connection_groups {
                reads.entry(key).or_default().insert(role.clone());
            }
        }
    }
    let mut under: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for c in &export.connections {
        if let Some(place) = c.group.as_ref().and_then(|g| places.get(g)) {
            for key in &place.chain {
                under.entry(key).or_default().push(&c.key);
            }
        }
    }
    // READ on a balancing group lets its holders use its own connections (Guacamole balances
    // over those alone), not those of the groups in it.
    for c in export.connections.iter().filter(|c| c.balancing) {
        let readers = c.group.as_deref().and_then(|g| reads.get(g));
        for role in readers.into_iter().flatten() {
            admits.entry(&c.key).or_default().insert(role.clone());
        }
    }
    // A role is granted on a folder when it may READ its connection group and use every
    // connection in it and below it: then its people may use there what they could in
    // Guacamole, and no more. Only on the topmost such folder; one there already gets no grant
    // (it holds what the admin put there), and a grant there or above it that holds the role
    // counts as made.
    let held = |path: &str| -> BTreeSet<String> {
        and_above(path)
            .flat_map(|p| {
                options
                    .existing_groups
                    .get(p)
                    .into_iter()
                    .flatten()
                    .cloned()
            })
            .collect()
    };
    let mut grant_on: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut carried: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut not_granted: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for key in &order {
        let place = &places[key];
        let conns = under
            .get(key.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !place.own || conns.is_empty() {
            continue;
        }
        let path = place.path.as_str();
        let reach: BTreeSet<String> = and_above(path)
            .flat_map(|p| carried.get(p).into_iter().flatten().cloned())
            .collect();
        let held = held(path);
        for role in reads.get(key.as_str()).into_iter().flatten() {
            let all = conns
                .iter()
                .all(|c| admits.get(c).is_some_and(|a| a.contains(role)));
            if !all || reach.contains(role) {
                continue;
            }
            if held.contains(role) {
                carried.entry(path).or_default().insert(role.clone());
            } else if options.existing_groups.contains_key(path) {
                not_granted.entry(path).or_default().insert(role.clone());
            } else {
                grant_on.entry(path).or_default().insert(role.clone());
                carried.entry(path).or_default().insert(role.clone());
            }
        }
    }
    let reached = |path: &str| -> BTreeSet<&String> {
        and_above(path)
            .flat_map(|p| carried.get(p).into_iter().flatten())
            .collect()
    };
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut secrets = BTreeSet::new();
    let mut targets = Vec::new();
    let mut imported_roles: BTreeSet<String> = BTreeSet::new();
    for (c, name) in &named {
        let from = connection_from(c);
        let about = connection_about(c, name);
        let pin = options.pins.get(name).map(String::as_str);
        let roles: Vec<String> = admits
            .get(c.key.as_str())
            .map(|r| r.iter().cloned().collect())
            .unwrap_or_default();
        let group = c
            .group
            .as_ref()
            .and_then(|g| places.get(g))
            .map(|p| p.path.clone());
        // Its own roles: those its folder's grants don't give it.
        let own: Vec<String> = match &group {
            Some(path) => {
                let reach = reached(path);
                roles
                    .iter()
                    .filter(|r| !reach.contains(r))
                    .cloned()
                    .collect()
            }
            None => roles.clone(),
        };
        let mut needs_pin = false;
        let mut secret = None;
        let built = build(c, name, pin).and_then(|mut b| {
            b.input.roles = own;
            b.input.group = group.clone();
            secret = b
                .password
                .take()
                .map(|pw| (secret_name(name, &mut secrets), pw));
            if let Some((s, _)) = &secret {
                b.input.password_ref = Some(s.clone());
            }
            if let Some(why) = b.unpinned {
                // Checked with a stand-in pin, so that a pin is all `--pin` is told it needs.
                let mut input = b.input.clone();
                match input.kind {
                    TargetKind::Rdp => input.cert_sha256 = Some("0".repeat(64)),
                    _ => input.host_key_sha256 = Some(format!("SHA256:{}", "A".repeat(43))),
                }
                input.check_cli().map_err(|r| r.message)?;
                needs_pin = true;
                return Err(why);
            }
            let entry = b.input.clone().check_cli().map_err(|r| r.message)?;
            Ok((entry, b.notes))
        });
        let entry = match built {
            Ok((entry, n)) => {
                for (level, text) in n {
                    notes.push(Note {
                        about: about.clone(),
                        level,
                        text,
                    });
                }
                if for_files.iter().any(|f| f.key == c.key) {
                    notes.push(Note::changed(
                        about.clone(),
                        "the SFTP account Guacamole moved the desktop's files with, as an SSH \
                         target of its own: no one may open it until you give it a role",
                    ));
                } else if roles.is_empty() {
                    notes.push(Note::changed(
                        about.clone(),
                        "no one imported may use it: a target with no roles is no one's until \
                         you give it one",
                    ));
                }
                imported_roles.extend(roles.iter().cloned());
                if let Some(path) = &group
                    && !options.existing.contains(name)
                {
                    used.extend(and_above(path).map(str::to_owned));
                }
                Ok(entry)
            }
            // A target of its name is there already, and kept: it needs no pin, and the roles
            // that admit it are still granted, for the admin to give it.
            Err(why) if needs_pin && options.existing.contains(name) => {
                imported_roles.extend(roles.iter().cloned());
                Err(why)
            }
            Err(why) => {
                notes.push(Note::skipped(about, why.clone()));
                if !needs_pin {
                    secret = None;
                }
                Err(why)
            }
        };
        targets.push(Planned {
            from,
            name: name.clone(),
            protocol: c.protocol.clone(),
            entry,
            needs_pin,
            roles,
            group,
            secret,
        });
    }
    // A desktop names its files connection when that is a target.
    let by_key: BTreeMap<&str, usize> = (named.iter().enumerate())
        .map(|(i, (c, _))| (c.key.as_str(), i))
        .collect();
    for (desktop, ssh) in &files_via {
        let (desktop, ssh) = (by_key[desktop.as_str()], by_key[ssh.as_str()]);
        let via = targets[ssh].name.clone();
        let there = match &targets[ssh].entry {
            Ok(_) => true,
            Err(_) => targets[ssh].needs_pin && options.existing.contains(&via),
        };
        let about = connection_about(named[desktop].0, &named[desktop].1);
        let Ok(entry) = &mut targets[desktop].entry else {
            continue;
        };
        if there {
            entry.target.files_via = Some(via);
        } else {
            notes.push(Note::left_out(
                about,
                format!(
                    "its SFTP: {via} wasn't imported (its own line says why); once it is a \
                     target, name it as this one's files connection in Connections"
                ),
            ));
        }
    }
    // The folders it makes or puts targets in, and what the report says of them.
    let from_of: BTreeMap<&str, &str> = places
        .values()
        .filter(|p| p.own)
        .map(|p| (p.path.as_str(), p.from.as_str()))
        .collect();
    let mut folders = Vec::new();
    for path in &used {
        let path = path.as_str();
        let from = from_of.get(path).copied().unwrap_or(path);
        let about = format!("connection group \"{from}\"");
        let have = options.existing_groups.get(path);
        let ours: BTreeSet<&String> = carried.get(path).into_iter().flatten().collect();
        if let Some(roles) = not_granted.get(path) {
            notes.push(Note::changed(
                about.clone(),
                format!(
                    "a folder {path} is in Salsa already, so the import grants nothing on it: \
                     {} is granted on the folders it makes in it, else on its connections",
                    roles.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        let others: Vec<&str> = have
            .into_iter()
            .flatten()
            .filter(|r| !ours.contains(r))
            .map(String::as_str)
            .collect();
        if !others.is_empty() {
            notes.push(Note::changed(
                about,
                format!(
                    "a folder {path} is in Salsa already: the roles granted on it there ({}) \
                     reach the connections put in it",
                    others.join(", ")
                ),
            ));
        }
        folders.push(Folder {
            path: path.to_owned(),
            from: from.to_owned(),
            exists: have.is_some(),
            roles: match have {
                Some(have) => have.iter().filter(|r| ours.contains(r)).cloned().collect(),
                None => grant_on.get(path).into_iter().flatten().cloned().collect(),
            },
        });
    }
    for key in &order {
        let place = &places[key];
        if !place.own
            && under.contains_key(key.as_str())
            && place.chain.len() == crate::groups::MAX_DEPTH + 1
        {
            notes.push(Note::changed(
                format!("connection group \"{}\"", place.from),
                format!(
                    "Salsa's folders are at most {} deep: its connections, and those below it, \
                     are in {}",
                    crate::groups::MAX_DEPTH,
                    place.path
                ),
            ));
        }
    }

    // The grants: a person's own role and their groups', each one some target admits.
    let admitted: BTreeSet<&String> = admits.values().flatten().collect();
    let mut grants = Vec::new();
    for (u, email) in people {
        let mut roles = BTreeSet::new();
        if let Some(role) = user_role.get(u.name.as_str()) {
            roles.insert(role.clone());
        }
        for g in reach(&u.groups, &groups) {
            if let Some(role) = group_role.get(g.as_str()) {
                roles.insert(role.clone());
            }
        }
        roles.retain(|r| imported_roles.contains(r));
        let about = format!("user \"{}\"", u.name);
        if roles.is_empty() {
            let had = user_role
                .get(u.name.as_str())
                .is_some_and(|r| admitted.contains(r))
                || reach(&u.groups, &groups).iter().any(|g| {
                    group_role
                        .get(g.as_str())
                        .is_some_and(|r| admitted.contains(r))
                });
            if had {
                notes.push(Note::skipped(
                    about,
                    "none of their connections is imported, so nothing is granted",
                ));
            } else if !u.connection_groups.is_empty() {
                notes.push(Note::skipped(
                    about,
                    "READ on a connection group alone shows it in Guacamole, and none of its \
                     connections: nothing is granted",
                ));
            }
            continue;
        }
        let roles: Vec<String> = roles.into_iter().collect();
        let Some(email) = email else {
            notes.push(Note::skipped(
                about,
                format!(
                    "no email, and roles are granted to an email: give --email-domain DOMAIN, or \
                     grant theirs yourself: salsa user grant EMAIL {}",
                    roles.join(" ")
                ),
            ));
            continue;
        };
        grants.push(Grant {
            from: u.name.clone(),
            email,
            roles,
        });
    }
    Plan {
        source: export.source,
        summary: export.summary.clone(),
        targets,
        folders,
        grants,
        notes,
    }
}

/// The day an account was valid until, if that is before `today` (both `YYYY-MM-DD`, a date
/// column's text: a timestamp's time of day is passed over).
fn expired<'a>(valid_until: Option<&'a str>, today: Option<&str>) -> Option<&'a str> {
    let until = day(valid_until?.trim())?;
    (until < day(today?)?).then_some(until)
}

/// The `YYYY-MM-DD` a date's text starts with.
fn day(text: &str) -> Option<&str> {
    let d = text.get(..10)?;
    d.bytes()
        .enumerate()
        .all(|(i, c)| {
            if i == 4 || i == 7 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
        .then_some(d)
}

/// A connection with its groups: `Production/Web 1`.
fn connection_from(c: &Connection) -> String {
    match &c.folder {
        Some(f) => format!("{f}/{}", c.name),
        None => c.name.clone(),
    }
}

/// What the report names a connection by: `connection "Production/Web 1" (web-1)`.
fn connection_about(c: &Connection, name: &str) -> String {
    format!("connection \"{}\" ({name})", connection_from(c))
}

fn system_notes(notes: &mut Vec<Note>, about: &str, system: &BTreeSet<String>) {
    for p in system {
        let text = match p.as_str() {
            "ADMINISTER" => {
                "ADMINISTER: the import grants no admin role; grant one of Salsa's admin roles \
                 ([admin] roles) yourself if they should have it"
            }
            "AUDIT" => {
                "AUDIT: the import grants no auditor role; grant Salsa's auditor role yourself if \
                 they should read recordings and the audit log"
            }
            _ => continue,
        };
        notes.push(Note::left_out(about.to_owned(), text));
    }
    let creates: Vec<&str> = system
        .iter()
        .filter(|p| p.starts_with("CREATE_"))
        .map(String::as_str)
        .collect();
    if !creates.is_empty() {
        notes.push(Note::left_out(
            about.to_owned(),
            format!(
                "{}: in Salsa, an admin role adds targets and invites people",
                creates.join(", ")
            ),
        ));
    }
}
