//! The recording key: `<state>/keys/recording.key`, which wraps each
//! recording's data key. Until a KMS holds it, it is a file.
//!
//! - **The file** is one line of 43 base64url characters (32 random bytes, no padding) and a
//!   newline, mode 0600. The keys process makes it at start when it is missing ([`RecordingKey::
//!   open_or_create`]); `salsa recording` only reads it ([`RecordingKey::open`]).
//! - **Its id,** `kek`, is `rk-` and 16 lowercase hex digits: the first 8 bytes of the key's
//!   SHA-256. A recording's header names the `kek` that wrapped its data key.
//! - **Wrapping:** a data key is 32 random bytes. Wrapped, it is a 12-byte random nonce, then
//!   AES-256-GCM of the key under the recording key, with the associated data
//!   `salsa-recording-key`, a NUL byte and the recording's id: 60 bytes. A wrapped key moved to
//!   another recording doesn't open.

use std::path::{Path, PathBuf};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use zeroize::Zeroizing;

use crate::keyfile;
use crate::store::KEYS_DIR;

/// The key file's name, in `keys/`.
pub const RECORDING_KEY_FILE: &str = "recording.key";
/// The key, in errors: `PATH: not a recording key (…)`.
const WHAT: &str = "a recording key";
/// The associated data's prefix; the recording's id follows a NUL byte.
const WRAP_CONTEXT: &[u8] = b"salsa-recording-key";
/// A wrapped data key's length: the nonce, the key and the tag.
pub const WRAPPED_LEN: usize = 12 + 32 + 16;

/// The recording key, zeroized on drop. It has no `Debug` that shows it.
pub struct RecordingKey {
    key: Zeroizing<[u8; 32]>,
    kek: String,
}

impl std::fmt::Debug for RecordingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingKey")
            .field("kek", &self.kek)
            .finish_non_exhaustive()
    }
}

/// The recording key's path under the state directory.
pub fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(KEYS_DIR).join(RECORDING_KEY_FILE)
}

impl RecordingKey {
    /// Opens the key in `<state_dir>/keys/`, making it when it is missing (the keys process, at
    /// start, after the CA's store has made `keys/`). Returns the key, and whether it made it.
    pub fn open_or_create(state_dir: &Path) -> Result<(Self, bool), String> {
        let (key, created) = keyfile::open_or_create(state_dir, &path(state_dir), WHAT)?;
        Ok((Self::from_key(key), created))
    }

    /// Opens the key in `<state_dir>/keys/`, which must exist (`salsa recording`).
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let missing = "salsa serve makes the recording key at its first start";
        Ok(Self::from_key(keyfile::open(
            &path(state_dir),
            WHAT,
            missing,
        )?))
    }

    fn from_key(key: Zeroizing<[u8; 32]>) -> Self {
        let digest = ring::digest::digest(&ring::digest::SHA256, key.as_ref());
        let kek = format!("rk-{}", salsa_ipc::hex(&digest.as_ref()[..8]));
        Self { key, kek }
    }

    /// The key's id: `rk-` and 16 hex digits.
    pub fn kek(&self) -> &str {
        &self.kek
    }

    fn aead(&self) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, self.key.as_ref()).expect("a 32-byte key"))
    }

    /// A new data key for `recording`, and its wrapped form.
    pub fn new_data_key(&self, recording: &str) -> Result<(Zeroizing<[u8; 32]>, Vec<u8>), String> {
        let mut key = Zeroizing::new([0u8; 32]);
        getrandom::fill(key.as_mut()).map_err(|e| format!("getrandom: {e}"))?;
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|e| format!("getrandom: {e}"))?;
        let mut wrapped = Vec::with_capacity(WRAPPED_LEN);
        wrapped.extend_from_slice(&nonce);
        wrapped.extend_from_slice(key.as_ref());
        let tag = self
            .aead()
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(context(recording)),
                &mut wrapped[12..],
            )
            .map_err(|_| "wrapping the data key failed".to_owned())?;
        wrapped.extend_from_slice(tag.as_ref());
        Ok((key, wrapped))
    }

    /// Opens `recording`'s data key, wrapped by the key `kek`. The error says why it was refused.
    pub fn open_data_key(
        &self,
        recording: &str,
        kek: &str,
        wrapped: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, String> {
        if kek != self.kek {
            return Err(format!(
                "the recording's key is wrapped by {kek}, not by this node's recording key {}",
                self.kek
            ));
        }
        if wrapped.len() != WRAPPED_LEN {
            return Err(format!(
                "a wrapped key is {WRAPPED_LEN} bytes, not {}",
                wrapped.len()
            ));
        }
        let nonce: [u8; 12] = wrapped[..12].try_into().expect("12 bytes");
        let mut sealed = Zeroizing::new(wrapped[12..].to_vec());
        let opened = self
            .aead()
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(context(recording)),
                &mut sealed,
            )
            .map_err(|_| "the wrapped key doesn't open for this recording".to_owned())?;
        let key: [u8; 32] = (&*opened).try_into().expect("a 32-byte key");
        Ok(Zeroizing::new(key))
    }
}

