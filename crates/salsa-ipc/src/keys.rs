//! The edge ⇄ keys channel ([`Channel::Keys`](crate::Channel::Keys)): the
//! edge's fd 5, and the keys process's fd 3. The edge asks for the user CA's public key, for user
//! certificates, and for the vault's secrets bound to a target; the keys
//! process builds every certificate from one template, whatever the request asks, and answers
//! requests in order, echoing their `id`. It also makes and opens recordings' data keys, which it
//! wraps with its recording key, and signs anchors with control's anchor key,
//! and nothing else. It signs a node's hellos with the node's own key, and
//! nothing else.

use serde::{Deserialize, Serialize};

use crate::{Message, NamedSecret, Secret};

/// The edge ⇄ keys channel's version. Version 2 added `Secrets`. Version 3
/// added `NewRecordingKey`, `OpenRecordingKey` and `RecordingKey`. Version 4 added
/// `SignAnchor` and `AnchorSigned`. Version 5 added the vault's writes: `ListSecrets`,
/// `PutSecret` and `RemoveSecret`, and their answers. Version 6 (Agents in the app) added LLM providers'
/// keys: `ProviderKey`, `PutProviderKey` and `RemoveProviderKey`, and their answers. Version 7
/// added `SignPush` and `PushSigned`: Web Push's VAPID key. Version 8
/// added the app's mail server's password:
/// `MailPassword`, `PutMailPassword` and `RemoveMailPassword`, answered as a provider's key is.
/// Version 9 added `TypeSecret`, and `SecretInfo`'s `typeable`
/// and `typed_at`. Version 10 added the vault's files sealed under the instance key,
/// which the edge carries to and from the store: `VaultExport`, `VaultImport`, and their answers.
/// Version 11 added the node's own key: `NodeKey`, `SignHello`, and their
/// answers.
/// Version 12 added `EdgeKey`: the key every node's edge seals with alike.
/// Version 13 added `AnchorKey` and its answer: the anchor key's public key,
/// which a node gives with its anchor log to another node's `salsa recording`.
/// Version 14 added `UnbindTarget` and `TargetUnbound`:
/// a target's removal unbinds its secrets.
/// Version 15 added `RenameTarget` and `TargetRenamed`: a target's rename binds
/// its secrets to its new name.
/// Version 16 added `SignClientCertificate` and `ClientCertificateSigned`: the certificate a Salsa
/// client is to trust from now on.
/// Version 17 added `SignClientBuild`: the Salsa client's builds that came with this salsa.
pub const KEYS_IPC_VERSION: u32 = 17;
/// A VAPID token's signing input starts with its header, `{"typ":"JWT","alg":"ES256"}` in
/// base64url, and a dot, as the edge writes it: the keys process signs nothing
/// else with the push key.
pub const PUSH_TOKEN_PREFIX: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9.";
/// The longest VAPID signing input the keys process signs.
pub const MAX_PUSH_TOKEN: usize = 1024;

/// Whether `message` is a VAPID token's signing input: [`PUSH_TOKEN_PREFIX`], then base64url
/// characters, at most [`MAX_PUSH_TOKEN`] bytes in all.
pub fn is_push_token(message: &[u8]) -> bool {
    message.len() <= MAX_PUSH_TOKEN
        && message
            .strip_prefix(PUSH_TOKEN_PREFIX.as_bytes())
            .is_some_and(|rest| {
                !rest.is_empty()
                    && rest
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
            })
}
/// An anchor message's first bytes: `salsa-anchor` and a NUL byte.
/// `salsa_rec::anchor` keeps its own copy, and the edge asserts they agree.
pub const ANCHOR_MESSAGE_PREFIX: &[u8; 13] = b"salsa-anchor\0";
/// An anchor message's length.
pub const ANCHOR_MESSAGE_LEN: usize = 138;
/// A certificate is valid from this many seconds before it is signed, for targets whose clocks
/// run a little behind.
pub const CERT_BACKDATE_S: u64 = 60;
/// The longest a certificate may be valid after it is signed (`valid_for_s`).
pub const CERT_MAX_TTL_S: u32 = 3600;
/// The longest SSH user name a principal may hold, in bytes.
pub const MAX_USER: usize = 255;

