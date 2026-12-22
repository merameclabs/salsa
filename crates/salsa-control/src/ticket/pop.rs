//! Proof of possession: the client's P-256 public key as a JWK, its RFC
//! 7638 thumbprint, the PoP input, and the check of a 64-byte r ‖ s signature over it.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The PoP input's first line.
pub const POP_V1: &str = "salsa-pop-v1";
/// The PoP input's last line on a WebSocket.
pub const TRANSPORT_WSS: &str = "wss";
/// The PoP input's last line on a WebTransport session.
pub const TRANSPORT_WEBTRANSPORT: &str = "webtransport";

/// A P-256 public key: exactly `{"kty":"EC","crv":"P-256","x":X,"y":Y}`, X and Y 32 bytes each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jwk {
    x: [u8; 32],
    y: [u8; 32],
}

fn coordinate(value: Option<&Value>) -> Option<[u8; 32]> {
    URL_SAFE_NO_PAD
        .decode(value?.as_str()?)
        .ok()?
        .try_into()
        .ok()
}

impl Jwk {
    /// The JWK, if it has exactly the four members: any other member, `d` included, is refused.
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        if object.len() != 4
            || object.get("kty")?.as_str()? != "EC"
            || object.get("crv")?.as_str()? != "P-256"
        {
            return None;
        }
        Some(Self {
            x: coordinate(object.get("x"))?,
            y: coordinate(object.get("y"))?,
        })
    }

    /// From an uncompressed point, `0x04 ‖ x ‖ y`.
    pub fn from_point(point: &[u8]) -> Option<Self> {
        let point = point.strip_prefix(&[4])?;
        if point.len() != 64 {
            return None;
        }
        Some(Self {
            x: point[..32].try_into().ok()?,
            y: point[32..].try_into().ok()?,
        })
    }

    pub fn to_value(&self) -> Value {
        json!({
            "kty": "EC",
            "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(self.x),
            "y": URL_SAFE_NO_PAD.encode(self.y),
        })
    }

    /// The RFC 7638 thumbprint: base64url(SHA-256 of the required members in lexical order).
    pub fn thumbprint(&self) -> String {
        let canonical = format!(
            r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
            URL_SAFE_NO_PAD.encode(self.x),
            URL_SAFE_NO_PAD.encode(self.y)
        );
        URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes()))
    }

    /// Whether `signature` (r ‖ s, 64 bytes) is this key's over `input`. A point off the curve
    /// verifies nothing.
    pub fn verifies(&self, input: &[u8], signature: &[u8]) -> bool {
        let mut point = Vec::with_capacity(65);
        point.push(4);
        point.extend_from_slice(&self.x);
        point.extend_from_slice(&self.y);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
            .verify(input, signature)
            .is_ok()
    }
}

/// The PoP input: `salsa-pop-v1`, the nonce, the ticket's SHA-256, the edge id and the
/// transport, one per line, with no newline at the end.
pub fn pop_input(nonce: &[u8], ticket: &str, edge: &str, transport: &str) -> String {
    [
        POP_V1,
        &URL_SAFE_NO_PAD.encode(nonce),
        &URL_SAFE_NO_PAD.encode(Sha256::digest(ticket.as_bytes())),
        edge,
        transport,
    ]
    .join("\n")
}
