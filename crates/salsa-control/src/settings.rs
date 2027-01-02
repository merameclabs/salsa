//! A target's settings as one document, `TargetSettings`:
//! what the admin API reads and writes, and `api/openapi.json` publishes.
//!
//! - **In:** [`check`] reads a document into a [`TargetInput`], with each value where `salsa
//!   target add`'s flag would put it, and runs the CLI's own checks with [`Labels::API`]: each
//!   refusal names the member's JSON Pointer. Only the document's shape (types, members, sets) is
//!   checked here first, because a document isn't a list of flags.
//! - **Out:** [`document`] writes a stored [`Entry`] back, normalized: pins in
//!   lowercase hex, the realm uppercased, roles and tags sorted, a host CA as `ALGO BASE64`, the
//!   kdc as the `url` crate serializes it, and a resolved logon.
//! - **Its tag:** [`etag`], over the document's compact bytes, members in the schema's order.

use salsa_ipc::HostTrust;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::inventory::{
    Entry, Files, Labels, Osc52, RdpAudio, RdpClass, Source, TargetInput, TargetKind,
};
use crate::rdp_login::{Auth, Credentials, Field, RdpLoginInput, Refusal, Style};

/// The most bytes of a `TargetSettings` body.
pub const MAX_BODY: usize = 65_536;
/// The most tags (the schema's `maxItems`).
pub const MAX_TAGS: usize = crate::validate::MAX_TAGS;
/// The most headers of a WebSocket address.
pub const MAX_HEADERS: usize = salsa_ipc::ws::MAX_HEADERS;

/// A refusal of a document: the JSON Pointer of the member it names, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub pointer: String,
    pub message: String,
}

pub(crate) fn problem(pointer: &str, message: impl Into<String>) -> Problem {
    Problem {
        pointer: pointer.to_owned(),
        message: message.into(),
    }
}

/// The JSON type of `v`, for messages.
pub(crate) fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// One object of the document, at its pointer.
struct Obj<'a> {
    map: &'a Map<String, Value>,
    at: String,
}

impl<'a> Obj<'a> {
    fn of(v: &'a Value, at: &str, schema: &str) -> Result<Self, Problem> {
        match v {
            Value::Object(map) => Ok(Self {
                map,
                at: at.to_owned(),
            }),
            other => Err(problem(
                at,
                format!(
                    "{} must be an object ({schema}), not {}",
                    shown_at(at),
                    type_of(other)
                ),
            )),
        }
    }

    fn ptr(&self, member: &str) -> String {
        format!("{}/{member}", self.at)
    }

    /// Every member `allowed` names is there, and no other: the unknown first.
    /// Only `allowed` members, and every one of them but those of [`OPTIONAL`].
    fn members(&self, allowed: &[&str], schema: &str) -> Result<(), Problem> {
        if let Some(extra) = self.map.keys().find(|k| !allowed.contains(&k.as_str())) {
            let at = self.ptr(extra);
            return Err(problem(&at, format!("{at} isn't a member of {schema}")));
        }
        if let Some(missing) = allowed
            .iter()
            .find(|m| !self.map.contains_key(**m) && !OPTIONAL.contains(&(schema, **m)))
        {
            let at = self.ptr(missing);
            return Err(problem(&at, format!("{at} is required ({schema})")));
        }
        Ok(())
    }