/// Edge → keys.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToKeys {
    /// The user CA's public key: answered with `FromKeys::UserCa`.
    UserCa { id: u64 },
    /// A user certificate: answered with `FromKeys::Signed` or `FromKeys::Refused`.
    SignUser { id: u64, request: UserCertRequest },
    /// Every vault secret bound to `target`: answered with `FromKeys::Secrets`, or
    /// `FromKeys::Refused` when the vault can't be read.
    Secrets { id: u64, target: String },
    /// A new data key for the recording `recording` (a session id): answered with
    /// `FromKeys::RecordingKey`, or `FromKeys::Refused`.
    NewRecordingKey { id: u64, recording: String },
    /// Opens the data key `wrapped` of the recording `recording`, wrapped by the recording key
    /// `kek`: answered with `FromKeys::RecordingKey`, or `FromKeys::Refused` when `kek` isn't the
    /// recording key's id or the wrap doesn't open.
    OpenRecordingKey {
        id: u64,
        recording: String,
        kek: String,
        wrapped: Vec<u8>,
    },
    /// An anchor's message, to sign with the anchor key: answered with `FromKeys::AnchorSigned`,
    /// or `FromKeys::Refused` (`not an anchor message`) unless [`is_anchor_message`] holds.
    SignAnchor { id: u64, message: Vec<u8> },
    /// Every vault secret, without its value: answered with
    /// `FromKeys::SecretList`, or `FromKeys::Refused` when the vault can't be read.
    ListSecrets { id: u64 },
    /// Writes the secret `name`, bound to `targets`, with `value`, if `precondition` holds of it
    /// as the vault holds it now: answered with `FromKeys::SecretPut` or
    /// `FromKeys::SecretRefused`. Every write carries its value.
    PutSecret {
        id: u64,
        name: String,
        targets: Vec<String>,
        value: Secret,
        precondition: Precondition,
    },
    /// Removes the secret `name` if `precondition` holds: answered with
    /// `FromKeys::SecretRemoved` or `FromKeys::SecretRefused`.
    RemoveSecret {
        id: u64,
        name: String,
        precondition: Precondition,
    },
    /// The API key of the LLM provider `name` (Agents in the app): answered with `FromKeys::ProviderKey`,
    /// or `FromKeys::Refused`.
    ProviderKey { id: u64, name: String },
    /// Writes the API key of the provider `name`, replacing any: answered with
    /// `FromKeys::ProviderKeySet`, or `FromKeys::Refused` (a message that never holds the value).
    PutProviderKey {
        id: u64,
        name: String,
        value: Secret,
    },
    /// Removes the API key of the provider `name`: answered with `FromKeys::ProviderKeyRemoved`,
    /// or `FromKeys::Refused`.
    RemoveProviderKey { id: u64, name: String },
    /// A VAPID token's signing input, to sign with the push key, made in the vault
    /// at its first use: answered with `FromKeys::PushSigned`, or `FromKeys::Refused` unless
    /// [`is_push_token`] holds.
    SignPush { id: u64, message: Vec<u8> },
    /// The password of the mail server an admin set in the app:
    /// answered with `FromKeys::ProviderKey` (`None`
    /// when none is set), or `FromKeys::Refused`.
    MailPassword { id: u64 },
    /// Writes the mail server's password, replacing any: answered with `FromKeys::ProviderKeySet`,
    /// or `FromKeys::Refused` (a message that never holds the value).
    PutMailPassword { id: u64, value: Secret },
    /// Removes the mail server's password: answered with `FromKeys::ProviderKeyRemoved`, or
    /// `FromKeys::Refused`.
    RemoveMailPassword { id: u64 },
    /// The value of the typeable secret `name` bound to `target`, for a desktop act's
    /// `type_secret`, which the vault marks typed before it
    /// answers: answered with `FromKeys::ProviderKey` (always `Some`), or `FromKeys::Refused` (no
    /// such secret bound there, not typeable, or this value typed already; a message that never
    /// holds the value).
    TypeSecret {
        id: u64,
        target: String,
        name: String,
    },
    /// The vault's files `names` ([`VaultEntry`]'s names), or with `None` every
    /// one there is, sealed under the instance key: answered with `FromKeys::VaultExported`, or
    /// `FromKeys::Refused`.
    VaultExport { id: u64, names: Option<Vec<String>> },
    /// Writes the vault's files as the store has them, sealed (another node's writes): answered
    /// with `FromKeys::VaultImported`, or `FromKeys::Refused` (an entry that doesn't open with
    /// this node's instance key, or a name that is no vault file's).
    VaultImport { id: u64, entries: Vec<VaultEntry> },
    /// The node key's public key, which the edge writes in the store's
    /// `node_keys`: answered with `FromKeys::NodeKey`.
    NodeKey { id: u64 },
    /// A node's hello, to sign with the node key: answered with `FromKeys::HelloSigned`, or
    /// `FromKeys::Refused` (`not a hello message`) unless [`NodeHello::parse`] reads it.
    SignHello { id: u64, message: Vec<u8> },
    /// The edge's sealing key: 32 bytes derived from the instance key, the
    /// same on every node, for what one node's edge seals and another's opens (a held call's
    /// `requestState`, a Teams link code in the store). Answered with `FromKeys::ProviderKey`
    /// (always `Some`), or `FromKeys::Refused` when the vault has no instance key.
    EdgeKey { id: u64 },
    /// The anchor key's public key, which checks this node's anchor log:
    /// answered with `FromKeys::AnchorKey`.
    AnchorKey { id: u64 },
    /// The certificate whose SHA-256 is `sha256` (64 lowercase hex digits), to name to the Salsa
    /// clients: answered with `FromKeys::ClientCertificateSigned`, or `FromKeys::Refused`. The
    /// keys process writes what it signs itself, so nothing else is signed this way.
    SignClientCertificate { id: u64, sha256: String },
    /// The Salsa client's build `file` (its download's name) whose SHA-256 is `sha256`: answered
    /// with `FromKeys::ClientCertificateSigned`, or `FromKeys::Refused` unless it is one of the
    /// builds that came with this salsa, which the keys process read at its own start. So the edge
    /// can have no other build signed.
    SignClientBuild {
        id: u64,
        file: String,
        sha256: String,
    },
    /// Unbinds every secret from the target `target`, which is being removed:
    /// answered with `FromKeys::TargetUnbound`, or
    /// `FromKeys::Refused` when the vault can't be read or written.
    UnbindTarget { id: u64, target: String },
    /// Binds every secret bound to the target `target` to `to` in its place, the target being
    /// renamed: answered with `FromKeys::TargetRenamed`, or `FromKeys::Refused`
    /// when the vault can't be read or written.
    RenameTarget { id: u64, target: String, to: String },
}

