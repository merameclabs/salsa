//! The vault's files as the nodes of a cluster keep them the same: each sealed
//! under the instance key ([`crate::instance`]) for its name, a [`VaultEntry`]. The edge carries
//! the sealed bytes to and from the store, and can't open them; the keys process alone seals and
//! opens them, and reads and writes the files.
//!
//! - **The entries:** `secret/NAME` is `NAME.json` (its value, targets and marks, the file as it
//!   is), `provider/NAME` is `providers/NAME.key`, `mail` is `mail/password.key`, and `push` is
//!   `push.key`, all in `keys/vault/`.
//! - **Export** reads each file asked for (or every one there is) and seals it; a missing file is
//!   an entry with nothing sealed: removed.
//! - **Import** opens each entry and writes its file, replacing (a rename) only one that differs,
//!   or removes the file of an entry with nothing sealed. An entry that doesn't open with this
//!   node's key is refused before any file is written.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use salsa_ipc::keys::{VaultEntry, valid_vault_entry};
use zeroize::Zeroizing;

use crate::instance::InstanceKey;
use crate::push::PUSH_KEY_FILE;
use crate::store::{read_private, sync_dir, write_new};
use crate::vault::{MAIL_DIR, MAIL_PASSWORD, PROVIDERS_DIR};

/// The sealing's purpose ([`InstanceKey::seal`]).
pub const PURPOSE: &str = "salsa-vault-entry";
/// The largest file an entry carries: a secret's file's limit.
const MAX_FILE: u64 = 64 * 1024;

/// The file of the entry `name` in the vault's directory `vault`, or why it is no entry's name.
pub fn entry_path(vault: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_vault_entry(name) {
        return Err(format!("{name:?} isn't a vault entry's name"));
    }
    Ok(match name.split_once('/') {
        Some(("secret", secret)) => vault.join(format!("{secret}.json")),
        Some((_, provider)) => vault.join(PROVIDERS_DIR).join(format!("{provider}.key")),
        None if name == "mail" => vault.join(MAIL_DIR).join(MAIL_PASSWORD),
        None => vault.join(PUSH_KEY_FILE),
    })
}

