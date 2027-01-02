//! Guacamole's encrypted JSON (`guacamole-auth-json`, Guacamole 1.6): an application's backend
//! signs a person in by a JSON that names them and the connections they may open, under a key it
//! shares with the server.
//!
//! - **The format** ([`open`]): the JSON's HMAC-SHA256 under the key, its 32 bytes before the
//!   JSON, the whole encrypted with AES-128-CBC (PKCS #7 padding) under the same key and an IV of
//!   zeros, then base64. The key is 128 bits, written as 32 hex digits ([`Key`]). The signature
//!   is checked in constant time before anything reads the JSON, and a bad padding costs what a
//!   bad signature does.
//! - **The JSON** ([`parse`]): `{"username", "expires", "singleUse", "connections": {NAME:
//!   {"id", "protocol", "parameters", "singleUse"}}}`, `expires` in milliseconds since the epoch;
//!   or a connection `{"join": ID, "parameters": {"read-only": …}}`, which watches the session
//!   that the connection with that `id`, under the same key, has open ([`Join`]). A `singleUse`
//!   blob signs in once, and a `singleUse` connection opens once: either spends the blob until
//!   its `expires` ([`Opened::spent_mark`]), which therefore needs one.
//! - **A connection** becomes a target as `salsa import guacamole` makes one ([`target`], the
//!   parent's `build`): SSH, VNC and RDP, and an SSH or RDP host only with its pin.
//! - **Its sign-in** is in the store ([`store`]): the person, its targets and its token.

use std::collections::BTreeMap;

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockModeDecrypt, KeyIvInit};
use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::Connection;
use crate::inventory::{TargetInput, TargetKind};

pub mod store;

#[cfg(test)]
mod tests;

/// The longest blob read, in base64 bytes: a JSON of about 48 KiB.
pub const MAX_BLOB: usize = 65_536;
/// The most connections one JSON may list.
pub const MAX_CONNECTIONS: usize = 32;
/// The longest `username`, in bytes.
pub const MAX_USERNAME: usize = 128;

/// The shared key: `json-secret-key`'s 128 bits. No `Debug`, and zeroized on drop.
pub struct Key(Zeroizing<[u8; 16]>);

impl Key {
    /// The key from its 32 hex digits (`[guacamole_json] secret_key_file`'s first line, as
    /// Guacamole's `json-secret-key` holds it), either case.
    pub fn from_hex(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("the key must be 32 hex digits (128 bits), as Guacamole's \
                        json-secret-key is: openssl rand -hex 16 makes one"
                .to_owned());
        }
        let mut key = Zeroizing::new([0u8; 16]);
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("checked hex");
        }
        Ok(Self(key))
    }

    /// The key's name in the audit log and on Live: `gk-` and the first 8 hex digits of its
    /// SHA-256, from which nothing of the key can be learnt.
    pub fn id(&self) -> String {
        format!("gk-{}", &salsa_ipc::hex(&Sha256::digest(&self.0[..]))[..8])
    }
}

/// Why a blob is refused: each answers as Guacamole's failed sign-in, and is audited by its
/// [`Self::as_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The body is over [`MAX_BLOB`], or has no `data`.
    Malformed(&'static str),
    /// Not base64.
    Base64,
    /// It doesn't decrypt under the key, or its signature doesn't verify: another key's, or
    /// changed on its way.
    Signature,
    /// The signed JSON isn't the format's.
    Json(String),
    /// Its `expires` has passed.
    Expired,
    /// It has no `expires`, and `[guacamole_json] allow_no_expiry` is off.
    NoExpiry,
    /// It is `singleUse` (or holds a `singleUse` connection) and was used before: it is refused
    /// until its `expires`.
    Spent,
    /// It came from an address `trusted_networks` doesn't list.
    Untrusted,
    /// The token a browser brought opens nothing.
    Token(store::NotRedeemed),
}

impl Refused {
    /// The reason in `login.failed`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed",
            Self::Base64 => "bad_base64",
            Self::Signature => "bad_signature",
            Self::Json(_) => "bad_json",
            Self::Expired => "expired",
            Self::NoExpiry => "no_expiry",
            Self::Spent => "single_use_spent",
            Self::Untrusted => "untrusted_network",
            Self::Token(why) => why.as_str(),
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(why) => f.write_str(why),
            Self::Base64 => f.write_str("the data isn't base64"),
            Self::Signature => {
                f.write_str("the data isn't signed and encrypted by this server's key")
            }
            Self::Json(why) => write!(f, "the signed JSON {why}"),
            Self::Expired => f.write_str("the JSON's expires has passed"),
            Self::NoExpiry => f.write_str(
                "the JSON has no expires, which this server requires ([guacamole_json] \
                 allow_no_expiry)",
            ),
            Self::Spent => f.write_str(
                "the data is singleUse, or holds a singleUse connection, and was used before: it \
                 is refused until its expires",
            ),
            Self::Untrusted => {
                f.write_str("the request came from outside [guacamole_json] trusted_networks")
            }
            Self::Token(why) => why.fmt(f),
        }
    }
}

