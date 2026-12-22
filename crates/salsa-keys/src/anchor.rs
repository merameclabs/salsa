//! The anchor key: control's Ed25519 key, `<state>/keys/anchor.key`, which
//! signs anchors and nothing else. Until a KMS holds it, it is a file.
//!
//! - **The file** is one line of 43 base64url characters (a 32-byte Ed25519 seed, no padding) and a
//!   newline, mode 0600. The keys process makes it at start when it is missing, after the recording
//!   key ([`AnchorKey::open_or_create`]), and keeps the seed in memory, zeroized on drop.
//! - **Its id,** `kid`, is `ak-` and 16 lowercase hex digits: the first 8 bytes of the SHA-256 of
//!   the 32-byte public key.
//! - **Signing:** [`AnchorKey::sign`] refuses anything but an anchor message
//!   ([`salsa_ipc::keys::is_anchor_message`]).
//! - **The CLIs** derive the public key alone ([`public_key`]), to check anchors.

use std::path::{Path, PathBuf};

use ring::signature::{Ed25519KeyPair, KeyPair};
use zeroize::Zeroizing;

use crate::keyfile;
use crate::store::KEYS_DIR;

/// The key file's name, in `keys/`.
pub const ANCHOR_KEY_FILE: &str = "anchor.key";
/// The key, in errors: `PATH: not an anchor key (…)`.
const WHAT: &str = "an anchor key";
/// Why a file that isn't there can't be read.
const MISSING: &str = "salsa serve makes the anchor key at its first start";
/// The refusal of a message that isn't an anchor's.
pub const NOT_AN_ANCHOR: &str = "not an anchor message";

/// The anchor key's path under the state directory.
pub fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(KEYS_DIR).join(ANCHOR_KEY_FILE)
}

/// The anchor key, its seed zeroized on drop. It has no `Debug` that shows it.
pub struct AnchorKey {
    seed: Zeroizing<[u8; 32]>,
    public: [u8; 32],
    kid: String,
}

impl std::fmt::Debug for AnchorKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnchorKey")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl AnchorKey {
    /// Opens the key in `<state_dir>/keys/`, making it when it is missing. Returns the key, and
    /// whether it made it.
    pub fn open_or_create(state_dir: &Path) -> Result<(Self, bool), String> {
        let (seed, created) = keyfile::open_or_create(state_dir, &path(state_dir), WHAT)?;
        Ok((Self::from_seed(seed), created))
    }

    fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        let public = public_of(&seed);
        Self {
            kid: kid_of(&public),
            seed,
            public,
        }
    }

    /// The key's id: `ak-` and 16 hex digits.
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The Ed25519 public key.
    pub fn public_key(&self) -> &[u8; 32] {
        &self.public
    }

    /// Signs an anchor message: its Ed25519 signature, 64 bytes. Anything else is refused with
    /// [`NOT_AN_ANCHOR`].
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        if !salsa_ipc::keys::is_anchor_message(message) {
            return Err(NOT_AN_ANCHOR.into());
        }
        let pair = Ed25519KeyPair::from_seed_unchecked(self.seed.as_ref())
            .map_err(|_| "the anchor key isn't an Ed25519 seed".to_owned())?;
        Ok(pair.sign(message).as_ref().to_vec())
    }
}

/// The anchor key's public key, derived from `<state_dir>/keys/anchor.key`, which must exist (the
/// CLIs, which check anchors). The seed is dropped, zeroized, before this returns.
pub fn public_key(state_dir: &Path) -> Result<[u8; 32], String> {
    let seed = keyfile::open(&path(state_dir), WHAT, MISSING)?;
    Ok(public_of(&seed))
}

/// The key's id from its public key: `ak-` and the first 8 bytes of its SHA-256, in hex.
pub fn kid_of(public: &[u8; 32]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, public);
    format!("ak-{}", salsa_ipc::hex(&digest.as_ref()[..8]))
}

