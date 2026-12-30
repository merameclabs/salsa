//! Which certificate the client trusts its server by, and how it follows one that is replaced
//! (`docs/design/security.md`, "The Salsa client's trust in its server").
//!
//! - **The pin:** the SHA-256 of the server's certificate, given at enrolment. A certificate that
//!   is it is trusted until [`PAST_END`] past its own end; any other only by the web PKI's roots
//!   and the URL's host name.
//! - **The next one** is named by the server, `{"certificate": {"sha256", "key", "signature"}}` on
//!   the link, so only over a connection the pin authenticated; and signed with the server's build
//!   key, which the client keeps from the first signature it took ([`Named::check`]): a thief of
//!   the certificate's key alone names nothing. The client then connects once trusting that one
//!   alone, and only when the server has it does the pin move, and the old one is dropped.
//! - **For a server that has replaced it already,** each handshake offers the pin beside
//!   `http/1.1` ([`PIN_ALPN`]): the server, which keeps the certificate it replaced for a while,
//!   shows that one, over which it names the new one.
//! - **A server that moved to a public authority's certificate** is trusted as in a browser, and
//!   the pin is dropped.

use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio_rustls::TlsConnector;

use crate::update::sha256_hex;

/// How long past its end a pinned certificate is trusted: an operator who replaces it a little
/// late loses no computer, and a stolen old key doesn't open one for ever (the server's
/// `kept::PAST_END_DAYS`).
pub const PAST_END: Duration = Duration::from_secs(30 * 86_400);
/// What a handshake's ALPN offers with the pin after it (the server's `kept::PIN_ALPN`).
const PIN_ALPN: &str = "salsa-pin/";
/// The head of the message that names a certificate: `salsa_keys::client_build`'s.
const CONTEXT: &[u8] = b"salsa-client certificate v1";

/// Whether `text` is a certificate's SHA-256: 64 lowercase hex digits.
fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The certificate the server names on the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub sha256: String,
    pub key: String,
    signature: String,
}

impl Named {
    /// The certificate a link's message names, if it is one that does.
    pub fn of(message: &serde_json::Value) -> Option<Self> {
        let named = message.get("certificate")?;
        let text = |field: &str| named[field].as_str().map(str::to_owned);
        Some(Self {
            sha256: text("sha256").filter(|s| is_sha256(s))?,
            key: text("key")?,
            signature: text("signature")?,
        })
    }

    /// Whether the server's build key names it, `kept` the one this client keeps (none before the
    /// first signature it took); or why it isn't followed.
    pub fn check(&self, kept: Option<&str>) -> Result<(), String> {
        if let Some(kept) = kept
            && kept != self.key
        {
            return Err(format!(
                "the server's build key is {} now, not the {kept} this client keeps",
                self.key
            ));
        }
        let decode = |text: &str| {
            STANDARD
                .decode(text)
                .map_err(|_| "it isn't base64".to_owned())
        };
        let message = [CONTEXT, b"\0", self.sha256.as_bytes()].concat();
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, decode(&self.key)?)
            .verify(&message, &decode(&self.signature)?)
            .map_err(|_| "its signature isn't the server's build key's".to_owned())
    }
}

/// How the client knows its server: the pin it has now, and the TLS that goes with it. Its clones
/// share it, so a pin that moves is every later connection's.
#[derive(Clone)]
pub struct Trust(Arc<RwLock<Now>>);

struct Now {
    pin: Option<String>,
    tls: TlsConnector,
    refused: Arc<Mutex<Option<String>>>,
}

impl Trust {
    pub fn new(pin: Option<&str>) -> Result<Self> {
        Ok(Self(Arc::new(RwLock::new(Now::new(pin)?))))
    }

    pub fn pin(&self) -> Option<String> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).pin.clone()
    }

    /// Trusts `pin` from the next connection on, and no longer the one before. The TLS sessions
    /// kept to be resumed go with it.
    pub fn set(&self, pin: Option<&str>) -> Result<()> {
        let now = Now::new(pin)?;
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = now;
        Ok(())
    }

    /// The TLS to connect with, and where its verifier says why it refused a certificate.
    pub fn tls(&self) -> (TlsConnector, Arc<Mutex<Option<String>>>) {
        let now = self.0.read().unwrap_or_else(|e| e.into_inner());
        (now.tls.clone(), now.refused.clone())
    }
}

