//! Tickets for SWP, on the client's side: a P-256 proof-of-possession key, the hand-off
//! (the contract's `launch_create`, `POST /api/v1/launches`, then `POST /api/ticket` with the
//! key's JWK), and the PoP input that answers the server's `Challenge`. A black-box client: it
//! shares no code with the edge.

use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::pki_types::pem::PemObject;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::http::Uri;

use crate::cert::write_private;
use crate::client::http_request;

/// An ECDSA P-256 key that signs `Proof`s.
pub struct PopKey {
    pair: EcdsaKeyPair,
    pkcs8: Vec<u8>,
}

/// Never prints the key.
impl std::fmt::Debug for PopKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopKey")
            .field("jkt", &self.thumbprint())
            .finish_non_exhaustive()
    }
}

impl PopKey {
    pub fn generate() -> Self {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .expect("the OS random number generator works");
        Self::from_pkcs8(pkcs8.as_ref()).expect("a key ring just made parses")
    }

    fn from_pkcs8(der: &[u8]) -> Result<Self> {
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der, &SystemRandom::new())
                .map_err(|e| anyhow::anyhow!("not a P-256 PKCS#8 key: {e}"))?;
        Ok(Self {
            pair,
            pkcs8: der.to_vec(),
        })
    }

    /// The key in `path`, a PKCS#8 PEM file; a new one is written there (mode 0600) when the
    /// file doesn't exist.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(pem) => {
                let der = PrivatePkcs8KeyDer::from_pem_slice(&pem)
                    .with_context(|| format!("{} isn't a PKCS#8 PEM file", path.display()))?;
                Self::from_pkcs8(der.secret_pkcs8_der())
                    .with_context(|| format!("reading {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = Self::generate();
                write_private(path, key.pem()?.as_bytes())?;
                Ok(key)
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    fn pem(&self) -> Result<String> {
        Ok(rcgen::KeyPair::try_from(self.pkcs8.as_slice())?.serialize_pem())
    }

    /// The public point's x and y, in base64url.
    fn xy(&self) -> (String, String) {
        let point = self.pair.public_key().as_ref();
        (
            URL_SAFE_NO_PAD.encode(&point[1..33]),
            URL_SAFE_NO_PAD.encode(&point[33..65]),
        )
    }

    /// The public key as exactly `{"kty":"EC","crv":"P-256","x","y"}`.
    pub fn jwk(&self) -> Value {
        let (x, y) = self.xy();
        json!({ "kty": "EC", "crv": "P-256", "x": x, "y": y })
    }

    /// The JWK's RFC 7638 thumbprint.
    pub fn thumbprint(&self) -> String {
        let (x, y) = self.xy();
        let canonical = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
        URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes()))
    }

    /// An ECDSA P-256 / SHA-256 signature over `message`: 64 bytes, r ‖ s.
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.pair
            .sign(&SystemRandom::new(), message)
            .expect("signing with a valid key works")
            .as_ref()
            .try_into()
            .expect("a fixed-size P-256 signature is 64 bytes")
    }
}

/// The key this process proves with, made at first use.
pub fn process_key() -> &'static PopKey {
    static KEY: OnceLock<PopKey> = OnceLock::new();
    KEY.get_or_init(PopKey::generate)
}

/// The PoP input: `salsa-pop-v1`, the nonce, the ticket's SHA-256, the edge id and the
/// transport, one per line, with no newline at the end.
pub fn pop_input(nonce: &[u8], ticket: &str, edge: &str, transport: &str) -> String {
    [
        "salsa-pop-v1",
        &URL_SAFE_NO_PAD.encode(nonce),
        &URL_SAFE_NO_PAD.encode(Sha256::digest(ticket.as_bytes())),
        edge,
        transport,
    ]
    .join("\n")
}

/// What a ticket is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    Open(String),
    Join(String),
    Resume { session: String, viewer: String },
}

impl Launch {
    /// `launch_create`'s body (`LaunchRequest`).
    pub fn body(&self) -> Value {
        match self {
            Self::Open(target) => json!({ "target": target }),
            Self::Join(session) => json!({ "join": session }),
            Self::Resume { session, viewer } => json!({ "resume": session, "viewer": viewer }),
        }
    }

    /// The SWP error code a 404 maps to, as the page maps it.
    fn not_found(&self) -> &'static str {
        match self {
            Self::Open(_) => "unknown_target",
            Self::Join(_) | Self::Resume { .. } => "unknown_session",
        }
    }
}

/// The server refused an attachment with this code, before or at the handshake: a launch's 404
/// (`unknown_target`, `unknown_session`) or 401 (`unauthenticated`), or the handshake's
/// `Error{code}` (`ticket_refused`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the server refused with {0}")]
pub struct Refused(pub String);

/// An HTTP answer: its status, and its body parsed as JSON, else as text, else `null`.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

