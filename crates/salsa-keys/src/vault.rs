//! The vault: [`SecretStore`], and the file-backed store that holds secrets
//! until an external vault does.
//!
//! `<state>/keys/vault/` is 0700. It holds one file per secret, `NAME.json`, mode 0600:
//! `{"name", "targets", "value", "updated_at"}`, and for a secret a desktop act may type
//! (`type_secret`) `"typeable": true`, and once its value is typed
//! `"typed_at"`. A secret is sent only to the targets it names.
//!
//! - **Typing** ([`FileSecretStore::take_typeable`]): a typeable secret's value is released for
//!   typing once. The keys process marks the file typed (a rename, as a replacement is) before it
//!   answers, so a value is typed at most once, until a new value clears the mark: `salsa secret
//!   set`, or the admin API's write, which keeps `typeable`.
//!
//! - **Reading** (the keys process at each request, and `salsa secret list`) reads every `*.json`
//!   file whose name doesn't start with `.`. A file that breaks a rule fails the whole read, with
//!   a message that names the path and never the value.
//! - **Writing** is `salsa secret`'s, and the keys process's at the admin API's
//!   request ([`FileSecretStore::put_if`], [`FileSecretStore::remove_if`]), each under a
//!   precondition it checks against the file as it reads it then. A new value goes to a
//!   temporary file in the directory, then is linked into place (a new name) or renamed over the
//!   old one (a replacement). Readers never see half a file, and the directory itself is never
//!   removed or replaced: the keys process's Landlock rule is on it.
//! - **Values** are [`Secret`]s once read, and every buffer that held file bytes is zeroized.
//!
//! The files aren't encrypted: they sit beside the CA's key under the 0700 `keys/` (a shortcut
//! until external vaults).

use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use salsa_ipc::control::{
    MAX_SECRET_TARGETS, SECRET_VALUE_RULE, valid_secret_name, valid_secret_value, valid_target_name,
};
use salsa_ipc::keys::{Precondition, SecretInfo, SecretRefusal, Unbound};
use salsa_ipc::{NamedSecret, Secret};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::store::{KEYS_DIR, sync_dir, write_new};

/// The directory under `keys/`.
pub const VAULT_DIR: &str = "vault";
/// The largest file the vault reads: a value of 1,024 bytes, escaped, and 64 targets fit well.
const MAX_FILE: u64 = 64 * 1024;

/// Where secrets live. External vaults implement it later.
pub trait SecretStore: Send + Sync {
    /// Every secret bound to `target`, sorted by name, with its value. An error says what is
    /// wrong, naming a path where there is one, and never holds a value.
    fn bound_to(&self, target: &str) -> Result<Vec<NamedSecret>, String>;

    /// Every secret, sorted by name, without its value.
    fn list_info(&self) -> Result<Vec<SecretInfo>, String>;

    /// Writes a secret if `precondition` holds of it now, its targets
    /// sorted and its `updated_at` to the millisecond `now_ms` (Unix milliseconds): what it wrote,
    /// and whether the name was new.
    fn put_if(
        &self,
        name: &str,
        targets: &[String],
        value: &Secret,
        precondition: &Precondition,
        now_ms: i64,
    ) -> Result<(SecretInfo, bool), SecretRefusal>;

    /// Removes a secret if `precondition` holds of it now.
    fn remove_if(&self, name: &str, precondition: &Precondition) -> Result<(), SecretRefusal>;

    /// Unbinds every secret from `target`, which is being removed:
    /// one bound to other targets too stays bound to
    /// those (its `updated_at` to `now_ms`), and one bound to it alone is removed.
    fn unbind_target(&self, target: &str, now_ms: i64) -> Result<Unbound, String>;

    /// Binds every secret bound to `target` to `to` in its place, the target having been renamed,
    /// each one's `updated_at` to `now_ms`: their names, sorted.
    fn rename_target(&self, target: &str, to: &str, now_ms: i64) -> Result<Vec<String>, String>;

    /// The value of the typeable secret `name` bound to `target`, released for typing once
    /// (`type_secret`): the secret is marked typed at `now_ms` first. A refusal says why, and
    /// never holds the value.
    fn take_typeable(&self, name: &str, target: &str, now_ms: i64) -> Result<Secret, String> {
        let _ = (name, target, now_ms);
        Err("this vault keeps no typeable secrets".into())
    }

    /// The API key of the LLM provider `name` (Agents in the app), if one is set. Provider keys are bound
    /// to no target and listed nowhere: only the edge's call to that provider reads one.
    fn provider_key(&self, name: &str) -> Result<Option<Secret>, String> {
        let _ = name;
        Err("this vault keeps no provider keys".into())
    }

    /// Writes the API key of the provider `name`, replacing any.
    fn put_provider_key(&self, name: &str, value: &Secret) -> Result<(), String> {
        let _ = (name, value);
        Err("this vault keeps no provider keys".into())
    }

    /// Removes the API key of the provider `name`: whether there was one.
    fn remove_provider_key(&self, name: &str) -> Result<bool, String> {
        let _ = name;
        Err("this vault keeps no provider keys".into())
    }

    /// Signs a VAPID token's signing input with the push key ([`crate::push`]):
    /// the public key and the signature.
    fn sign_push(&self, message: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
        let _ = message;
        Err("this vault keeps no push key".into())
    }

    /// The password of the mail server an admin set in the app,
    /// if one is set. Listed nowhere: only the edge's
    /// mail reads it.
    fn mail_password(&self) -> Result<Option<Secret>, String> {
        Err("this vault keeps no mail password".into())
    }

    /// Writes the mail server's password, replacing any.
    fn put_mail_password(&self, value: &Secret) -> Result<(), String> {
        let _ = value;
        Err("this vault keeps no mail password".into())
    }

    /// Removes the mail server's password: whether there was one.
    fn remove_mail_password(&self) -> Result<bool, String> {
        Err("this vault keeps no mail password".into())
    }

    /// The vault's files `names` (every one, with `None`) sealed under the instance key, and its
    /// id ([`crate::sync`]).
    fn export(
        &self,
        names: Option<&[String]>,
    ) -> Result<(String, Vec<salsa_ipc::keys::VaultEntry>), String> {
        let _ = names;
        Err("this vault isn't kept the same across nodes".into())
    }

    /// Writes the sealed files `entries`: the names whose file changed.
    fn import(&self, entries: &[salsa_ipc::keys::VaultEntry]) -> Result<Vec<String>, String> {
        let _ = entries;
        Err("this vault isn't kept the same across nodes".into())
    }

    /// The edge's sealing key: derived from the instance key, the same on
    /// every node of the instance.
    fn edge_key(&self) -> Result<Secret, String> {
        Err("this vault has no instance key".into())
    }