    fn get(&self, member: &str) -> &'a Value {
        self.map.get(member).unwrap_or(&Value::Null)
    }

    fn string(&self, member: &str) -> Result<String, Problem> {
        match self.get(member) {
            Value::String(s) => Ok(s.clone()),
            other => {
                let at = self.ptr(member);
                Err(problem(
                    &at,
                    format!("{at} must be a string, not {}", type_of(other)),
                ))
            }
        }
    }

    fn nullable_string(&self, member: &str) -> Result<Option<String>, Problem> {
        match self.get(member) {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s.clone())),
            other => {
                let at = self.ptr(member);
                Err(problem(
                    &at,
                    format!("{at} must be a string or null, not {}", type_of(other)),
                ))
            }
        }
    }

    fn integer(&self, member: &str) -> Result<i64, Problem> {
        let v = self.get(member);
        let n = v.as_i64().or_else(|| {
            // An integral number out of i64's range, or written with a fraction of zero: the
            // checks' range refuses it by its value.
            v.as_f64()
                .filter(|f| f.fract() == 0.0)
                .map(|f| f.clamp(i64::MIN as f64, i64::MAX as f64) as i64)
        });
        n.ok_or_else(|| {
            let at = self.ptr(member);
            problem(&at, format!("{at} must be an integer, not {}", type_of(v)))
        })
    }

    /// A string that is one of `choices`.
    fn choice(&self, member: &str, choices: &[&'static str]) -> Result<&'static str, Problem> {
        let at = self.ptr(member);
        let s = self.string(member)?;
        choices.iter().find(|c| **c == s).copied().ok_or_else(|| {
            problem(
                &at,
                format!("{at} must be one of {}, not {s:?}", choices.join(", ")),
            )
        })
    }

    /// An array of strings, each once, at most `max` (a document's lists are
    /// sets).
    fn strings(&self, member: &str, max: Option<usize>) -> Result<Vec<String>, Problem> {
        let at = self.ptr(member);
        let Value::Array(items) = self.get(member) else {
            return Err(problem(
                &at,
                format!(
                    "{at} must be an array of strings, not {}",
                    type_of(self.get(member))
                ),
            ));
        };
        if let Some(max) = max.filter(|m| items.len() > *m) {
            return Err(problem(
                &at,
                format!(
                    "{at} lists {} items; at most {max} are allowed",
                    items.len()
                ),
            ));
        }
        let mut out: Vec<String> = Vec::with_capacity(items.len());
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let Value::String(s) = item else {
                let at = format!("{at}/{i}");
                return Err(problem(
                    &at,
                    format!("{at} must be a string, not {}", type_of(item)),
                ));
            };
            if !seen.insert(s.as_str()) {
                return Err(problem(&at, format!("{at} lists {s:?} twice")));
            }
            out.push(s.clone());
        }
        Ok(out)
    }

    fn object(&self, member: &str, schema: &str) -> Result<Obj<'a>, Problem> {
        Obj::of(self.get(member), &self.ptr(member), schema)
    }
}

/// A pointer for a message: the root is "the document".
fn shown_at(at: &str) -> &str {
    if at.is_empty() { "the document" } else { at }
}

/// The members a document may leave out, each with its schema: later than the first release, whose
/// clients don't send them.
const OPTIONAL: [(&str, &str); 4] = [
    ("VncSettings", "files"),
    ("VncSettings", "files_via"),
    ("RdpSettings", "files"),
    ("RdpSettings", "files_via"),
];

/// Each kind's members, in the schema's order.
const SSH_MEMBERS: [&str; 13] = [
    "name",
    "kind",
    "address",
    "user",
    "host_trust",
    "password_ref",
    "max_sessions",
    "sudo_path",
    "osc52",
    "osc8_schemes",
    "files",
    "roles",
    "tags",
];
const VNC_MEMBERS: [&str; 12] = [
    "name",
    "kind",
    "address",
    "user",
    "password_ref",
    "cert_sha256",
    "cert_ca",
    "clipboard",
    "files",
    "files_via",
    "roles",
    "tags",
];
const RDP_MEMBERS: [&str; 13] = [
    "name",
    "kind",
    "address",
    "cert_sha256",
    "login",
    "clipboard",
    "files",
    "files_via",
    "audio",
    "class",
    "session_hosts",
    "roles",
    "tags",
];

