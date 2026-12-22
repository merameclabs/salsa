//! The push key: Web Push's VAPID key (RFC 8292), an ECDSA P-256 key that signs
//! the edge's VAPID tokens and nothing else. The edge never holds it: it sends a token's signing
//! input, and gets the signature and the public key back.
//!
//! - **The file** is `<state>/keys/vault/push.key`, mode 0600: one line of base64url (no padding),
//!   the key's PKCS#8 document as `ring` makes it, and a newline. The vault reads only `*.json`
//!   files as secrets, so it is never a target's. The keys process makes it at its first
//!   signature, beneath the vault's directory, which its sandbox may write; one made first by
//!   another process wins.
//! - **Signing:** [`sign`] refuses anything but a VAPID token's signing input
//!   ([`salsa_ipc::keys::is_push_token`]). The signature is ES256's fixed form, `r` then `s`.
//! - **The public key** is the 65-byte uncompressed point, the `applicationServerKey` a browser
//!   subscribes with: a new key would end every subscription made with the old one.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use zeroize::Zeroizing;

use crate::store::{read_private, write_new};

/// The key file's name, in `keys/vault/`.
pub const PUSH_KEY_FILE: &str = "push.key";
/// The refusal of a message that isn't a VAPID token's signing input.
pub const NOT_A_PUSH_TOKEN: &str = "not a VAPID token's signing input";

/// The push key's path, beneath the vault's directory `vault_dir`.
pub fn path(vault_dir: &Path) -> PathBuf {
    vault_dir.join(PUSH_KEY_FILE)
}

/// Opens the push key in `vault_dir`, making it when it is missing.
fn open_or_create(vault_dir: &Path) -> Result<EcdsaKeyPair, String> {
    let file = path(vault_dir);
    let rng = SystemRandom::new();
    if std::fs::symlink_metadata(&file).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| "making the push key: the random number generator failed".to_owned())?;
        let mut line = Zeroizing::new(URL_SAFE_NO_PAD.encode(pkcs8.as_ref()).into_bytes());
        line.push(b'\n');
        // A link never replaces a key that is there: one another process made first wins.
        write_new(vault_dir, &file, &line, 0o600, |tmp, path| {
            std::fs::hard_link(tmp, path)
        })?;
        tracing::info!(path = %file.display(), "push key made");
    }
    let not_a_key = || {
        format!(
            "{}: not a push key (one line of base64url, a P-256 PKCS#8 document)",
            file.display()
        )
    };
    let text = read_private(&file, 4096)?;
    let line = text.strip_suffix(b"\n").ok_or_else(not_a_key)?;
    let der = Zeroizing::new(URL_SAFE_NO_PAD.decode(line).map_err(|_| not_a_key())?);
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng).map_err(|_| not_a_key())
}

/// Signs a VAPID token's signing input with the push key in `vault_dir` (made at its first use):
/// the public key (65 bytes) and the signature (64). Anything else is refused with
/// [`NOT_A_PUSH_TOKEN`].
pub fn sign(vault_dir: &Path, message: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    if !salsa_ipc::keys::is_push_token(message) {
        return Err(NOT_A_PUSH_TOKEN.to_owned());
    }
    let pair = open_or_create(vault_dir)?;
    let signature = pair
        .sign(&SystemRandom::new(), message)
        .map_err(|_| "signing with the push key failed".to_owned())?;
    Ok((
        pair.public_key().as_ref().to_vec(),
        signature.as_ref().to_vec(),
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    use super::*;

    const TOKEN: &[u8] =
        b"eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9.eyJhdWQiOiJodHRwczovL3B1c2guZXhhbXBsZSJ9";

    #[test]
    fn the_key_is_made_once_and_signs_tokens_alone() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!path(dir.path()).exists());
        let (public, signature) = sign(dir.path(), TOKEN).unwrap();
        assert_eq!((public.len(), public[0], signature.len()), (65, 4, 64));
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &public)
            .verify(TOKEN, &signature)
            .unwrap();
        let mode = std::fs::metadata(path(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        // The same key the next time.
        let (again, _) = sign(dir.path(), TOKEN).unwrap();
        assert_eq!(again, public);
        for bad in [
            &b""[..],
            b"eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9.",
            b"salsa-anchor\0xxxx",
            b"eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9.a.b",
            b"eyJhbGciOiJFUzI1NiJ9.eyJhdWQiOiJ4In0",
        ] {
            assert_eq!(
                sign(dir.path(), bad).unwrap_err(),
                NOT_A_PUSH_TOKEN,
                "{bad:?}"
            );
        }
        let long = [TOKEN, &[b'A'; 1024][..]].concat();
        assert_eq!(sign(dir.path(), &long).unwrap_err(), NOT_A_PUSH_TOKEN);
    }

    #[test]
    fn a_damaged_key_file_is_refused_by_its_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path(dir.path()), "not a key\n").unwrap();
        std::fs::set_permissions(path(dir.path()), std::fs::Permissions::from_mode(0o600)).unwrap();
        let e = sign(dir.path(), TOKEN).unwrap_err();
        assert!(e.contains("push.key: not a push key"), "{e}");
    }
}
