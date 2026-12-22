//! A join token's bundle: what a new node needs of the instance's keys that the
//! store doesn't carry, sealed under the token, for an hour. `salsa node token` makes it on a
//! node; `salsa serve --join TOKEN` opens it on the new one, before anything else is in its state
//! directory.
//!
//! - **The token** is `snj_` and 64 base64url characters: a 16-byte id, which names its row in
//!   the store, then a 32-byte secret, which the store never sees. Shown once.
//! - **The bundle** is files of the state directory, each its path, its mode and its bytes: the
//!   instance key, the SSH user CA and its `.pub`, the recording key ([`KEY_FILES`]), and the
//!   self-signed certificate and its key when the node serves one (the caller names them). The
//!   vault isn't in it: the new node takes it from the store, sealed under the instance key
//!   ([`crate::sync`]). Nor is the anchor key, which is each node's own.
//! - **Sealed** with AES-256-GCM under HMAC-SHA256(secret, `salsa-join-token`), its associated
//!   data `salsa-join`, a NUL byte and the token's id: a wrong secret, or another token's row,
//!   doesn't open.
//! - **The instance's file** ([`InstanceFile`]) is a token that doesn't end: an id
//!   and a secret, made once per instance with no node running (`salsa node file --new`), given
//!   to every node (`salsa serve --instance-file FILE`). The first node on an empty store makes
//!   the instance's keys and keeps the same bundle in the store, sealed under the file's secret
//!   (HMAC-SHA256(secret, `salsa-instance-file`), its associated data `salsa-instance-file`, a NUL
//!   byte and the file's id); every later node with a new state directory opens it. A file made
//!   again on a node (`salsa node file`) seals the bundle under a new secret, and the old file's
//!   row is replaced. Such a file names its instance (its key's id), so that a node given it on a
//!   store with no instance (another store than the instance's) refuses rather than make a second
//!   instance under it: only a `--new` file, which names none, makes one.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use zeroize::Zeroizing;

use crate::instance::{derived, open_with, seal_with};
use crate::store::{read_private, write_new};

/// A join token's prefix.
pub const TOKEN_PREFIX: &str = "snj_";
/// The instance's keys a node joins with, by their path in the state directory.
pub const KEY_FILES: [&str; 4] = [
    "keys/instance.key",
    "keys/ssh-user-ca",
    "keys/ssh-user-ca.pub",
    "keys/recording.key",
];
/// The largest file a bundle carries.
const MAX_FILE: u64 = 1024 * 1024;
const PURPOSE: &[u8] = b"salsa-join-token";
const CONTEXT: &[u8] = b"salsa-join";
/// The instance file's token's prefix.
pub const FILE_PREFIX: &str = "sif_";
/// The instance file's first line.
pub const FILE_HEADER: &str = "# Salsa's instance file: as good as the instance's keys. Give it to each node with salsa \
                               serve --instance-file, and keep it as you keep a node's keys/.";
/// The largest instance file read.
pub const FILE_MAX: u64 = 4096;
const FILE_PURPOSE: &[u8] = b"salsa-instance-file";
const FILE_CONTEXT: &[u8] = b"salsa-instance-file";

/// A join token. No `Debug` that shows its secret.
pub struct Token {
    /// 32 lowercase hex digits: its row's id in the store.
    pub id: String,
    /// The id's bytes, then the secret.
    raw: Zeroizing<[u8; 48]>,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Token {
    /// A new token: 48 random bytes.
    pub fn generate() -> Result<Self, String> {
        let mut bytes = Zeroizing::new([0u8; 48]);
        getrandom::fill(bytes.as_mut()).map_err(|e| format!("getrandom: {e}"))?;
        Ok(Self::from_bytes(&bytes))
    }

    fn from_bytes(bytes: &[u8; 48]) -> Self {
        Self {
            id: salsa_ipc::hex(&bytes[..16]),
            raw: Zeroizing::new(*bytes),
        }
    }

    /// The token as typed: refused, with the reason, when it isn't one's form.
    pub fn parse(text: &str) -> Result<Self, String> {
        let not_one = || {
            format!(
                "that isn't a join token: one is {TOKEN_PREFIX} and 64 characters, as salsa node \
                 token prints it"
            )
        };
        let rest = text.trim().strip_prefix(TOKEN_PREFIX).ok_or_else(not_one)?;
        if rest.len() != 64 {
            return Err(not_one());
        }
        let decoded = Zeroizing::new(URL_SAFE_NO_PAD.decode(rest).map_err(|_| not_one())?);
        let bytes: &[u8; 48] = decoded.as_slice().try_into().map_err(|_| not_one())?;
        Ok(Self::from_bytes(bytes))
    }

    /// The token as it is shown, once.
    pub fn text(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "{TOKEN_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(self.raw.as_ref())
        ))
    }

    fn aad(&self) -> Vec<u8> {
        let mut aad = CONTEXT.to_vec();
        aad.push(0);
        aad.extend_from_slice(self.id.as_bytes());
        aad
    }

    fn key(&self) -> ring::aead::LessSafeKey {
        derived(&self.raw[16..], PURPOSE)
    }

    /// `bundle` sealed under the token.
    pub fn seal(&self, bundle: &[u8]) -> Result<Vec<u8>, String> {
        seal_with(&self.key(), &self.aad(), bundle)
    }

    /// The bundle the token sealed, or `None`: another token's secret.
    pub fn open(&self, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        open_with(&self.key(), &self.aad(), sealed)
    }
}

