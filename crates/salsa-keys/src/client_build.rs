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
//! - **The builds that came with a salsa** (`share/salsa-client` beside its `bin`: the quick start's
//!   and the container image's) need no admin to sign them: the keys process, which holds the
//!   instance key, reads them at its start ([`shipped`]) and signs those alone when the edge asks.
//!   Whoever can change them can change the salsa beside them, which is as trusted.
//! - **It also names the server's certificate** to the clients that pinned one
//!   ([`certificate_message`], `docs/design/security.md`, "The Salsa client's trust in its
//!   server"): the keys process signs that for the edge, under a context of its own.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::InstanceKey;

/// What the key is derived for: no other purpose of the instance key is this.
pub const PURPOSE: &[u8] = b"salsa client build key v1";
/// The head of every signed message.
const CONTEXT: &[u8] = b"salsa-client build v1";
/// The head of the message that names the server's certificate.
const CERTIFICATE_CONTEXT: &[u8] = b"salsa-client certificate v1";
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

/// What is signed to name the certificate whose SHA-256 is `sha256` (64 lowercase hex digits) as
/// the one the server's clients trust: the context, a NUL byte, the digest.
pub fn certificate_message(sha256: &str) -> Vec<u8> {
    [CERTIFICATE_CONTEXT, b"\0", sha256.as_bytes()].concat()
}

/// The SHA-256 of a build's bytes, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    salsa_ipc::hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// The Salsa client's builds in `dir`, each file's name with its SHA-256: what came with a salsa.
/// One that can't be read is left out, with a warning, and so is never signed.
pub fn shipped(dir: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    let mut found = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.starts_with("salsa-client-") || name.ends_with(SIG_SUFFIX) {
            continue;
        }
        match std::fs::read(entry.path()) {
            Ok(bytes) => {
                found.insert(name, sha256_hex(&bytes));
            }
            Err(e) => {
                tracing::warn!(name, error = %e, "reading a client build that came with salsa")
            }
        }
    }
    found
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

    /// The signature that names the certificate whose SHA-256 is `sha256`, in standard base64.
    /// Refused for anything but 64 lowercase hex digits.
    pub fn sign_certificate(&self, sha256: &str) -> Result<String, String> {
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if sha256.len() != 64 || !sha256.bytes().all(hex) {
            return Err("not a certificate's SHA-256".into());
        }
        Ok(STANDARD.encode(self.0.sign(&certificate_message(sha256)).as_ref()))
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

    /// The vault signs the builds that came with this salsa, by name and digest, and no other.
    #[test]
    fn the_builds_that_came_with_salsa_are_signed_and_no_other() {
        use crate::vault::{FileSecretStore, SecretStore as _};
        let (state, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(share.path().join(VECTOR_FILE), b"a build").unwrap();
        std::fs::write(share.path().join("README"), b"no build").unwrap();
        std::fs::write(share.path().join(format!("{VECTOR_FILE}.sig")), b"x").unwrap();
        let came = shipped(share.path());
        let sha = sha256_hex(b"a build");
        assert_eq!(came.len(), 1, "{came:?}");
        let vault = FileSecretStore::open(state.path())
            .unwrap()
            .with_instance(std::sync::Arc::new(instance(7)))
            .with_builds(came);
        let (public, signature) = vault.sign_client_build(VECTOR_FILE, &sha).unwrap();
        verify(&public, VECTOR_FILE, &sha, &signature).unwrap();
        assert_eq!(public, BuildKey::of(&instance(7)).public());
        for (file, sha) in [
            (VECTOR_FILE, VECTOR_SHA),
            ("salsa-client-linux-aarch64", sha.as_str()),
        ] {
            let refused = vault.sign_client_build(file, sha).unwrap_err();
            assert!(refused.contains("came with this salsa"), "{refused}");
        }
        assert!(shipped(&share.path().join("none")).is_empty());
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
        // And the vector of the client's trust.rs, for a certificate.
        assert_eq!(key.sign_certificate(VECTOR_SHA).unwrap(), VECTOR_CERT_SIG);
    }

    #[test]
    fn only_a_certificate_s_digest_is_named() {
        let key = BuildKey::of(&instance(7));
        let upper = VECTOR_SHA.to_uppercase();
        for bad in ["", "salsa-client-linux-x86_64", &VECTOR_SHA[1..], &upper] {
            assert!(key.sign_certificate(bad).is_err(), "{bad}");
        }
    }

    pub const VECTOR_PUBLIC: &str = "IcrGXWvNXPoDrw97Z4Xh5OPB8fKlIGt4w6BDlE9xils=";
    pub const VECTOR_CERT_SIG: &str =
        "yYCicTN8qQvH/DIsqNwGD7Zf5Sv0CiCx65WOEfXyEqAJvXMplpuMAaPaTcAFTG07mLZJFpiET6xWvJVE/4UTBw==";
    pub const VECTOR_SIG: &str =
        "nB+7MTOXagIc38bfjvUQLs76RPEz/HhNonMBzfM9KOuQDEylwiPu4I14FLcF7tINz4cc8m/VDSTxo05Nw5svCw==";
}