/// A blob opened: its JSON, and its mark once spent.
pub struct Opened {
    pub json: Zeroizing<Vec<u8>>,
    signature: [u8; 32],
}

impl Opened {
    /// What a spent blob is known by in the store: the SHA-256 of its signature, as Guacamole's
    /// denylist knows it by its signature. Two blobs of the same JSON under the same key are the
    /// same blob, as they are to Guacamole.
    pub fn spent_mark(&self) -> [u8; 32] {
        Sha256::digest(self.signature).into()
    }
}

/// The JSON that `blob` carries, if it is signed and encrypted by `key`: base64 (padded or not,
/// and with any whitespace a form or a terminal put in it), then AES-128-CBC with a zero IV, then
/// the HMAC-SHA256 of the rest, checked in constant time.
pub fn open(key: &Key, blob: &str) -> Result<Opened, Refused> {
    if blob.len() > MAX_BLOB {
        return Err(Refused::Malformed("the data is too long"));
    }
    let compact: String = blob.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let sealed = engine.decode(compact).map_err(|_| Refused::Base64)?;
    let mac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key.0[..]);
    let decryptor = cbc::Decryptor::<aes::Aes128>::new(&(*key.0).into(), &[0u8; 16].into());
    let Ok(plain) = decryptor.decrypt_padded_vec::<Pkcs7>(&sealed) else {
        // A bad padding costs what a bad signature does, so that the time of the refusal tells
        // nothing of the plaintext (no padding oracle on CBC): an HMAC over as many bytes.
        let _ = ring::hmac::verify(&mac, &sealed, &[0u8; 32]);
        return Err(Refused::Signature);
    };
    let plain = Zeroizing::new(plain);
    if plain.len() < 32 {
        return Err(Refused::Signature);
    }
    let (signature, json) = plain.split_at(32);
    ring::hmac::verify(&mac, json, signature).map_err(|_| Refused::Signature)?;
    Ok(Opened {
        json: Zeroizing::new(json.to_vec()),
        signature: signature.try_into().expect("32 bytes"),
    })
}

/// `json` signed and encrypted under `key` by Guacamole's recipe ([`open`]'s inverse), in
/// base64: what an application's backend posts. For tests: a server never makes one.
#[cfg(any(test, feature = "test-support"))]
pub fn seal(key: &Key, json: &[u8]) -> String {
    use aes::cipher::BlockModeEncrypt;
    let mac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key.0[..]);
    let mut plain = ring::hmac::sign(&mac, json).as_ref().to_vec();
    plain.extend_from_slice(json);
    let encryptor = cbc::Encryptor::<aes::Aes128>::new(&(*key.0).into(), &[0u8; 16].into());
    base64::engine::general_purpose::STANDARD.encode(encryptor.encrypt_padded_vec::<Pkcs7>(&plain))
}

/// What a JSON gives: its person, its end, whether it signs in once, and its connections, by
/// name in byte order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub username: String,
    /// In milliseconds since the epoch; `None` for none.
    pub expires: Option<i64>,
    /// `singleUse`: the blob signs in once, then is refused until its `expires`.
    pub single_use: bool,
    pub connections: Vec<Listed>,
}

/// One of a JSON's connections: what it asks for, or why it can't be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub connection: Result<Ask, String>,
}

/// What a connection asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// A connection to a host: the import's [`Connection`], and the connection's `id` (by which
    /// another sign-in of the same key joins its session) and `singleUse` (it opens once).
    Open {
        connection: Connection,
        id: Option<String>,
        single_use: bool,
    },
    /// A watch of the session the connection with this `id` has open.
    Join(Join),
}

impl Ask {
    /// The connection to a host, if it asks for one.
    pub fn connection(&self) -> Option<&Connection> {
        match self {
            Self::Open { connection, .. } => Some(connection),
            Self::Join(_) => None,
        }
    }
}