/// The instance's file: an id, which names its row in the store, a secret,
/// which the store never sees, the instance it was made for (its key's id's 8 bytes; zeros in a
/// new instance's file, made before there is one), and a check of the three, so that a damaged
/// file is told from another one. Its text is [`FILE_HEADER`], then `sif_` and the 60 bytes in
/// base64url. No `Debug` that shows its secret.
pub struct InstanceFile {
    /// 32 lowercase hex digits: its row's id in the store.
    pub id: String,
    /// The id's bytes, then the secret.
    raw: Zeroizing<[u8; 48]>,
    /// The instance it was made for: `None` in a new instance's file.
    instance: Option<[u8; 8]>,
}

impl std::fmt::Debug for InstanceFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstanceFile")
            .field("id", &self.id)
            .field("instance", &self.instance())
            .finish_non_exhaustive()
    }
}

/// The bytes of an instance file's line, less its check.
const FILE_BODY: usize = 56;
/// The base64url characters of an instance file's line, after `sif_`.
const FILE_CHARS: usize = 80;

fn file_check(body: &[u8]) -> [u8; 4] {
    let digest = ring::digest::digest(&ring::digest::SHA256, body);
    digest.as_ref()[..4].try_into().expect("4 bytes")
}

/// An instance key's id (`ik-` and 16 hex digits) as its 8 bytes.
fn instance_bytes(id: &str) -> Result<[u8; 8], String> {
    let bad = || format!("{id:?} isn't an instance key's id (ik- and 16 hex digits)");
    let hex = id
        .strip_prefix("ik-")
        .filter(|h| h.len() == 16)
        .ok_or_else(bad)?;
    let mut out = [0u8; 8];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * i..2 * i + 2).ok_or_else(bad)?, 16)
            .map_err(|_| bad())?;
    }
    if out == [0; 8] {
        return Err(bad());
    }
    Ok(out)
}

impl InstanceFile {
    /// A new instance's file: 48 random bytes, and no instance yet.
    pub fn generate() -> Result<Self, String> {
        let mut bytes = Zeroizing::new([0u8; 48]);
        getrandom::fill(bytes.as_mut()).map_err(|e| format!("getrandom: {e}"))?;
        Ok(Self::from_bytes(&bytes, None))
    }

    /// A file of the instance whose key's id is `instance` (`ik-…`): 48 random bytes.
    pub fn generate_for(instance: &str) -> Result<Self, String> {
        let instance = instance_bytes(instance)?;
        let mut made = Self::generate()?;
        made.instance = Some(instance);
        Ok(made)
    }

    fn from_bytes(bytes: &[u8; 48], instance: Option<[u8; 8]>) -> Self {
        Self {
            id: salsa_ipc::hex(&bytes[..16]),
            raw: Zeroizing::new(*bytes),
            instance,
        }
    }

    /// The file's id as it is shown: `sif-` and its first 12 hex digits.
    pub fn short_id(&self) -> String {
        format!("sif-{}", &self.id[..12])
    }

    /// The instance it was made for, its key's id (`ik-…`): `None` for a new instance's file
    /// (`salsa node file --new`), which the first node on a store with no instance makes.
    pub fn instance(&self) -> Option<String> {
        self.instance.map(|b| format!("ik-{}", salsa_ipc::hex(&b)))
    }

