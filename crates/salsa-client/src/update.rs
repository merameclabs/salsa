//! The client's own updates: the portable part, what a build offered by the
//! server must be before the client runs it.
//!
//! - **What the client says** as its link opens: its version, its program's SHA-256
//!   ([`own_build`]) and its system ([`platform`]), as its download's name says it; and a build it
//!   couldn't take since its last link, with why.
//! - **An offer** (`{"update": {"build", "file", "signature", "key"}}` on the link, [`Offer`]): the
//!   client fetches `/download/FILE` while its link stays open, and takes it only when its
//!   SHA-256 is `build` and `signature` is the server's build key's over the file's name and that
//!   SHA-256 ([`check`]). The key is the one the client kept from its first offer; a server that
//!   offers another is refused, until the computer is enrolled again.
//! - **A trial** before it replaces itself: once no session is open, it closes its link and runs
//!   the new build with `--trial`, which links, says [`TRIAL_LINKED`] and exits. A build that
//!   doesn't within [`TRIAL_WAIT`] is deleted, the client links again on its own build, and says
//!   so: the server offers that build to no client from then on, until its admin chooses again
//!   (who may have signed it since, or put another in its place).

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

/// What the trial says once it linked, on its own line.
pub const TRIAL_LINKED: &str = "salsa-client: trial linked";
/// How long a trial has to link.
pub const TRIAL_WAIT: Duration = Duration::from_secs(60);
/// The largest build the client fetches.
pub const MAX_BUILD: usize = 256 << 20;
/// The head of every signed message: `salsa_keys::client_build::message`'s.
const CONTEXT: &[u8] = b"salsa-client build v1";

/// A build the server offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// Its SHA-256, 64 lowercase hex digits.
    pub build: String,
    /// Its download's name.
    pub file: String,
    pub signature: Option<String>,
    pub key: Option<String>,
}

impl Offer {
    /// The offer in a link's message, if it is one.
    pub fn of(message: &serde_json::Value) -> Option<Self> {
        let update = message.get("update")?;
        let build = update["build"].as_str()?.to_owned();
        let file = update["file"].as_str()?.to_owned();
        let sha = build.len() == 64 && build.bytes().all(|b| b.is_ascii_hexdigit());
        let name = file.starts_with("salsa-client-")
            && !file.contains("..")
            && file
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        (sha && name).then(|| Self {
            build: build.to_ascii_lowercase(),
            file,
            signature: update["signature"].as_str().map(str::to_owned),
            key: update["key"].as_str().map(str::to_owned),
        })
    }
}

/// This program's system and architecture, as its download's name says them: `linux-x86_64`,
/// `linux-aarch64`, `windows-x86_64`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The SHA-256 of the program at `exe`.
pub fn own_build(exe: &Path) -> std::io::Result<String> {
    Ok(sha256_hex(&std::fs::read(exe)?))
}

/// What is signed for the build `file` whose SHA-256 is `sha256`.
fn message(file: &str, sha256: &str) -> Vec<u8> {
    let mut out = CONTEXT.to_vec();
    out.push(0);
    out.extend_from_slice(file.as_bytes());
    out.push(0);
    out.extend_from_slice(sha256.as_bytes());
    out
}

/// Whether `bytes`, fetched for `offer`, is a build to take, with `kept` the build key this
/// client kept (none before its first offer): the key to keep from then on, or why not.
pub fn check(offer: &Offer, kept: Option<&str>, bytes: &[u8]) -> Result<String, String> {
    let Some(signature) = &offer.signature else {
        return Err(format!(
            "{} isn't signed: the server's admin signs a build with `salsa target updates sign`",
            offer.file
        ));
    };
    let Some(key) = offer.key.as_deref().or(kept) else {
        return Err("the server offers no build key to check its signature with".into());
    };
    if let Some(kept) = kept
        && kept != key
    {
        return Err(format!(
            "the server's build key is {key} now, not the {kept} this client keeps: enrol this \
             computer again to take it"
        ));
    }
    let got = sha256_hex(bytes);
    if got != offer.build {
        return Err(format!(
            "{}'s SHA-256 is {got}, not the {} offered",
            offer.file, offer.build
        ));
    }
    let public = STANDARD
        .decode(key.trim())
        .map_err(|_| "the server's build key isn't base64".to_owned())?;
    let signature = STANDARD
        .decode(signature.trim())
        .map_err(|_| format!("{}'s signature isn't base64", offer.file))?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(&message(&offer.file, &got), &signature)
        .map_err(|_| {
            format!(
                "{}'s signature isn't the server's build key's: it wasn't signed by this \
                 server, or was changed",
                offer.file
            )
        })?;
    Ok(key.to_owned())
}