/// The document read into `salsa target add`'s fields: its shape checked, its values not yet.
/// `name` is the path's: the document's must equal it (`admin_target_rename` renames a target).
pub fn input(doc: &Value, name: &str) -> Result<TargetInput, Problem> {
    let top = Obj::of(doc, "", "TargetSettings")?;
    let kind = top.choice("kind", &["ssh", "vnc", "rdp"])?;
    let (kind, members, schema): (TargetKind, &[&str], &str) = match kind {
        "ssh" => (TargetKind::Ssh, &SSH_MEMBERS, "SshSettings"),
        "vnc" => (TargetKind::Vnc, &VNC_MEMBERS, "VncSettings"),
        _ => (TargetKind::Rdp, &RDP_MEMBERS, "RdpSettings"),
    };
    top.members(members, schema)?;
    let doc_name = top.string("name")?;
    if doc_name != name {
        return Err(problem(
            "/name",
            format!(
                "/name is {doc_name:?}; it must be the path's name, {name}: admin_target_rename renames a target"
            ),
        ));
    }
    let mut input = TargetInput {
        // A target's folder isn't one of its settings: `admin_target_group_set` sets it.
        group: None,
        client: false,
        client_of: None,
        name: name.to_owned(),
        kind,
        host: None,
        port: None,
        url: None,
        headers: Vec::new(),
        user: String::new(),
        host_key_sha256: None,
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: top.strings("roles", None)?,
        tags: top.strings("tags", Some(MAX_TAGS))?,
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
    };
    address(&top, kind, &mut input)?;
    match kind {
        TargetKind::Ssh => {
            // Null is a Proxmox console's terminal's, which has no SSH user: the target's checks
            // ask any other address for one.
            input.user = top.nullable_string("user")?.unwrap_or_default();
            let console = input
                .url
                .as_deref()
                .and_then(|url| salsa_ipc::ws::parse_wss(url).ok())
                .is_some_and(|url| salsa_ipc::ws::ProxmoxConsole::of(&url).is_some());
            let trust = top.object("host_trust", "HostKeyPin, HostCa or NoHostTrust")?;
            match trust.choice("type", &["pin", "ca", "none"])? {
                "pin" => {
                    trust.members(&["type", "sha256"], "HostKeyPin")?;
                    input.host_key_sha256 = Some(trust.string("sha256")?);
                }
                // A Proxmox console's terminal alone: said of its URL, or of the trust when the
                // address has none, before the checks ask any other address for a user and a pin.
                "none" => {
                    trust.members(&["type"], "NoHostTrust")?;
                    if !console {
                        return Err(no_host_trust(input.url.as_deref()));
                    }
                }
                _ => {
                    trust.members(&["type", "public_key"], "HostCa")?;
                    input.host_ca = Some(trust.string("public_key")?);
                }
            }
            input.password_ref = top.nullable_string("password_ref")?;
            input.max_sessions = Some(top.integer("max_sessions")?);
            input.sudo_path = Some(top.string("sudo_path")?);
            input.osc52 = Some(match top.choice("osc52", &["deny", "allow-write"])? {
                "deny" => Osc52::Deny,
                _ => Osc52::AllowWrite,
            });
            input.osc8_schemes =
                Some(top.strings("osc8_schemes", Some(crate::validate::MAX_SCHEMES))?);
            input.files = Some(top.choice("files", &Files::MODES)?.to_owned());
            // A Proxmox console's terminal has no SSH: its document holds an SSH account's
            // other members as `document` writes them for one, or as a form's defaults are, and
            // its checks refuse any other value.
            if console {
                input
                    .max_sessions
                    .take_if(|n| *n == i64::from(crate::validate::DEFAULT_MAX_SESSIONS));
                input
                    .sudo_path
                    .take_if(|path| path == crate::validate::DEFAULT_SUDO_PATH);
                // A form's default is `both`: a console's is always `off`.
                input
                    .files
                    .take_if(|mode| mode == Files::Off.mode() || mode == Files::Both.mode());
            }
        }
        TargetKind::Vnc => {
            // Null is none; "" isn't a user, as `user = ""` in the config isn't.
            input.user = match top.nullable_string("user")? {
                None => String::new(),
                Some(user) if user.is_empty() => {
                    return Err(problem(
                        "/user",
                        "/user is \"\"; it must be 1 to 63 bytes, with no control character, or \
                         null",
                    ));
                }
                Some(user) => user,
            };
            input.password_ref = top.nullable_string("password_ref")?;
            // The VNC server's own certificate's pin, for VeNCrypt: a tcp address's alone. A
            // websocket address's pin is the WebSocket's (`/address/cert_sha256`).
            if let Some(pin) = top.nullable_string("cert_sha256")? {
                if input.url.is_some() || input.client {
                    return Err(problem(
                        "/cert_sha256",
                        "/cert_sha256 is the VNC server's certificate's, for VeNCrypt: it is for \
                         a tcp address; it must be null here",
                    ));
                }
                input.cert_sha256 = Some(pin);
            }
            // Its CA, in place of the pin: the VNC server's own certificate's too.
            if let Some(ca) = top.nullable_string("cert_ca")? {
                if input.url.is_some() || input.client {
                    return Err(problem(
                        "/cert_ca",
                        "/cert_ca is the CA of the VNC server's certificate, for VeNCrypt: it is \
                         for a tcp address; it must be null here",
                    ));
                }
                input.cert_ca = Some(ca);
            }
            clipboard(&top, &mut input)?;
            desktop_files(&top, &mut input)?;
        }
        TargetKind::Rdp => {
            input.cert_sha256 = Some(top.string("cert_sha256")?);
            login(&top, &mut input)?;
            clipboard(&top, &mut input)?;
            desktop_files(&top, &mut input)?;
            input.audio = Some(top.choice("audio", &RdpAudio::NAMES)?.to_owned());
            input.class = Some(top.choice("class", &RdpClass::NAMES)?.to_owned());
            input.session_hosts = session_hosts(&top)?;
        }
    }
    Ok(input)
}

