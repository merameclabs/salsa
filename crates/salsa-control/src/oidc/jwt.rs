//! The ID token's checks, in order. Nothing in the token is
//! trusted before its signature is checked: the header only picks the key.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::Value;

/// The longest `sub` and `email` (in bytes) and `name` (in characters) the store keeps.
pub const MAX_SUB: usize = 255;
pub const MAX_EMAIL: usize = 254;
pub const MAX_NAME_CHARS: usize = 128;

/// How far `exp` and `iat` may be off.
pub const CLOCK_SKEW_S: i64 = 60;

/// The check an ID token failed, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Three base64url parts, and a JSON header.
    Format,
    /// `alg` isn't `RS256`.
    Alg,
    /// The header has `crit`.
    Crit,
    /// No usable key: an unknown `kid`, or no `kid` and not exactly one key.
    Key,
    Signature,
    /// The payload isn't a JSON object.
    Payload,
    Iss,
    Aud,
    Azp,
    Exp,
    Iat,
    Nonce,
    Sub,
    Email,
    Name,
}

impl Check {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::Alg => "alg",
            Self::Crit => "crit",
            Self::Key => "key",
            Self::Signature => "signature",
            Self::Payload => "payload",
            Self::Iss => "iss",
            Self::Aud => "aud",
            Self::Azp => "azp",
            Self::Exp => "exp",
            Self::Iat => "iat",
            Self::Nonce => "nonce",
            Self::Sub => "sub",
            Self::Email => "email",
            Self::Name => "name",
        }
    }
}

/// An RS256 key from the JWKS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub kid: Option<String>,
    /// The modulus and the exponent, big-endian.
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

/// A token whose header passed: the key it asks for, and what the signature covers.
pub struct Parsed<'a> {
    pub kid: Option<String>,
    signed: &'a str,
    payload: &'a str,
    signature: Vec<u8>,
}

/// The header's checks: three base64url parts, a JSON header with `alg` `RS256` and no `crit`.
pub fn parse(token: &str) -> Result<Parsed<'_>, Check> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Check::Format);
    };
    let signed = &token[..header.len() + 1 + payload.len()];
    let header = URL_SAFE_NO_PAD.decode(header).map_err(|_| Check::Format)?;
    let Ok(Value::Object(header)) = serde_json::from_slice::<Value>(&header) else {
        return Err(Check::Format);
    };
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| Check::Format)?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(Check::Alg);
    }
    if header.contains_key("crit") {
        return Err(Check::Crit);
    }
    let kid = match header.get("kid") {
        None => None,
        Some(Value::String(k)) => Some(k.clone()),
        Some(_) => return Err(Check::Format),
    };
    Ok(Parsed {
        kid,
        signed,
        payload,
        signature,
    })
}

/// The key a token asks for: by `kid` when it names one; without one, the only key.
pub fn select<'k>(keys: &'k [Key], kid: Option<&str>) -> Result<&'k Key, Check> {
    match kid {
        Some(kid) => keys
            .iter()
            .find(|k| k.kid.as_deref() == Some(kid))
            .ok_or(Check::Key),
        None if keys.len() == 1 => Ok(&keys[0]),
        None => Err(Check::Key),
    }
}

/// What a checked ID token says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claims {
    pub sub: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
}

/// What the claims must match.
pub struct Expect<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub nonce: &'a str,
    /// Unix seconds.
    pub now: i64,
}

