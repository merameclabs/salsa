//! Web Push from the edge: a message to one browser's push subscription, encrypted
//! for it (RFC 8291, `aes128gcm`, RFC 8188) and sent to its push service with a VAPID token (RFC
//! 8292) the keys process signs with the push key. The edge never holds that key.
//!
//! - **The endpoint** ([`Endpoint::parse`]) is `https:`, or `http:` on a push service the config
//!   lists (`[notify] push_services`). The connection is the dialer's ([`Egress::push`]): a listed
//!   service by the destination policy, any other host on a public address alone, as a CIMD fetch.
//!   TLS (the web PKI's roots) and HTTP/1.1 run here, one request per connection.
//! - **The message** is one record of at most [`MAX_PLAINTEXT`] bytes, with `TTL`
//!   ([`TTL_S`]), `Urgency: high` and a `Topic` (the run's id), so a newer message of a run's
//!   replaces one the push service hasn't delivered yet.
//! - **The answer:** 201 (or any 2xx) is sent; 404 and 410 say the subscription is gone, and the
//!   caller forgets it; anything else is logged. The endpoint is a capability, and only its origin
//!   is ever logged.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::header::{CONNECTION, CONTENT_ENCODING, CONTENT_TYPE, HOST, USER_AGENT};
use hyper_util::rt::TokioIo;
use ring::{aead, agreement, hkdf, rand};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::config::PushService;
use crate::oauth::cimd::Egress;

/// How long the push service keeps a message the browser hasn't fetched: 12 hours.
pub(crate) const TTL_S: u64 = 12 * 3600;
/// How long one message may take: the dial, TLS and the answer.
pub(crate) const PUSH_TIMEOUT: Duration = Duration::from_secs(20);
/// The largest message, before encryption (a push service takes 4096 bytes of record).
pub(crate) const MAX_PLAINTEXT: usize = 3000;
/// A record's size, as the header says: the one record is smaller.
const RECORD_SIZE: u32 = 4096;
/// The most bytes of the push service's answer read.
const MAX_ANSWER: usize = 16 * 1024;

/// A subscription's endpoint, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub(crate) tls: bool,
    /// Lowercase, an IPv6 literal without its brackets.
    pub(crate) host: String,
    pub(crate) port: u16,
    /// `Host`'s value.
    pub(crate) authority: String,
    /// The path and query.
    pub(crate) target: String,
    /// `scheme://authority`: the VAPID token's audience, and what logs say.
    pub(crate) origin: String,
}

impl Endpoint {
    /// Reads an endpoint: `https:`, or `http:` on a listed push service; no user, no fragment,
    /// at most [`salsa_control::push::MAX_ENDPOINT`] bytes. The error says why, never the URL.
    pub(crate) fn parse(endpoint: &str, listed: &[PushService]) -> Result<Self, String> {
        if endpoint.len() > salsa_control::push::MAX_ENDPOINT {
            return Err(format!(
                "is longer than {} bytes",
                salsa_control::push::MAX_ENDPOINT
            ));
        }
        let url = url::Url::parse(endpoint).map_err(|_| "isn't a URL".to_owned())?;
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return Err("must have no user, password or fragment".to_owned());
        }
        let host = match url.host() {
            Some(url::Host::Domain(d)) => d.to_ascii_lowercase(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return Err("has no host".to_owned()),
        };
        let tls = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err("must be https".to_owned()),
        };
        let port = url
            .port_or_known_default()
            .ok_or_else(|| "has no port".to_owned())?;
        let is_listed = listed
            .iter()
            .any(|s| s.tls == tls && s.port == port && s.host == host);
        if !tls && !is_listed {
            return Err(
                "must be https (or a push service [notify] push_services lists)".to_owned(),
            );
        }
        let authority = match url.port() {
            Some(p) if url.host_str().is_some() => {
                format!("{}:{p}", url.host_str().unwrap_or_default())
            }
            _ => url.host_str().unwrap_or_default().to_owned(),
        };
        let target = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        Ok(Self {
            origin: format!("{}://{authority}", url.scheme()),
            tls,
            host,
            port,
            authority,
            target,
        })
    }
}