/// A desktop's `files` and `files_via`, which a client from before they were there leaves out:
/// a new target's directions are the clipboard's then, and it has no files connection
/// ([`keep_files`] gives those of one that is there).
fn desktop_files(top: &Obj<'_>, input: &mut TargetInput) -> Result<(), Problem> {
    if top.map.contains_key("files") {
        input.files = Some(top.choice("files", &Files::MODES)?.to_owned());
    }
    input.files_via = top.nullable_string("files_via")?;
    Ok(())
}

/// The refusal of `host_trust` `none` at an address that isn't a Proxmox console (`url` its URL,
/// if it has one): said of the URL, which is what is wrong when an admin meant a console.
fn no_host_trust(url: Option<&str>) -> Problem {
    let console = salsa_ipc::ws::PROXMOX_CONSOLE_URL;
    match url {
        Some("") => problem(
            "/address/url",
            format!(
                "/address/url is required: /host_trust \"none\" is for a Proxmox console's \
                 terminal alone, at {console}"
            ),
        ),
        Some(url) => problem(
            "/address/url",
            format!(
                "/address/url is {url:?}, which isn't a Proxmox console's: /host_trust \"none\" \
                 trusts no host, and is for a console's terminal alone, at {console}; else trust \
                 the host by its key's pin or a host CA"
            ),
        ),
        None => problem(
            "/host_trust/type",
            format!(
                "/host_trust/type is \"none\", which is for a Proxmox console's terminal alone: \
                 a websocket address at {console}; trust this host by its key's pin or a host CA"
            ),
        ),
    }
}