/// A connection's `join`: the `id` of the connection whose session it watches, and whether
/// Guacamole would have made it read-only (`read-only: true`). Salsa's join is a watcher's
/// either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Join {
    pub id: String,
    pub read_only: bool,
}

impl Join {
    /// What Salsa does with it, for the answer and the audit log.
    pub fn note(&self) -> String {
        if self.read_only {
            format!(
                "joins the session of {:?} as a watcher (read-only)",
                self.id
            )
        } else {
            format!(
                "changed: joins the session of {:?} as a watcher, read-only: Guacamole would let \
                 it type (no read-only: true), and Salsa's join is always a watcher's, so its keys \
                 and pointer reach nothing",
                self.id
            )
        }
    }
}

/// The longest connection `id` (and `join`), in bytes.
pub const MAX_ID: usize = 128;

/// The JSON's members, checked. Guacamole's other members are ignored, as its own reader
/// ignores what it doesn't know.
pub fn parse(json: &[u8]) -> Result<Blob, Refused> {
    let bad = |why: &str| Refused::Json(why.to_owned());
    let value: Value = serde_json::from_slice(json).map_err(|_| bad("isn't JSON"))?;
    let Value::Object(top) = value else {
        return Err(bad("isn't an object"));
    };
    let username = match top.get("username") {
        Some(Value::String(u))
            if (1..=MAX_USERNAME).contains(&u.len()) && !u.chars().any(char::is_control) =>
        {
            u.clone()
        }
        _ => {
            return Err(bad(&format!(
                "has no username of 1 to {MAX_USERNAME} bytes without a control character \
                 (Salsa names every sign-in: an anonymous one isn't served)"
            )));
        }
    };
    let expires = match top.get("expires") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => Some(
            n.as_i64()
                .ok_or_else(|| bad("has an expires that isn't a whole number of milliseconds"))?,
        ),
        Some(_) => return Err(bad("has an expires that isn't a number")),
    };
    let single_use = truthy(top.get("singleUse"));
    let connections = match top.get("connections") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(map)) => {
            if map.len() > MAX_CONNECTIONS {
                return Err(bad(&format!(
                    "lists {} connections; at most {MAX_CONNECTIONS}",
                    map.len()
                )));
            }
            map.iter()
                .map(|(name, c)| Listed {
                    name: name.clone(),
                    connection: connection(name, c),
                })
                .collect()
        }
        Some(_) => return Err(bad("has connections that aren't an object")),
    };
    Ok(Blob {
        username,
        expires,
        single_use,
        connections,
    })
}

/// Whether a member is there and true (Jackson takes `"true"` too).
fn truthy(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Bool(true)))
        || matches!(value, Some(Value::String(s)) if s == "true")
}

/// An `id` or a `join`: a string of 1 to [`MAX_ID`] bytes without a control character.
fn id_of(c: &serde_json::Map<String, Value>, member: &str) -> Result<Option<String>, String> {
    match c.get(member) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id))
            if (1..=MAX_ID).contains(&id.len()) && !id.chars().any(char::is_control) =>
        {
            Ok(Some(id.clone()))
        }
        Some(_) => Err(format!(
            "its {member} isn't a string of 1 to {MAX_ID} bytes without a control character"
        )),
    }
}

/// One connection's members: its `id`, `singleUse`, protocol and parameters, each parameter a
/// string (a number or a boolean is taken as its text, as Jackson takes it); or its `join` and
/// parameters, where Guacamole ignores a protocol.
fn connection(name: &str, value: &Value) -> Result<Ask, String> {
    let Value::Object(c) = value else {
        return Err("it isn't an object".to_owned());
    };
    let params = parameters(c)?;
    let single_use = truthy(c.get("singleUse"));
    if let Some(id) = id_of(c, "join")? {
        if single_use {
            return Err(
                "singleUse on a join isn't served: a join is a watch, and the \
                        connection it joins is the one that opens once"
                    .to_owned(),
            );
        }
        return Ok(Ask::Join(Join {
            id,
            read_only: params.get("read-only").is_some_and(|v| v == "true"),
        }));
    }
    let id = id_of(c, "id")?;
    let protocol = match c.get("protocol") {
        Some(Value::String(p)) => p.clone(),
        _ => return Err("it has no protocol".to_owned()),
    };
    Ok(Ask::Open {
        connection: Connection {
            key: name.to_owned(),
            name: name.to_owned(),
            protocol,
            params,
            ..Connection::default()
        },
        id,
        single_use,
    })
}