/// HKDF's output length, as `ring` wants it.
struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf(salt: &[u8], ikm: &[u8], info: &[&[u8]], out: &mut [u8]) {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    prk.expand(info, Len(out.len()))
        .and_then(|okm| okm.fill(out))
        .expect("HKDF-SHA256 gives up to 8160 bytes");
}

/// RFC 8291's encryption of `plaintext` as one `aes128gcm` record, from the ECDH secret on: the
/// whole body, its header (`salt`, the record size, and the sender's public key `as_public`)
/// first.
pub(crate) fn seal(
    secret: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
    auth: &[u8],
    salt: &[u8; 16],
    plaintext: &[u8],
) -> Vec<u8> {
    let mut ikm = [0u8; 32];
    hkdf(
        auth,
        secret,
        &[b"WebPush: info\0", ua_public, as_public],
        &mut ikm,
    );
    let mut cek = [0u8; 16];
    hkdf(salt, &ikm, &[b"Content-Encoding: aes128gcm\0"], &mut cek);
    let mut nonce = [0u8; 12];
    hkdf(salt, &ikm, &[b"Content-Encoding: nonce\0"], &mut nonce);
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_128_GCM, &cek).expect("a 16-byte AES-128 key"),
    );
    // The last (and only) record's delimiter, 2, with no padding.
    let mut record = Vec::with_capacity(plaintext.len() + 17);
    record.extend_from_slice(plaintext);
    record.push(2);
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::empty(),
        &mut record,
    )
    .expect("a record this small seals");
    let mut body = Vec::with_capacity(16 + 4 + 1 + as_public.len() + record.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(as_public.len() as u8);
    body.extend_from_slice(as_public);
    body.extend_from_slice(&record);
    body
}

/// Encrypts `plaintext` for the browser whose keys are `ua_public` and `auth`, with a new
/// sender key and salt.
pub(crate) fn encrypt(ua_public: &[u8], auth: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use rand::SecureRandom as _;
    if plaintext.len() > MAX_PLAINTEXT {
        return Err(format!("the message is longer than {MAX_PLAINTEXT} bytes"));
    }
    let rng = rand::SystemRandom::new();
    let ours = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng)
        .map_err(|_| "making a sender key failed".to_owned())?;
    let as_public = ours
        .compute_public_key()
        .map_err(|_| "making a sender key failed".to_owned())?;
    let mut salt = [0u8; 16];
    rng.fill(&mut salt)
        .map_err(|_| "the random number generator failed".to_owned())?;
    agreement::agree_ephemeral(
        ours,
        &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, ua_public),
        |secret| {
            seal(
                secret,
                ua_public,
                as_public.as_ref(),
                auth,
                &salt,
                plaintext,
            )
        },
    )
    .map_err(|_| "the subscription's p256dh isn't a P-256 point".to_owned())
}

/// A VAPID token's signing input (`header.claims`): its audience the push service's origin, its
/// expiry `exp` (Unix seconds), and a contact `sub` if there is one.
pub(crate) fn token_input(audience: &str, exp: i64, sub: Option<&str>) -> String {
    let mut claims = serde_json::json!({ "aud": audience, "exp": exp });
    if let Some(sub) = sub {
        claims["sub"] = serde_json::Value::from(sub);
    }
    format!(
        "{}{}",
        salsa_ipc::keys::PUSH_TOKEN_PREFIX,
        URL_SAFE_NO_PAD.encode(claims.to_string())
    )
}

/// What the push service answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sent {
    /// 2xx: it has the message.
    Accepted(u16),
    /// 404 or 410: the subscription is gone.
    Gone(u16),
    /// Anything else.
    Refused(u16),
}