/// `session_hosts`: an array of `RdpSessionHost`, each as `salsa target
/// add`'s `--session-host` takes it (`HOST:PORT=SHA256`), for its checks.
fn session_hosts(top: &Obj<'_>) -> Result<Vec<String>, Problem> {
    let at = top.ptr("session_hosts");
    let items = match top.get("session_hosts") {
        Value::Array(items) => items,
        other => {
            return Err(problem(
                &at,
                format!(
                    "{at} must be an array of RdpSessionHost, not {}",
                    type_of(other)
                ),
            ));
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let h = Obj::of(item, &format!("{at}/{i}"), "RdpSessionHost")?;
        h.members(&["host", "port", "cert_sha256"], "RdpSessionHost")?;
        let port = h.integer("port")?;
        out.push(format!(
            "{}:{port}={}",
            h.string("host")?,
            h.string("cert_sha256")?
        ));
    }
    Ok(out)
}

/// `address`: a `TcpAddress`, a `WebSocketAddress` (ssh and vnc alone), a `ClientAddress` (vnc
/// alone), or a `ClientShellAddress` (ssh alone).
fn address(top: &Obj<'_>, kind: TargetKind, input: &mut TargetInput) -> Result<(), Problem> {
    let a = top.object(
        "address",
        match kind {
            TargetKind::Rdp => "TcpAddress",
            TargetKind::Ssh => "TcpAddress, WebSocketAddress or ClientShellAddress",
            TargetKind::Vnc => "TcpAddress, WebSocketAddress or ClientAddress",
        },
    )?;
    let types: &[&'static str] = match kind {
        TargetKind::Rdp => &["tcp"],
        TargetKind::Ssh => &["tcp", "websocket", "client"],
        TargetKind::Vnc => &["tcp", "websocket", "client"],
    };
    match a.choice("type", types)? {
        "tcp" => {
            a.members(&["type", "host", "port"], "TcpAddress")?;
            input.host = Some(a.string("host")?);
            input.port = Some(a.integer("port")?);
            return Ok(());
        }
        "client" if kind == TargetKind::Ssh => {
            a.members(&["type", "computer"], "ClientShellAddress")?;
            input.client_of = Some(a.string("computer")?);
            return Ok(());
        }
        "client" => {
            a.members(&["type"], "ClientAddress")?;
            input.client = true;
            return Ok(());
        }
        _ => {}
    }
    a.members(
        &["type", "url", "headers", "cert_sha256"],
        "WebSocketAddress",
    )?;
    input.url = Some(a.string("url")?);
    let at = a.ptr("headers");
    let Value::Array(headers) = a.get("headers") else {
        return Err(problem(&at, format!("{at} must be an array")));
    };
    if headers.len() > MAX_HEADERS {
        return Err(problem(
            &at,
            format!(
                "{at} lists {} headers; a target may have at most {MAX_HEADERS}",
                headers.len()
            ),
        ));
    }
    for (i, header) in headers.iter().enumerate() {
        let h = Obj::of(header, &format!("{at}/{i}"), "WebSocketHeader")?;
        h.members(&["name", "secret_ref"], "WebSocketHeader")?;
        let (name, secret) = (h.string("name")?, h.string("secret_ref")?);
        if name.contains('=') {
            let at = h.ptr("name");
            return Err(problem(&at, format!("{at} {name:?} isn't a header name")));
        }
        input.headers.push(format!("{name}={secret}"));
    }
    input.cert_sha256 = a.nullable_string("cert_sha256")?;
    Ok(())
}

/// `clipboard`: a vnc or rdp target's `ClipboardSettings`.
fn clipboard(top: &Obj<'_>, input: &mut TargetInput) -> Result<(), Problem> {
    let c = top.object("clipboard", "ClipboardSettings")?;
    c.members(
        &["mode", "max_bytes", "formats", "max_image_bytes"],
        "ClipboardSettings",
    )?;
    input.clipboard = Some(c.string("mode")?);
    input.clipboard_max_bytes = Some(c.integer("max_bytes")?);
    input.clipboard_formats = Some(c.string("formats")?);
    input.clipboard_max_image_bytes = Some(c.integer("max_image_bytes")?);
    Ok(())
}

/// `login`: an rdp target's `RdpLogin`.
fn login(top: &Obj<'_>, input: &mut TargetInput) -> Result<(), Problem> {
    let l = top.object("login", "RdpLogin")?;
    l.members(&["auth", "credentials", "logon"], "RdpLogin")?;
    let auth = l.object("auth", "KerberosAuth, NtlmAuth or TlsAuth")?;
    let mut rdp = RdpLoginInput::default();
    match auth.choice("type", &["kerberos", "ntlm", "tls"])? {
        "kerberos" => {
            auth.members(
                &["type", "realm", "kdc", "kdc_cert_sha256", "spn_host"],
                "KerberosAuth",
            )?;
            rdp.auth = Some("kerberos".into());
            rdp.realm = Some(auth.string("realm")?);
            rdp.kdc = Some(auth.string("kdc")?);
            rdp.kdc_cert_sha256 = auth.nullable_string("kdc_cert_sha256")?;
            rdp.spn_host = auth.nullable_string("spn_host")?;
        }
        "ntlm" => {
            auth.members(&["type"], "NtlmAuth")?;
            rdp.auth = Some("ntlm".into());
        }
        _ => {
            auth.members(&["type"], "TlsAuth")?;
            rdp.auth = Some("tls".into());
        }
    }
    let credentials = l.object("credentials", "VaultCredentials or PromptCredentials")?;
    match credentials.choice("type", &["vault", "prompt"])? {
        "vault" => {
            credentials.members(&["type", "user", "password_ref"], "VaultCredentials")?;
            rdp.credentials = Some("vault".into());
            input.user = credentials.string("user")?;
            input.password_ref = Some(credentials.string("password_ref")?);
        }
        _ => {
            credentials.members(&["type"], "PromptCredentials")?;
            rdp.credentials = Some("prompt".into());
        }
    }
    rdp.logon = match l.nullable_string("logon")? {
        Some(logon) if !["delegate", "restricted-admin"].contains(&logon.as_str()) => {
            return Err(problem(
                "/login/logon",
                format!("/login/logon must be delegate, restricted-admin or null, not {logon:?}"),
            ));
        }
        logon => logon,
    };
    input.rdp_login = rdp;
    Ok(())
}

/// Every label [`Labels::API`] and [`Style::Api`] give: the pointers a refusal may begin with.
fn api_labels() -> Vec<&'static str> {
    let mut labels: Vec<&'static str> = Labels::API.all().to_vec();
    for field in [
        Field::Auth,
        Field::Realm,
        Field::Kdc,
        Field::KdcCertSha256,
        Field::SpnHost,
        Field::Credentials,
        Field::Logon,
        Field::Host,
        Field::User,
        Field::PasswordRef,
    ] {
        labels.push(Style::Api.name(field));
    }
    labels
}