fn context(recording: &str) -> Vec<u8> {
    let mut aad = WRAP_CONTEXT.to_vec();
    aad.push(0);
    aad.extend_from_slice(recording.as_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const ID: &str = "s-0123456789abcdef01234567";

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn recording_keys_wrap_and_open() {
        let state = tempfile::tempdir().unwrap();
        // The CLI refuses a state directory without one, naming the path and who makes it.
        let err = RecordingKey::open(state.path()).unwrap_err();
        assert!(
            err.contains(&path(state.path()).display().to_string()),
            "{err}"
        );
        assert!(err.contains("salsa serve makes the recording key"), "{err}");
        std::fs::create_dir(state.path().join(KEYS_DIR)).unwrap();

        // Made 0600, one line of 43 base64url characters, and its id stable across opens.
        let (key, created) = RecordingKey::open_or_create(state.path()).unwrap();
        assert!(created);
        let file = path(state.path());
        assert_eq!(mode(&file), 0o600);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.len(), 44);
        assert!(text.ends_with('\n'));
        assert!(
            text[..43]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let kek = key.kek().to_owned();
        assert!(kek.starts_with("rk-") && kek.len() == 19, "{kek}");
        assert!(
            kek[3..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        let (again, created) = RecordingKey::open_or_create(state.path()).unwrap();
        assert!(!created);
        assert_eq!(again.kek(), kek);
        assert_eq!(RecordingKey::open(state.path()).unwrap().kek(), kek);
        assert!(!format!("{key:?}").contains(&text[..43]));

        // Wrap and open; two data keys differ, and so do their wraps.
        let (data, wrapped) = key.new_data_key(ID).unwrap();
        assert_eq!(wrapped.len(), WRAPPED_LEN);
        let opened = again.open_data_key(ID, &kek, &wrapped).unwrap();
        assert_eq!(*opened, *data);
        let (data2, wrapped2) = key.new_data_key(ID).unwrap();
        assert_ne!(*data, *data2);
        assert_ne!(wrapped, wrapped2);

        // Another recording's id, another kek, a changed byte: refused.
        let err = key
            .open_data_key("s-ffffffffffffffffffffffff", &kek, &wrapped)
            .unwrap_err();
        assert!(err.contains("doesn't open"), "{err}");
        let err = key
            .open_data_key(ID, "rk-0000000000000000", &wrapped)
            .unwrap_err();
        assert!(err.contains("rk-0000000000000000"), "{err}");
        for i in [0, 12, 30, WRAPPED_LEN - 1] {
            let mut bad = wrapped.clone();
            bad[i] ^= 1;
            assert!(key.open_data_key(ID, &kek, &bad).is_err(), "byte {i}");
        }
        assert!(key.open_data_key(ID, &kek, &wrapped[1..]).is_err());

        // Each bad key file, refused with its message.
        let shown = file.display().to_string();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        for err in [
            RecordingKey::open_or_create(state.path()).unwrap_err(),
            RecordingKey::open(state.path()).unwrap_err(),
        ] {
            assert_eq!(
                err,
                format!(
                    "{shown} is readable or writable by others (mode 644); run chmod 600 {shown}"
                )
            );
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let not_a_key =
            format!("{shown}: not a recording key (one line of 43 base64url characters)");
        for bad in [
            "not-a-key\n".to_owned(),
            text[..43].to_owned(),
            format!("{}\n\n", &text[..43]),
            format!("{}A\n", &text[..43]),
            format!("{}+\n", &text[..42]),
            "A".repeat(100),
            String::new(),
        ] {
            std::fs::write(&file, &bad).unwrap();
            assert_eq!(
                RecordingKey::open(state.path()).unwrap_err(),
                not_a_key,
                "{bad:?}"
            );
            assert_eq!(
                RecordingKey::open_or_create(state.path()).unwrap_err(),
                not_a_key,
                "{bad:?}"
            );
        }
    }
}