/// One message for a browser: its body as encrypted, and its headers' values.
pub(crate) struct Message {
    pub(crate) endpoint: Endpoint,
    pub(crate) body: Vec<u8>,
    /// `Authorization`'s value: `vapid t=TOKEN, k=PUBLIC`.
    pub(crate) authorization: String,
    pub(crate) topic: Option<String>,
}

/// Sends `message` through `egress`: what the push service answered, or why nothing did.
pub(crate) async fn send(
    egress: &dyn Egress,
    message: Message,
    user_agent: &str,
) -> Result<Sent, String> {
    match tokio::time::timeout(PUSH_TIMEOUT, exchange(egress, message, user_agent)).await {
        Ok(sent) => sent,
        Err(_) => Err(format!(
            "the push service gave no answer within {} s",
            PUSH_TIMEOUT.as_secs()
        )),
    }
}

async fn exchange(egress: &dyn Egress, message: Message, user_agent: &str) -> Result<Sent, String> {
    let Message {
        endpoint,
        body,
        authorization,
        topic,
    } = message;
    let tcp = egress
        .push(&endpoint.host, endpoint.port)
        .await
        .map_err(|r| {
            format!(
                "the dialer refused the push service ({}): {}",
                r.reason, r.detail
            )
        })?;
    let mut builder = hyper::Request::post(&endpoint.target)
        .header(HOST, &endpoint.authority)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(CONTENT_ENCODING, "aes128gcm")
        .header(USER_AGENT, user_agent)
        .header(CONNECTION, "close")
        .header("ttl", TTL_S.to_string())
        .header("urgency", "high")
        .header("authorization", authorization);
    if let Some(topic) = topic {
        builder = builder.header("topic", topic);
    }
    let http = builder
        .body(Full::new(Bytes::from(body)))
        .map_err(|e| format!("the request: {e}"))?;
    let status = if endpoint.tls {
        let tls = salsa_control::oidc::http::tls_connector(&[]).map_err(|e| format!("TLS: {e}"))?;
        let name = ServerName::try_from(endpoint.host.clone())
            .map_err(|e| format!("the push service's host: {e}"))?;
        let stream = tls
            .connect(name, tcp)
            .await
            .map_err(|e| format!("TLS with {}: {e}", endpoint.origin))?;
        over(stream, http).await?
    } else {
        over(tcp, http).await?
    };
    Ok(match status {
        200..=299 => Sent::Accepted(status),
        404 | 410 => Sent::Gone(status),
        _ => Sent::Refused(status),
    })
}

async fn over<S>(stream: S, request: hyper::Request<Full<Bytes>>) -> Result<u16, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let broken = |e: hyper::Error| format!("no HTTP answer from the push service: {e}");
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(broken)?;
    let conn = tokio::spawn(async move {
        let _ = conn.await;
    });
    let response = sender.send_request(request).await.map_err(broken)?;
    let status = response.status().as_u16();
    // The answer's body says nothing the edge acts on: read a little of it, and close.
    let mut body = response.into_body();
    let mut read = 0;
    while let Some(Ok(frame)) = body.frame().await {
        read += frame.data_ref().map_or(0, Bytes::len);
        if read > MAX_ANSWER {
            break;
        }
    }
    conn.abort();
    Ok(status)
}

