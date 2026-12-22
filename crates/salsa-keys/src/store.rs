//! The user CA's store: [`KeyStore`], and the file-backed store that holds
//! the CA until a KMS does.
//!
//! `<state>/keys/` is 0700. It holds `ssh-user-ca`, the private key in OpenSSH format
//! (unencrypted, Ed25519, comment `salsa-user-ca`, 0600), and `ssh-user-ca.pub`, its public line
//! (0644).
//!
//! - **Creating it:** when the key is missing, its seed is 32 bytes from `getrandom`. The key is
//!   written to a file of its own, then linked into place: it appears whole, and a key another
//!   process made first is never replaced, but used.
//! - **Loading it** refuses, naming the path, a key file that others may read or write, a file
//!   that isn't an unencrypted OpenSSH Ed25519 private key, and a `.pub` of another key. A missing
//!   `.pub` is written.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use ssh_key::private::{Ed25519Keypair, KeypairData};
use ssh_key::{Algorithm, HashAlg, LineEnding, PrivateKey, PublicKey, Signature};
use zeroize::Zeroizing;

/// The directory under the state directory.
pub const KEYS_DIR: &str = "keys";
/// The private key's file name.
pub const CA_FILE: &str = "ssh-user-ca";
/// The public key's file name.
pub const CA_PUB_FILE: &str = "ssh-user-ca.pub";
/// The CA key's comment.
pub const CA_COMMENT: &str = "salsa-user-ca";

/// Where Salsa's SSH user CA lives. Certificates are built outside it ([`crate::template`]): an
/// implementation only gives the public key and signs, as a KMS would.
pub trait KeyStore: Send + Sync {
    /// The CA's public key.
    fn public_key(&self) -> &PublicKey;
    /// Signs `message` with the CA: an Ed25519 signature.
    fn sign(&self, message: &[u8]) -> Result<Signature, String>;
}

/// The CA in a file under the state directory.
pub struct FileKeyStore {
    key: PrivateKey,
    dir: PathBuf,
}

impl std::fmt::Debug for FileKeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileKeyStore")
            .field("dir", &self.dir)
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

impl KeyStore for FileKeyStore {
    fn public_key(&self) -> &PublicKey {
        self.key.public_key()
    }

    fn sign(&self, message: &[u8]) -> Result<Signature, String> {
        signature::Signer::try_sign(&self.key, message)
            .map_err(|e| format!("signing with the user CA: {e}"))
    }
}

impl FileKeyStore {
    /// Opens the CA in `<state_dir>/keys/`, creating the directories and the CA when they are
    /// missing. Returns the store, and whether it made the CA. Errors name the path.
    pub fn open(state_dir: &Path) -> Result<(Self, bool), String> {
        let dir = state_dir.join(KEYS_DIR);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let path = dir.join(CA_FILE);
        let created = match std::fs::symlink_metadata(&path) {
            Ok(_) => false,
            Err(e) if e.kind() == ErrorKind::NotFound => create(&dir, &path)?,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let key = load(&path)?;
        let store = Self { key, dir };
        store.check_pub()?;
        Ok((store, created))
    }

    /// The `.pub` line: `ssh-ed25519 BASE64 salsa-user-ca`, without its newline.
    pub fn public_line(&self) -> String {
        let mut public = self.key.public_key().clone();
        public.set_comment(CA_COMMENT);
        public
            .to_openssh()
            .expect("an Ed25519 public key encodes")
            .trim_end()
            .to_owned()
    }

    /// The CA's fingerprint, `SHA256:…`, as `ssh-keygen -l` prints it.
    pub fn fingerprint(&self) -> String {
        self.key.fingerprint(HashAlg::Sha256).to_string()
    }

    /// The `.pub` file's path.
    pub fn pub_path(&self) -> PathBuf {
        self.dir.join(CA_PUB_FILE)
    }

    /// Checks the `.pub` against the key, or writes it when it is missing.
    fn check_pub(&self) -> Result<(), String> {
        let path = self.pub_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let line = format!("{}\n", self.public_line());
                // A rename replaces a file that is there, so it never finds one.
                write_new(&self.dir, &path, line.as_bytes(), 0o644, |tmp, path| {
                    std::fs::rename(tmp, path)
                })?;
                return Ok(());
            }
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        let matches = PublicKey::from_openssh(text.trim())
            .is_ok_and(|public| public.key_data() == self.key.public_key().key_data());
        if !matches {
            return Err(format!("{} doesn't match {CA_FILE}", path.display()));
        }
        Ok(())
    }
}