/// What a target's removal did to the vault's secrets bound to it,
/// each list sorted. Secrets are bound to targets by
/// name, so a new target of the same name would otherwise be sent the old one's secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unbound {
    /// Secrets that are bound to other targets too: they stay bound to those alone.
    pub unbound: Vec<String>,
    /// Secrets that were bound to it alone: removed, since a secret is bound to at least one
    /// target, and binding a value to another takes a write that carries the value anyway.
    pub removed: Vec<String>,
}

impl Unbound {
    /// Every secret the removal changed: the unbound, then the removed.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.unbound.iter().chain(&self.removed)
    }
}

/// A vault file as the nodes of a cluster keep it the same, sealed under the
/// instance key, which the keys processes alone hold: the edge and the store carry its bytes and
/// can't open them. Its name is `secret/NAME` (`NAME.json`), `provider/NAME`, `mail` or `push`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEntry {
    pub name: String,
    /// `None`: there is no such file (it was removed).
    pub sealed: Option<Vec<u8>>,
}

impl std::fmt::Debug for VaultEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultEntry")
            .field("name", &self.name)
            .field("sealed_len", &self.sealed.as_ref().map(Vec::len))
            .finish()
    }
}

/// Whether `name` is a [`VaultEntry`]'s: `secret/` and a secret's name, `provider/` and a
/// provider's (a target name's rule), `mail` or `push`.
pub fn valid_vault_entry(name: &str) -> bool {
    match name.split_once('/') {
        Some(("secret", secret)) => crate::control::valid_secret_name(secret),
        Some(("provider", provider)) => crate::control::valid_target_name(provider),
        Some(_) => false,
        None => name == "mail" || name == "push",
    }
}

/// A value never shows: its length alone.
impl std::fmt::Debug for ToKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UserCa { id } => f.debug_struct("UserCa").field("id", id).finish(),
            Self::SignUser { id, request } => f
                .debug_struct("SignUser")
                .field("id", id)
                .field("request", request)
                .finish(),
            Self::Secrets { id, target } => f
                .debug_struct("Secrets")
                .field("id", id)
                .field("target", target)
                .finish(),
            Self::NewRecordingKey { id, recording } => f
                .debug_struct("NewRecordingKey")
                .field("id", id)
                .field("recording", recording)
                .finish(),
            Self::OpenRecordingKey {
                id,
                recording,
                kek,
                wrapped,
            } => f
                .debug_struct("OpenRecordingKey")
                .field("id", id)
                .field("recording", recording)
                .field("kek", kek)
                .field("wrapped_len", &wrapped.len())
                .finish(),
            Self::SignAnchor { id, message } => f
                .debug_struct("SignAnchor")
                .field("id", id)
                .field("message_len", &message.len())
                .finish(),
            Self::ListSecrets { id } => f.debug_struct("ListSecrets").field("id", id).finish(),
            Self::PutSecret {
                id,
                name,
                targets,
                value,
                precondition,
            } => f
                .debug_struct("PutSecret")
                .field("id", id)
                .field("name", name)
                .field("targets", targets)
                .field("value_len", &value.expose().len())
                .field("precondition", precondition)
                .finish(),
            Self::RemoveSecret {
                id,
                name,
                precondition,
            } => f
                .debug_struct("RemoveSecret")
                .field("id", id)
                .field("name", name)
                .field("precondition", precondition)
                .finish(),
            Self::ProviderKey { id, name } => f
                .debug_struct("ProviderKey")
                .field("id", id)
                .field("name", name)
                .finish(),
            Self::PutProviderKey { id, name, value } => f
                .debug_struct("PutProviderKey")
                .field("id", id)
                .field("name", name)
                .field("value_len", &value.expose().len())
                .finish(),
            Self::RemoveProviderKey { id, name } => f
                .debug_struct("RemoveProviderKey")
                .field("id", id)
                .field("name", name)
                .finish(),
            Self::SignPush { id, message } => f
                .debug_struct("SignPush")
                .field("id", id)
                .field("message_len", &message.len())
                .finish(),
            Self::MailPassword { id } => f.debug_struct("MailPassword").field("id", id).finish(),
            Self::PutMailPassword { id, value } => f
                .debug_struct("PutMailPassword")
                .field("id", id)
                .field("value_len", &value.expose().len())
                .finish(),
            Self::RemoveMailPassword { id } => f
                .debug_struct("RemoveMailPassword")
                .field("id", id)
                .finish(),
            Self::TypeSecret { id, target, name } => f
                .debug_struct("TypeSecret")
                .field("id", id)
                .field("target", target)
                .field("name", name)
                .finish(),
            Self::VaultExport { id, names } => f
                .debug_struct("VaultExport")
                .field("id", id)
                .field("names", names)
                .finish(),
            Self::VaultImport { id, entries } => f
                .debug_struct("VaultImport")
                .field("id", id)
                .field("entries", entries)
                .finish(),
            Self::NodeKey { id } => f.debug_struct("NodeKey").field("id", id).finish(),
            Self::SignHello { id, message } => f
                .debug_struct("SignHello")
                .field("id", id)
                .field("message_len", &message.len())
                .finish(),
            Self::EdgeKey { id } => f.debug_struct("EdgeKey").field("id", id).finish(),
            Self::AnchorKey { id } => f.debug_struct("AnchorKey").field("id", id).finish(),
            Self::SignClientCertificate { id, sha256 } => f
                .debug_struct("SignClientCertificate")
                .field("id", id)
                .field("sha256", sha256)
                .finish(),
            Self::SignClientBuild { id, file, sha256 } => f
                .debug_struct("SignClientBuild")
                .field("id", id)
                .field("file", file)
                .field("sha256", sha256)
                .finish(),
            Self::UnbindTarget { id, target } => f
                .debug_struct("UnbindTarget")
                .field("id", id)
                .field("target", target)
                .finish(),
            Self::RenameTarget { id, target, to } => f
                .debug_struct("RenameTarget")
                .field("id", id)
                .field("target", target)
                .field("to", to)
                .finish(),
        }
    }
}