#[cfg(test)]
mod tests {
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// A vector made with Python's `cryptography` (its ECDH, HKDF and AES-GCM), from fixed keys:
    /// an implementation of RFC 8291 of its own.
    #[test]
    fn the_encryption_is_rfc_8291_s() {
        let secret = unhex("e2fd6197b8017aee20a946f6232f57fa0931e13d692e52a86996d1b8bea33a44");
        let ua = unhex(
            "04471c3e758c4904285bba7e53118ed0f524adeb0757d25bd2f8e7b0d76dfa714cdd520f7aca8a8b917acc37f51de8f0c9bbe3ad858382e702dc25a12d09f7a858",
        );
        let ours = unhex(
            "0458893cc65cc5c0da46a14c5a42878d877003623cdceec62cb9a9069fa2c02ea40265ab8ca5eec646d3f4cdebdb55f31ceee66e947cff69ef3a22746be8b394d4",
        );
        let auth = unhex("000102030405060708090a0b0c0d0e0f");
        let salt: [u8; 16] = unhex("6465666768696a6b6c6d6e6f70717273")
            .try_into()
            .unwrap();
        let body = seal(&secret, &ua, &ours, &auth, &salt, br#"{"title":"hello"}"#);
        assert_eq!(
            salsa_ipc::hex(&body),
            "6465666768696a6b6c6d6e6f7071727300001000410458893cc65cc5c0da46a14c5a42878d877003623cdceec62cb9a9069fa2c02ea40265ab8ca5eec646d3f4cdebdb55f31ceee66e947cff69ef3a22746be8b394d418566f25b5e07001150e00100eb8cadefdff458146650c889d7f8fdee8f1e57e4f3a"
        );
        // A new sender key and salt each time; a p256dh that isn't a point is refused.
        let a = encrypt(&ua, &auth, b"x").unwrap();
        let b = encrypt(&ua, &auth, b"x").unwrap();
        assert_eq!(a.len(), 16 + 4 + 1 + 65 + 1 + 1 + 16);
        assert_ne!(a, b);
        assert!(encrypt(&[4; 65], &auth, b"x").is_err());
    }

    #[test]
    fn the_token_input_is_what_the_keys_process_signs() {
        let input = token_input(
            "https://push.example",
            1_700_000_000,
            Some("https://salsa.test"),
        );
        assert!(salsa_ipc::keys::is_push_token(input.as_bytes()), "{input}");
        let (_, claims) = input.split_once('.').unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).unwrap()).unwrap();
        assert_eq!(
            claims,
            serde_json::json!({"aud": "https://push.example", "exp": 1_700_000_000, "sub": "https://salsa.test"})
        );
        assert!(!token_input("https://p", 1, None).contains('='));
        // What the keys process makes of it verifies with its public key.
        let dir = tempfile::tempdir().unwrap();
        let (public, signature) = salsa_keys::push::sign(dir.path(), input.as_bytes()).unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &public)
            .verify(input.as_bytes(), &signature)
            .unwrap();
    }

    #[test]
    fn endpoints_are_https_or_listed() {
        let listed = [PushService {
            tls: false,
            host: "127.0.0.1".into(),
            port: 4555,
        }];
        let e = Endpoint::parse("https://FCM.googleapis.com/fcm/send/abc?x=1", &listed).unwrap();
        assert_eq!(
            (
                e.tls,
                e.host.as_str(),
                e.port,
                e.authority.as_str(),
                e.target.as_str(),
                e.origin.as_str()
            ),
            (
                true,
                "fcm.googleapis.com",
                443,
                "fcm.googleapis.com",
                "/fcm/send/abc?x=1",
                "https://fcm.googleapis.com"
            )
        );
        let e = Endpoint::parse("http://127.0.0.1:4555/wpush/v2/abc", &listed).unwrap();
        assert_eq!(
            (e.tls, e.port, e.authority.as_str(), e.origin.as_str()),
            (false, 4555, "127.0.0.1:4555", "http://127.0.0.1:4555")
        );
        let e = Endpoint::parse("https://[::1]:8/p", &listed).unwrap();
        assert_eq!((e.host.as_str(), e.authority.as_str()), ("::1", "[::1]:8"));
        for (bad, why) in [
            ("http://127.0.0.1:4556/x", "must be https"),
            ("http://push.example/x", "must be https"),
            ("ftp://push.example/x", "must be https"),
            ("https://u:p@push.example/x", "no user"),
            ("https://push.example/x#f", "fragment"),
            ("not a url", "isn't a URL"),
        ] {
            let e = Endpoint::parse(bad, &listed).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
            assert!(!e.contains("push.example"), "{e}");
        }
        let long = format!("https://p.example/{}", "a".repeat(2048));
        assert!(
            Endpoint::parse(&long, &listed)
                .unwrap_err()
                .contains("longer")
        );
    }
}