    /// The client build key's public key and its signature that names the certificate whose
    /// SHA-256 is `sha256` ([`crate::client_build::BuildKey::sign_certificate`]).
    fn sign_client_certificate(&self, sha256: &str) -> Result<(String, String), String> {
        let _ = sha256;
        Err("this vault has no instance key".into())
    }

    /// The client build key's public key and its signature of the Salsa client's build `file`
    /// whose SHA-256 is `sha256`, when that build came with this salsa.
    fn sign_client_build(&self, file: &str, sha256: &str) -> Result<(String, String), String> {
        let _ = sha256;
        Err(format!("{file} isn't a build that came with this salsa"))
    }
}

/// The directory under `keys/vault/` that holds providers' API keys (Agents in the app), one file
/// `NAME.key` each, 0600, holding the value alone. The vault's listing reads only `*.json` files
/// in `keys/vault/`, so a provider key is never a target's secret.
pub const PROVIDERS_DIR: &str = "providers";
/// The directory under `keys/vault/` that holds the app's mail server's password:
/// `password.key`, 0600, the value alone.
pub const MAIL_DIR: &str = "mail";
/// The mail server's password's file in [`MAIL_DIR`].
pub(crate) const MAIL_PASSWORD: &str = "password.key";

/// What [`FileSecretStore::set`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Put {
    /// The name was new.
    Set,
    /// It replaced a secret of that name.
    Replaced,
}

/// The vault in files under the state directory.
#[derive(Debug, Clone)]
pub struct FileSecretStore {
    dir: PathBuf,
    /// The instance key, which seals the files for the other nodes ([`crate::sync`]): the keys
    /// process's vault has it ([`FileSecretStore::with_instance`]).
    instance: Option<std::sync::Arc<crate::InstanceKey>>,
    /// The Salsa client's builds that came with this salsa, each with its SHA-256
    /// ([`crate::client_build::shipped`]): the only ones it signs.
    builds: std::collections::BTreeMap<String, String>,
}

impl SecretStore for FileSecretStore {
    fn bound_to(&self, target: &str) -> Result<Vec<NamedSecret>, String> {
        Ok(self
            .read()?
            .into_iter()
            .filter(|(listed, _)| listed.targets.iter().any(|t| t == target))
            .map(|(listed, value)| NamedSecret {
                name: listed.name,
                value,
            })
            .collect())
    }

    fn list_info(&self) -> Result<Vec<SecretInfo>, String> {
        self.list()
    }

    fn unbind_target(&self, target: &str, now_ms: i64) -> Result<Unbound, String> {
        FileSecretStore::unbind_target(self, target, &rfc3339_ms(now_ms))
    }

    fn rename_target(&self, target: &str, to: &str, now_ms: i64) -> Result<Vec<String>, String> {
        FileSecretStore::rename_target(self, target, to, &rfc3339_ms(now_ms))
    }

    fn take_typeable(&self, name: &str, target: &str, now_ms: i64) -> Result<Secret, String> {
        FileSecretStore::take_typeable(self, name, target, now_ms)
    }

    fn put_if(
        &self,
        name: &str,
        targets: &[String],
        value: &Secret,
        precondition: &Precondition,
        now_ms: i64,
    ) -> Result<(SecretInfo, bool), SecretRefusal> {
        check_binding(name, targets).map_err(SecretRefusal::Invalid)?;
        check_value(name, value.expose()).map_err(SecretRefusal::Invalid)?;
        let current = self.admit(name, precondition)?;
        let exists = current.is_some();
        // A new value keeps the secret typeable, and may be typed once more.
        let typeable = current.is_some_and(|c| c.typeable);
        let mut targets = targets.to_vec();
        targets.sort();
        let updated_at = rfc3339_ms(now_ms);
        let mark = Mark {
            typeable,
            typed_at: None,
        };
        match self.write(name, &targets, value, exists, updated_at.clone(), mark) {
            Ok(true) => {}
            // Another writer made the name between the check and the link.
            Ok(false) => return Err(SecretRefusal::Exists),
            Err(e) => return Err(SecretRefusal::Invalid(e)),
        }
        let info = SecretInfo {
            name: name.to_owned(),
            targets,
            updated_at,
            typeable,
            typed_at: None,
        };
        Ok((info, !exists))
    }

    fn provider_key(&self, name: &str) -> Result<Option<Secret>, String> {
        read_key(name, &self.provider_path(name)?)
    }

    fn put_provider_key(&self, name: &str, value: &Secret) -> Result<(), String> {
        write_key(
            name,
            &self.dir.join(PROVIDERS_DIR),
            &self.provider_path(name)?,
            value,
        )
    }

    fn remove_provider_key(&self, name: &str) -> Result<bool, String> {
        remove_key(&self.dir.join(PROVIDERS_DIR), &self.provider_path(name)?)
    }

    fn mail_password(&self) -> Result<Option<Secret>, String> {
        read_key(
            "the mail password",
            &self.dir.join(MAIL_DIR).join(MAIL_PASSWORD),
        )
    }

    fn put_mail_password(&self, value: &Secret) -> Result<(), String> {
        let dir = self.dir.join(MAIL_DIR);
        write_key("the mail password", &dir, &dir.join(MAIL_PASSWORD), value)
    }

    fn remove_mail_password(&self) -> Result<bool, String> {
        let dir = self.dir.join(MAIL_DIR);
        remove_key(&dir, &dir.join(MAIL_PASSWORD))
    }

    fn sign_push(&self, message: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
        crate::push::sign(&self.dir, message)
    }

    fn export(
        &self,
        names: Option<&[String]>,
    ) -> Result<(String, Vec<salsa_ipc::keys::VaultEntry>), String> {
        let key = self.instance()?;
        Ok((
            key.id().to_owned(),
            crate::sync::export(&self.dir, key, names)?,
        ))
    }

    fn import(&self, entries: &[salsa_ipc::keys::VaultEntry]) -> Result<Vec<String>, String> {
        crate::sync::import(&self.dir, self.instance()?, entries)
    }

    fn edge_key(&self) -> Result<Secret, String> {
        Ok(Secret::new(self.instance()?.edge_key().to_vec()))
    }

    fn sign_client_certificate(&self, sha256: &str) -> Result<(String, String), String> {
        let key = crate::client_build::BuildKey::of(self.instance()?);
        Ok((key.public(), key.sign_certificate(sha256)?))
    }