/// Every entry whose file is in `vault`, sorted.
pub fn entry_names(vault: &Path) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let list = |dir: &Path, suffix: &str, prefix: &str, names: &mut Vec<String>| {
        let shown = dir.display();
        for entry in std::fs::read_dir(dir).map_err(|e| format!("reading {shown}: {e}"))? {
            let entry = entry.map_err(|e| format!("reading {shown}: {e}"))?;
            let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if file.starts_with('.') {
                continue;
            }
            if let Some(stem) = file.strip_suffix(suffix) {
                let name = format!("{prefix}{stem}");
                if valid_vault_entry(&name) {
                    names.push(name);
                }
            }
        }
        Ok::<(), String>(())
    };
    list(vault, ".json", "secret/", &mut names)?;
    list(&vault.join(PROVIDERS_DIR), ".key", "provider/", &mut names)?;
    for single in ["mail", "push"] {
        if std::fs::symlink_metadata(entry_path(vault, single)?).is_ok() {
            names.push(single.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// The file at `path`, or `None` when there is none.
fn read(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    match read_private(path, MAX_FILE) {
        Ok(text) => Ok(Some(text)),
        Err(_)
            if std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// The entries `names` (every one there is, with `None`), sealed under `key`, sorted by name.
pub fn export(
    vault: &Path,
    key: &InstanceKey,
    names: Option<&[String]>,
) -> Result<Vec<VaultEntry>, String> {
    let mut names = match names {
        Some(names) => names.to_vec(),
        None => entry_names(vault)?,
    };
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let path = entry_path(vault, &name)?;
            let sealed = read(&path)?
                .map(|plain| key.seal(PURPOSE, &name, &plain))
                .transpose()?;
            Ok(VaultEntry { name, sealed })
        })
        .collect()
}

/// Writes `entries` into `vault`, opened with `key`: the names whose file changed. Every entry is
/// opened before any file is written.
pub fn import(
    vault: &Path,
    key: &InstanceKey,
    entries: &[VaultEntry],
) -> Result<Vec<String>, String> {
    let mut opened = Vec::with_capacity(entries.len());
    for entry in entries {
        let path = entry_path(vault, &entry.name)?;
        let plain = entry
            .sealed
            .as_ref()
            .map(|sealed| key.open_sealed(PURPOSE, &entry.name, sealed))
            .transpose()?;
        opened.push((&entry.name, path, plain));
    }
    let mut changed = Vec::new();
    for (name, path, plain) in opened {
        let dir = path.parent().expect("an entry's file is in a directory");
        let now = read(&path)?;
        match plain {
            Some(plain) if now.as_deref().map(|n| &n[..]) != Some(&plain[..]) => {
                write_new(dir, &path, &plain, 0o600, |tmp, path| {
                    std::fs::rename(tmp, path)
                })?;
                changed.push(name.clone());
            }
            Some(_) => {}
            None if now.is_some() => {
                match std::fs::remove_file(&path) {
                    Ok(()) => sync_dir(dir),
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("removing {}: {e}", path.display())),
                }
                changed.push(name.clone());
            }
            None => {}
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{FileSecretStore, SecretStore};
    use salsa_ipc::Secret;

    fn key(byte: u8) -> InstanceKey {
        InstanceKey::from_key(Zeroizing::new([byte; 32]))
    }

    #[test]
    fn a_vault_s_files_go_sealed_to_another_and_come_out_the_same() {
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let a = FileSecretStore::open(one.path()).unwrap();
        let b = FileSecretStore::open(two.path()).unwrap();
        let k = key(1);
        a.set(
            "vnc-pw",
            &["dev-vnc".into()],
            &Secret::new(b"hunter22".to_vec()),
            false,
            1_700_000_000,
        )
        .unwrap();
        a.put_provider_key("openai", &Secret::new(b"sk-provider".to_vec()))
            .unwrap();
        a.put_mail_password(&Secret::new(b"mail-pw".to_vec()))
            .unwrap();
        let all = export(a.dir(), &k, None).unwrap();
        let names: Vec<_> = all.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["mail", "provider/openai", "secret/vnc-pw"]);
        for e in &all {
            let sealed = e.sealed.as_ref().unwrap();
            for plain in [&b"hunter22"[..], b"sk-provider", b"mail-pw"] {
                assert!(
                    !sealed.windows(plain.len()).any(|w| w == plain),
                    "{}",
                    e.name
                );
            }
        }
        // Another node's key opens none of it, and writes nothing.
        let e = import(b.dir(), &key(2), &all).unwrap_err();
        assert!(e.contains("another instance"), "{e}");
        assert!(b.list().unwrap().is_empty());
        // The instance's key: the same files, then nothing to change.
        assert_eq!(import(b.dir(), &k, &all).unwrap().len(), 3);
        assert_eq!(b.list().unwrap(), a.list().unwrap());
        let bound = b.bound_to("dev-vnc").unwrap();
        assert_eq!(bound[0].value.expose(), b"hunter22");
        assert_eq!(
            b.provider_key("openai").unwrap().unwrap().expose(),
            b"sk-provider"
        );
        assert_eq!(b.mail_password().unwrap().unwrap().expose(), b"mail-pw");
        assert!(import(b.dir(), &k, &all).unwrap().is_empty());
        let mode = |p: &Path| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(p).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode(&b.dir().join("vnc-pw.json")), 0o600);

        // A removal: the entry is there with nothing sealed, and the file goes.
        a.remove_provider_key("openai").unwrap();
        let gone = export(a.dir(), &k, Some(&["provider/openai".to_owned()])).unwrap();
        assert!(gone[0].sealed.is_none());
        assert_eq!(import(b.dir(), &k, &gone).unwrap(), ["provider/openai"]);
        assert!(b.provider_key("openai").unwrap().is_none());

        // An entry sealed for one name doesn't open as another's; a bad name is refused.
        let moved = VaultEntry {
            name: "secret/other".into(),
            sealed: all[2].sealed.clone(),
        };
        assert!(import(b.dir(), &k, &[moved]).is_err());
        for bad in ["secret/../x", "provider/A", "keys", "secret/a/b", "../push"] {
            let e = export(a.dir(), &k, Some(&[bad.to_owned()])).unwrap_err();
            assert!(e.contains("isn't a vault entry"), "{bad}: {e}");
        }
    }
}