/// A ticket and the edge that redeemed it. No `Debug`: it holds the ticket.
pub struct Issued {
    pub ticket: String,
    pub edge: String,
    /// The certificate hashes the edge offers for WebTransport: none when
    /// it serves none.
    pub certificate_hashes: Vec<String>,
}

/// `https://HOST:PORT` for a `wss://HOST:PORT/…` or `https://HOST:PORT…` URL.
pub fn https_base(url: &str) -> Result<String> {
    let uri: Uri = url.parse().with_context(|| format!("parsing {url}"))?;
    match (uri.scheme_str(), uri.authority()) {
        (Some("wss" | "https"), Some(authority)) => Ok(format!("https://{authority}")),
        _ => bail!("{url} isn't a wss:// or https:// URL"),
    }
}

/// A JSON POST to `base` + `path`, with `Sec-Fetch-Site: same-origin` and `headers`.
pub async fn post(
    base: &str,
    path: &str,
    body: &Value,
    headers: &[(&str, &str)],
    insecure: bool,
) -> Result<Answer> {
    let mut all = vec![
        ("Content-Type", "application/json"),
        ("Sec-Fetch-Site", "same-origin"),
    ];
    all.extend_from_slice(headers);
    let body = body.to_string();
    let (status, bytes) = http_request(base, "POST", path, &all, Some(body.as_bytes()), insecure)
        .await
        .with_context(|| format!("POST {path}"))?;
    let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| match String::from_utf8(bytes) {
        Ok(text) if !text.is_empty() => Value::String(text),
        _ => Value::Null,
    });
    Ok(Answer { status, body })
}

/// `POST /api/v1/launches`: the contract's `launch_create`. Its refusals are problem details
/// (`{"code", "status", "detail", …}`).
pub async fn launch(
    url: &str,
    launch: &Launch,
    headers: &[(&str, &str)],
    insecure: bool,
) -> Result<Answer> {
    post(
        &https_base(url)?,
        "/api/v1/launches",
        &launch.body(),
        headers,
        insecure,
    )
    .await
}

/// `POST /api/ticket` with `code` and `jwk`.
pub async fn redeem(
    url: &str,
    code: &str,
    jwk: &Value,
    headers: &[(&str, &str)],
    insecure: bool,
) -> Result<Answer> {
    let body = json!({ "code": code, "jwk": jwk });
    post(&https_base(url)?, "/api/ticket", &body, headers, insecure).await
}

/// Launches and redeems: a ticket for `what`, bound to `key`. A launch's 404 and a 401 are
/// [`Refused`], with the code the page would show.
pub async fn issue(
    url: &str,
    what: &Launch,
    key: &PopKey,
    headers: &[(&str, &str)],
    insecure: bool,
) -> Result<Issued> {
    let refused = |answer: &Answer, on_404: &str| -> Result<()> {
        match answer.status {
            200 => Ok(()),
            404 => Err(Refused(on_404.into()).into()),
            401 => Err(Refused("unauthenticated".into()).into()),
            status => bail!("HTTP {status}: {}", answer.body),
        }
    };
    let launched = launch(url, what, headers, insecure).await?;
    refused(&launched, what.not_found()).context("launching")?;
    let code = launched.body["code"]
        .as_str()
        .context("a launch without a code")?;
    let redeemed = redeem(url, code, &key.jwk(), headers, insecure).await?;
    refused(&redeemed, "unauthenticated").context("redeeming the launch code")?;
    let text = |name: &str| {
        redeemed.body[name]
            .as_str()
            .map(str::to_owned)
            .with_context(|| format!("a ticket answer without {name}"))
    };
    let certificate_hashes = redeemed.body["webtransport"]["certificate_hashes"]
        .as_array()
        .map(|hashes| {
            hashes
                .iter()
                .filter_map(|h| h.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Ok(Issued {
        ticket: text("ticket")?,
        edge: text("edge")?,
        certificate_hashes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_input_and_keys_match_the_vectors() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/swp/pop.json");
        let vectors: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        for case in vectors["cases"].as_array().unwrap() {
            let text = |name: &str| case[name].as_str().unwrap();
            let nonce = URL_SAFE_NO_PAD.decode(text("nonce")).unwrap();
            let input = pop_input(&nonce, text("ticket"), text("edge"), text("transport"));
            assert_eq!(input, text("input"), "{}", text("name"));
        }

        // A key signs what its JWK verifies, and survives a round trip through its PEM file.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key.pem");
        let key = PopKey::load_or_create(&path).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let again = PopKey::load_or_create(&path).unwrap();
        assert_eq!(key.jwk(), again.jwk());
        let jwk = key.jwk();
        let mut point = vec![4];
        point.extend(URL_SAFE_NO_PAD.decode(jwk["x"].as_str().unwrap()).unwrap());
        point.extend(URL_SAFE_NO_PAD.decode(jwk["y"].as_str().unwrap()).unwrap());
        let signature = again.sign(b"input");
        ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, point)
            .verify(b"input", &signature)
            .unwrap();
        assert_eq!(
            jwk.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["kty", "crv", "x", "y"]
        );
    }
}