    /// The file's text: refused, with the reason, when it isn't an instance file, or is one
    /// damaged.
    pub fn parse(text: &str) -> Result<Self, String> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .unwrap_or("");
        let Some(rest) = line.strip_prefix(FILE_PREFIX) else {
            return Err(format!(
                "it isn't an instance file: one has a line {FILE_PREFIX} and {FILE_CHARS} \
                 characters, as salsa node file writes it"
            ));
        };
        let damaged = || {
            "it is damaged: its line isn't the one salsa node file wrote (a character changed, \
             or some are missing). Give the node the file as it was made"
                .to_owned()
        };
        if rest.len() != FILE_CHARS {
            return Err(damaged());
        }
        let decoded = Zeroizing::new(URL_SAFE_NO_PAD.decode(rest).map_err(|_| damaged())?);
        if decoded.len() != FILE_BODY + 4 {
            return Err(damaged());
        }
        let (body, check) = decoded.split_at(FILE_BODY);
        if file_check(body) != check {
            return Err(damaged());
        }
        let raw: &[u8; 48] = body[..48].try_into().map_err(|_| damaged())?;
        let instance: [u8; 8] = body[48..].try_into().map_err(|_| damaged())?;
        Ok(Self::from_bytes(
            raw,
            (instance != [0; 8]).then_some(instance),
        ))
    }

    /// The file's text, as it is written.
    pub fn text(&self) -> Zeroizing<String> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(FILE_BODY + 4));
        bytes.extend_from_slice(self.raw.as_ref());
        bytes.extend_from_slice(&self.instance.unwrap_or_default());
        let check = file_check(&bytes);
        bytes.extend_from_slice(&check);
        Zeroizing::new(format!(
            "{FILE_HEADER}\n{FILE_PREFIX}{}\n",
            URL_SAFE_NO_PAD.encode(bytes.as_slice())
        ))
    }

    fn aad(&self) -> Vec<u8> {
        let mut aad = FILE_CONTEXT.to_vec();
        aad.push(0);
        aad.extend_from_slice(self.id.as_bytes());
        aad
    }

    fn key(&self) -> ring::aead::LessSafeKey {
        derived(&self.raw[16..], FILE_PURPOSE)
    }

    /// `bundle` sealed under the file.
    pub fn seal(&self, bundle: &[u8]) -> Result<Vec<u8>, String> {
        seal_with(&self.key(), &self.aad(), bundle)
    }

    /// The bundle the file sealed, or `None`: another file's secret.
    pub fn open(&self, sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        open_with(&self.key(), &self.aad(), sealed)
    }
}

/// Whether `path` is one a bundle may hold: relative, plain names alone.
fn plain_relative(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// The bundle of `state_dir`'s files `required` (each must be there) and `optional` (each that is
/// there), each its path, mode and bytes.
pub fn bundle(
    state_dir: &Path,
    required: &[&str],
    optional: &[&str],
) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut out = Zeroizing::new(Vec::new());
    for (path, needed) in required
        .iter()
        .map(|p| (p, true))
        .chain(optional.iter().map(|p| (p, false)))
    {
        assert!(plain_relative(path), "{path}");
        let full = state_dir.join(path);
        let meta = match std::fs::symlink_metadata(&full) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !needed => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "{} is missing: salsa serve makes it at its start, so start this node first",
                    full.display()
                ));
            }
            Err(e) => return Err(format!("{}: {e}", full.display())),
        };
        let mode = meta.permissions().mode() & 0o777;
        let data = if mode & 0o077 == 0 {
            read_private(&full, MAX_FILE)?
        } else {
            Zeroizing::new(
                std::fs::read(&full).map_err(|e| format!("reading {}: {e}", full.display()))?,
            )
        };
        let name = path.as_bytes();
        out.extend_from_slice(&(name.len() as u32).to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&mode.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&data);
    }
    Ok(out)
}

/// A bundle's file: its path, mode and bytes.
type File<'a> = (String, u32, &'a [u8]);

/// A bundle's files.
fn files(bundle: &[u8]) -> Result<Vec<File<'_>>, String> {
    let bad = || "the join token's bundle is malformed".to_owned();
    let mut rest = bundle;
    let mut take = |n: usize| -> Result<&[u8], String> {
        if rest.len() < n {
            return Err(bad());
        }
        let (head, tail) = rest.split_at(n);
        rest = tail;
        Ok(head)
    };
    let mut out = Vec::new();
    while let Ok(len) = take(4) {
        let len = u32::from_be_bytes(len.try_into().expect("4 bytes")) as usize;
        let path = std::str::from_utf8(take(len)?)
            .map_err(|_| bad())?
            .to_owned();
        let mode = u32::from_be_bytes(take(4)?.try_into().expect("4 bytes")) & 0o777;
        let len = u32::from_be_bytes(take(4)?.try_into().expect("4 bytes")) as usize;
        let data = take(len)?;
        if !plain_relative(&path) {
            return Err(bad());
        }
        out.push((path, mode, data));
    }
    if !rest.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

