//! The node key: this node's own Ed25519 key, `<state>/keys/node.key`, which
//! signs its hellos to the other nodes of its instance and nothing else. Each node has its own:
//! a join token never carries it (`join::KEY_FILES`), and the store keeps its public key alone
//! (`node_keys`), which is how the other nodes know this one.
//!
//! - **The file** has the anchor key's form ([`crate::keyfile`]): the keys process makes it at its
//!   start when it is missing ([`NodeKey::open_or_create`]), and keeps the seed in memory,
//!   zeroized on drop.
//! - **Its id,** `kid`, is `nk-` and 16 lowercase hex digits: the first 8 bytes of the SHA-256 of
//!   the 32-byte public key.
//! - **Signing:** [`NodeKey::sign`] refuses anything but a hello
//!   ([`salsa_ipc::keys::NodeHello::parse`]).
//! - **By hand:** [`sign_hello_with_file`] signs one from the file, for a program that speaks as
//!   its node from the state directory (the CLI's link to another node, `salsa-dev node hello`);
//!   the server's edge asks its keys process.

use std::path::{Path, PathBuf};

use ring::signature::{Ed25519KeyPair, KeyPair};
use salsa_ipc::keys::{NOT_A_HELLO, NodeHello};
use zeroize::Zeroizing;

use crate::keyfile;
use crate::store::KEYS_DIR;

/// The key file's name, in `keys/`.
pub const NODE_KEY_FILE: &str = "node.key";
/// The key, in errors.
const WHAT: &str = "a node key";
/// Why a file that isn't there can't be read.
const MISSING: &str = "salsa serve makes the node key at its first start";

/// The node key's path under the state directory.
pub fn path(state_dir: &Path) -> PathBuf {
    state_dir.join(KEYS_DIR).join(NODE_KEY_FILE)
}

/// The node key, its seed zeroized on drop. It has no `Debug` that shows it.
pub struct NodeKey {
    seed: Zeroizing<[u8; 32]>,
    public: [u8; 32],
    kid: String,
}

impl std::fmt::Debug for NodeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeKey")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl NodeKey {
    /// Opens the key in `<state_dir>/keys/`, making it when it is missing. Returns the key, and
    /// whether it made it.
    pub fn open_or_create(state_dir: &Path) -> Result<(Self, bool), String> {
        let (seed, created) = keyfile::open_or_create(state_dir, &path(state_dir), WHAT)?;
        Ok((Self::from_seed(seed), created))
    }

    /// Opens the key in `<state_dir>/keys/`, which must exist.
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        Ok(Self::from_seed(keyfile::open(
            &path(state_dir),
            WHAT,
            MISSING,
        )?))
    }

    fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        let public: [u8; 32] = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
            .expect("any 32 bytes are an Ed25519 seed")
            .public_key()
            .as_ref()
            .try_into()
            .expect("an Ed25519 public key is 32 bytes");
        Self {
            kid: kid_of(&public),
            seed,
            public,
        }
    }

    /// The key's id: `nk-` and 16 hex digits.
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The Ed25519 public key.
    pub fn public_key(&self) -> &[u8; 32] {
        &self.public
    }

    /// Signs a hello's message: its Ed25519 signature, 64 bytes. Anything else is refused with
    /// [`NOT_A_HELLO`].
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        if NodeHello::parse(message).is_none() {
            return Err(NOT_A_HELLO.into());
        }
        let pair = Ed25519KeyPair::from_seed_unchecked(self.seed.as_ref())
            .map_err(|_| "the node key isn't an Ed25519 seed".to_owned())?;
        Ok(pair.sign(message).as_ref().to_vec())
    }
}

/// The key's id from its public key: `nk-` and the first 8 bytes of its SHA-256, in hex.
pub fn kid_of(public: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, public);
    format!("nk-{}", salsa_ipc::hex(&digest.as_ref()[..8]))
}

/// `hello` signed with the node key in `<state_dir>/keys/`, read from its file: for a CLI or a
/// dev tool that speaks as its node. The signature, 64 bytes.
pub fn sign_hello_with_file(state_dir: &Path, hello: &NodeHello) -> Result<Vec<u8>, String> {
    NodeKey::open(state_dir)?.sign(&hello.message())
}

#[cfg(test)]
mod tests {
    use ring::signature::{ED25519, UnparsedPublicKey};

    use super::*;

    fn hello() -> NodeHello {
        NodeHello {
            from: "n2".into(),
            to: "n1".into(),
            at_ms: 1_765_000_000_000,
            nonce: "00112233445566778899aabbccddeeff".into(),
            binding: None,
        }
    }

    #[test]
    fn the_node_key_is_made_once_and_signs_hellos_alone() {
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(state.path().join(KEYS_DIR)).unwrap();
        NodeKey::open(state.path()).unwrap_err();
        let (key, created) = NodeKey::open_or_create(state.path()).unwrap();
        assert!(created);
        assert!(
            key.kid().starts_with("nk-") && key.kid().len() == 19,
            "{}",
            key.kid()
        );
        let (again, created) = NodeKey::open_or_create(state.path()).unwrap();
        assert!(!created);
        assert_eq!(again.public_key(), key.public_key());
        assert!(!format!("{key:?}").contains("seed"));
        let message = hello().message();
        let signature = key.sign(&message).unwrap();
        UnparsedPublicKey::new(&ED25519, key.public_key())
            .verify(&message, &signature)
            .unwrap();
        assert_eq!(
            sign_hello_with_file(state.path(), &hello()).unwrap(),
            signature
        );
        assert_eq!(key.sign(b"anything else").unwrap_err(), NOT_A_HELLO);
        let anchor = [0u8; salsa_ipc::keys::ANCHOR_MESSAGE_LEN];
        assert_eq!(key.sign(&anchor).unwrap_err(), NOT_A_HELLO);
    }
}
