//! The client build key: the Ed25519 key that signs the Salsa client's builds
//! a server offers its clients, so that a client replaces itself only with a build its server's
//! admin signed.
//!
//! - **The key** is derived from the instance key ([`crate::InstanceKey::client_build_seed`]):
//!   every node of an instance signs with the same, and none keeps a file of it. `salsa target
//!   updates sign` derives it to sign, and writes its public key in the store, where the edge
//!   reads it to offer with each build.
//! - **What is signed** is [`message`]: the build's download name (`salsa-client-linux-x86_64`,
//!   which says its system and architecture) and its SHA-256, so that a signature moved to another
//!   file, or to another system's build, doesn't hold.
//! - **The signature** is kept beside the build, in `NAME.sig`: its 64 bytes in standard base64,
//!   and a newline. The public key travels as its 32 bytes in standard base64.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::InstanceKey;

/// What the key is derived for: no other purpose of the instance key is this.
pub const PURPOSE: &[u8] = b"salsa client build key v1";
/// The head of every signed message.
const CONTEXT: &[u8] = b"salsa-client build v1";
/// A signature file's suffix, after the build's name.
pub const SIG_SUFFIX: &str = ".sig";

/// What is signed for the build `file` (its download name) whose SHA-256 is `sha256` (64
/// lowercase hex digits): the context, a NUL byte, the name, a NUL byte, the digest.
pub fn message(file: &str, sha256: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(CONTEXT.len() + file.len() + sha256.len() + 2);
    out.extend_from_slice(CONTEXT);
    out.push(0);
    out.extend_from_slice(file.as_bytes());
    out.push(0);
    out.extend_from_slice(sha256.as_bytes());
    out
}

/// The SHA-256 of a build's bytes, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    salsa_ipc::hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// The client build key.
pub struct BuildKey(Ed25519KeyPair);

impl BuildKey {
    /// The key of the instance whose key is `instance`.
    pub fn of(instance: &InstanceKey) -> Self {
        let seed = instance.client_build_seed();
        Self(Ed25519KeyPair::from_seed_unchecked(seed.as_ref()).expect("any 32 bytes are a seed"))
    }

    /// Its public key, in standard base64.
    pub fn public(&self) -> String {
        STANDARD.encode(self.0.public_key().as_ref())
    }

    /// The signature of the build `file` whose SHA-256 is `sha256`, in standard base64.
    pub fn sign(&self, file: &str, sha256: &str) -> String {
        STANDARD.encode(self.0.sign(&message(file, sha256)).as_ref())
    }
}

/// Whether `signature` (standard base64) is `public`'s (standard base64) over the build `file`
/// whose SHA-256 is `sha256`: the client's own check, kept here for the CLI's.
pub fn verify(public: &str, file: &str, sha256: &str, signature: &str) -> Result<(), String> {
    let public = STANDARD
        .decode(public.trim())
        .map_err(|_| "the public key isn't base64".to_owned())?;
    let signature = STANDARD
        .decode(signature.trim())
        .map_err(|_| "the signature isn't base64".to_owned())?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(&message(file, sha256), &signature)
        .map_err(|_| format!("{file}'s signature isn't the server's key's over its SHA-256"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroizing;

    /// The vector the client's own check (`crates/salsa-client/src/update.rs`) is tested with.
    pub const VECTOR_FILE: &str = "salsa-client-linux-x86_64";
    pub const VECTOR_SHA: &str = "6a09e667bb67ae853c6ef372a54ff53a510e527f9b05688c1f83d9ab5be0cd19";

    fn instance(byte: u8) -> InstanceKey {
        InstanceKey::from_key(Zeroizing::new([byte; 32]))
    }

    #[test]
    fn a_signature_holds_for_its_file_and_digest_alone() {
        let key = BuildKey::of(&instance(7));
        let sig = key.sign(VECTOR_FILE, VECTOR_SHA);
        verify(&key.public(), VECTOR_FILE, VECTOR_SHA, &sig).unwrap();
        // Another build's name, another digest, another instance's key: refused.
        assert!(
            verify(
                &key.public(),
                "salsa-client-linux-aarch64",
                VECTOR_SHA,
                &sig
            )
            .is_err()
        );
        let other_sha = VECTOR_SHA.replace('6', "7");
        assert!(verify(&key.public(), VECTOR_FILE, &other_sha, &sig).is_err());
        let other = BuildKey::of(&instance(8));
        assert_ne!(other.public(), key.public());
        assert!(verify(&other.public(), VECTOR_FILE, VECTOR_SHA, &sig).is_err());
        assert!(verify(&key.public(), VECTOR_FILE, VECTOR_SHA, "not base64!").is_err());
    }

    #[test]
    fn every_node_of_an_instance_signs_with_the_same_key() {
        assert_eq!(
            BuildKey::of(&instance(7)).public(),
            BuildKey::of(&instance(7)).public()
        );
        // The client's test vector (update.rs): this instance's key and signature.
        let key = BuildKey::of(&instance(7));
        assert_eq!(key.public(), VECTOR_PUBLIC);
        assert_eq!(key.sign(VECTOR_FILE, VECTOR_SHA), VECTOR_SIG);
    }

    pub const VECTOR_PUBLIC: &str = "IcrGXWvNXPoDrw97Z4Xh5OPB8fKlIGt4w6BDlE9xils=";
    pub const VECTOR_SIG: &str =
        "nB+7MTOXagIc38bfjvUQLs76RPEz/HhNonMBzfM9KOuQDEylwiPu4I14FLcF7tINz4cc8m/VDSTxo05Nw5svCw==";
}