/// How [`SecretInfo::typing_refusal`]'s reason starts when no such secret is bound to the target.
pub const NOT_BOUND: &str = "no secret named";

/// A vault secret as the admin API shows it: never its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretInfo {
    pub name: String,
    /// Sorted.
    pub targets: Vec<String>,
    /// RFC 3339 in UTC, as the file holds it: whole seconds from `salsa secret`, milliseconds
    /// from the keys process's writes.
    pub updated_at: String,
    /// Whether a desktop act's `type_secret` may type it (`salsa secret set --typeable`).
    #[serde(default)]
    pub typeable: bool,
    /// When `type_secret` typed its value, RFC 3339 in UTC; `None` until then. A typed value
    /// isn't typed again: a new value (`salsa secret set`) clears it.
    #[serde(default)]
    pub typed_at: Option<String>,
}

impl SecretInfo {
    /// Why `type_secret` can't type the secret `name` (`info`, `None` when the vault has none)
    /// into a desktop of `target`: none bound there, not
    /// typeable, or its value typed already. `None` when it can, as far as its file says. The
    /// reason never holds a value; one that starts with [`NOT_BOUND`] is a `not_found`.
    pub fn typing_refusal(name: &str, target: &str, info: Option<&Self>) -> Option<String> {
        let Some(info) = info.filter(|i| i.targets.iter().any(|t| t == target)) else {
            return Some(format!(
                "{NOT_BOUND} {name} is bound to the target {target}"
            ));
        };
        if !info.typeable {
            return Some(format!(
                "the secret {name} isn't typeable: only a secret set with `salsa secret set \
                 {name} --typeable` is typed into a desktop"
            ));
        }
        if let Some(at) = &info.typed_at {
            return Some(format!(
                "the secret {name}'s value was typed at {at}, and a value is typed once: it is \
                 typed again once it has a new value (`salsa secret set {name} --typeable \
                 --replace`)"
            ));
        }
        None
    }

    /// Its strong tag: `"` + the first 32 hex digits of SHA-256 over its
    /// name, LF, its targets joined by `,`, LF, and its `updated_at` + `"`.
    pub fn etag(&self) -> String {
        use sha2::Digest;
        let text = format!(
            "{}\n{}\n{}",
            self.name,
            self.targets.join(","),
            self.updated_at
        );
        let digest = sha2::Sha256::digest(text.as_bytes());
        format!("\"{}\"", &crate::hex(&digest)[..32])
    }
}

/// Why the keys process refused a secret's write or removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretRefusal {
    /// `Absent`, and the name is taken.
    Exists,
    /// `Exists` or `Etag`, and there is no such secret.
    NotFound,
    /// `Etag`, and it isn't the secret's tag.
    Stale,
    /// The vault's own rule (`check_binding`, `check_value`) or an I/O failure: a message that
    /// never holds the value.
    Invalid(String),
}

/// An edit's precondition, from its request's headers: a
/// target's in the store, a secret's in the keys process. A missing header is never one of these:
/// its absence is the edge's 428.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Precondition {
    /// `If-None-Match: *`: the name is free.
    Absent,
    /// `If-Match: *`: the resource exists.
    Exists,
    /// `If-Match: "…"`: the resource's current tag is exactly this, quotes included.
    Etag(String),
}

/// Whether `message` is one the anchor key signs: exactly [`ANCHOR_MESSAGE_LEN`] bytes, starting
/// with [`ANCHOR_MESSAGE_PREFIX`], then version 1.
pub fn is_anchor_message(message: &[u8]) -> bool {
    message.len() == ANCHOR_MESSAGE_LEN
        && message.starts_with(ANCHOR_MESSAGE_PREFIX)
        && message[ANCHOR_MESSAGE_PREFIX.len()] == 1
}

/// A node's hello's first bytes: `salsa-node-hello` and a NUL byte.
pub const HELLO_MESSAGE_PREFIX: &[u8; 17] = b"salsa-node-hello\0";
/// A hello's nonce: this many random bytes, in lowercase hex.
pub const HELLO_NONCE_BYTES: usize = 16;
/// What the node key refuses to sign.
pub const NOT_A_HELLO: &str = "not a hello message";
/// A bound hello's binding: this many bytes of the TLS exporter of the connection
/// it rides, in lowercase hex.
pub const HELLO_BINDING_BYTES: usize = 32;
/// The TLS exporter's label for a relay connection's binding (RFC 8446 §7.5; no context).
pub const RELAY_EXPORTER_LABEL: &[u8] = b"EXPORTER-salsa-node-relay";

