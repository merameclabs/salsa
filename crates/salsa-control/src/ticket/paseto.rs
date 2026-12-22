//! PASETO v4.public: Ed25519 over `PAE("v4.public.", message, footer, implicit)`.
//! The token is `v4.public.` + base64url(message ‖ signature), then `.` + base64url(footer) when
//! the footer isn't empty.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};

pub const HEADER: &str = "v4.public.";
const SIGNATURE_LEN: usize = 64;

/// Pre-authentication encoding: LE64(count), then LE64(len) and the bytes of each piece. LE64 is
/// a little-endian u64 with its top bit cleared.
fn pae(pieces: &[&[u8]]) -> Vec<u8> {
    let le64 = |n: usize| ((n as u64) & !(1 << 63)).to_le_bytes();
    let mut out = le64(pieces.len()).to_vec();
    for piece in pieces {
        out.extend_from_slice(&le64(piece.len()));
        out.extend_from_slice(piece);
    }
    out
}

/// Signs `message` into a token.
pub fn sign(key: &Ed25519KeyPair, message: &[u8], footer: &[u8], implicit: &[u8]) -> String {
    let signature = key.sign(&pae(&[HEADER.as_bytes(), message, footer, implicit]));
    let mut body = message.to_vec();
    body.extend_from_slice(signature.as_ref());
    let mut token = format!("{HEADER}{}", URL_SAFE_NO_PAD.encode(body));
    if !footer.is_empty() {
        token.push('.');
        token.push_str(&URL_SAFE_NO_PAD.encode(footer));
    }
    token
}

/// A token that parsed but isn't verified: its message stays out of reach until a key verifies
/// it.
pub struct Unverified {
    message: Vec<u8>,
    signature: Vec<u8>,
    footer: Vec<u8>,
}

/// Parses a v4.public token: its header, the base64url of a message and its 64-byte signature,
/// and an optional footer.
pub fn parse(token: &str) -> Option<Unverified> {
    let rest = token.strip_prefix(HEADER)?;
    let (body, footer) = match rest.split_once('.') {
        Some((body, footer)) => (body, URL_SAFE_NO_PAD.decode(footer).ok()?),
        None => (rest, Vec::new()),
    };
    let mut message = URL_SAFE_NO_PAD.decode(body).ok()?;
    if message.len() < SIGNATURE_LEN {
        return None;
    }
    let signature = message.split_off(message.len() - SIGNATURE_LEN);
    Some(Unverified {
        message,
        signature,
        footer,
    })
}

impl Unverified {
    pub fn footer(&self) -> &[u8] {
        &self.footer
    }

    /// The message, if `public_key` signed it with this footer and `implicit`.
    pub fn verify(&self, public_key: &[u8], implicit: &[u8]) -> Option<&[u8]> {
        let signed = pae(&[HEADER.as_bytes(), &self.message, &self.footer, implicit]);
        UnparsedPublicKey::new(&ED25519, public_key)
            .verify(&signed, &self.signature)
            .ok()
            .map(|()| self.message.as_slice())
    }
}
