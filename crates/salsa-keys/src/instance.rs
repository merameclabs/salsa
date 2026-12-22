//! The instance key: `<state>/keys/instance.key`, the one key every node of an
//! instance holds, in its keys process alone. It seals what the nodes keep the same through the
//! store: the vault's files ([`crate::sync`]). A node gets it at its join, sealed under the join
//! token ([`crate::join`]); the first node makes it at its first start.
//!
//! - **The file** is a 32-byte key file as the recording key's is ([`crate::keyfile`]).
//! - **Its id,** `ik-` and 16 lowercase hex digits (the first 8 bytes of the key's SHA-256): the
//!   store keeps the instance's, and a node whose key has another id isn't this instance's node.
//! - **Sealing:** AES-256-GCM under a key derived from it for the purpose (HMAC-SHA256 of the
//!   purpose's name), a 12-byte random nonce first, with the associated data the purpose, a NUL
//!   byte and the sealed thing's name: what is sealed for one name doesn't open as another's.

use std::path::{Path, PathBuf};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use zeroize::Zeroizing;

use crate::keyfile;
use crate::store::KEYS_DIR;

/// The key file's name, in `keys/`.
pub const INSTANCE_KEY_FILE: &str = "instance.key";
/// The key, in errors.
const WHAT: &str = "an instance key";
/// What the edge's sealing key is derived for: no purpose the vault seals for is this.
pub const EDGE_KEY_PURPOSE: &[u8] = b"salsa edge sealing key v1";

/// The instance key, zeroized on drop. It has no `Debug` that shows it.
pub struct InstanceKey {
    key: Zeroizing<[u8; 32]>,
    id: String,
}

impl std::fmt::Debug for InstanceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstanceKey")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The instance key's path under the state directory.
pub fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(KEYS_DIR).join(INSTANCE_KEY_FILE)
}

impl InstanceKey {
    /// Opens the key in `<state_dir>/keys/`, making it when it is missing (the keys process, at
    /// start, after the CA's store has made `keys/`). Returns the key, and whether it made it.
    pub fn open_or_create(state_dir: &Path) -> Result<(Self, bool), String> {
        let (key, created) = keyfile::open_or_create(state_dir, &path(state_dir), WHAT)?;
        Ok((Self::from_key(key), created))
    }

    /// Opens the key in `<state_dir>/keys/`, which must exist (`salsa node token`).
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let missing = "salsa serve makes the instance key at its start: start this node first";
        Ok(Self::from_key(keyfile::open(
            &path(state_dir),
            WHAT,
            missing,
        )?))
    }

    /// The key from its 32 bytes (a join's).
    pub fn from_key(key: Zeroizing<[u8; 32]>) -> Self {
        let digest = ring::digest::digest(&ring::digest::SHA256, key.as_ref());
        let id = format!("ik-{}", salsa_ipc::hex(&digest.as_ref()[..8]));
        Self { key, id }
    }

    /// The key's id: `ik-` and 16 hex digits.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The edge's sealing key: HMAC-SHA256 of [`EDGE_KEY_PURPOSE`] under this
    /// key. Every node's edge gets the same, and none can work back to this key from it.
    pub fn edge_key(&self) -> Zeroizing<[u8; 32]> {
        let derive = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.key.as_ref());
        Zeroizing::new(
            <[u8; 32]>::try_from(ring::hmac::sign(&derive, EDGE_KEY_PURPOSE).as_ref())
                .expect("HMAC-SHA256 is 32 bytes"),
        )
    }

    /// The seed of the key that signs the Salsa client's builds: HMAC-SHA256
    /// of [`crate::client_build::PURPOSE`] under this key, so that every node signs with the same.
    pub fn client_build_seed(&self) -> Zeroizing<[u8; 32]> {
        let derive = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.key.as_ref());
        Zeroizing::new(
            <[u8; 32]>::try_from(ring::hmac::sign(&derive, crate::client_build::PURPOSE).as_ref())
                .expect("HMAC-SHA256 is 32 bytes"),
        )
    }

    fn aead(&self, purpose: &str) -> LessSafeKey {
        derived(self.key.as_ref(), purpose.as_bytes())
    }

    /// `plain` sealed for `purpose` and `name`: the nonce, then the ciphertext and its tag.
    pub fn seal(&self, purpose: &str, name: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
        seal_with(&self.aead(purpose), &associated(purpose, name), plain)
    }

    /// What [`InstanceKey::seal`] sealed for `purpose` and `name`, or why not: sealed under
    /// another key, for another name, or changed.
    pub fn open_sealed(
        &self,
        purpose: &str,
        name: &str,
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, String> {
        open_with(&self.aead(purpose), &associated(purpose, name), sealed).ok_or_else(|| {
            format!(
                "{name} doesn't open with this node's instance key ({}): it was sealed by another \
                 instance's node, or changed",
                self.id
            )
        })
    }
}