/// Whether `name` is a node's name (`[node] name`): 1–63 lowercase letters, digits and dashes, not
/// starting with a dash.
pub fn valid_node_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
}

/// A node's hello: the node `from` says it is itself to the node `to`, at
/// `at_ms` (Unix milliseconds, its clock), once (`nonce`). Its node key signs [`Self::message`],
/// and the node it is for checks that against the store's public key of `from`.
///
/// A hello on the relay is bound to the TLS connection it rides: `binding` is
/// [`HELLO_BINDING_BYTES`] of that connection's exporter ([`RELAY_EXPORTER_LABEL`]), which both
/// ends compute and no other connection shares, so a hello taken off one connection proves
/// nothing on another, and the answer to a hello is good only on the connection it answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeHello {
    pub from: String,
    pub to: String,
    pub at_ms: i64,
    /// [`HELLO_NONCE_BYTES`] random bytes, in lowercase hex.
    pub nonce: String,
    /// The TLS connection it is bound to, in lowercase hex; `None`: bound to
    /// none, as `salsa-dev node hello`'s are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
}

impl NodeHello {
    /// What is signed: [`HELLO_MESSAGE_PREFIX`], then `from`, `to`, `at_ms` in decimal, the
    /// nonce and a bound hello's binding, each after the one before and a NUL byte.
    pub fn message(&self) -> Vec<u8> {
        let mut message = HELLO_MESSAGE_PREFIX.to_vec();
        message.extend_from_slice(
            format!("{}\0{}\0{}\0{}", self.from, self.to, self.at_ms, self.nonce).as_bytes(),
        );
        if let Some(binding) = &self.binding {
            message.push(0);
            message.extend_from_slice(binding.as_bytes());
        }
        message
    }

    /// The hello `message` is, when it is exactly one: two node names, a time and a nonce, as
    /// [`Self::message`] writes them.
    pub fn parse(message: &[u8]) -> Option<Self> {
        let rest = std::str::from_utf8(message.strip_prefix(HELLO_MESSAGE_PREFIX)?).ok()?;
        let mut fields = rest.split('\0');
        let hello = Self {
            from: fields.next()?.to_owned(),
            to: fields.next()?.to_owned(),
            at_ms: fields.next()?.parse().ok()?,
            nonce: fields.next()?.to_owned(),
            binding: fields.next().map(str::to_owned),
        };
        (fields.next().is_none() && hello.well_formed() && hello.message() == message)
            .then_some(hello)
    }

    /// Its names are node names, its time isn't before 1970, its nonce is
    /// [`HELLO_NONCE_BYTES`] bytes in lowercase hex, and its binding, if any,
    /// [`HELLO_BINDING_BYTES`].
    pub fn well_formed(&self) -> bool {
        let hex = |s: &str, bytes: usize| {
            s.len() == 2 * bytes
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        valid_node_name(&self.from)
            && valid_node_name(&self.to)
            && self.at_ms >= 0
            && hex(&self.nonce, HELLO_NONCE_BYTES)
            && self
                .binding
                .as_deref()
                .is_none_or(|b| hex(b, HELLO_BINDING_BYTES))
    }
}

/// Keys → edge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromKeys {
    /// The user CA's public key, `ALGO BASE64`.
    UserCa { id: u64, public_key: String },
    /// The certificate in OpenSSH form, `ssh-ed25519-cert-v01@openssh.com BASE64`, with its
    /// serial and validity in Unix seconds.
    Signed {
        id: u64,
        certificate: String,
        serial: u64,
        valid_after: u64,
        valid_before: u64,
    },
    /// The request breaks the template, or the vault can't be read.
    Refused { id: u64, reason: String },
    /// The target's secrets, sorted by name: none is an empty list.
    Secrets { id: u64, secrets: Vec<NamedSecret> },
    /// A recording's data key (32 bytes), and the same key wrapped by the recording key `kek`
    /// (60 bytes).
    RecordingKey {
        id: u64,
        kek: String,
        key: Secret,
        wrapped: Vec<u8>,
    },
    /// An anchor's Ed25519 signature (64 bytes), by the anchor key `kid`.
    AnchorSigned {
        id: u64,
        kid: String,
        signature: Vec<u8>,
    },
    /// Every secret, sorted by name, without its value.
    SecretList { id: u64, secrets: Vec<SecretInfo> },
    /// The secret written, and whether its name was new.
    SecretPut {
        id: u64,
        secret: SecretInfo,
        created: bool,
    },
    /// The secret is removed.
    SecretRemoved { id: u64 },
    /// The write or removal didn't happen.
    SecretRefused { id: u64, why: SecretRefusal },
    /// A provider's API key, or `None` when none is set.
    ProviderKey { id: u64, key: Option<Secret> },
    /// The provider's key is written.
    ProviderKeySet { id: u64 },
    /// The provider's key is removed, if there was one.
    ProviderKeyRemoved { id: u64, existed: bool },
    /// A VAPID token's ES256 signature (64 bytes, `r` then `s`), and the push key's public key
    /// (65 bytes, an uncompressed P-256 point).
    PushSigned {
        id: u64,
        public_key: Vec<u8>,
        signature: Vec<u8>,
    },
    /// The vault's files asked for, sealed, sorted by name, and the instance key's id (`ik-…`).
    VaultExported {
        id: u64,
        instance: String,
        entries: Vec<VaultEntry>,
    },
    /// The entries imported: the names whose file changed.
    VaultImported { id: u64, changed: Vec<String> },
    /// The node key's id (`nk-…`) and its Ed25519 public key (32 bytes).
    NodeKey {
        id: u64,
        kid: String,
        public_key: Vec<u8>,
    },
    /// A hello's Ed25519 signature (64 bytes), by the node key `kid`.
    HelloSigned {
        id: u64,
        kid: String,
        signature: Vec<u8>,
    },
    /// The anchor key's id (`ak-…`) and its Ed25519 public key (32 bytes).
    AnchorKey {
        id: u64,
        kid: String,
        public_key: Vec<u8>,
    },
    /// The client build key's public key and its signature, each in standard base64: of a
    /// certificate, or of a build that came with this salsa.
    ClientCertificateSigned {
        id: u64,
        key: String,
        signature: String,
    },
    /// What unbinding the target did.
    TargetUnbound { id: u64, unbound: Unbound },
    /// The secrets the target's rename bound to its new name, sorted.
    TargetRenamed { id: u64, secrets: Vec<String> },
}