fn public_of(seed: &[u8; 32]) -> [u8; 32] {
    Ed25519KeyPair::from_seed_unchecked(seed)
        .expect("any 32 bytes are an Ed25519 seed")
        .public_key()
        .as_ref()
        .try_into()
        .expect("an Ed25519 public key is 32 bytes")
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use ring::signature::{ED25519, UnparsedPublicKey};
    use salsa_ipc::keys::{ANCHOR_MESSAGE_LEN, ANCHOR_MESSAGE_PREFIX};

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn message(seq: u8) -> Vec<u8> {
        let mut m = ANCHOR_MESSAGE_PREFIX.to_vec();
        m.push(1);
        m.resize(ANCHOR_MESSAGE_LEN, seq);
        m
    }

    #[test]
    fn anchor_key_signs_only_anchor_messages() {
        let state = tempfile::tempdir().unwrap();
        // The CLIs refuse a state directory without one, naming the path and who makes it.
        let file = path(state.path());
        let shown = file.display().to_string();
        assert_eq!(
            public_key(state.path()).unwrap_err(),
            format!("{shown} is missing: salsa serve makes the anchor key at its first start")
        );
        std::fs::create_dir(state.path().join(KEYS_DIR)).unwrap();

        // Made 0600, one line of 43 base64url characters, and its kid stable across opens.
        let (key, created) = AnchorKey::open_or_create(state.path()).unwrap();
        assert!(created);
        assert_eq!(mode(&file), 0o600);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.len(), 44);
        assert!(text.ends_with('\n'));
        let kid = key.kid().to_owned();
        assert!(kid.starts_with("ak-") && kid.len() == 19, "{kid}");
        assert!(
            kid[3..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        let (again, created) = AnchorKey::open_or_create(state.path()).unwrap();
        assert!(!created);
        assert_eq!(again.kid(), kid);
        assert_eq!(kid_of(&public_key(state.path()).unwrap()), kid);
        assert_eq!(&public_key(state.path()).unwrap(), key.public_key());
        assert!(!format!("{key:?}").contains(&text[..43]));

        // Signatures verify with the public key, and only for their message.
        let public = UnparsedPublicKey::new(&ED25519, *key.public_key());
        let sig = key.sign(&message(7)).unwrap();
        assert_eq!(sig.len(), 64);
        public.verify(&message(7), &sig).unwrap();
        assert!(public.verify(&message(8), &sig).is_err());
        assert_eq!(
            again.sign(&message(7)).unwrap(),
            sig,
            "Ed25519 is deterministic"
        );

        // The wrong length, prefix or version is refused.
        let mut wrong_prefix = message(7);
        wrong_prefix[0] = b'S';
        let mut no_nul = message(7);
        no_nul[12] = b'-';
        let mut version_2 = message(7);
        version_2[13] = 2;
        for bad in [
            message(7)[..ANCHOR_MESSAGE_LEN - 1].to_vec(),
            [message(7), vec![0]].concat(),
            Vec::new(),
            wrong_prefix,
            no_nul,
            version_2,
            b"SSHSIG".to_vec(),
        ] {
            assert_eq!(key.sign(&bad).unwrap_err(), NOT_AN_ANCHOR, "{bad:?}");
        }

        // Each bad key file, refused with its message.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let open = || AnchorKey::open_or_create(state.path()).map(|_| ());
        for err in [open().unwrap_err(), public_key(state.path()).unwrap_err()] {
            assert_eq!(
                err,
                format!(
                    "{shown} is readable or writable by others (mode 640); run chmod 600 {shown}"
                )
            );
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let not_a_key = format!("{shown}: not an anchor key (one line of 43 base64url characters)");
        for bad in [
            "not-a-key\n".to_owned(),
            text[..43].to_owned(),
            format!("{}\n\n", &text[..43]),
            format!("{}A\n", &text[..43]),
            format!("{}+\n", &text[..42]),
            String::new(),
        ] {
            std::fs::write(&file, &bad).unwrap();
            assert_eq!(open().unwrap_err(), not_a_key, "{bad:?}");
            assert_eq!(public_key(state.path()).unwrap_err(), not_a_key, "{bad:?}");
        }
    }
}