    fn sign_client_build(&self, file: &str, sha256: &str) -> Result<(String, String), String> {
        if self.builds.get(file).is_none_or(|came| came != sha256) {
            return Err(format!("{file} isn't a build that came with this salsa"));
        }
        let key = crate::client_build::BuildKey::of(self.instance()?);
        Ok((key.public(), key.sign(file, sha256)))
    }

    fn remove_if(&self, name: &str, precondition: &Precondition) -> Result<(), SecretRefusal> {
        if !valid_secret_name(name) {
            return Err(SecretRefusal::Invalid(name_rule(name)));
        }
        if self.admit(name, precondition)?.is_none() {
            return Err(SecretRefusal::NotFound);
        }
        self.remove(name).map_err(|e| {
            if e.starts_with("no secret named") {
                SecretRefusal::NotFound
            } else {
                SecretRefusal::Invalid(e)
            }
        })
    }
}

/// Unix milliseconds as RFC 3339 in UTC, to the millisecond: `2026-11-22T18:00:00.123Z`.
pub fn rfc3339_ms(ms: i64) -> String {
    let whole = salsa_ipc::time::rfc3339(ms.div_euclid(1000));
    format!(
        "{}.{:03}Z",
        whole.trim_end_matches('Z'),
        ms.rem_euclid(1000)
    )
}

impl FileSecretStore {
    /// The precondition against the secret `name` as its file is now: the secret, if
    /// it exists, when the precondition holds.
    fn admit(
        &self,
        name: &str,
        precondition: &Precondition,
    ) -> Result<Option<SecretInfo>, SecretRefusal> {
        let path = self.path(name);
        let current = match read_file(&path) {
            Ok((listed, _value)) => Some(listed),
            Err(_)
                if std::fs::symlink_metadata(&path)
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                None
            }
            Err(e) => return Err(SecretRefusal::Invalid(e)),
        };
        match (precondition, current) {
            (Precondition::Absent, None) => Ok(None),
            (Precondition::Absent, Some(_)) => Err(SecretRefusal::Exists),
            (_, None) => Err(SecretRefusal::NotFound),
            (Precondition::Exists, Some(info)) => Ok(Some(info)),
            (Precondition::Etag(tag), Some(info)) if info.etag() == *tag => Ok(Some(info)),
            (Precondition::Etag(_), Some(_)) => Err(SecretRefusal::Stale),
        }
    }
}