/// Makes a CA and puts it at `path`, unless another process put one there first. True if this
/// one is the CA.
fn create(dir: &Path, path: &Path) -> Result<bool, String> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut()).map_err(|e| format!("getrandom: {e}"))?;
    let keypair = Ed25519Keypair::from_seed(&seed);
    let key = PrivateKey::new(KeypairData::Ed25519(keypair), CA_COMMENT)
        .map_err(|e| format!("making the user CA: {e}"))?;
    let text = key
        .to_openssh(LineEnding::LF)
        .map_err(|e| format!("encoding the user CA: {e}"))?;
    // A link never replaces a key that is there.
    write_new(dir, path, text.as_bytes(), 0o600, |tmp, path| {
        std::fs::hard_link(tmp, path)
    })
}

/// Writes `data` to a new file beside `path` (`.NAME.tmp-RANDOM`), with `mode` and synced, then
/// puts it at `path` with `put` (`rename` or `hard_link`). False if `put` found a file there.
pub(crate) fn write_new(
    dir: &Path,
    path: &Path,
    data: &[u8],
    mode: u32,
    put: fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<bool, String> {
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut suffix).map_err(|e| format!("getrandom: {e}"))?;
    let name = format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("new"),
        salsa_ipc::hex(&suffix)
    );
    let tmp = dir.join(name);
    let written = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        // The mode, whatever the umask.
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.write_all(data)?;
        file.sync_all()?;
        put(&tmp, path)
    })();
    let _ = std::fs::remove_file(&tmp);
    match written {
        Ok(()) => {
            sync_dir(dir);
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("writing {}: {e}", path.display())),
    }
}

/// Makes a change to `dir`'s entries durable, as far as it can.
pub(crate) fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Reads a file only its owner may read or write, of at most `max` bytes, into a buffer zeroized
/// on drop.
pub(crate) fn read_private(path: &Path, max: u64) -> Result<Zeroizing<Vec<u8>>, String> {
    let shown = path.display();
    let file = File::open(path).map_err(|e| format!("reading {shown}: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("reading {shown}: {e}"))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "{shown} is readable or writable by others (mode {mode:03o}); run chmod 600 {shown}"
        ));
    }
    if !meta.is_file() {
        return Err(format!("{shown} isn't a file"));
    }
    // Sized up front, so the buffer never grows: growing would free a copy unzeroized. The one
    // byte over is how a file larger than `max` shows.
    let limit = meta.len().min(max).saturating_add(1);
    let mut text = Zeroizing::new(Vec::with_capacity(
        usize::try_from(limit).unwrap_or(usize::MAX),
    ));
    (&file)
        .take(limit)
        .read_to_end(&mut text)
        .map_err(|e| format!("reading {shown}: {e}"))?;
    if text.len() as u64 > max {
        return Err(format!("{shown}: larger than {max} bytes"));
    }
    Ok(text)
}