/// The pointer a refusal of the checks names: its field, else the longest label its message
/// begins with, else the whole document.
fn pointer_of(refusal: &Refusal) -> String {
    if let Some(field) = refusal.field {
        return field.to_owned();
    }
    let m = &refusal.message;
    api_labels()
        .into_iter()
        .filter(|l| {
            m.strip_prefix(l)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ':']))
        })
        .max_by_key(|l| l.len())
        .unwrap_or("")
        .to_owned()
}

/// A document checked by every rule `salsa target add` has, its shape's first: the inventory's
/// entry, with source `api`.
pub fn check(doc: &Value, name: &str) -> Result<Entry, Problem> {
    let mut entry = input(doc, name)?
        .check_as(&Labels::API)
        .map_err(|r| Problem {
            pointer: pointer_of(&r),
            message: r.message,
        })?;
    entry.source = Source::Api;
    Ok(entry)
}

/// Whether `doc`, a desktop's, leaves out a member of [`OPTIONAL`].
pub fn leaves_files_out(doc: &Value) -> bool {
    matches!(doc["kind"].as_str(), Some("vnc" | "rdp"))
        && ["files", "files_via"].iter().any(|m| doc.get(m).is_none())
}

/// Puts what `held`, the target `doc` is written over, has for its files in the members `doc`
/// leaves out: a client that doesn't know them neither opens what an admin closed nor takes a files
/// connection away.
pub fn keep_files(doc: &mut Value, held: &Entry) {
    if held.target.kind == TargetKind::Ssh || !leaves_files_out(doc) {
        return;
    }
    let held = document(held);
    for member in ["files", "files_via"] {
        if doc.get(member).is_none() {
            doc[member] = held[member].clone();
        }
    }
}