/// A data key never shows.
impl std::fmt::Debug for FromKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UserCa { id, public_key } => f
                .debug_struct("UserCa")
                .field("id", id)
                .field("public_key", public_key)
                .finish(),
            Self::Signed {
                id,
                certificate,
                serial,
                valid_after,
                valid_before,
            } => f
                .debug_struct("Signed")
                .field("id", id)
                .field("certificate", certificate)
                .field("serial", serial)
                .field("valid_after", valid_after)
                .field("valid_before", valid_before)
                .finish(),
            Self::Refused { id, reason } => f
                .debug_struct("Refused")
                .field("id", id)
                .field("reason", reason)
                .finish(),
            Self::Secrets { id, secrets } => f
                .debug_struct("Secrets")
                .field("id", id)
                .field("secrets", secrets)
                .finish(),
            Self::RecordingKey {
                id, kek, wrapped, ..
            } => f
                .debug_struct("RecordingKey")
                .field("id", id)
                .field("kek", kek)
                .field("wrapped_len", &wrapped.len())
                .finish_non_exhaustive(),
            Self::AnchorSigned { id, kid, signature } => f
                .debug_struct("AnchorSigned")
                .field("id", id)
                .field("kid", kid)
                .field("signature_len", &signature.len())
                .finish(),
            Self::SecretList { id, secrets } => f
                .debug_struct("SecretList")
                .field("id", id)
                .field("secrets", secrets)
                .finish(),
            Self::SecretPut {
                id,
                secret,
                created,
            } => f
                .debug_struct("SecretPut")
                .field("id", id)
                .field("secret", secret)
                .field("created", created)
                .finish(),
            Self::SecretRemoved { id } => f.debug_struct("SecretRemoved").field("id", id).finish(),
            Self::SecretRefused { id, why } => f
                .debug_struct("SecretRefused")
                .field("id", id)
                .field("why", why)
                .finish(),
            Self::ProviderKey { id, key } => f
                .debug_struct("ProviderKey")
                .field("id", id)
                .field("set", &key.is_some())
                .finish(),
            Self::ProviderKeySet { id } => {
                f.debug_struct("ProviderKeySet").field("id", id).finish()
            }
            Self::ProviderKeyRemoved { id, existed } => f
                .debug_struct("ProviderKeyRemoved")
                .field("id", id)
                .field("existed", existed)
                .finish(),
            Self::PushSigned {
                id,
                public_key,
                signature,
            } => f
                .debug_struct("PushSigned")
                .field("id", id)
                .field("public_key_len", &public_key.len())
                .field("signature_len", &signature.len())
                .finish(),
            Self::VaultExported {
                id,
                instance,
                entries,
            } => f
                .debug_struct("VaultExported")
                .field("id", id)
                .field("instance", instance)
                .field("entries", entries)
                .finish(),
            Self::VaultImported { id, changed } => f
                .debug_struct("VaultImported")
                .field("id", id)
                .field("changed", changed)
                .finish(),
            Self::NodeKey {
                id,
                kid,
                public_key,
            } => f
                .debug_struct("NodeKey")
                .field("id", id)
                .field("kid", kid)
                .field("public_key_len", &public_key.len())
                .finish(),
            Self::HelloSigned { id, kid, signature } => f
                .debug_struct("HelloSigned")
                .field("id", id)
                .field("kid", kid)
                .field("signature_len", &signature.len())
                .finish(),
            Self::AnchorKey {
                id,
                kid,
                public_key,
            } => f
                .debug_struct("AnchorKey")
                .field("id", id)
                .field("kid", kid)
                .field("public_key_len", &public_key.len())
                .finish(),
            Self::ClientCertificateSigned { id, key, .. } => f
                .debug_struct("ClientCertificateSigned")
                .field("id", id)
                .field("key", key)
                .finish(),
            Self::TargetUnbound { id, unbound } => f
                .debug_struct("TargetUnbound")
                .field("id", id)
                .field("unbound", unbound)
                .finish(),
            Self::TargetRenamed { id, secrets } => f
                .debug_struct("TargetRenamed")
                .field("id", id)
                .field("secrets", secrets)
                .finish(),
        }
    }
}