impl FileSecretStore {
    /// Opens the vault in `<state_dir>/keys/vault/`, creating `keys/` and `vault/` (0700) when
    /// they are missing.
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let keys = state_dir.join(KEYS_DIR);
        let dir = keys.join(VAULT_DIR);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir.join(PROVIDERS_DIR))
            .and_then(|()| {
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .recursive(true)
                    .create(dir.join(MAIL_DIR))
            })
            .map_err(|e| format!("creating {}: {e}", dir.display()))?;
        Ok(Self {
            dir,
            instance: None,
            builds: std::collections::BTreeMap::new(),
        })
    }

    /// The vault with the Salsa client's builds that came with this salsa, which it signs.
    pub fn with_builds(mut self, builds: std::collections::BTreeMap<String, String>) -> Self {
        self.builds = builds;
        self
    }

    /// The vault with the instance key, which seals its files for the other nodes.
    pub fn with_instance(mut self, key: std::sync::Arc<crate::InstanceKey>) -> Self {
        self.instance = Some(key);
        self
    }

    fn instance(&self) -> Result<&crate::InstanceKey, String> {
        self.instance
            .as_deref()
            .ok_or_else(|| "this vault has no instance key".to_owned())
    }

    /// The vault's directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every secret, sorted by name, without its value.
    pub fn list(&self) -> Result<Vec<SecretInfo>, String> {
        Ok(self.read()?.into_iter().map(|(listed, _)| listed).collect())
    }

    /// Every secret, sorted by name. The first file that breaks a rule fails the read.
    fn read(&self) -> Result<Vec<(SecretInfo, Secret)>, String> {
        let shown = self.dir.display();
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&self.dir).map_err(|e| format!("reading {shown}: {e}"))? {
            let entry = entry.map_err(|e| format!("reading {shown}: {e}"))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.ends_with(".json") && !name.starts_with('.') {
                names.push(name);
            }
        }
        names.sort();
        self.read_listed(&names)
    }

    /// Reads the files `names` of a listing. A file removed after the listing (`salsa secret
    /// remove` beside this read) is skipped, as if it had gone before: it must not fail a read
    /// for another secret, such as a session's open.
    fn read_listed(&self, names: &[String]) -> Result<Vec<(SecretInfo, Secret)>, String> {
        let mut out = Vec::with_capacity(names.len());
        for file in names {
            let path = self.dir.join(file);
            match read_file(&path) {
                Ok(secret) => out.push(secret),
                Err(_)
                    if std::fs::symlink_metadata(&path)
                        .is_err_and(|e| e.kind() == ErrorKind::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Puts a secret in the vault: a new name, or with `replace` any name. `now` is Unix seconds.
    pub fn set(
        &self,
        name: &str,
        targets: &[String],
        value: &Secret,
        replace: bool,
        now: i64,
    ) -> Result<Put, String> {
        self.set_as(name, targets, value, replace, false, now)
    }

    /// [`FileSecretStore::set`], typeable (`type_secret` may type it) or not: a typeable value
    /// must be one `type_secret` can type ([`check_typeable`]). Its value is untyped.
    pub fn set_as(
        &self,
        name: &str,
        targets: &[String],
        value: &Secret,
        replace: bool,
        typeable: bool,
        now: i64,
    ) -> Result<Put, String> {
        check_binding(name, targets)?;
        check_value(name, value.expose())?;
        if typeable {
            check_typeable(name, value.expose())?;
        }
        let existed = std::fs::symlink_metadata(self.path(name)).is_ok();
        let mark = Mark {
            typeable,
            typed_at: None,
        };
        let updated_at = salsa_ipc::time::rfc3339(now);
        if !self.write(name, targets, value, replace, updated_at, mark)? {
            return Err(format!("a secret named {name} exists; use --replace"));
        }
        Ok(if replace && existed {
            Put::Replaced
        } else {
            Put::Set
        })
    }

    /// Unbinds every secret from `target`, which is being removed:
    /// a secret bound to other targets too is written
    /// again bound to those alone (its value and marks kept, `updated_at` the binding's change),
    /// and one bound to it alone is removed: what it did, each list sorted. A secret removed
    /// beside it is skipped.
    pub fn unbind_target(&self, target: &str, updated_at: &str) -> Result<Unbound, String> {
        if !valid_target_name(target) {
            return Err(format!(
                "the target name {target} must match ^[a-z0-9][a-z0-9-]{{0,62}}$"
            ));
        }
        let mut unbound = Unbound::default();
        for (info, value) in self.read()? {
            if !info.targets.iter().any(|t| t == target) {
                continue;
            }
            let rest: Vec<String> = info
                .targets
                .iter()
                .filter(|t| *t != target)
                .cloned()
                .collect();
            if rest.is_empty() {
                match self.remove(&info.name) {
                    Ok(()) => unbound.removed.push(info.name),
                    Err(e) if e.starts_with("no secret named") => {}
                    Err(e) => return Err(e),
                }
                continue;
            }
            let mark = Mark {
                typeable: info.typeable,
                typed_at: info.typed_at,
            };
            self.write(&info.name, &rest, &value, true, updated_at.to_owned(), mark)?;
            unbound.unbound.push(info.name);
        }
        Ok(unbound)
    }

    /// Binds every secret bound to `target` to `to` in its place: each is written
    /// again with its targets sorted (its value and marks kept, `updated_at` the binding's
    /// change). Their names, sorted. A secret removed beside it is skipped.
    pub fn rename_target(
        &self,
        target: &str,
        to: &str,
        updated_at: &str,
    ) -> Result<Vec<String>, String> {
        for name in [target, to] {
            if !valid_target_name(name) {
                return Err(format!(
                    "the target name {name} must match ^[a-z0-9][a-z0-9-]{{0,62}}$"
                ));
            }
        }
        let mut renamed = Vec::new();
        for (info, value) in self.read()? {
            if !info.targets.iter().any(|t| t == target) {
                continue;
            }
            let mut targets: Vec<String> = info
                .targets
                .iter()
                .map(|t| {
                    if t == target {
                        to.to_owned()
                    } else {
                        t.clone()
                    }
                })
                .collect();
            targets.sort();
            targets.dedup();
            let mark = Mark {
                typeable: info.typeable,
                typed_at: info.typed_at,
            };
            match self.write(
                &info.name,
                &targets,
                &value,
                true,
                updated_at.to_owned(),
                mark,
            ) {
                Ok(_) => renamed.push(info.name),
                Err(e) if e.starts_with("no secret named") => {}
                Err(e) => return Err(e),
            }
        }
        renamed.sort();
        Ok(renamed)
    }

    /// The value of the typeable secret `name`, if it is bound to `target` and its value isn't
    /// typed yet: the file is marked typed at `now_ms` (Unix milliseconds) before the value is
    /// returned, so that it is released for typing once. A refusal says why, and never holds
    /// the value.
    pub fn take_typeable(&self, name: &str, target: &str, now_ms: i64) -> Result<Secret, String> {
        let refusal = |info| SecretInfo::typing_refusal(name, target, info);
        let unbound = || refusal(None).expect("a missing secret is refused");
        if !valid_secret_name(name) {
            return Err(unbound());
        }
        let path = self.path(name);
        let (info, value) = match read_file(&path) {
            Ok(read) => read,
            Err(_)
                if std::fs::symlink_metadata(&path)
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                return Err(unbound());
            }
            Err(e) => return Err(e),
        };
        if let Some(why) = refusal(Some(&info)) {
            return Err(why);
        }
        check_typeable(name, value.expose())?;
        let mark = Mark {
            typeable: true,
            typed_at: Some(rfc3339_ms(now_ms)),
        };
        self.write(name, &info.targets, &value, true, info.updated_at, mark)?;
        Ok(value)
    }

    /// Writes a checked secret's file: linked into place (false if a file is there), or with
    /// `replace` renamed over any.
    fn write(
        &self,
        name: &str,
        targets: &[String],
        value: &Secret,
        replace: bool,
        updated_at: String,
        mark: Mark,
    ) -> Result<bool, String> {
        let value = std::str::from_utf8(value.expose()).expect("checked as UTF-8");
        let path = self.path(name);
        let file = File {
            name,
            targets,
            updated_at,
            typeable: mark.typeable,
            typed_at: mark.typed_at,
            value,
        };
        // The value is written into a buffer that is zeroized, never into a JSON value.
        let mut text = Zeroizing::new(Vec::with_capacity(4096 + value.len() * 6));
        serde_json::to_writer(&mut *text, &file).expect("JSON encodes");
        text.push(b'\n');
        let put: fn(&Path, &Path) -> std::io::Result<()> = if replace {
            |tmp, path| std::fs::rename(tmp, path)
        } else {
            |tmp, path| std::fs::hard_link(tmp, path)
        };
        write_new(&self.dir, &path, &text, 0o600, put)
    }

    /// Removes a secret.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        if !valid_secret_name(name) {
            return Err(name_rule(name));
        }
        let path = self.path(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {
                sync_dir(&self.dir);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Err(format!("no secret named {name}")),
            Err(e) => Err(format!("removing {}: {e}", path.display())),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    /// A provider key's file, for a provider name of the targets' rule.
    fn provider_path(&self, name: &str) -> Result<PathBuf, String> {
        if !valid_target_name(name) {
            return Err(format!(
                "the provider name {name} must match ^[a-z0-9][a-z0-9-]{{0,62}}$"
            ));
        }
        Ok(self.dir.join(PROVIDERS_DIR).join(format!("{name}.key")))
    }
}

/// A key's value in its own file (a provider's, the mail password), or `None` when there is none.
fn read_key(name: &str, path: &Path) -> Result<Option<Secret>, String> {
    match crate::store::read_private(path, MAX_FILE) {
        Ok(text) => {
            check_value(name, &text)?;
            Ok(Some(Secret::new(text.to_vec())))
        }
        Err(_)
            if std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// Writes a key's value to its own file in `dir` (0600), replacing any.
fn write_key(name: &str, dir: &Path, path: &Path, value: &Secret) -> Result<(), String> {
    check_value(name, value.expose())?;
    write_new(dir, path, value.expose(), 0o600, |tmp, path| {
        std::fs::rename(tmp, path)
    })
    .map(|_| ())
}

/// Removes a key's file in `dir`: whether there was one.
fn remove_key(dir: &Path, path: &Path) -> Result<bool, String> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            sync_dir(dir);
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("removing {}: {e}", path.display())),
    }
}

/// Checks a secret's name and targets, as `salsa secret set` does before it reads the value.
pub fn check_binding(name: &str, targets: &[String]) -> Result<(), String> {
    if !valid_secret_name(name) {
        return Err(name_rule(name));
    }
    if targets.is_empty() || targets.len() > MAX_SECRET_TARGETS {
        return Err(format!(
            "the secret {name} must be bound to 1 to {MAX_SECRET_TARGETS} targets"
        ));
    }
    for (i, target) in targets.iter().enumerate() {
        if !valid_target_name(target) {
            return Err(format!(
                "the target name {target} must match ^[a-z0-9][a-z0-9-]{{0,62}}$"
            ));
        }
        if targets[..i].contains(target) {
            return Err(format!("the target {target} is named twice"));
        }
    }
    Ok(())
}

/// Checks a value. The message never holds it.
pub fn check_value(name: &str, value: &[u8]) -> Result<(), String> {
    if valid_secret_value(value) {
        return Ok(());
    }
    Err(value_rule(name))
}

/// Checks that `type_secret` can type a value: no control character (a tab would move the
/// focus out of the field). The message never holds it.
pub fn check_typeable(name: &str, value: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(value).map_err(|_| value_rule(name))?;
    if text.chars().any(char::is_control) {
        return Err(format!(
            "a typeable secret holds no control character, such as a tab: {name}'s does"
        ));
    }
    Ok(())
}

/// A typeable secret's marks, as its file holds them.
struct Mark {
    typeable: bool,
    typed_at: Option<String>,
}

/// A value's refusal, which never holds it: [`SECRET_VALUE_RULE`].
pub fn value_rule(name: &str) -> String {
    format!("the value of {name} must be {SECRET_VALUE_RULE}")
}

fn name_rule(name: &str) -> String {
    format!("the secret name {name} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$")
}

/// A vault file as [`FileSecretStore::set`] writes it, the value last. It borrows the value, so
/// the value is only ever encoded into `set`'s zeroized buffer.
#[derive(Serialize)]
struct File<'a> {
    name: &'a str,
    targets: &'a [String],
    updated_at: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    typeable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    typed_at: Option<String>,
    value: &'a str,
}

/// A vault file, as it must be: exactly these keys.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VaultFile {
    name: String,
    targets: Vec<String>,
    value: Value,
    updated_at: String,
    #[serde(default)]
    typeable: bool,
    #[serde(default)]
    typed_at: Option<String>,
}