/// A stored entry as its `TargetSettings` document, normalized, members in the schema's order.
pub fn document(entry: &Entry) -> Value {
    let t = &entry.target;
    let address = match &t.websocket {
        Some(ws) => json!({
            "type": "websocket",
            "url": ws.url,
            "headers": ws.headers.iter().map(|h| json!({
                "name": h.name,
                "secret_ref": h.secret.clone().unwrap_or_default(),
            })).collect::<Vec<_>>(),
            "cert_sha256": ws.cert_sha256,
        }),
        None => match t.client_computer() {
            Some(computer) => json!({"type": "client", "computer": computer}),
            None if t.client => json!({"type": "client"}),
            None => json!({"type": "tcp", "host": t.ssh.host, "port": t.ssh.port}),
        },
    };
    let clipboard = json!({
        "mode": t.clipboard.mode(),
        "max_bytes": t.clipboard.max_bytes,
        "formats": t.clipboard.formats(),
        "max_image_bytes": t.clipboard.max_image_bytes,
    });
    match t.kind {
        TargetKind::Ssh => {
            let host_trust = match &t.ssh.host_trust {
                // A Proxmox console's terminal has no SSH host.
                HostTrust::Pin(_) if t.proxmox_console().is_some() => json!({"type": "none"}),
                HostTrust::Pin(pin) => json!({"type": "pin", "sha256": pin}),
                HostTrust::Ca(key) => json!({"type": "ca", "public_key": key}),
            };
            json!({
                "name": t.name,
                "kind": "ssh",
                "address": address,
                "user": Some(&t.ssh.user).filter(|user| !user.is_empty()),
                "host_trust": host_trust,
                "password_ref": t.password_ref,
                "max_sessions": t.max_sessions,
                "sudo_path": t.sudo_path,
                "osc52": Osc52::of(&t.terminal).as_str(),
                "osc8_schemes": t.terminal.hyperlink_schemes,
                "files": t.files.mode(),
                "roles": entry.roles,
                "tags": t.tags,
            })
        }
        TargetKind::Vnc => json!({
            "name": t.name,
            "kind": "vnc",
            "address": address,
            "user": (!t.ssh.user.is_empty()).then_some(&t.ssh.user),
            "password_ref": t.password_ref,
            "cert_sha256": t.cert_sha256(),
            "cert_ca": t.cert_ca(),
            "clipboard": clipboard,
            "files": t.files.mode(),
            "files_via": t.files_via,
            "roles": entry.roles,
            "tags": t.tags,
        }),
        TargetKind::Rdp => {
            let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
            let r = &t.rdp;
            let auth = match r.auth {
                Auth::Kerberos => json!({
                    "type": "kerberos",
                    "realm": r.realm,
                    "kdc": r.kdc,
                    "kdc_cert_sha256": opt(&r.kdc_cert_sha256),
                    "spn_host": opt(&r.spn_host),
                }),
                Auth::Ntlm => json!({"type": "ntlm"}),
                Auth::Tls => json!({"type": "tls"}),
            };
            let credentials = match r.credentials {
                Credentials::Vault => json!({
                    "type": "vault",
                    "user": t.ssh.user,
                    "password_ref": t.password_ref.clone().unwrap_or_default(),
                }),
                Credentials::Prompt => json!({"type": "prompt"}),
            };
            let session_hosts: Vec<Value> = t
                .rdp_session_hosts
                .iter()
                .map(|h| json!({"host": h.host, "port": h.port, "cert_sha256": h.cert_sha256}))
                .collect();
            json!({
                "name": t.name,
                "kind": "rdp",
                "address": address,
                "cert_sha256": t.cert_sha256().unwrap_or_default(),
                "login": {"auth": auth, "credentials": credentials, "logon": r.logon.as_str()},
                "clipboard": clipboard,
                "files": t.files.mode(),
                "files_via": t.files_via,
                "audio": t.rdp_audio.as_str(),
                "class": t.rdp_class.as_str(),
                "session_hosts": session_hosts,
                "roles": entry.roles,
                "tags": t.tags,
            })
        }
    }
}

/// A target's strong tag: `"` + the first 32 hex digits of SHA-256 over its
/// settings' compact JSON + `"`. Equal settings, equal tags.
pub fn etag(settings: &Value) -> String {
    let digest = Sha256::digest(settings.to_string().as_bytes());
    format!("\"{}\"", &salsa_ipc::hex(&digest)[..32])
}

/// An entry's tag: [`etag`] of its [`document`].
pub fn entry_etag(entry: &Entry) -> String {
    etag(&document(entry))
}

#[cfg(test)]
mod tests;