/// A session's certificate, as the edge asks for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserCertRequest {
    /// The session key, `ssh-ed25519 BASE64`.
    pub public_key: String,
    /// The target's name: the principal is `TARGET/USER`.
    pub target: String,
    /// The target's SSH user.
    pub user: String,
    pub kind: CertKind,
    /// `user:ID/s:SESSION` or `agent:ID/s:SESSION`.
    pub key_id: String,
    /// How long it is valid after it is signed: 1–[`CERT_MAX_TTL_S`].
    pub valid_for_s: u32,
}

/// Which session a certificate is for, and so its extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CertKind {
    /// A terminal session: `permit-pty`.
    Terminal,
    /// An agent session: no extension.
    Agent,
}

impl CertKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Agent => "agent",
        }
    }
}

impl Message for ToKeys {}
impl Message for FromKeys {}

/// An SSH user a certificate may name: 1–[`MAX_USER`] bytes, with no ASCII whitespace or control
/// character, so that `TARGET/USER` is one line of an `AuthorizedPrincipalsFile`.
pub fn valid_ssh_user(user: &str) -> bool {
    (1..=MAX_USER).contains(&user.len())
        && !user
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}

/// The principal a target's certificates carry, `TARGET/USER`: a line of the host's
/// `AuthorizedPrincipalsFile`.
pub fn principal(target: &str, user: &str) -> String {
    format!("{target}/{user}")
}

/// `ACTOR/for:USER`: a hosted MCP client's principal id, or a connector
/// token's.
pub fn composite(client: &str, user: &str) -> String {
    format!("{client}/for:{user}")
}

/// A composite principal id's actor (a client or a connector token) and user, or `None` for any
/// other id.
pub fn split_composite(id: &str) -> Option<(&str, &str)> {
    id.split_once("/for:")
}

/// A certificate's key ID: `user:ID/s:SESSION` for a terminal session, `agent:ID/s:SESSION` for
/// an agent's, where `ID` is the session's principal's id.
pub fn key_id(kind: CertKind, id: &str, session: &str) -> String {
    let who = match kind {
        CertKind::Terminal => "user",
        CertKind::Agent => "agent",
    };
    format!("{who}:{id}/s:{session}")
}

