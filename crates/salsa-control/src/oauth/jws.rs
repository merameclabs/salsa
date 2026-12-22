//! Compact JWS with ES256: `B64(header) "." B64(payload) "." B64(signature)`, each
//! part base64url without padding, the header and the payload UTF-8 JSON objects, and the
//! signature 64 bytes, r ‖ s, over the ASCII `B64(header) "." B64(payload)`.
//!
//! A parsed JWS keeps its payload out of reach until a key verifies the signature; only the
//! assertion's `iss`, which picks the key, can be read before ([`Jws::unverified_iss`]).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::EcdsaKeyPair;
use serde_json::{Map, Value};

use crate::ticket::Jwk;

/// The longest proof or assertion, in bytes.
pub const MAX_JWS_LEN: usize = 8192;

/// A JWS that parsed. No `Debug`: it is a credential.
pub struct Jws {
    header: Map<String, Value>,
    payload: Map<String, Value>,
    /// `B64(header) "." B64(payload)`.
    signed: Vec<u8>,
    signature: [u8; 64],
}

/// Decodes one part: base64url without padding, nothing else.
fn part(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

fn object(bytes: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice(bytes).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Parses `token`, if it is a JWS of at most [`MAX_JWS_LEN`] bytes with JSON objects for its
/// header and payload and a 64-byte signature.
pub fn parse(token: &str) -> Option<Jws> {
    if token.len() > MAX_JWS_LEN {
        return None;
    }
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let signed = token.as_bytes()[..header.len() + 1 + payload.len()].to_vec();
    Some(Jws {
        header: object(&part(header)?)?,
        payload: object(&part(payload)?)?,
        signed,
        signature: part(signature)?.try_into().ok()?,
    })
}

impl Jws {
    /// The protected header, which says how to verify the JWS.
    pub fn header(&self) -> &Map<String, Value> {
        &self.header
    }

    /// The header's `alg` is `ES256`, and it has no `crit`.
    pub fn es256_without_crit(&self) -> bool {
        self.header.get("alg").and_then(Value::as_str) == Some("ES256")
            && !self.header.contains_key("crit")
    }

    /// The payload's `iss`, before the signature is checked: only to pick the key that checks
    /// it.
    pub fn unverified_iss(&self) -> Option<&str> {
        self.payload.get("iss")?.as_str()
    }

    /// The payload, if `jwk`'s key made the signature.
    pub fn verify(&self, jwk: &Jwk) -> Option<&Map<String, Value>> {
        jwk.verifies(&self.signed, &self.signature)
            .then_some(&self.payload)
    }
}

/// Signs `header` and `payload` (JSON objects) with `key`: a compact JWS.
pub fn sign(key: &EcdsaKeyPair, header: &Value, payload: &Value) -> String {
    let mut out = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(payload.to_string())
    );
    let signature = key
        .sign(&SystemRandom::new(), out.as_bytes())
        .expect("signing with a valid key works");
    out.push('.');
    out.push_str(&URL_SAFE_NO_PAD.encode(signature.as_ref()));
    out
}