/// A header's value from `text`: printable ASCII, at most 300 characters.
pub fn header_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '?'
            }
        })
        .take(300)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // salsa_keys::client_build's test vector: the instance key [7; 32]'s build key, and its
    // signature over this file and digest.
    const FILE: &str = "salsa-client-linux-x86_64";
    const SHA: &str = "6a09e667bb67ae853c6ef372a54ff53a510e527f9b05688c1f83d9ab5be0cd19";
    const PUBLIC: &str = "IcrGXWvNXPoDrw97Z4Xh5OPB8fKlIGt4w6BDlE9xils=";
    const SIG: &str =
        "nB+7MTOXagIc38bfjvUQLs76RPEz/HhNonMBzfM9KOuQDEylwiPu4I14FLcF7tINz4cc8m/VDSTxo05Nw5svCw==";

    fn offer() -> Offer {
        Offer {
            build: SHA.into(),
            file: FILE.into(),
            signature: Some(SIG.into()),
            key: Some(PUBLIC.into()),
        }
    }

    #[test]
    fn the_server_s_signature_is_checked_as_the_server_makes_it() {
        assert_eq!(message(FILE, SHA).len(), CONTEXT.len() + FILE.len() + 66);
        let public = STANDARD.decode(PUBLIC).unwrap();
        let signature = STANDARD.decode(SIG).unwrap();
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
            .verify(&message(FILE, SHA), &signature)
            .unwrap();
    }

    #[test]
    fn a_build_is_taken_only_with_its_digest_and_the_kept_key_s_signature() {
        let bytes = b"a new build";
        let mut offer = offer();
        offer.build = sha256_hex(bytes);
        // Signed over another digest: refused, saying so.
        let why = check(&offer, None, bytes).unwrap_err();
        assert!(why.contains("isn't the server's build key's"), "{why}");
        // Fetched bytes that aren't the build offered.
        let why = check(&self::offer(), None, bytes).unwrap_err();
        assert!(why.contains("SHA-256 is"), "{why}");
        // Unsigned.
        let mut unsigned = offer.clone();
        unsigned.signature = None;
        assert!(
            check(&unsigned, None, bytes)
                .unwrap_err()
                .contains("isn't signed")
        );
        // A key other than the one kept.
        let why = check(&offer, Some("b3RoZXI="), bytes).unwrap_err();
        assert!(why.contains("enrol this computer again"), "{why}");
    }

    #[test]
    fn an_offer_names_a_build_and_a_download() {
        let message = serde_json::json!({"update": {"build": SHA, "file": FILE,
            "signature": SIG, "key": PUBLIC}});
        assert_eq!(Offer::of(&message), Some(offer()));
        for (build, file) in [
            ("abc", FILE),
            (SHA, "../salsa-client-x"),
            (SHA, "other-file"),
            (SHA, "salsa-client-a/b"),
        ] {
            let message = serde_json::json!({"update": {"build": build, "file": file}});
            assert_eq!(Offer::of(&message), None, "{build} {file}");
        }
        assert_eq!(Offer::of(&serde_json::json!({"open": "st-1"})), None);
    }

    #[test]
    fn a_header_s_text_is_printable() {
        assert_eq!(header_text("exited\n(1)\u{e9}"), "exited?(1)?");
        assert_eq!(header_text(&"x".repeat(400)).len(), 300);
    }
}