/// `^(user|agent):(dev|u-[0-9a-f]{24}|sp-[0-9a-f]{24})/s:s-[0-9a-f]{24}$`, or a hosted MCP
/// client's `^agent:mc-[0-9a-f]{24}/for:u-[0-9a-f]{24}/s:s-[0-9a-f]{24}$`
/// or a connector token's, the same with `ct-`, or an agent run's, `ru-`,
/// for `u-…`, `dev` (Agents in the app) or `sp-…` (an embedder's backend's, the embed kit), or a
/// sign-in by Guacamole's encrypted JSON's terminal, `user:gj-…`: a
/// certificate's key ID.
pub fn valid_key_id(key_id: &str) -> bool {
    let hex24 = |s: &str| {
        s.len() == 24
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let Some(rest) = key_id
        .strip_prefix("user:")
        .or_else(|| key_id.strip_prefix("agent:"))
    else {
        return false;
    };
    let Some((id, session)) = rest.split_once("/s:") else {
        return false;
    };
    let id_ok = id == "dev"
        || id.strip_prefix("u-").is_some_and(hex24)
        || key_id.starts_with("user:") && id.strip_prefix("gj-").is_some_and(hex24)
        || id.strip_prefix("sp-").is_some_and(hex24)
        || key_id.starts_with("agent:")
            && split_composite(id).is_some_and(|(client, user)| {
                (client.strip_prefix("mc-").is_some_and(hex24)
                    || client.strip_prefix("ct-").is_some_and(hex24))
                    && user.strip_prefix("u-").is_some_and(hex24)
                    || client.strip_prefix("ru-").is_some_and(hex24)
                        && (user == "dev"
                            || user.strip_prefix("u-").is_some_and(hex24)
                            || user.strip_prefix("sp-").is_some_and(hex24))
            });
    id_ok && crate::control::valid_session_id(session)
}

/// When to renew a certificate: a third of its life after it was signed,
/// in Unix seconds. It was signed at `valid_after + CERT_BACKDATE_S`.
pub fn renew_at(valid_after: u64, valid_before: u64) -> u64 {
    let issued = valid_after.saturating_add(CERT_BACKDATE_S);
    issued + valid_before.saturating_sub(issued) / 3
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_hello_message_reads_back_and_nothing_else_is_one() {
        use super::{NodeHello, valid_node_name};
        let hello = NodeHello {
            from: "n2".into(),
            to: "n1".into(),
            at_ms: 1_765_000_000_123,
            nonce: "0123456789abcdef0123456789abcdef".into(),
            binding: None,
        };
        let message = hello.message();
        assert!(message.starts_with(b"salsa-node-hello\0n2\0n1\x001765000000123\0"));
        assert_eq!(NodeHello::parse(&message), Some(hello.clone()));
        let not = |h: NodeHello| assert_eq!(NodeHello::parse(&h.message()), None, "{h:?}");
        not(NodeHello {
            from: "N2".into(),
            ..hello.clone()
        });
        not(NodeHello {
            to: String::new(),
            ..hello.clone()
        });
        not(NodeHello {
            at_ms: -1,
            ..hello.clone()
        });
        not(NodeHello {
            nonce: "0123".into(),
            ..hello.clone()
        });
        not(NodeHello {
            nonce: "0123456789ABCDEF0123456789ABCDEF".into(),
            ..hello.clone()
        });
        let mut more = message.clone();
        more.extend_from_slice(b"\0x");
        assert_eq!(NodeHello::parse(&more), None);
        // A bound hello reads back as bound, and is never the unbound one.
        let bound = NodeHello {
            binding: Some("ab".repeat(32)),
            ..hello.clone()
        };
        assert_eq!(NodeHello::parse(&bound.message()), Some(bound.clone()));
        assert_ne!(bound.message(), message);
        not(NodeHello {
            binding: Some("ab".repeat(16)),
            ..hello.clone()
        });
        not(NodeHello {
            binding: Some("AB".repeat(32)),
            ..hello.clone()
        });
        let mut after = bound.message();
        after.extend_from_slice(b"\0x");
        assert_eq!(NodeHello::parse(&after), None);
        // A leading zero on the time reads as the same number, but isn't the message as written.
        let zero = String::from_utf8(message.clone())
            .unwrap()
            .replace("\x001765", "\x0001765");
        assert_eq!(NodeHello::parse(zero.as_bytes()), None);
        assert_eq!(NodeHello::parse(b"salsa-anchor\0"), None);
        assert!(
            valid_node_name("n-1") && !valid_node_name("-n") && !valid_node_name(&"a".repeat(64))
        );
    }

    use super::*;

    #[test]
    fn users_key_ids_and_renewal() {
        assert!(valid_ssh_user("alice"));
        assert!(valid_ssh_user(&"u".repeat(255)));
        for bad in [
            "",
            "al ice",
            "al\tice",
            "a\nb",
            "a\u{7f}b",
            &"u".repeat(256),
        ] {
            assert!(!valid_ssh_user(bad), "{bad:?}");
        }
        let hex = "0123456789abcdef01234567";
        for good in [
            format!("user:dev/s:s-{hex}"),
            format!("agent:dev/s:s-{hex}"),
            format!("user:u-{hex}/s:s-{hex}"),
            format!("agent:sp-{hex}/s:s-{hex}"),
            // A hosted MCP client for a user.
            format!("agent:mc-{hex}/for:u-{hex}/s:s-{hex}"),
            // A connector token for a user.
            format!("agent:ct-{hex}/for:u-{hex}/s:s-{hex}"),
            // An agent run for a user, or for --dev's (Agents in the app).
            format!("agent:ru-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("agent:ru-{hex}/for:dev/s:s-{hex}"),
            // An embedder's backend's run, for its service principal (the embed kit).
            format!("agent:ru-{hex}/for:sp-{hex}/s:s-{hex}"),
            // A sign-in by Guacamole's encrypted JSON's terminal.
            format!("user:gj-{hex}/s:s-{hex}"),
        ] {
            assert!(valid_key_id(&good), "{good}");
        }
        for bad in [
            format!("root:dev/s:s-{hex}"),
            format!("user:bob/s:s-{hex}"),
            format!("user:u-{}/s:s-{hex}", &hex[1..]),
            format!("user:u-{}/s:s-{hex}", hex.to_uppercase()),
            format!("user:dev/s:s-{hex}0"),
            format!("user:dev/s-{hex}"),
            format!("user:dev/s:s-{hex}\n"),
            // `for:` takes only a client for a user, and only in an agent's key ID.
            format!("agent:dev/for:u-{hex}/s:s-{hex}"),
            format!("agent:sp-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("agent:u-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("agent:mc-{hex}/for:sp-{hex}/s:s-{hex}"),
            format!("agent:mc-{hex}/for:dev/s:s-{hex}"),
            format!("agent:mc-{hex}/for:mc-{hex}/s:s-{hex}"),
            format!("agent:mc-{hex}/s:s-{hex}"),
            format!("user:mc-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("agent:mc-{}/for:u-{hex}/s:s-{hex}", hex.to_uppercase()),
            format!("agent:mc-{hex}/for:u-{hex}/for:u-{hex}/s:s-{hex}"),
            // A connector token's composite likewise.
            format!("user:ct-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("agent:ct-{hex}/for:sp-{hex}/s:s-{hex}"),
            format!("agent:ct-{hex}/for:ct-{hex}/s:s-{hex}"),
            format!("agent:ct-{hex}/s:s-{hex}"),
            format!("agent:ct-{}/for:u-{hex}/s:s-{hex}", &hex[1..]),
            format!("agent:ct-{hex}/for:u-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("agent:cx-{hex}/for:u-{hex}/s:s-{hex}"),
            // A run's likewise, and only for a user, dev or a service principal.
            format!("user:ru-{hex}/for:u-{hex}/s:s-{hex}"),
            format!("user:ru-{hex}/for:sp-{hex}/s:s-{hex}"),
            format!("agent:ru-{hex}/for:mc-{hex}/s:s-{hex}"),
            format!("agent:ru-{hex}/for:sp-{}/s:s-{hex}", &hex[1..]),
            format!("agent:ru-{hex}/s:s-{hex}"),
            // A JSON sign-in is never an agent, and its id is the form's.
            format!("agent:gj-{hex}/s:s-{hex}"),
            format!("user:gj-{}/s:s-{hex}", &hex[1..]),
            String::new(),
        ] {
            assert!(!valid_key_id(&bad), "{bad}");
        }
        // Signed at 1060, valid until 4660: renewed 1200 s after signing.
        assert_eq!(renew_at(1000, 4660), 2260);
        // Signed at 1060, valid for 9 s: renewed 3 s after signing.
        assert_eq!(renew_at(1000, 1069), 1063);
    }
}