/// A value, read straight into a [`Secret`]. Anything but a string is refused without showing it.
struct Value(Secret);

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Value;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Value, E> {
                Ok(Value(Secret::new(v.as_bytes().to_vec())))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Value, E> {
                let v = Zeroizing::new(v);
                Ok(Value(Secret::new(v.as_bytes().to_vec())))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Value, E> {
                Err(E::custom("value must be a string"))
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Value, E> {
                Err(E::custom("value must be a string"))
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Value, E> {
                Err(E::custom("value must be a string"))
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Value, E> {
                Err(E::custom("value must be a string"))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
                Err(E::custom("value must be a string"))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, _: A) -> Result<Value, A::Error> {
                Err(serde::de::Error::custom("value must be a string"))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, _: A) -> Result<Value, A::Error> {
                Err(serde::de::Error::custom("value must be a string"))
            }
        }
        // Any, not str: serde_json's own type errors would show a number that is there.
        d.deserialize_any(Visitor)
    }
}

/// Reads and checks one file.
fn read_file(path: &Path) -> Result<(SecretInfo, Secret), String> {
    let shown = path.display();
    let text = crate::store::read_private(path, MAX_FILE)?;
    let parsed: VaultFile = serde_json::from_slice(&text).map_err(|e| format!("{shown}: {e}"))?;
    let expected = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".json"))
        .unwrap_or_default();
    if !valid_secret_name(&parsed.name) {
        return Err(format!("{shown}: {}", name_rule(&parsed.name)));
    }
    if parsed.name != expected {
        return Err(format!("{shown} holds the secret {}", parsed.name));
    }
    check_binding(&parsed.name, &parsed.targets).map_err(|e| format!("{shown}: {e}"))?;
    check_value(&parsed.name, parsed.value.0.expose()).map_err(|e| format!("{shown}: {e}"))?;
    if !valid_updated_at(&parsed.updated_at) {
        return Err(format!(
            "{shown}: updated_at must be RFC 3339 in UTC, such as 2026-11-05T12:00:00Z"
        ));
    }
    if parsed
        .typed_at
        .as_deref()
        .is_some_and(|t| !valid_updated_at(t))
    {
        return Err(format!(
            "{shown}: typed_at must be RFC 3339 in UTC, such as 2026-11-05T12:00:00Z"
        ));
    }
    Ok((
        SecretInfo {
            name: parsed.name,
            targets: parsed.targets,
            updated_at: parsed.updated_at,
            typeable: parsed.typeable,
            typed_at: parsed.typed_at,
        },
        parsed.value.0,
    ))
}