impl Parsed<'_> {
    /// The signature, then the claims, in order.
    pub fn verify(&self, key: &Key, expect: &Expect<'_>) -> Result<Claims, Check> {
        RsaPublicKeyComponents {
            n: &key.n,
            e: &key.e,
        }
        .verify(
            &RSA_PKCS1_2048_8192_SHA256,
            self.signed.as_bytes(),
            &self.signature,
        )
        .map_err(|_| Check::Signature)?;
        let payload = URL_SAFE_NO_PAD
            .decode(self.payload)
            .map_err(|_| Check::Payload)?;
        let Ok(Value::Object(claims)) = serde_json::from_slice::<Value>(&payload) else {
            return Err(Check::Payload);
        };
        if claims.get("iss").and_then(Value::as_str) != Some(expect.issuer) {
            return Err(Check::Iss);
        }
        match claims.get("aud") {
            Some(Value::String(aud)) if aud == expect.client_id => {}
            Some(Value::Array(auds))
                if auds.iter().any(|a| a.as_str() == Some(expect.client_id)) =>
            {
                if auds.len() > 1
                    && claims.get("azp").and_then(Value::as_str) != Some(expect.client_id)
                {
                    return Err(Check::Azp);
                }
            }
            _ => return Err(Check::Aud),
        }
        let time = |name: &str| claims.get(name).and_then(Value::as_f64);
        match time("exp") {
            Some(exp) if exp > (expect.now - CLOCK_SKEW_S) as f64 => {}
            _ => return Err(Check::Exp),
        }
        match time("iat") {
            Some(iat) if iat <= (expect.now + CLOCK_SKEW_S) as f64 => {}
            _ => return Err(Check::Iat),
        }
        if claims.get("nonce").and_then(Value::as_str) != Some(expect.nonce) {
            return Err(Check::Nonce);
        }
        let sub = match claims.get("sub") {
            Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_SUB => s.clone(),
            _ => return Err(Check::Sub),
        };
        let email = match claims.get("email") {
            None | Some(Value::Null) => None,
            Some(Value::String(e)) if e.len() <= MAX_EMAIL => Some(e.clone()),
            Some(_) => return Err(Check::Email),
        };
        let name = match claims.get("name") {
            None | Some(Value::Null) => None,
            Some(Value::String(n)) => Some(n.chars().take(MAX_NAME_CHARS).collect()),
            Some(_) => return Err(Check::Name),
        };
        Ok(Claims {
            sub,
            email,
            email_verified: claims.get("email_verified") == Some(&Value::Bool(true)),
            name,
        })
    }
}

/// The usable keys of a JWKS document: `kty` `RSA`, `use` absent or `sig`, `alg` absent or
/// `RS256`, and a modulus of at least 2048 bits. Others are skipped.
pub fn usable_keys(jwks: &[u8]) -> Result<Vec<Key>, String> {
    let Ok(Value::Object(doc)) = serde_json::from_slice::<Value>(jwks) else {
        return Err("the JWKS isn't a JSON object".into());
    };
    let Some(Value::Array(keys)) = doc.get("keys") else {
        return Err("the JWKS has no keys array".into());
    };
    let mut usable = Vec::new();
    for key in keys {
        let s = |name: &str| key.get(name).and_then(Value::as_str);
        if s("kty") != Some("RSA")
            || !matches!(key.get("use"), None | Some(Value::Null)) && s("use") != Some("sig")
            || !matches!(key.get("alg"), None | Some(Value::Null)) && s("alg") != Some("RS256")
        {
            continue;
        }
        let (Some(n), Some(e)) = (
            s("n").and_then(|n| URL_SAFE_NO_PAD.decode(n).ok()),
            s("e").and_then(|e| URL_SAFE_NO_PAD.decode(e).ok()),
        ) else {
            continue;
        };
        if modulus_bits(&n) < 2048 {
            continue;
        }
        usable.push(Key {
            kid: s("kid").map(str::to_owned),
            n,
            e,
        });
    }
    Ok(usable)
}

/// A big-endian number's length in bits.
fn modulus_bits(n: &[u8]) -> usize {
    match n.iter().position(|&b| b != 0) {
        Some(i) => (n.len() - i) * 8 - n[i].leading_zeros() as usize,
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modulus_lengths() {
        assert_eq!(modulus_bits(&[]), 0);
        assert_eq!(modulus_bits(&[0, 0x80, 0]), 16);
        assert_eq!(modulus_bits(&[0x01]), 1);
        let mut n = vec![0u8; 257];
        n[1] = 0xff;
        assert_eq!(modulus_bits(&n), 2048);
        n[1] = 0x7f;
        assert_eq!(modulus_bits(&n), 2047);
    }

    #[test]
    fn header_shapes() {
        let enc = |v: &str| URL_SAFE_NO_PAD.encode(v);
        let tok = |h: &str| format!("{}.{}.{}", enc(h), enc("{}"), enc("sig"));
        assert_eq!(parse("a.b").err(), Some(Check::Format));
        assert_eq!(parse("a.b.c.d").err(), Some(Check::Format));
        assert_eq!(parse(&tok("[]")).err(), Some(Check::Format));
        assert_eq!(parse(&tok(r#"{"alg":"none"}"#)).err(), Some(Check::Alg));
        assert_eq!(
            parse(&tok(r#"{"alg":"RS256","kid":3}"#)).err(),
            Some(Check::Format)
        );
        let token = tok(r#"{"alg":"RS256","kid":"k1"}"#);
        let parsed = parse(&token).unwrap();
        assert_eq!(parsed.kid.as_deref(), Some("k1"));
        assert_eq!(parsed.signature, b"sig");
        assert_eq!(
            parsed.signed,
            &token[..token.rfind('.').unwrap()],
            "the signature covers header.payload"
        );
    }
}
