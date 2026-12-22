//! The client's side: a principal's P-256 key, from or to a PKCS#8 PEM file's
//! bytes, and the assertion and the proofs it signs. The agent CLIs use it, and the edge makes
//! `--dev`'s dev principal with it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::pki_types::pem::PemObject;
use serde_json::json;
use zeroize::Zeroizing;

use super::dpop::DPOP_TYP;
use super::{ath, jws, new_jti};
use crate::ticket::Jwk;

/// How long the CLIs' assertions live.
pub const ASSERTION_LIFETIME_S: i64 = 60;

/// An agent file: where the server is, which principal to be, its key file, and
/// the CA to trust. Exactly these members, in this order; `ca_file` may be null or left out.
/// Relative paths are relative to the file's directory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentFile {
    /// `https://HOST:PORT`, with an optional path.
    pub url: String,
    pub principal: String,
    pub key_file: String,
    #[serde(default)]
    pub ca_file: Option<String>,
}

/// A principal's private key. No `Debug`: it is the key.
pub struct ClientKey {
    pair: EcdsaKeyPair,
    jwk: Jwk,
}

impl ClientKey {
    /// A new key, as PKCS#8 DER.
    pub fn generate_pkcs8() -> Zeroizing<Vec<u8>> {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .expect("the OS random number generator works");
        Zeroizing::new(pkcs8.as_ref().to_vec())
    }

    /// The key in PKCS#8 DER, if it is a P-256 key.
    pub fn from_pkcs8(der: &[u8]) -> Result<Self, String> {
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der, &SystemRandom::new())
                .map_err(|_| "it isn't a P-256 private key".to_owned())?;
        let jwk = Jwk::from_point(pair.public_key().as_ref())
            .expect("a P-256 public key is an uncompressed point");
        Ok(Self { pair, jwk })
    }

    /// The key in a PKCS#8 PEM file's bytes (`-----BEGIN PRIVATE KEY-----`).
    pub fn from_pem(pem: &[u8]) -> Result<Self, String> {
        let der = PrivatePkcs8KeyDer::from_pem_slice(pem)
            .map_err(|_| "it isn't a PKCS#8 PEM file (-----BEGIN PRIVATE KEY-----)".to_owned())?;
        Self::from_pkcs8(der.secret_pkcs8_der())
    }

    /// The public key.
    pub fn jwk(&self) -> &Jwk {
        &self.jwk
    }

    /// A client assertion: header `{"alg":"ES256","typ":"JWT"}`; `iss` and `sub`
    /// the principal's name, `aud` the token endpoint's URL, `iat` now, `exp` a minute later, and
    /// a 22-character `jti`.
    pub fn assertion(&self, principal: &str, endpoint: &str, now: i64) -> Zeroizing<String> {
        Zeroizing::new(jws::sign(
            &self.pair,
            &json!({"alg": "ES256", "typ": "JWT"}),
            &json!({
                "iss": principal,
                "sub": principal,
                "aud": endpoint,
                "iat": now,
                "exp": now + ASSERTION_LIFETIME_S,
                "jti": new_jti(),
            }),
        ))
    }

    /// A DPoP proof for one request: its method and URL, and at a resource the access token's
    /// `ath`.
    pub fn proof(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        now: i64,
    ) -> Zeroizing<String> {
        let mut claims = json!({
            "jti": new_jti(),
            "htm": method,
            "htu": url,
            "iat": now,
        });
        if let Some(token) = token {
            claims["ath"] = ath(token).into();
        }
        Zeroizing::new(jws::sign(
            &self.pair,
            &json!({"typ": DPOP_TYP, "alg": "ES256", "jwk": self.jwk.to_value()}),
            &claims,
        ))
    }
}

/// PKCS#8 DER as a PEM file's text: `-----BEGIN PRIVATE KEY-----`, base64 in lines of 64, the
/// end line.
pub fn pkcs8_pem(der: &[u8]) -> Zeroizing<String> {
    pem_block("PRIVATE KEY", der)
}

/// DER as a PEM block labelled `label`: `-----BEGIN LABEL-----`, base64 in lines of 64, the end
/// line. Zeroized on drop, for a key's sake.
pub fn pem_block(label: &str, der: &[u8]) -> Zeroizing<String> {
    let b64 = Zeroizing::new(STANDARD.encode(der));
    let mut pem = Zeroizing::new(String::with_capacity(b64.len() + b64.len() / 64 + 64));
    pem.push_str(&format!("-----BEGIN {label}-----\n"));
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        pem.push('\n');
    }
    pem.push_str(&format!("-----END {label}-----\n"));
    pem
}