impl Now {
    fn new(pin: Option<&str>) -> Result<Self> {
        if let Some(pin) = pin
            && !is_sha256(pin)
        {
            bail!("the pin {pin:?} isn't a certificate's SHA-256 (64 hex digits)");
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let pki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()?;
        let refused = Arc::default();
        let verifier = Verifier {
            pin: pin.map(str::to_owned),
            pki,
            provider: provider.clone(),
            refused: Arc::clone(&refused),
        };
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        if let Some(pin) = pin {
            config
                .alpn_protocols
                .push(format!("{PIN_ALPN}{pin}").into_bytes());
        }
        Ok(Self {
            pin: pin.map(str::to_owned),
            tls: TlsConnector::from(Arc::new(config)),
            refused,
        })
    }
}

/// Trusts the pinned certificate, or else the web PKI and the server's name.
#[derive(Debug)]
struct Verifier {
    pin: Option<String>,
    pki: Arc<WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
    /// Why the last certificate refused was, in words for a person.
    refused: Arc<Mutex<Option<String>>>,
}

/// When the certificate `der` ends, in Unix seconds.
fn not_after(der: &CertificateDer<'_>) -> Result<i64> {
    let (_, cert) =
        x509_parser::parse_x509_certificate(der.as_ref()).map_err(|e| anyhow!("{e}"))?;
    Ok(cert.validity().not_after.timestamp())
}

impl Verifier {
    /// Why the pinned certificate `der` isn't trusted at `now`, if it isn't.
    fn ended(der: &CertificateDer<'_>, now: UnixTime) -> Option<&'static str> {
        let Ok(end) = not_after(der) else {
            return Some("this client can't read when it ends");
        };
        let end = u64::try_from(end).unwrap_or(0) + PAST_END.as_secs();
        (now.as_secs() > end).then_some("it ended more than 30 days ago")
    }
}

const ENROL_AGAIN: &str = "enrol this computer again with a new code (in Salsa: Connections, this \
     computer's connection, Make an enrolment code)";

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let mut why = None;
        if let Some(pin) = &self.pin {
            let got = sha256_hex(end_entity.as_ref());
            why = Some(if got != *pin {
                format!(
                    "the server shows the certificate {got}, not the one this client trusts, \
                     {pin}, so nothing was sent to it. If Salsa's certificate was replaced while \
                     this client was off, {ENROL_AGAIN}"
                )
            } else if let Some(why) = Self::ended(end_entity, now) {
                format!(
                    "the server's certificate is the one this client trusts, {pin}, but {why}, so \
                     nothing was sent to it. Check this computer's clock; else have Salsa's \
                     certificate replaced, and {ENROL_AGAIN}"
                )
            } else {
                return Ok(ServerCertVerified::assertion());
            });
        }
        let by_authority =
            self.pki
                .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now);
        if by_authority.is_err() {
            *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = why;
        }
        by_authority
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // salsa_keys::client_build's test vectors: the instance key [7; 32]'s build key, and its
    // signature that names this certificate.
    const KEY: &str = "IcrGXWvNXPoDrw97Z4Xh5OPB8fKlIGt4w6BDlE9xils=";
    const SHA: &str = "6a09e667bb67ae853c6ef372a54ff53a510e527f9b05688c1f83d9ab5be0cd19";
    const SIG: &str =
        "yYCicTN8qQvH/DIsqNwGD7Zf5Sv0CiCx65WOEfXyEqAJvXMplpuMAaPaTcAFTG07mLZJFpiET6xWvJVE/4UTBw==";
    /// The same key's signature of the build `salsa-client-linux-x86_64` with that SHA-256.
    const BUILD_SIG: &str =
        "nB+7MTOXagIc38bfjvUQLs76RPEz/HhNonMBzfM9KOuQDEylwiPu4I14FLcF7tINz4cc8m/VDSTxo05Nw5svCw==";

    fn named(sha256: &str, key: &str, signature: &str) -> Option<Named> {
        Named::of(&serde_json::json!({ "certificate": {
            "sha256": sha256, "key": key, "signature": signature,
        }}))
    }

    #[test]
    fn a_certificate_is_named_by_the_kept_key_alone() {
        let good = named(SHA, KEY, SIG).unwrap();
        assert_eq!(good.check(None), Ok(()));
        assert_eq!(good.check(Some(KEY)), Ok(()));
        // Another key than the one kept, however well it signs.
        let other = "AAAAWvNXPoDrw97Z4Xh5OPB8fKlIGt4w6BDlE9xils=";
        assert!(good.check(Some(other)).unwrap_err().contains("keeps"));
        // Another certificate under the same signature, and a build's signature.
        let moved = named(&SHA.replace('6', "7"), KEY, SIG).unwrap();
        assert!(moved.check(Some(KEY)).is_err());
        assert!(named(SHA, KEY, BUILD_SIG).unwrap().check(None).is_err());
        // What isn't a certificate's name at all.
        assert_eq!(named(&SHA.to_uppercase(), KEY, SIG), None);
        assert_eq!(named("", KEY, SIG), None);
        assert_eq!(Named::of(&serde_json::json!({ "open": "st-1" })), None);
    }

    #[test]
    fn a_pin_offers_itself_and_moves_for_every_clone() {
        let trust = Trust::new(Some(SHA)).unwrap();
        let clone = trust.clone();
        let offers = |t: &Trust| t.tls().0.config().alpn_protocols.clone();
        let offered = format!("salsa-pin/{SHA}").into_bytes();
        assert_eq!(offers(&clone), [b"http/1.1".to_vec(), offered]);
        trust.set(None).unwrap();
        assert_eq!(clone.pin(), None);
        assert_eq!(offers(&clone), [b"http/1.1".to_vec()]);
        assert!(Trust::new(Some("AB")).is_err());
    }
}