/// Reads and checks the key file.
fn load(path: &Path) -> Result<PrivateKey, String> {
    let shown = path.display();
    let text = read_private(path, u64::MAX)?;
    // A key of an algorithm this build doesn't know doesn't parse: the message names what is
    // wanted.
    let key = PrivateKey::from_openssh(&*text)
        .map_err(|e| format!("{shown} isn't an unencrypted OpenSSH Ed25519 private key ({e})"))?;
    if key.is_encrypted() {
        return Err(format!(
            "{shown} is encrypted; the user CA's key must be unencrypted"
        ));
    }
    if key.algorithm() != Algorithm::Ed25519 {
        return Err(format!(
            "{shown} holds a {} key; the user CA must be Ed25519",
            key.algorithm()
        ));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn keygen(dir: &Path, name: &str, args: &[&str]) -> PathBuf {
        let path = dir.join(name);
        let status = std::process::Command::new("ssh-keygen")
            .args(["-q", "-C", name, "-f"])
            .arg(&path)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
        path
    }

    /// A state directory whose CA files are copies of `key` and `public`.
    fn with_files(key: &Path, public: &Path) -> tempfile::TempDir {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join(KEYS_DIR);
        std::fs::create_dir(&dir).unwrap();
        std::fs::copy(key, dir.join(CA_FILE)).unwrap();
        std::fs::set_permissions(dir.join(CA_FILE), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        std::fs::copy(public, dir.join(CA_PUB_FILE)).unwrap();
        state
    }

    #[test]
    fn file_key_store_creates_and_checks_keys() {
        // A new CA: the files, their modes and the comment.
        let state = tempfile::tempdir().unwrap();
        let root = state.path().join("state");
        let (store, created) = FileKeyStore::open(&root).unwrap();
        assert!(created);
        let dir = root.join(KEYS_DIR);
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(CA_FILE)), 0o600);
        assert_eq!(mode(&dir.join(CA_PUB_FILE)), 0o644);
        let text = std::fs::read_to_string(dir.join(CA_FILE)).unwrap();
        assert!(text.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----\n"));
        let line = std::fs::read_to_string(dir.join(CA_PUB_FILE)).unwrap();
        assert_eq!(line, format!("{}\n", store.public_line()));
        assert!(line.starts_with("ssh-ed25519 ") && line.ends_with(" salsa-user-ca\n"));
        let key = PrivateKey::from_openssh(&text).unwrap();
        assert_eq!(key.comment().as_bytes(), b"salsa-user-ca");
        assert!(store.fingerprint().starts_with("SHA256:"));
        // ssh-keygen reads it as the same key, unencrypted.
        let out = std::process::Command::new("ssh-keygen")
            .args(["-y", "-P", "", "-f"])
            .arg(dir.join(CA_FILE))
            .output()
            .unwrap();
        assert!(out.status.success());
        let derived = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            derived.split_whitespace().take(2).collect::<Vec<_>>(),
            line.split_whitespace().take(2).collect::<Vec<_>>()
        );

        // Loaded again: the same key, not created.
        let (again, created) = FileKeyStore::open(&root).unwrap();
        assert!(!created);
        assert_eq!(again.public_line(), store.public_line());

        // A missing .pub is written again.
        std::fs::remove_file(dir.join(CA_PUB_FILE)).unwrap();
        let (_, created) = FileKeyStore::open(&root).unwrap();
        assert!(!created);
        assert_eq!(
            std::fs::read_to_string(dir.join(CA_PUB_FILE)).unwrap(),
            line
        );
        assert_eq!(mode(&dir.join(CA_PUB_FILE)), 0o644);

        // Refused, naming the path: a key with group or other bits.
        for bits in [0o640, 0o604, 0o620, 0o602] {
            std::fs::set_permissions(dir.join(CA_FILE), std::fs::Permissions::from_mode(bits))
                .unwrap();
            let e = FileKeyStore::open(&root).unwrap_err();
            let path = dir.join(CA_FILE).display().to_string();
            assert!(e.contains(&path), "{e}");
            assert!(e.contains(&format!("run chmod 600 {path}")), "{e}");
            assert!(e.contains(&format!("mode {bits:03o}")), "{e}");
        }
        std::fs::set_permissions(dir.join(CA_FILE), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        FileKeyStore::open(&root).unwrap();

        // Refused: keys that aren't Ed25519 or aren't unencrypted, garbage, and another key's .pub.
        let keys = tempfile::tempdir().unwrap();
        let rsa = keygen(keys.path(), "rsa", &["-t", "rsa", "-b", "2048", "-N", ""]);
        let ecdsa = keygen(keys.path(), "ecdsa", &["-t", "ecdsa", "-N", ""]);
        let encrypted = keygen(keys.path(), "enc", &["-t", "ed25519", "-N", "a passphrase"]);
        let other = keygen(keys.path(), "other", &["-t", "ed25519", "-N", ""]);
        let garbage = keys.path().join("garbage");
        std::fs::write(&garbage, "not a key\n").unwrap();
        let pub_of = |p: &Path| p.with_extension("pub");
        let cases = [
            (rsa.clone(), pub_of(&rsa), CA_FILE, "Ed25519"),
            (ecdsa.clone(), pub_of(&ecdsa), CA_FILE, "Ed25519"),
            (encrypted.clone(), pub_of(&encrypted), CA_FILE, "encrypted"),
            (
                garbage.clone(),
                pub_of(&other),
                CA_FILE,
                "OpenSSH Ed25519 private key",
            ),
            (
                dir.join(CA_FILE),
                pub_of(&other),
                CA_PUB_FILE,
                "doesn't match ssh-user-ca",
            ),
        ];
        for (key, public, named, why) in cases {
            let bad = with_files(&key, &public);
            let e = FileKeyStore::open(bad.path()).unwrap_err();
            let path = bad.path().join(KEYS_DIR).join(named);
            assert!(e.contains(&path.display().to_string()), "{e}");
            assert!(e.contains(why), "{why}: {e}");
        }

        // Two creators at once end with one key.
        two_creators_end_with_one_key();
    }

    fn two_creators_end_with_one_key() {
        for _ in 0..10 {
            let state = tempfile::tempdir().unwrap();
            let root = state.path().to_owned();
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let root = root.clone();
                    std::thread::spawn(move || FileKeyStore::open(&root).unwrap())
                })
                .collect();
            let opened: Vec<(FileKeyStore, bool)> =
                threads.into_iter().map(|t| t.join().unwrap()).collect();
            assert_eq!(opened.iter().filter(|(_, created)| *created).count(), 1);
            let line = opened[0].0.public_line();
            assert!(opened.iter().all(|(s, _)| s.public_line() == line));
            let written = std::fs::read_to_string(root.join(KEYS_DIR).join(CA_PUB_FILE)).unwrap();
            assert_eq!(written, format!("{line}\n"));
            // No temporary file is left.
            let names: Vec<_> = std::fs::read_dir(root.join(KEYS_DIR))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            assert_eq!(names.len(), 2, "{names:?}");
        }
    }
}