/// `YYYY-MM-DDTHH:MM:SSZ`, with or without a fraction of a second.
fn valid_updated_at(text: &str) -> bool {
    let whole = match text.split_once('.') {
        None => text.to_owned(),
        Some((head, fraction)) => match fraction.strip_suffix('Z') {
            Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
                format!("{head}Z")
            }
            _ => return false,
        },
    };
    salsa_ipc::time::parse_rfc3339(&whole).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn secret(value: &str) -> Secret {
        Secret::new(value.as_bytes().to_vec())
    }

    fn targets(names: &[&str]) -> Vec<String> {
        names.iter().map(|&n| n.to_owned()).collect()
    }

    fn names(secrets: &[NamedSecret]) -> Vec<&str> {
        secrets.iter().map(|s| s.name.as_str()).collect()
    }

    const NOW: i64 = 1_793_880_000; // 2026-11-05T12:00:00Z

    /// A removed target's secrets aren't sent to a new target of its name: one bound to it alone
    /// is removed, one bound to others too stays theirs alone, value and marks kept, and another
    /// target's is untouched.
    #[test]
    fn unbinding_a_target_removes_its_own_secrets_and_keeps_shared_ones_for_the_others() {
        let state = tempfile::tempdir().unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        vault
            .set(
                "web-1-password",
                &targets(&["web-1"]),
                &secret("alone-value"),
                false,
                NOW,
            )
            .unwrap();
        vault
            .set_as(
                "shared",
                &targets(&["db", "web-1", "web-2"]),
                &secret("shared-value"),
                false,
                true,
                NOW,
            )
            .unwrap();
        vault
            .set(
                "other",
                &targets(&["web-2"]),
                &secret("other-value"),
                false,
                NOW,
            )
            .unwrap();
        vault.take_typeable("shared", "db", NOW * 1000).unwrap();
        let before = vault.list().unwrap();

        let unbound = SecretStore::unbind_target(&vault, "web-1", NOW * 1000 + 5).unwrap();
        assert_eq!(
            unbound,
            Unbound {
                unbound: targets(&["shared"]),
                removed: targets(&["web-1-password"]),
            }
        );
        assert!(vault.bound_to("web-1").unwrap().is_empty());
        let listed = vault.list().unwrap();
        assert_eq!(
            listed.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["other", "shared"]
        );
        assert_eq!(listed[0], before[0], "another target's secret is untouched");
        let shared = &listed[1];
        assert_eq!(shared.targets, targets(&["db", "web-2"]));
        assert_eq!(shared.updated_at, "2026-11-05T12:00:00.005Z");
        assert!(shared.typeable);
        assert!(before[1].typed_at.is_some());
        assert_eq!(shared.typed_at, before[1].typed_at);
        assert_eq!(
            vault.bound_to("web-2").unwrap()[1].value.expose(),
            b"shared-value"
        );

        // Again, and for a target nothing is bound to: nothing changes.
        assert_eq!(
            vault
                .unbind_target("web-1", "2026-11-05T13:00:00Z")
                .unwrap(),
            Unbound::default()
        );
        assert_eq!(vault.list().unwrap(), listed);
        assert!(vault.unbind_target("Bad Name", "x").is_err());
    }

    /// A renamed target's secrets are bound to its new name in its place: a
    /// shared one stays bound to the others, sorted, its value and marks kept; another target's
    /// is untouched, and the old name has none.
    #[test]
    fn renaming_a_target_binds_its_secrets_to_its_new_name() {
        let state = tempfile::tempdir().unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        let alone = secret("alone-value");
        vault
            .set("web-1-password", &targets(&["web-1"]), &alone, false, NOW)
            .unwrap();
        vault
            .set_as(
                "shared",
                &targets(&["db", "web-1"]),
                &secret("shared-value"),
                false,
                true,
                NOW,
            )
            .unwrap();
        vault
            .set(
                "other",
                &targets(&["web-2"]),
                &secret("other-value"),
                false,
                NOW,
            )
            .unwrap();
        vault.take_typeable("shared", "db", NOW * 1000).unwrap();
        let before = vault.list().unwrap();

        let renamed = SecretStore::rename_target(&vault, "web-1", "app", NOW * 1000 + 5).unwrap();
        assert_eq!(renamed, targets(&["shared", "web-1-password"]));
        assert!(vault.bound_to("web-1").unwrap().is_empty());
        assert_eq!(
            names(&vault.bound_to("app").unwrap()),
            ["shared", "web-1-password"]
        );
        assert_eq!(
            vault.bound_to("app").unwrap()[1].value.expose(),
            b"alone-value"
        );
        let listed = vault.list().unwrap();
        assert_eq!(listed[0], before[0], "another target's secret is untouched");
        assert_eq!(listed[1].targets, targets(&["app", "db"]));
        assert_eq!(listed[1].updated_at, "2026-11-05T12:00:00.005Z");
        assert!(listed[1].typeable);
        assert_eq!(listed[1].typed_at, before[1].typed_at);
        assert_eq!(listed[2].targets, targets(&["app"]));

        // Renamed to a name a secret is bound to already: bound to it once.
        vault
            .set(
                "both",
                &targets(&["app", "db"]),
                &secret("both-value"),
                false,
                NOW,
            )
            .unwrap();
        vault
            .rename_target("db", "app", "2026-11-05T13:00:00Z")
            .unwrap();
        let both = vault
            .list()
            .unwrap()
            .into_iter()
            .find(|s| s.name == "both")
            .unwrap();
        assert_eq!(both.targets, targets(&["app"]));
        assert!(vault.rename_target("app", "Bad Name", "x").is_err());
        assert!(vault.rename_target("Bad Name", "app", "x").is_err());
    }

    #[test]
    fn file_secret_store_keeps_secrets() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path().join("state");
        let vault = FileSecretStore::open(&root).unwrap();
        let dir = root.join(KEYS_DIR).join(VAULT_DIR);
        assert_eq!(vault.dir(), dir);
        assert_eq!(mode(&root.join(KEYS_DIR)), 0o700);
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(vault.list().unwrap(), []);

        // Set: the file, its mode and its exact JSON.
        let put = vault.set(
            "dev-sudo",
            &targets(&["dev-ssh", "other"]),
            &secret("a \"quoted\" värde"),
            false,
            NOW,
        );
        assert_eq!(put, Ok(Put::Set));
        let file = dir.join("dev-sudo.json");
        assert_eq!(mode(&file), 0o600);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "name": "dev-sudo",
                "targets": ["dev-ssh", "other"],
                "value": "a \"quoted\" värde",
                "updated_at": "2026-11-05T12:00:00Z",
            })
        );
        assert_eq!(
            vault.list().unwrap(),
            [SecretInfo {
                name: "dev-sudo".into(),
                targets: targets(&["dev-ssh", "other"]),
                updated_at: "2026-11-05T12:00:00Z".into(),
                typeable: false,
                typed_at: None,
            }]
        );

        // An existing name needs replace; replacing keeps the mode and takes everything new.
        let e = vault
            .set(
                "dev-sudo",
                &targets(&["x"]),
                &secret("another value"),
                false,
                NOW,
            )
            .unwrap_err();
        assert_eq!(e, "a secret named dev-sudo exists; use --replace");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).unwrap();
        let put = vault.set(
            "dev-sudo",
            &targets(&["dev-ssh"]),
            &secret("replaced-value"),
            true,
            NOW + 60,
        );
        assert_eq!(put, Ok(Put::Replaced));
        assert_eq!(mode(&file), 0o600);
        let got = vault.bound_to("dev-ssh").unwrap();
        assert_eq!(names(&got), ["dev-sudo"]);
        assert_eq!(got[0].value.expose(), b"replaced-value");
        assert_eq!(vault.list().unwrap()[0].updated_at, "2026-11-05T12:01:00Z");
        // Replace of a new name sets it.
        assert_eq!(
            vault.set("fresh", &targets(&["t"]), &secret("fresh-value"), true, NOW),
            Ok(Put::Set)
        );

        // bound_to: only the target's secrets, sorted by name.
        vault
            .set(
                "b-pass",
                &targets(&["dev-ssh"]),
                &secret("b-password"),
                false,
                NOW,
            )
            .unwrap();
        vault
            .set(
                "a.pass",
                &targets(&["web", "dev-ssh"]),
                &secret("a-password"),
                false,
                NOW,
            )
            .unwrap();
        assert_eq!(
            names(&vault.bound_to("dev-ssh").unwrap()),
            ["a.pass", "b-pass", "dev-sudo"]
        );
        assert_eq!(names(&vault.bound_to("web").unwrap()), ["a.pass"]);
        assert!(vault.bound_to("nobody").unwrap().is_empty());

        // Remove.
        vault.remove("b-pass").unwrap();
        assert!(!dir.join("b-pass.json").exists());
        assert_eq!(
            vault.remove("b-pass").unwrap_err(),
            "no secret named b-pass"
        );
        assert!(vault.remove("../keys").unwrap_err().contains("must match"));

        // A temporary file, and files that aren't .json, are ignored.
        std::fs::write(dir.join(".half.json.tmp-1"), "junk").unwrap();
        std::fs::write(dir.join(".hidden.json"), "junk").unwrap();
        std::fs::write(dir.join("notes.txt"), "junk").unwrap();
        assert_eq!(vault.list().unwrap().len(), 3);

        // Every rule of set, refused with a message that holds no value, and nothing written.
        let before = std::fs::read_dir(&dir).unwrap().count();
        let rule = "must be 8 to 1024 bytes of UTF-8, with no NUL, CR or LF (1 to 1024 when each \
                    target it is bound to is a vnc or rdp target)";
        let long = "k".repeat(1025);
        for (value, why) in [
            (long.as_str(), rule),
            ("carriage\rreturn", rule),
            ("first-line\nsecond", rule),
            ("nul-\0-inside", rule),
            ("", rule),
        ] {
            let e = vault
                .set("v", &targets(&["t"]), &secret(value), false, NOW)
                .unwrap_err();
            assert_eq!(e, format!("the value of v {why}"));
        }
        let e = vault
            .set(
                "v",
                &targets(&["t"]),
                &Secret::new(b"\xff\xfe-not-utf8".to_vec()),
                false,
                NOW,
            )
            .unwrap_err();
        assert!(e.contains(rule));
        for bad in ["Bad", ".dot", "_u", "a b", "a/b", &"x".repeat(64)] {
            let e = vault
                .set(bad, &targets(&["t"]), &secret("good-value"), false, NOW)
                .unwrap_err();
            assert_eq!(
                e,
                format!("the secret name {bad} must match ^[a-z0-9][a-z0-9._-]{{0,62}}$")
            );
        }
        for bad in ["No Such", "", "a.b", &"t".repeat(64)] {
            let e = vault
                .set("v", &targets(&[bad]), &secret("good-value"), false, NOW)
                .unwrap_err();
            assert_eq!(
                e,
                format!("the target name {bad} must match ^[a-z0-9][a-z0-9-]{{0,62}}$")
            );
        }
        for bad in [targets(&[]), targets(&["t", "t"]), vec!["t".to_owned(); 65]] {
            let e = vault
                .set("v", &bad, &secret("good-value"), false, NOW)
                .unwrap_err();
            assert!(e.contains("target"), "{e}");
        }
        // The vault keeps a short value, a desktop's account password (macOS takes one byte).
        // Whether a secret may be short is for its writers, which know the targets' kinds.
        for (name, value) in [("ok1", "k"), ("ok5", "bob12"), ("ok8", "eight888")] {
            vault
                .set(name, &targets(&["t"]), &secret(value), false, NOW)
                .unwrap();
            let read = vault.bound_to("t").unwrap();
            let kept = read.iter().find(|s| s.name == name).expect(name);
            assert_eq!(kept.value.expose(), value.as_bytes());
        }
        assert!(
            vault
                .set(
                    "ok1024",
                    &targets(&["t"]),
                    &secret(&"k".repeat(1024)),
                    false,
                    NOW
                )
                .is_ok()
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before + 4);
        vault.remove("ok1").unwrap();
        vault.remove("ok5").unwrap();
        vault.remove("ok8").unwrap();
        vault.remove("ok1024").unwrap();

        // Files that break a rule fail the read, naming the path, never the value.
        let good = std::fs::read_to_string(dir.join("fresh.json")).unwrap();
        let broken = |file: &str, text: &str, why: &str| {
            let path = dir.join(file);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            for e in [vault.list().unwrap_err(), vault.bound_to("t").unwrap_err()] {
                assert!(e.contains(&path.display().to_string()), "{e}");
                assert!(e.contains(why), "{why}: {e}");
                assert!(
                    !e.contains("fresh-value") && !e.contains("secret-1234"),
                    "{e}"
                );
            }
            std::fs::remove_file(&path).unwrap();
        };
        let with = |key: &str, value: serde_json::Value| {
            let mut json: serde_json::Value = serde_json::from_str(&good).unwrap();
            json["name"] = "x".into();
            json[key] = value;
            json.to_string()
        };
        broken("x.json", &with("bogus", 1.into()), "unknown field `bogus`");
        broken(
            "x.json",
            r#"{"name": "x", "targets": ["t"], "value": "secret-1234"}"#,
            "missing field `updated_at`",
        );
        broken("x.json", r#"{"name": "x""#, "x.json: ");
        broken(
            "x.json",
            &with("value", 12345678.into()),
            "value must be a string",
        );
        broken("x.json", &with("value", "secret\n123".into()), rule);
        broken("x.json", &with("value", "".into()), rule);
        broken(
            "x.json",
            &with("targets", serde_json::json!([])),
            "1 to 64 targets",
        );
        broken(
            "x.json",
            &with("targets", serde_json::json!(["Bad"])),
            "the target name Bad",
        );
        broken(
            "x.json",
            &with("updated_at", "yesterday".into()),
            "updated_at",
        );
        broken("x.json", &with("name", "Bad".into()), "the secret name Bad");
        broken("other.json", &good, "other.json holds the secret fresh");
        // Any group or other bit.
        let fresh = dir.join("fresh.json");
        for bits in [0o640, 0o604, 0o620, 0o602, 0o644] {
            std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(bits)).unwrap();
            let e = vault.list().unwrap_err();
            let path = fresh.display().to_string();
            assert!(e.contains(&format!("{path} is readable or writable by others (mode {bits:03o}); run chmod 600 {path}")), "{e}");
        }
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(vault.list().unwrap().len(), 3);
        // A fraction of a second is RFC 3339 too.
        assert!(valid_updated_at("2026-11-05T12:00:00.123Z"));
        assert!(!valid_updated_at("2026-11-05T12:00:00.Z"));
        assert!(!valid_updated_at("2026-11-05T12:00:00+01:00"));

        // Two creators of one name at once end with one secret, and no temporary file.
        for round in 0..10 {
            let name = format!("race-{round}");
            let threads: Vec<_> = (0..4)
                .map(|i| {
                    let vault = vault.clone();
                    let name = name.clone();
                    std::thread::spawn(move || {
                        vault.set(
                            &name,
                            &targets(&["t"]),
                            &secret(&format!("racer-{i}-value")),
                            false,
                            NOW,
                        )
                    })
                })
                .collect();
            let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            assert_eq!(
                results.iter().filter(|r| r.is_ok()).count(),
                1,
                "{results:?}"
            );
            assert!(
                results
                    .iter()
                    .filter(|r| r.is_err())
                    .all(|r| r.as_ref().unwrap_err().ends_with("exists; use --replace"))
            );
            assert_eq!(
                names(&vault.bound_to("t").unwrap()).last(),
                Some(&name.as_str())
            );
        }
        let tmp: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.contains(".tmp-") && n != ".half.json.tmp-1")
            .collect();
        assert!(tmp.is_empty(), "{tmp:?}");
    }

    /// A typeable secret is released for typing once per value,
    /// marked typed first; refused (naming no value) where it isn't bound, isn't typeable or holds
    /// a control character; a new value types once more, and `set` without typeable makes it
    /// plain.
    #[test]
    fn a_typeable_secret_is_released_for_typing_once_per_value() {
        let state = tempfile::tempdir().unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        let t = targets(&["desk"]);
        let ms = NOW * 1000;
        vault
            .set_as("pw", &t, &secret("hunter2-x"), false, true, NOW)
            .unwrap();
        vault
            .set("plain", &t, &secret("plain-value"), false, NOW)
            .unwrap();
        let file = || std::fs::read_to_string(vault.dir().join("pw.json")).unwrap();
        assert!(file().contains(r#""typeable":true"#), "{}", file());
        assert!(
            !std::fs::read_to_string(vault.dir().join("plain.json"))
                .unwrap()
                .contains("typeable"),
            "a secret that isn't typeable keeps its file as before"
        );

        // Not bound there, no such secret, not typeable: refused, naming no value.
        for (name, target, why) in [
            (
                "pw",
                "other",
                "no secret named pw is bound to the target other",
            ),
            (
                "nope",
                "desk",
                "no secret named nope is bound to the target desk",
            ),
            ("Bad Name", "desk", "no secret named Bad Name is bound"),
            ("plain", "desk", "the secret plain isn't typeable"),
        ] {
            let e = vault.take_typeable(name, target, ms).err().unwrap();
            assert!(e.contains(why), "{e}");
            assert!(!e.contains("hunter2") && !e.contains("plain-value"), "{e}");
        }

        // Released once, marked typed before.
        let value = vault.take_typeable("pw", "desk", ms + 5).unwrap();
        assert_eq!(value.expose(), b"hunter2-x");
        let listed = vault.list().unwrap();
        let pw = listed.iter().find(|s| s.name == "pw").unwrap();
        assert!(pw.typeable);
        assert_eq!(pw.typed_at.as_deref(), Some("2026-11-05T12:00:00.005Z"));
        assert_eq!(
            pw.updated_at, "2026-11-05T12:00:00Z",
            "typing isn't a new value"
        );
        let e = vault.take_typeable("pw", "desk", ms + 9).err().unwrap();
        assert!(e.contains("was typed at 2026-11-05T12:00:00.005Z"), "{e}");
        assert!(!e.contains("hunter2"), "{e}");
        assert_eq!(vault.bound_to("desk").unwrap().len(), 2, "still bound");

        // The admin API's new value keeps it typeable, and untyped.
        let (info, created) = vault
            .put_if(
                "pw",
                &t,
                &secret("hunter3-y"),
                &Precondition::Exists,
                ms + 20,
            )
            .unwrap();
        assert!(!created && info.typeable && info.typed_at.is_none());
        let value = vault.take_typeable("pw", "desk", ms + 30).unwrap();
        assert_eq!(value.expose(), b"hunter3-y");

        // `salsa secret set --replace` without --typeable makes it plain again; with it, untyped.
        vault
            .set("pw", &t, &secret("hunter4-z"), true, NOW + 1)
            .unwrap();
        assert!(
            vault
                .take_typeable("pw", "desk", ms)
                .err()
                .unwrap()
                .contains("isn't typeable")
        );
        vault
            .set_as("pw", &t, &secret("hunter5-w"), true, true, NOW + 2)
            .unwrap();
        assert_eq!(
            vault.take_typeable("pw", "desk", ms).unwrap().expose(),
            b"hunter5-w"
        );

        // A value type_secret can't type is refused as typeable, without showing it.
        let e = vault
            .set_as("tab", &t, &secret("has\ttab-1"), false, true, NOW)
            .err()
            .unwrap();
        assert!(
            e.contains("no control character") && !e.contains("has"),
            "{e}"
        );
    }

    /// The mail server's password is a file of its own
    /// (0600, the value alone) under `mail/`, read back, replaced, removed, and never listed as a
    /// target's secret; a value the vault's rule refuses is refused without being said.
    #[test]
    fn the_mail_password_is_kept_apart() {
        let state = tempfile::tempdir().unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        let dir = vault.dir().join(MAIL_DIR);
        assert_eq!(mode(&dir), 0o700);
        assert!(vault.mail_password().unwrap().is_none());
        assert!(!vault.remove_mail_password().unwrap());
        vault.put_mail_password(&secret("hunter2-mail")).unwrap();
        let file = dir.join(MAIL_PASSWORD);
        assert_eq!(mode(&file), 0o600);
        assert_eq!(std::fs::read(&file).unwrap(), b"hunter2-mail");
        assert_eq!(
            vault.mail_password().unwrap().unwrap().expose(),
            b"hunter2-mail"
        );
        vault.put_mail_password(&secret("hunter3-mail")).unwrap();
        assert_eq!(
            vault.mail_password().unwrap().unwrap().expose(),
            b"hunter3-mail"
        );
        assert_eq!(vault.list().unwrap(), []);
        let why = vault.put_mail_password(&secret("two\nlines")).unwrap_err();
        assert!(!why.contains("lines"), "{why}");
        assert!(vault.remove_mail_password().unwrap());
        assert!(vault.mail_password().unwrap().is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_secret_removed_after_the_listing_is_skipped() {
        let state = tempfile::tempdir().unwrap();
        let vault = FileSecretStore::open(state.path()).unwrap();
        vault
            .set(
                "kept",
                &targets(&["web"]),
                &secret("first-value"),
                false,
                NOW,
            )
            .unwrap();
        vault
            .set(
                "gone",
                &targets(&["web"]),
                &secret("second-value"),
                false,
                NOW,
            )
            .unwrap();
        let listing = vec!["gone.json".to_owned(), "kept.json".to_owned()];
        vault.remove("gone").unwrap();
        let read = vault.read_listed(&listing).unwrap();
        let names: Vec<&str> = read.iter().map(|(l, _)| l.name.as_str()).collect();
        assert_eq!(names, ["kept"]);
        // Damage still fails the read.
        std::fs::write(vault.dir().join("kept.json"), "{").unwrap();
        assert!(vault.read_listed(&listing).is_err());
    }
}