/// Writes a bundle's files into `state_dir`, each with its mode, its directories made (0700).
/// A path that isn't one of `allowed` (the files a token carries) is refused, and so is a file
/// that is there already: a join is onto a new state directory. Nothing is written when one is
/// refused. The paths written.
pub fn install(state_dir: &Path, bundle: &[u8], allowed: &[&str]) -> Result<Vec<String>, String> {
    let files = files(bundle)?;
    for (path, ..) in &files {
        if !allowed.contains(&path.as_str()) {
            return Err(format!(
                "the join token's bundle holds {path:?}, which isn't one of the instance's keys"
            ));
        }
        let full = state_dir.join(path);
        if std::fs::symlink_metadata(&full).is_ok() {
            return Err(format!(
                "{} is there already: --join makes a new node, on a new state directory",
                full.display()
            ));
        }
    }
    let mut written = Vec::new();
    for (path, mode, data) in files {
        let full = state_dir.join(&path);
        let dir = full.parent().expect("a file is in a directory");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("creating {}: {e}", dir.display()))?;
        if !write_new(dir, &full, data, mode, |tmp, path| {
            std::fs::hard_link(tmp, path)
        })? {
            return Err(format!("{} is there already", full.display()));
        }
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_file_is_read_back_and_a_damaged_one_is_told() {
        let made = InstanceFile::generate().unwrap();
        let text = made.text();
        assert!(text.starts_with("# Salsa's instance file"), "{}", *text);
        let back = InstanceFile::parse(&text).unwrap();
        assert_eq!(back.id, made.id);
        assert_eq!(back.short_id(), format!("sif-{}", &made.id[..12]));
        // Its secret isn't in its Debug.
        let shown = format!("{back:?}");
        let line = text.lines().nth(1).unwrap();
        assert!(!shown.contains(&line[4..20]), "{shown}");
        // Sealed under one file, opened by it alone.
        let sealed = made.seal(b"keys").unwrap();
        assert_eq!(&*back.open(&sealed).unwrap(), b"keys");
        assert!(InstanceFile::generate().unwrap().open(&sealed).is_none());
        // A token's secret doesn't open a file's bundle, nor the other way.
        let mut raw = [0u8; 48];
        raw.copy_from_slice(made.raw.as_ref());
        assert!(Token::from_bytes(&raw).open(&sealed).is_none());
        // The line alone, with spaces around it, is read too.
        assert_eq!(
            InstanceFile::parse(&format!("  {line}  ")).unwrap().id,
            made.id
        );
        for (bad, why) in [
            (String::new(), "isn't an instance file"),
            ("hello\n".to_owned(), "isn't an instance file"),
            (
                Token::generate().unwrap().text().to_string(),
                "isn't an instance file",
            ),
            (line[..line.len() - 1].to_owned(), "is damaged"),
            (format!("{line}x"), "is damaged"),
            (
                {
                    // One character changed: the check tells it.
                    let mut b = line.as_bytes().to_vec();
                    b[10] = if b[10] == b'A' { b'B' } else { b'A' };
                    String::from_utf8(b).unwrap()
                },
                "is damaged",
            ),
            (format!("sif_{}", "!".repeat(80)), "is damaged"),
        ] {
            let e = InstanceFile::parse(&bad).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
        }
    }

    #[test]
    fn an_instance_s_file_names_its_instance_and_a_new_one_names_none() {
        assert_eq!(InstanceFile::generate().unwrap().instance(), None);
        let made = InstanceFile::generate_for("ik-0123456789abcdef").unwrap();
        let back = InstanceFile::parse(&made.text()).unwrap();
        assert_eq!(back.instance().as_deref(), Some("ik-0123456789abcdef"));
        assert_eq!(back.id, made.id);
        let sealed = made.seal(b"keys").unwrap();
        assert_eq!(&*back.open(&sealed).unwrap(), b"keys");
        // The instance is under the check: changed, the file is damaged.
        let line = made.text().lines().nth(1).unwrap().to_owned();
        let mut bytes = URL_SAFE_NO_PAD.decode(&line[4..]).unwrap();
        bytes[50] ^= 1;
        let changed = format!("sif_{}", URL_SAFE_NO_PAD.encode(&bytes));
        let e = InstanceFile::parse(&changed).unwrap_err();
        assert!(e.contains("is damaged"), "{e}");
        for bad in [
            "",
            "ik-",
            "ik-0123",
            "ik-0123456789abcdeg",
            "0123456789abcdef01",
            "ik-0000000000000000",
        ] {
            assert!(InstanceFile::generate_for(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_token_s_bundle_carries_the_keys_to_a_new_state_directory_and_nowhere_else() {
        let from = tempfile::tempdir().unwrap();
        let (ca, _) = crate::FileKeyStore::open(from.path()).unwrap();
        crate::InstanceKey::open_or_create(from.path()).unwrap();
        crate::RecordingKey::open_or_create(from.path()).unwrap();
        std::fs::create_dir(from.path().join("tls")).unwrap();
        std::fs::write(from.path().join("tls/cert.pem"), "CERT").unwrap();

        // A node not started yet has no instance key to give.
        let empty = tempfile::tempdir().unwrap();
        let e = bundle(empty.path(), &KEY_FILES, &[]).unwrap_err();
        assert!(e.contains("start this node first"), "{e}");

        let plain = bundle(from.path(), &KEY_FILES, &["tls/cert.pem", "tls/none.pem"]).unwrap();
        let token = Token::generate().unwrap();
        let sealed = token.seal(&plain).unwrap();
        let text = token.text();
        assert!(
            text.starts_with(TOKEN_PREFIX) && text.len() == 68,
            "{}",
            *text
        );
        let typed = Token::parse(&text).unwrap();
        assert_eq!(typed.id, token.id);
        assert_eq!(&*typed.open(&sealed).unwrap(), &*plain);
        // Another token's secret, or the bundle under another id, doesn't open.
        let other = Token::generate().unwrap();
        assert!(other.open(&sealed).is_none());
        let mut raw = *typed.raw;
        raw[..16].copy_from_slice(&other.raw[..16]);
        let moved = Token::from_bytes(&raw);
        assert!(moved.open(&sealed).is_none());
        for bad in [
            "",
            "snj_",
            "snj_abc",
            "xyz_AAAA",
            &format!("snj_{}", "!".repeat(64)),
        ] {
            let e = Token::parse(bad).unwrap_err();
            assert!(e.contains("isn't a join token"), "{bad}: {e}");
        }

        let to = tempfile::tempdir().unwrap();
        let state = to.path().join("new");
        let allowed: Vec<&str> = KEY_FILES.iter().copied().chain(["tls/cert.pem"]).collect();
        // A bundle of files a token doesn't carry is refused, and writes nothing.
        let e = install(&state, &typed.open(&sealed).unwrap(), &KEY_FILES).unwrap_err();
        assert!(
            e.contains("\"tls/cert.pem\"") && e.contains("isn't one of"),
            "{e}"
        );
        assert!(!state.exists());
        let written = install(&state, &typed.open(&sealed).unwrap(), &allowed).unwrap();
        assert_eq!(written.len(), 5, "{written:?}");
        let (same, created) = crate::FileKeyStore::open(&state).unwrap();
        assert!(!created);
        assert_eq!(same.fingerprint(), ca.fingerprint());
        assert_eq!(
            crate::InstanceKey::open(&state).unwrap().id(),
            crate::InstanceKey::open(from.path()).unwrap().id()
        );
        let mode = |p: &str| {
            std::fs::metadata(state.join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("keys"), 0o700);
        assert_eq!(mode("keys/ssh-user-ca"), 0o600);
        assert_eq!(mode("keys/ssh-user-ca.pub"), 0o644);
        assert_eq!(
            std::fs::read_to_string(state.join("tls/cert.pem")).unwrap(),
            "CERT"
        );
        // Never over a node's own files.
        let e = install(&state, &plain, &allowed).unwrap_err();
        assert!(e.contains("is there already"), "{e}");
        // A bundle that names a path outside the state directory is refused.
        let mut evil = Vec::new();
        let name = b"../x";
        evil.extend_from_slice(&(name.len() as u32).to_be_bytes());
        evil.extend_from_slice(name);
        evil.extend_from_slice(&0o600u32.to_be_bytes());
        evil.extend_from_slice(&1u32.to_be_bytes());
        evil.push(b'x');
        assert!(
            install(&state, &evil, &["../x"])
                .unwrap_err()
                .contains("malformed")
        );
    }
}