/// A connection's parameters, each as its text.
fn parameters(c: &serde_json::Map<String, Value>) -> Result<BTreeMap<String, String>, String> {
    let mut params = BTreeMap::new();
    match c.get("parameters") {
        None | Some(Value::Null) => {}
        Some(Value::Object(p)) => {
            for (key, value) in p {
                let text = match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    Value::Null => continue,
                    _ => return Err(format!("its parameter {key} isn't a string")),
                };
                params.insert(key.clone(), text);
            }
        }
        Some(_) => return Err("its parameters aren't an object".to_owned()),
    }
    Ok(params)
}

/// A connection as a target: its input, named `name` (its roles none, its owner the caller's, its
/// `password_ref` [`secret_name`]'s when it has a password), its password, and the notes on what
/// Salsa does differently; or why it isn't served. An SSH host needs its `host-key`, an RDP host a SHA-256 in `cert-fingerprints`: `ignore-cert` and
/// `cert-tofu` don't stand in for a pin.
pub fn target(c: &Connection, name: &str) -> Result<Mapped, String> {
    let mut built = super::build(c, name, None)?;
    if built.unpinned.is_some() {
        return Err(match built.input.kind {
            TargetKind::Ssh => {
                "it has no host-key Salsa can pin (the host's OpenSSH public key, as a \
                 known_hosts line has it): Salsa opens a host only by its pin"
            }
            _ => {
                "it has no SHA-256 in cert-fingerprints: Salsa opens a host only by its \
                 certificate's pin, and ignore-cert and cert-tofu don't stand in for one"
            }
        }
        .to_owned());
    }
    if super::sftp_connection(c).is_some() {
        built.notes.push((
            super::Level::LeftOut,
            "enable-sftp: a JSON sign-in's desktop has no files connection: an RDP one's files go \
             by its clipboard and its drive"
                .to_owned(),
        ));
    }
    let notes = built
        .notes
        .into_iter()
        .map(|(level, note)| format!("{}: {note}", level.as_str()))
        .collect();
    // Named before the target is checked, as the import names it: an NTLM rdp target needs one.
    built.input.password_ref = built.password.as_ref().map(|_| secret_name(name));
    Ok(Mapped {
        input: built.input,
        password: built.password,
        notes,
    })
}

/// A connection as a target ([`target`]).
pub struct Mapped {
    pub input: TargetInput,
    /// Its password, for the vault.
    pub password: Option<Zeroizing<String>>,
    /// What Salsa does differently, or leaves out: `left out: …`, `changed: …`.
    pub notes: Vec<String>,
}

/// The targets' names of one sign-in, by its connections' names: `gj-`, 8 hex digits of the
/// sign-in's, then the connection's name as the import names a target (`Web 1` is `web-1`),
/// numbered when two come out the same. Within a target name's 63 bytes.
pub fn target_names<'a>(
    sign_in: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    let prefix = format!(
        "{}{}-",
        TARGET_PREFIX,
        &salsa_ipc::hex(&Sha256::digest(sign_in.as_bytes()))[..8]
    );
    let mut taken = std::collections::BTreeSet::new();
    names
        .into_iter()
        .map(|name| {
            let mut base = super::slug(name);
            if base.is_empty() {
                base = "connection".to_owned();
            }
            // Room for a number, and for its password's secret's name ([`secret_name`]).
            base.truncate(super::NAME_MAX - SECRET_SUFFIX.len() - prefix.len() - 3);
            let base = format!("{prefix}{}", base.trim_end_matches('-'));
            (name.to_owned(), super::unique(&base, &mut taken))
        })
        .collect()
}

/// What a target's name takes after it as its password's vault secret's.
const SECRET_SUFFIX: &str = ".password";

/// The vault secret that holds the password of a JSON sign-in's target `target`.
pub fn secret_name(target: &str) -> String {
    format!("{target}{SECRET_SUFFIX}")
}

/// The prefix of the targets a JSON sign-in opens: no other target may take it.
pub const TARGET_PREFIX: &str = "gj-";

/// A JSON sign-in's id, its principal: `gj-` and 24 random hex digits.
pub fn new_sign_in_id() -> String {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).expect("the system's random source");
    format!("{TARGET_PREFIX}{}", salsa_ipc::hex(&bytes))
}

/// Whether `id` is a JSON sign-in's principal.
pub fn is_sign_in(id: &str) -> bool {
    id.strip_prefix(TARGET_PREFIX)
        .is_some_and(|rest| rest.len() == 24 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}