fn associated(purpose: &str, name: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(purpose.len() + 1 + name.len());
    aad.extend_from_slice(purpose.as_bytes());
    aad.push(0);
    aad.extend_from_slice(name.as_bytes());
    aad
}

/// The AES-256-GCM key derived from `secret` for `purpose`: HMAC-SHA256(secret, purpose).
pub(crate) fn derived(secret: &[u8], purpose: &[u8]) -> LessSafeKey {
    let derive = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let key = Zeroizing::new(
        <[u8; 32]>::try_from(ring::hmac::sign(&derive, purpose).as_ref())
            .expect("HMAC-SHA256 is 32 bytes"),
    );
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_ref()).expect("a 32-byte key"))
}

/// `plain` sealed under `key` with `aad`: a random nonce, then the ciphertext and its tag.
pub(crate) fn seal_with(key: &LessSafeKey, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| format!("getrandom: {e}"))?;
    let mut out = Vec::with_capacity(NONCE_LEN + plain.len() + 16);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(plain);
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut out[NONCE_LEN..],
        )
        .map_err(|_| "sealing failed".to_owned())?;
    out.extend_from_slice(tag.as_ref());
    Ok(out)
}

/// What [`seal_with`] sealed, or `None`.
pub(crate) fn open_with(
    key: &LessSafeKey,
    aad: &[u8],
    sealed: &[u8],
) -> Option<Zeroizing<Vec<u8>>> {
    if sealed.len() < NONCE_LEN + 16 {
        return None;
    }
    let nonce = Nonce::try_assume_unique_for_key(&sealed[..NONCE_LEN]).ok()?;
    let mut text = Zeroizing::new(sealed[NONCE_LEN..].to_vec());
    let len = key
        .open_in_place(nonce, Aad::from(aad), &mut text)
        .ok()?
        .len();
    text.truncate(len);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every node of an instance (one instance key) gives its edge the same
    /// sealing key; another instance's is another, and neither is the instance key.
    #[test]
    fn the_edge_key_is_the_instance_s_on_every_node() {
        let one = InstanceKey::from_key(Zeroizing::new([7; 32]));
        let joined = InstanceKey::from_key(Zeroizing::new([7; 32]));
        let other = InstanceKey::from_key(Zeroizing::new([8; 32]));
        assert_eq!(*one.edge_key(), *joined.edge_key());
        assert_ne!(*one.edge_key(), *other.edge_key());
        assert_ne!(*one.edge_key(), [7; 32]);
    }

    #[test]
    fn what_the_instance_key_seals_opens_only_with_it_and_for_its_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(KEYS_DIR)).unwrap();
        let (key, created) = InstanceKey::open_or_create(dir.path()).unwrap();
        assert!(created);
        assert!(
            key.id().starts_with("ik-") && key.id().len() == 19,
            "{}",
            key.id()
        );
        let (again, created) = InstanceKey::open_or_create(dir.path()).unwrap();
        assert!(!created);
        assert_eq!(again.id(), key.id());
        assert_eq!(InstanceKey::open(dir.path()).unwrap().id(), key.id());

        let sealed = key.seal("vault", "secret/a", b"the value").unwrap();
        assert!(!sealed.windows(9).any(|w| w == b"the value"));
        assert_eq!(
            &*again.open_sealed("vault", "secret/a", &sealed).unwrap(),
            b"the value"
        );
        // Another name, another purpose, another key, a changed byte: refused.
        assert!(key.open_sealed("vault", "secret/b", &sealed).is_err());
        assert!(key.open_sealed("other", "secret/a", &sealed).is_err());
        let other = InstanceKey::from_key(Zeroizing::new([7u8; 32]));
        let e = other.open_sealed("vault", "secret/a", &sealed).unwrap_err();
        assert!(
            e.contains("another instance") && e.contains(other.id()),
            "{e}"
        );
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(key.open_sealed("vault", "secret/a", &changed).is_err());
        assert!(key.open_sealed("vault", "secret/a", &sealed[..20]).is_err());
        // Two seals of one value differ (a nonce each).
        assert_ne!(sealed, key.seal("vault", "secret/a", b"the value").unwrap());

        let missing = tempfile::tempdir().unwrap();
        let e = InstanceKey::open(missing.path()).unwrap_err();
        assert!(e.contains("start this node first"), "{e}");
    }
}
