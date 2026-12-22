use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};

use super::access::{self, AccessTokens};
use super::assertion::{self, Assertions, Client, Input};
use super::client::{ClientKey, pkcs8_pem};
use super::dpop::{self, Bound, Proofs, Request};
use super::*;
use crate::ticket::Jwk;

const T0: i64 = 1_793_744_100;

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl FakeClock {
    fn at(now: i64) -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(now)))
    }

    fn set(&self, now: i64) {
        self.0.store(now, Ordering::SeqCst);
    }
}

fn testdata(path: &str) -> Value {
    let path = format!("{}/../../testdata/{path}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
}

/// A P-256 key, and its public JWK.
struct Key {
    pair: EcdsaKeyPair,
    jwk: Jwk,
}

impl Key {
    fn new() -> Self {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8.as_ref(),
            &SystemRandom::new(),
        )
        .unwrap();
        let jwk = Jwk::from_point(pair.public_key().as_ref()).unwrap();
        Self { pair, jwk }
    }

    fn sign(&self, header: &Value, payload: &Value) -> String {
        jws::sign(&self.pair, header, payload)
    }
}

/// Replaces one base64url character of `jws`'s part `index` (0, 1 or 2) in its middle, keeping
/// it decodable.
fn flip(jws: &str, index: usize) -> String {
    let mut parts: Vec<String> = jws.split('.').map(str::to_owned).collect();
    let part = &mut parts[index];
    let at = part.len() / 2;
    let c = if &part[at..=at] == "A" { "B" } else { "A" };
    part.replace_range(at..=at, c);
    parts.join(".")
}

fn b64(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

// -------------------------------------------------------------------------------------------
// DPoP proofs

#[test]
fn dpop_rfc9449_examples_verify() {
    let vectors = testdata("dpop/rfc9449.json");
    let cases = vectors["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let proof = case["proof"].as_str().unwrap();
        let htm = case["htm"].as_str().unwrap();
        let htu = case["htu"].as_str().unwrap();
        let now = case["now"].as_i64().unwrap();
        let token = case["access_token"].as_str();
        let jkt = case["jkt"].as_str().unwrap();
        let bound = token.map(|token| Bound { token, jkt });
        let check = |proof: &str, method: &str, url: &str, at: i64, bound: Option<Bound<'_>>| {
            Proofs::new(FakeClock::at(at)).check(
                &[proof.as_bytes()],
                &Request {
                    method,
                    url,
                    token: bound,
                },
            )
        };

        // Every case passes at its own time, with its method and URL, and at a resource with its
        // token and thumbprint.
        let proven = check(proof, htm, htu, now, bound).unwrap_or_else(|r| panic!("{name}: {r:?}"));
        assert_eq!(proven.jkt, jkt, "{name}");
        // The proofs' iat is each case's now.
        let iat = now;

        // Each mutation fails with its reason.
        let other_method = if htm == "GET" { "POST" } else { "GET" };
        assert_eq!(
            check(proof, other_method, htu, now, bound),
            Err(dpop::Reason::Htm),
            "{name}"
        );
        let other_url = format!("{htu}/other");
        assert_eq!(
            check(proof, htm, &other_url, now, bound),
            Err(dpop::Reason::Htu),
            "{name}"
        );
        for at in [iat - 61, iat + 61] {
            assert_eq!(
                check(proof, htm, htu, at, bound),
                Err(dpop::Reason::Iat),
                "{name} at {at}"
            );
        }
        for at in [iat - 60, iat + 60] {
            assert!(check(proof, htm, htu, at, bound).is_ok(), "{name} at {at}");
        }
        assert_eq!(
            check(proof, htm, htu, now, None).map(|p| p.jkt),
            Ok(jkt.to_owned()),
            "{name}: without a token, ath and the key aren't compared"
        );
        if let Some(token) = token {
            let other = format!("{token}x");
            let wrong = Bound { token: &other, jkt };
            assert_eq!(
                check(proof, htm, htu, now, Some(wrong)),
                Err(dpop::Reason::Ath),
                "{name}"
            );
            let other_jkt = Bound {
                token,
                jkt: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            };
            assert_eq!(
                check(proof, htm, htu, now, Some(other_jkt)),
                Err(dpop::Reason::Key),
                "{name}"
            );
        }
        assert_eq!(
            check(&flip(proof, 2), htm, htu, now, bound),
            Err(dpop::Reason::Signature),
            "{name}"
        );
        // The same proof twice through one replay set.
        let proofs = Proofs::new(FakeClock::at(now));
        let request = Request {
            method: htm,
            url: htu,
            token: bound,
        };
        assert!(proofs.check(&[proof.as_bytes()], &request).is_ok());
        assert_eq!(
            proofs.check(&[proof.as_bytes()], &request),
            Err(dpop::Reason::Replayed),
            "{name}"
        );
    }
}

/// A proof's parts, each changeable: the header and the payload.
fn proof_parts(
    key: &Key,
    method: &str,
    url: &str,
    iat: i64,
    token: Option<&str>,
) -> (Value, Value) {
    let header = json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": key.jwk.to_value()});
    let mut payload = json!({"jti": new_jti(), "htm": method, "htu": url, "iat": iat});
    if let Some(token) = token {
        payload["ath"] = ath(token).into();
    }
    (header, payload)
}

#[test]
fn dpop_proofs_are_checked() {
    const URL: &str = "https://localhost:8444/api/v1/sessions";
    const TOKEN: &str = "v4.public.a-token";
    let key = Key::new();
    let jkt = key.jwk.thumbprint();
    let clock = FakeClock::at(T0);
    let proofs = Proofs::new(clock.clone());
    let bound = Bound {
        token: TOKEN,
        jkt: &jkt,
    };
    let at_resource = Request {
        method: "GET",
        url: URL,
        token: Some(bound),
    };
    let check = |values: &[&str], request: &Request<'_>| {
        let values: Vec<&[u8]> = values.iter().map(|v| v.as_bytes()).collect();
        proofs.check(&values, request)
    };
    let good = |key: &Key| {
        let (h, p) = proof_parts(key, "GET", URL, T0, Some(TOKEN));
        key.sign(&h, &p)
    };

    // A good proof passes, and gives its key.
    let proven = check(&[&good(&key)], &at_resource).unwrap();
    assert_eq!(
        (proven.jwk, proven.jkt.as_str()),
        (key.jwk.clone(), jkt.as_str())
    );
    assert_eq!(proven.jti.len(), 22);

    // Every reason, in the table's order: each proof below fails its check and every check
    // after it that it can, and gets the first.
    let other = Key::new();
    let stale = T0 - 3600;
    // A payload that fails 5 (no ath at a resource) and everything after.
    let late = |key: &Key| {
        let (h, mut p) = proof_parts(key, "POST", "https://evil.example/x", stale, None);
        p["jti"] = "dup".into();
        (h, p)
    };
    // 1. missing: no header, or two.
    assert_eq!(check(&[], &at_resource), Err(dpop::Reason::Missing));
    assert_eq!(
        check(&[&good(&key), &good(&key)], &at_resource),
        Err(dpop::Reason::Missing)
    );
    // 2. malformed.
    for bad in [
        "",
        "a.b",
        "a.b.c.d",
        "not a jws",
        "e30.e30.",
        "W10.e30.AAAA",
    ] {
        assert_eq!(
            check(&[bad], &at_resource),
            Err(dpop::Reason::Malformed),
            "{bad:?}"
        );
    }
    assert_eq!(
        proofs.check(&[b"\xff\xfe.e30.e30"], &at_resource),
        Err(dpop::Reason::Malformed)
    );
    // 3. header, with a payload that fails everything after.
    let (h, p) = late(&key);
    for (member, value) in [
        ("typ", json!("JWT")),
        ("typ", Value::Null),
        ("alg", json!("ES384")),
        ("alg", json!("none")),
        ("crit", json!(["exp"])),
        ("jwk", json!({"kty": "EC", "crv": "P-256"})),
        ("jwk", {
            let mut d = key.jwk.to_value();
            d["d"] = "AAAA".into();
            d
        }),
        ("jwk", Value::Null),
    ] {
        let mut h = h.clone();
        if value.is_null() {
            h.as_object_mut().unwrap().remove(member);
        } else {
            h[member] = value.clone();
        }
        assert_eq!(
            check(&[&key.sign(&h, &p)], &at_resource),
            Err(dpop::Reason::Header),
            "{member}: {value}"
        );
    }
    // 4. signature: another key's, or a changed payload.
    let (mut h, p) = late(&key);
    h["jwk"] = other.jwk.to_value();
    assert_eq!(
        check(&[&key.sign(&h, &p)], &at_resource),
        Err(dpop::Reason::Signature)
    );
    let (h, mut p) = late(&key);
    let proof = key.sign(&h, &p);
    p["htm"] = "GET".into();
    let mut parts: Vec<String> = proof.split('.').map(str::to_owned).collect();
    parts[1] = b64(&p);
    assert_eq!(
        check(&[&parts.join(".")], &at_resource),
        Err(dpop::Reason::Signature)
    );
    // 5. claims: each member missing or of the wrong type, and no ath at a resource.
    let (h, p) = late(&key);
    assert_eq!(
        check(&[&key.sign(&h, &p)], &at_resource),
        Err(dpop::Reason::Claims)
    );
    let (h, p) = proof_parts(&key, "GET", URL, T0, Some(TOKEN));
    for (member, value) in [
        ("jti", Value::Null),
        ("jti", json!("")),
        ("jti", json!("x".repeat(129))),
        ("jti", json!(7)),
        ("htm", Value::Null),
        ("htm", json!(["GET"])),
        ("htu", Value::Null),
        ("htu", json!(1)),
        ("iat", Value::Null),
        ("iat", json!(T0 as f64 + 0.5)),
        ("iat", json!(T0.to_string())),
        ("ath", Value::Null),
        ("ath", json!(1)),
    ] {
        let mut p = p.clone();
        if value.is_null() {
            p.as_object_mut().unwrap().remove(member);
        } else {
            p[member] = value.clone();
        }
        assert_eq!(
            check(&[&key.sign(&h, &p)], &at_resource),
            Err(dpop::Reason::Claims),
            "{member}: {value}"
        );
    }
    // A jti of 128 bytes is fine; ath isn't needed at the token endpoint, and is ignored there.
    let mut long = p.clone();
    long["jti"] = "x".repeat(128).into();
    assert!(check(&[&key.sign(&h, &long)], &at_resource).is_ok());
    let token_endpoint = Request {
        method: "POST",
        url: "https://localhost:8444/oauth/token",
        token: None,
    };
    let (th, mut tp) = proof_parts(&key, "POST", token_endpoint.url, T0, None);
    assert!(check(&[&key.sign(&th, &tp)], &token_endpoint).is_ok());
    tp["jti"] = new_jti().into();
    tp["ath"] = "not even a hash".into();
    assert!(check(&[&key.sign(&th, &tp)], &token_endpoint).is_ok());
    // 6. htm, with the URL, the time, ath and the key wrong too.
    let wrong_after = |method: &str, url: &str, iat: i64| {
        let (h, mut p) = proof_parts(&other, method, url, iat, Some("another token"));
        p["jti"] = "dup".into();
        other.sign(&h, &p)
    };
    assert_eq!(
        check(
            &[&wrong_after("POST", "https://evil.example/", stale)],
            &at_resource
        ),
        Err(dpop::Reason::Htm)
    );
    assert_eq!(
        check(&[&wrong_after("get", URL, T0)], &at_resource),
        Err(dpop::Reason::Htm),
        "htm is case-sensitive"
    );
    // 7. htu.
    assert_eq!(
        check(
            &[&wrong_after("GET", "https://evil.example/", stale)],
            &at_resource
        ),
        Err(dpop::Reason::Htu)
    );
    // 8. iat.
    assert_eq!(
        check(&[&wrong_after("GET", URL, stale)], &at_resource),
        Err(dpop::Reason::Iat)
    );
    // 9. ath.
    assert_eq!(
        check(&[&wrong_after("GET", URL, T0)], &at_resource),
        Err(dpop::Reason::Ath)
    );
    // 10. key: the token is bound to another key.
    let (h, mut p) = proof_parts(&other, "GET", URL, T0, Some(TOKEN));
    p["jti"] = "dup".into();
    assert_eq!(
        check(&[&other.sign(&h, &p)], &at_resource),
        Err(dpop::Reason::Key)
    );
    // 11. replayed: the same jti by the same key, once every other check passed.
    let (h, mut p) = proof_parts(&key, "GET", URL, T0, Some(TOKEN));
    p["jti"] = "dup".into();
    assert!(check(&[&key.sign(&h, &p)], &at_resource).is_ok());
    assert_eq!(
        check(&[&key.sign(&h, &p)], &at_resource),
        Err(dpop::Reason::Replayed)
    );
    // A refused proof wasn't remembered: the earlier `dup`s by the other key never got that far,
    // and the same jti by another key passes, since the set is keyed by thumbprint and jti.
    let (h, mut p) = proof_parts(&other, "GET", URL, T0, Some(TOKEN));
    p["jti"] = "dup".into();
    let other_bound = other.jwk.thumbprint();
    let for_other = Request {
        token: Some(Bound {
            token: TOKEN,
            jkt: &other_bound,
        }),
        ..at_resource
    };
    assert!(check(&[&other.sign(&h, &p)], &for_other).is_ok());

    // Padding in a part, and a proof over 8,192 bytes, are malformed.
    let proof = good(&key);
    let mut parts: Vec<String> = proof.split('.').map(str::to_owned).collect();
    let padded = [
        format!("{}=", parts[0]),
        format!("{}==", parts[1]),
        format!("{}=", parts[2]),
    ];
    for (i, p) in padded.iter().enumerate() {
        let mut changed = parts.clone();
        changed[i] = p.clone();
        assert_eq!(
            check(&[&changed.join(".")], &at_resource),
            Err(dpop::Reason::Malformed),
            "{i}"
        );
    }
    let (h, mut p) = proof_parts(&key, "GET", URL, T0, Some(TOKEN));
    p["pad"] = "x".repeat(8192).into();
    let big = key.sign(&h, &p);
    assert!(big.len() > jws::MAX_JWS_LEN);
    assert_eq!(check(&[&big], &at_resource), Err(dpop::Reason::Malformed));
    // A JSON payload that isn't an object is malformed too.
    parts[1] = b64(&json!([1]));
    assert_eq!(
        check(&[&parts.join(".")], &at_resource),
        Err(dpop::Reason::Malformed)
    );

    // htu: parsed and compared without the query and the fragment.
    let at = |url: &str, htu: &str| {
        let (h, p) = proof_parts(&key, "GET", htu, T0, None);
        check(
            &[&key.sign(&h, &p)],
            &Request {
                method: "GET",
                url,
                token: None,
            },
        )
        .map(drop)
    };
    assert_eq!(at("https://localhost/x", "HTTPS://LOCALHOST:443/x"), Ok(()));
    assert_eq!(
        at("https://localhost:8444/x", "https://localhost:8444/x?a=1#f"),
        Ok(())
    );
    assert_eq!(
        at("https://localhost:8444/x?b=2", "https://localhost:8444/x"),
        Ok(())
    );
    assert_eq!(
        at("https://localhost:8444/x", "https://localhost:8445/x"),
        Err(dpop::Reason::Htu)
    );
    assert_eq!(
        at("https://localhost:8444/x", "https://localhost:8444/y"),
        Err(dpop::Reason::Htu)
    );
    assert_eq!(
        at("https://localhost:8444/x", "http://localhost:8444/x"),
        Err(dpop::Reason::Htu)
    );
    assert_eq!(
        at("https://localhost:8444/x", "not a url"),
        Err(dpop::Reason::Htu)
    );

    // iat: ±60 s passes, ±61 s fails; the extremes fail without overflowing.
    for iat in [i64::MIN, i64::MAX] {
        let (h, p) = proof_parts(&key, "GET", URL, iat, Some(TOKEN));
        assert_eq!(
            check(&[&key.sign(&h, &p)], &at_resource),
            Err(dpop::Reason::Iat)
        );
    }
    for (offset, ok) in [(60, true), (-60, true), (61, false), (-61, false)] {
        let (h, p) = proof_parts(&key, "GET", URL, T0 + offset, Some(TOKEN));
        let result = check(&[&key.sign(&h, &p)], &at_resource);
        assert_eq!(result.is_ok(), ok, "{offset}: {result:?}");
        if !ok {
            assert_eq!(result, Err(dpop::Reason::Iat));
        }
    }

    // The replay set forgets a proof once its iat + 60 s has passed, and not before: by then it
    // fails iat.
    let (h, p) = proof_parts(&key, "GET", URL, T0, Some(TOKEN));
    let kept = key.sign(&h, &p);
    assert!(check(&[&kept], &at_resource).is_ok());
    clock.set(T0 + 60);
    proofs.tidy();
    assert_eq!(
        check(&[&kept], &at_resource),
        Err(dpop::Reason::Replayed),
        "kept until iat + 60"
    );
    clock.set(T0 + 61);
    assert_eq!(check(&[&kept], &at_resource), Err(dpop::Reason::Iat));
    clock.set(T0 + 200);
    proofs.tidy();
    assert_eq!(proofs.remembered(), 0);
}

// -------------------------------------------------------------------------------------------
// Client assertions

const ENDPOINT: &str = "https://localhost:8444/oauth/token";

fn assertion_claims(name: &str, now: i64) -> Value {
    json!({"iss": name, "sub": name, "aud": ENDPOINT, "iat": now, "exp": now + 60, "jti": new_jti()})
}

#[test]
fn client_assertions_are_checked() {
    let ci = Key::new();
    let other = Key::new();
    let clock = FakeClock::at(T0);
    let assertions = Assertions::new(clock.clone());
    let header = json!({"alg": "ES256", "typ": "JWT"});
    let lookup = |iss: &str| {
        (iss == "ci").then(|| Client {
            id: "sp-ci".to_owned(),
            jwk: ci.jwk.clone(),
            principal: 7,
        })
    };
    fn input(assertion: &str) -> Input<'_> {
        Input {
            assertion_type: Some(ASSERTION_TYPE),
            assertion: Some(assertion).filter(|a| !a.is_empty()),
            client_id: None,
            endpoint: ENDPOINT,
        }
    }
    let reason = |input: &Input<'_>| assertions.check(input, lookup).map_err(|r| r.reason);
    let signed = |key: &Key, claims: &Value| key.sign(&header, claims);

    // A good assertion passes.
    let claims = assertion_claims("ci", T0);
    let verified = assertions
        .check(&input(&signed(&ci, &claims)), lookup)
        .unwrap();
    assert_eq!(
        (verified.name.as_str(), verified.principal, verified.exp),
        ("ci", 7, T0 + 60)
    );
    assert_eq!(verified.jti, claims["jti"].as_str().unwrap());

    // Every reason, in the table's order: each assertion fails its check and the later ones it
    // can.
    // Claims that fail 5–8: sub differs, aud elsewhere, expired, and a jti seen before.
    let seen_jti = claims["jti"].clone();
    let bad_after = |name: &str| {
        json!({"iss": name, "sub": "x", "aud": "https://evil.example/", "exp": T0 - 3600,
               "jti": seen_jti})
    };
    // 1. missing.
    for (t, a) in [
        (None, Some("x.y.z")),
        (Some(ASSERTION_TYPE), None),
        (
            Some("urn:ietf:params:oauth:client-assertion-type:saml2-bearer"),
            Some("x.y.z"),
        ),
        (None, None),
    ] {
        let i = Input {
            assertion_type: t,
            assertion: a,
            ..input("")
        };
        assert_eq!(reason(&i), Err(assertion::Reason::Missing), "{t:?}");
    }
    // 2. malformed: not a JWS, another alg, crit.
    for bad in ["", "x", "a.b.c", "e30.e30"] {
        let i = Input {
            assertion: Some(bad),
            ..input("")
        };
        assert_eq!(reason(&i), Err(assertion::Reason::Malformed), "{bad:?}");
    }
    for h in [
        json!({"alg": "ES384"}),
        json!({"alg": "none"}),
        json!({"typ": "JWT"}),
        json!({"alg": "ES256", "crit": ["x"]}),
    ] {
        let a = ci.sign(&h, &bad_after("nobody"));
        assert_eq!(reason(&input(&a)), Err(assertion::Reason::Malformed), "{h}");
    }
    // Other header members are ignored.
    let a = ci.sign(
        &json!({"alg": "ES256", "kid": "k", "typ": "whatever"}),
        &assertion_claims("ci", T0),
    );
    assert!(reason(&input(&a)).is_ok());
    // 3. client: iss names no principal, or isn't a string.
    assert_eq!(
        reason(&input(&signed(&ci, &bad_after("nobody")))),
        Err(assertion::Reason::Client)
    );
    let mut no_iss = bad_after("ci");
    no_iss.as_object_mut().unwrap().remove("iss");
    assert_eq!(
        reason(&input(&signed(&ci, &no_iss))),
        Err(assertion::Reason::Client)
    );
    no_iss["iss"] = json!(["ci"]);
    assert_eq!(
        reason(&input(&signed(&ci, &no_iss))),
        Err(assertion::Reason::Client)
    );
    // 4. signature: another key's, or changed.
    assert_eq!(
        reason(&input(&signed(&other, &bad_after("ci")))),
        Err(assertion::Reason::Signature)
    );
    let good = signed(&ci, &assertion_claims("ci", T0));
    assert_eq!(
        reason(&input(&flip(&good, 2))),
        Err(assertion::Reason::Signature)
    );
    // A refusal after the signature names the principal; before, it doesn't.
    let refused = assertions
        .check(&input(&signed(&ci, &bad_after("ci"))), lookup)
        .unwrap_err();
    assert_eq!(
        (refused.reason, refused.principal.as_deref()),
        (assertion::Reason::Claims, Some("ci"))
    );
    let refused = assertions
        .check(&input(&signed(&other, &bad_after("ci"))), lookup)
        .unwrap_err();
    assert_eq!(refused.principal, None);
    // 5. claims: each member's rule, with aud elsewhere, expired and seen before too.
    let base = || {
        let mut c = bad_after("ci");
        c["sub"] = "ci".into();
        c
    };
    assert!(
        matches!(reason(&input(&signed(&ci, &base()))), Err(r) if r != assertion::Reason::Claims)
    );
    for (member, value) in [
        ("sub", json!("x")),
        ("sub", Value::Null),
        ("aud", Value::Null),
        ("aud", json!(7)),
        ("aud", json!([ENDPOINT, 7])),
        ("exp", Value::Null),
        ("exp", json!((T0 - 3600) as f64 + 0.5)),
        ("exp", json!("1793744100")),
        ("exp", json!(T0 + 301)),
        ("jti", Value::Null),
        ("jti", json!("")),
        ("jti", json!("j".repeat(129))),
        ("jti", json!(5)),
        ("iat", json!(T0 + 61)),
        ("iat", json!(1.5)),
        ("iat", json!("now")),
        ("nbf", json!(T0 + 61)),
        ("nbf", json!(null)),
    ] {
        let mut c = base();
        if value.is_null() {
            c.as_object_mut().unwrap().remove(member);
            if member == "nbf" {
                c["nbf"] = Value::Null;
            }
        } else {
            c[member] = value.clone();
        }
        assert_eq!(
            reason(&input(&signed(&ci, &c))),
            Err(assertion::Reason::Claims),
            "{member}: {value}"
        );
    }
    let a = signed(&ci, &base());
    let i = Input {
        client_id: Some("other"),
        ..input(&a)
    };
    assert_eq!(reason(&i), Err(assertion::Reason::Claims));
    // 6. audience.
    assert_eq!(
        reason(&input(&signed(&ci, &base()))),
        Err(assertion::Reason::Audience)
    );
    // 7. expired.
    let mut c = base();
    c["aud"] = ENDPOINT.into();
    assert_eq!(
        reason(&input(&signed(&ci, &c))),
        Err(assertion::Reason::Expired)
    );
    // 8. replayed.
    c["exp"] = (T0 + 60).into();
    assert_eq!(
        reason(&input(&signed(&ci, &c))),
        Err(assertion::Reason::Replayed)
    );

    // aud: a string, or an array that contains the URL.
    for (aud, ok) in [
        (json!([ENDPOINT, "https://other.example/"]), true),
        (json!(["https://other.example/", ENDPOINT]), true),
        (json!("HTTPS://LOCALHOST:8444/oauth/token"), true),
        (json!(["https://other.example/"]), false),
        (json!([]), false),
        (json!("https://localhost:8444/oauth/token/"), false),
    ] {
        let mut c = assertion_claims("ci", T0);
        c["aud"] = aud.clone();
        let result = reason(&input(&signed(&ci, &c)));
        if ok {
            assert!(result.is_ok(), "{aud}: {result:?}");
        } else {
            assert_eq!(result, Err(assertion::Reason::Audience), "{aud}");
        }
    }

    // exp: at most now + 300.
    let mut c = assertion_claims("ci", T0);
    c["exp"] = (T0 + 300).into();
    assert!(reason(&input(&signed(&ci, &c))).is_ok());
    c["exp"] = (T0 + 301).into();
    c["jti"] = new_jti().into();
    assert_eq!(
        reason(&input(&signed(&ci, &c))),
        Err(assertion::Reason::Claims)
    );
    // iat and nbf: at most 60 s ahead; optional.
    let mut c = assertion_claims("ci", T0);
    c["iat"] = (T0 + 60).into();
    c["nbf"] = (T0 + 60).into();
    assert!(reason(&input(&signed(&ci, &c))).is_ok());
    let mut c = assertion_claims("ci", T0);
    c.as_object_mut().unwrap().remove("iat");
    assert!(reason(&input(&signed(&ci, &c))).is_ok());

    // Expiry: now = exp + 59 passes, exp + 60 fails.
    let c = assertion_claims("ci", T0);
    let at_59 = signed(&ci, &c);
    let mut c2 = assertion_claims("ci", T0);
    c2["exp"] = c["exp"].clone();
    let at_60 = signed(&ci, &c2);
    clock.set(T0 + 60 + 59);
    assert!(reason(&input(&at_59)).is_ok());
    clock.set(T0 + 60 + 60);
    assert_eq!(reason(&input(&at_60)), Err(assertion::Reason::Expired));
    clock.set(T0);

    // client_id: equal to iss passes, another fails.
    let a = signed(&ci, &assertion_claims("ci", T0));
    let i = Input {
        client_id: Some("ci"),
        ..input(&a)
    };
    assert!(reason(&i).is_ok());
    let a = signed(&ci, &assertion_claims("ci", T0));
    let i = Input {
        client_id: Some("cj"),
        ..input(&a)
    };
    assert_eq!(reason(&i), Err(assertion::Reason::Claims));

    // A replay after the entry's exp + 60 is refused as expired, not accepted; the tidy tick
    // forgets the entry then, and not before.
    let c = assertion_claims("ci", T0);
    let once = signed(&ci, &c);
    assert!(reason(&input(&once)).is_ok());
    assert_eq!(reason(&input(&once)), Err(assertion::Reason::Replayed));
    let remembered = assertions.remembered();
    clock.set(T0 + 60 + 59);
    assertions.tidy();
    assert_eq!(assertions.remembered(), remembered);
    assert_eq!(reason(&input(&once)), Err(assertion::Reason::Replayed));
    clock.set(T0 + 60 + 60);
    assertions.tidy();
    assert_eq!(reason(&input(&once)), Err(assertion::Reason::Expired));
    clock.set(T0 + 3600);
    assertions.tidy();
    assert_eq!(assertions.remembered(), 0);
}

// -------------------------------------------------------------------------------------------
// Access tokens

const EDGE: &str = "e-0123456789abcdef01234567";
const SP: &str = "sp-0123456789abcdef01234567";
const JKT: &str = "0ZcOCORZNYy-DWpqq30jZyJGHTN0d2HglBV3uiguA4I";

fn token_claims(sub: &str, iat: i64) -> Value {
    json!({"aud": EDGE, "sub": sub, "jti": new_jti(), "iat": crate::store::rfc3339(iat),
           "exp": crate::store::rfc3339(iat + 600), "cnf": {"jkt": JKT}})
}

#[test]
fn access_tokens_are_checked() {
    let clock = FakeClock::at(T0);
    let login = AccessTokens::new(
        Arc::new(crate::shared::Memory::default()),
        clock.clone(),
        EDGE,
        false,
    );
    let dev = AccessTokens::new(
        Arc::new(crate::shared::Memory::default()),
        clock.clone(),
        EDGE,
        true,
    );
    let auth = |token: &str| format!("DPoP {token}");
    let check = |tokens: &AccessTokens, values: &[&str]| {
        let values: Vec<&[u8]> = values.iter().map(|v| v.as_bytes()).collect();
        tokens
            .check(&values)
            .map(|c| (c.sub, c.jti, c.jkt, c.expires_at))
    };
    let reason =
        |tokens: &AccessTokens, values: &[&str]| check(tokens, values).map_err(|r| r.reason);

    // A minted token verifies, with its claims.
    let minted = login.mint(SP, JKT);
    assert!(minted.token.len() <= access::MAX_ACCESS_TOKEN_LEN);
    let claims = access::claims_unverified(&minted.token);
    assert_eq!(
        claims,
        json!({"aud": EDGE, "sub": SP, "jti": minted.jti, "iat": crate::store::rfc3339(T0),
               "exp": crate::store::rfc3339(T0 + 600), "cnf": {"jkt": JKT}})
    );
    assert_eq!(minted.jti.len(), 22);
    assert_eq!(minted.expires_at, T0 + ACCESS_TOKEN_TTL_S);
    assert_eq!(
        check(&login, &[&auth(&minted.token)]),
        Ok((SP.to_owned(), minted.jti.clone(), JKT.to_owned(), T0 + 600))
    );
    // The scheme's case doesn't matter, and the token is exactly what follows the space.
    let lower = format!("dpop {}", minted.token.as_str());
    let values: Vec<&[u8]> = vec![lower.as_bytes()];
    assert_eq!(login.check(&values).unwrap().token, minted.token.as_str());
    let dev_minted = dev.mint("dev", JKT);
    assert_eq!(check(&dev, &[&auth(&dev_minted.token)]).unwrap().0, "dev");

    // Check 1: exactly one Authorization.
    assert_eq!(reason(&login, &[]), Err(access::Reason::Missing));
    assert_eq!(
        reason(&login, &[&auth(&minted.token), &auth(&minted.token)]),
        Err(access::Reason::Missing)
    );
    // Check 2: the scheme.
    for bad in [
        format!("Bearer {}", minted.token.as_str()),
        minted.token.to_string(),
        format!("DPoP\t{}", minted.token.as_str()),
        format!("DPoP{}", minted.token.as_str()),
        "DPoP".to_owned(),
        format!("DPoP-x {}", minted.token.as_str()),
        "DPé".to_owned(),
    ] {
        assert_eq!(
            reason(&login, &[&bad]),
            Err(access::Reason::Scheme),
            "{bad}"
        );
    }
    assert!(access::Reason::Scheme.no_token() && access::Reason::Missing.no_token());
    assert!(!access::Reason::Malformed.no_token());
    // Check 3: the form.
    let footer = format!("{}.e30", minted.token.as_str());
    let long = format!("v4.public.{}", "A".repeat(4100));
    for bad in [
        "garbage",
        "v4.local.AAAA",
        "v4.public.",
        "v4.public.AAAA",
        "v4.public.!!!",
        footer.as_str(),
        long.as_str(),
        "DPoP x",
        " v4.public.AAAA",
    ] {
        assert_eq!(
            reason(&login, &[&auth(bad)]),
            Err(access::Reason::Malformed),
            "{bad}"
        );
    }
    // Check 4: the signature: a changed token, another edge's, and a ticket.
    let changed = flip(&minted.token, 2);
    assert_eq!(
        reason(&login, &[&auth(&changed)]),
        Err(access::Reason::Signature)
    );
    assert_eq!(
        reason(&login, &[&auth(&dev_minted.token)]),
        Err(access::Reason::Signature)
    );
    let tickets = crate::ticket::Tickets::new(clock.clone(), false);
    let ticket = tickets.sign_claims(&token_claims(SP, T0));
    assert_eq!(
        reason(&login, &[&auth(&ticket)]),
        Err(access::Reason::Signature)
    );
    // A token signed with tickets' implicit assertion by the access key isn't one either.
    // (The access key signs with its own: a ticket key never verifies an access token.)
    // Check 5: the claims.
    let signed = |c: &Value| auth(&login.sign_claims(c));
    for (member, value) in [
        ("aud", Value::Null),
        ("sub", json!("dev")),
        ("sub", json!("u-0123456789abcdef01234567")),
        ("sub", json!("sp-0123")),
        ("jti", json!("short")),
        ("jti", json!(7)),
        ("iat", json!(T0)),
        ("iat", json!("2026-11-03 22:15:00Z")),
        ("exp", json!(crate::store::rfc3339(T0 + 601))),
        ("exp", json!(crate::store::rfc3339(T0))),
        ("iat", json!(crate::store::rfc3339(T0 + 6))),
        ("cnf", json!({"jkt": "short"})),
        ("cnf", json!({"jkt": JKT, "x": 1})),
        ("cnf", json!({"jwk": {}})),
        ("cnf", json!(JKT)),
        ("extra", json!(1)),
    ] {
        let mut c = token_claims(SP, T0);
        if value.is_null() {
            c.as_object_mut().unwrap().remove(member);
        } else {
            c[member] = value.clone();
        }
        if member == "iat"
            && value
                .as_str()
                .is_some_and(|s| s.ends_with('Z') && !s.contains(' '))
        {
            // An iat 6 s ahead, with its exp 600 s after it.
            c["exp"] = json!(crate::store::rfc3339(T0 + 606));
        }
        assert_eq!(
            reason(&login, &[&signed(&c)]),
            Err(access::Reason::Claims),
            "{member}: {value}"
        );
    }
    assert_eq!(
        reason(&login, &[&auth(&login.sign_claims(&json!([1])))]),
        Err(access::Reason::Claims)
    );
    // dev's sub only in --dev, a principal's only in login mode.
    let dev_signed = auth(&dev.sign_claims(&token_claims(SP, T0)));
    assert_eq!(reason(&dev, &[&dev_signed]), Err(access::Reason::Claims));
    let mut c = token_claims("dev", T0);
    assert!(reason(&dev, &[&auth(&dev.sign_claims(&c))]).is_ok());
    c["iat"] = json!(crate::store::rfc3339(T0 + 5));
    c["exp"] = json!(crate::store::rfc3339(T0 + 605));
    assert!(
        reason(&dev, &[&auth(&dev.sign_claims(&c))]).is_ok(),
        "iat 5 s ahead"
    );
    // Check 6: expired, with sub known; check 7: another edge.
    let mut c = token_claims(SP, T0 - 600);
    let expired = login
        .check(&[signed(&c).as_bytes()])
        .map(|c| c.sub)
        .unwrap_err();
    assert_eq!(
        (expired.reason, expired.sub.as_deref()),
        (access::Reason::Expired, Some(SP))
    );
    c = token_claims(SP, T0);
    c["aud"] = "e-ffffffffffffffffffffffff".into();
    assert_eq!(
        reason(&login, &[&signed(&c)]),
        Err(access::Reason::Audience)
    );
    // In order: an expired token for another edge is expired.
    c = token_claims(SP, T0 - 600);
    c["aud"] = "e-ffffffffffffffffffffffff".into();
    assert_eq!(reason(&login, &[&signed(&c)]), Err(access::Reason::Expired));

    // At exp it is expired, and a second before it isn't.
    clock.set(T0 + 599);
    assert!(reason(&login, &[&auth(&minted.token)]).is_ok());
    clock.set(T0 + 600);
    assert_eq!(
        reason(&login, &[&auth(&minted.token)]),
        Err(access::Reason::Expired)
    );

    // After 3,600 s new tokens use a new key; a token from just before the rotation verifies for
    // its remaining life, and the old key is gone 600 s after the rotation.
    let clock = FakeClock::at(T0);
    let tokens = AccessTokens::new(
        Arc::new(crate::shared::Memory::default()),
        clock.clone(),
        EDGE,
        false,
    );
    clock.set(T0 + ACCESS_KEY_ROTATION_S - 1);
    let before = tokens.mint(SP, JKT);
    let before_too = tokens.mint(SP, JKT);
    clock.set(T0 + ACCESS_KEY_ROTATION_S);
    let after = tokens.mint(SP, JKT);
    let reason = |values: &[&str]| {
        let values: Vec<&[u8]> = values.iter().map(|v| v.as_bytes()).collect();
        tokens.check(&values).map(drop).map_err(|r| r.reason)
    };
    assert!(reason(&[&auth(&after.token)]).is_ok());
    assert!(reason(&[&auth(&before.token)]).is_ok());
    // The old key doesn't verify the new token: the keys differ.
    let old_only = AccessTokens::new(
        Arc::new(crate::shared::Memory::default()),
        FakeClock::at(T0),
        EDGE,
        false,
    );
    assert_eq!(
        old_only
            .check(&[auth(&after.token).as_bytes()])
            .map(drop)
            .map_err(|r| r.reason),
        Err(access::Reason::Signature)
    );
    clock.set(T0 + ACCESS_KEY_ROTATION_S + ACCESS_TOKEN_TTL_S - 2);
    assert!(reason(&[&auth(&before_too.token)]).is_ok());
    clock.set(T0 + ACCESS_KEY_ROTATION_S + ACCESS_TOKEN_TTL_S);
    tokens.tidy();
    assert_eq!(
        reason(&[&auth(&before_too.token)]),
        Err(access::Reason::Signature)
    );
    assert!(reason(&[&auth(&after.token)]).is_err(), "expired by now");
}

// -------------------------------------------------------------------------------------------
// The client's side

#[test]
fn client_keys_sign_what_the_checks_accept() {
    let der = ClientKey::generate_pkcs8();
    let pem = pkcs8_pem(&der);
    assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----\n"));
    assert!(pem.ends_with("-----END PRIVATE KEY-----\n"));
    assert!(pem.lines().all(|l| l.len() <= 64));
    let key = ClientKey::from_pem(pem.as_bytes()).unwrap();
    assert_eq!(key.jwk(), ClientKey::from_pkcs8(&der).unwrap().jwk());
    assert!(ClientKey::from_pem(b"not a key").is_err());
    assert!(ClientKey::from_pkcs8(b"not a key").is_err());

    let clock = FakeClock::at(T0);
    let oauth = Oauth::new(clock.clone(), EDGE, false);
    let assertion = key.assertion("ci", ENDPOINT, T0);
    let verified = oauth
        .assertions
        .check(
            &Input {
                assertion_type: Some(ASSERTION_TYPE),
                assertion: Some(&assertion),
                client_id: Some("ci"),
                endpoint: ENDPOINT,
            },
            |iss| {
                (iss == "ci").then(|| Client {
                    id: SP.to_owned(),
                    jwk: key.jwk().clone(),
                    principal: (),
                })
            },
        )
        .unwrap();
    assert_eq!(verified.exp, T0 + 60);
    assert_eq!(verified.jti.len(), 22);
    let proof = key.proof("POST", ENDPOINT, None, T0);
    let proven = oauth
        .proofs
        .check(
            &[proof.as_bytes()],
            &Request {
                method: "POST",
                url: ENDPOINT,
                token: None,
            },
        )
        .unwrap();
    assert_eq!(&proven.jwk, key.jwk());
    let minted = oauth.tokens.mint(SP, &proven.jkt);
    let header = format!("DPoP {}", minted.token.as_str());
    let checked = oauth.tokens.check(&[header.as_bytes()]).unwrap();
    let url = "https://localhost:8444/api/v1/sessions";
    let proof = key.proof("GET", url, Some(checked.token), T0);
    oauth
        .proofs
        .check(
            &[proof.as_bytes()],
            &Request {
                method: "GET",
                url,
                token: Some(Bound {
                    token: checked.token,
                    jkt: &checked.jkt,
                }),
            },
        )
        .unwrap();
    oauth.tidy();
}

/// A proof or a client assertion whose use the store can't record is refused with that reason,
/// never as replayed: `store_away` while the store is away or was
/// busy past its timeout, when the same one may pass a
/// moment later; `unrecorded` when it failed otherwise. Nothing was recorded, so the same one passes once the
/// store is back, and then only once.
#[test]
fn a_use_the_store_cant_record_is_refused_as_that_not_as_a_replay() {
    use crate::shared::{Fault, Faulty};
    const URL: &str = "https://localhost:8444/api/v1/sessions";
    let clock = FakeClock::at(T0);
    let shared = Arc::new(Faulty::default());
    let proofs = Proofs::on(shared.clone(), clock.clone());
    let assertions = Assertions::on(shared.clone(), clock.clone());
    let key = Key::new();
    let (h, p) = proof_parts(&key, "GET", URL, T0, None);
    let proof = key.sign(&h, &p);
    let request = Request {
        method: "GET",
        url: URL,
        token: None,
    };
    let check = || proofs.check(&[proof.as_bytes()], &request).map(|_| ());
    let assertion = key.sign(
        &json!({"alg": "ES256", "typ": "JWT"}),
        &assertion_claims("ci", T0),
    );
    let input = Input {
        assertion_type: Some(ASSERTION_TYPE),
        assertion: Some(&assertion),
        client_id: None,
        endpoint: ENDPOINT,
    };
    let lookup = |_: &str| {
        Some(Client {
            id: "sp-ci".to_owned(),
            jwk: key.jwk.clone(),
            principal: 7,
        })
    };
    let assert_ = || {
        assertions
            .check(&input, lookup)
            .map(|_| ())
            .map_err(|r| r.reason)
    };
    for (fault, proof_why, assertion_why) in [
        (
            Fault::Away,
            dpop::Reason::StoreAway,
            assertion::Reason::StoreAway,
        ),
        (
            Fault::Busy,
            dpop::Reason::StoreAway,
            assertion::Reason::StoreAway,
        ),
        (
            Fault::Other,
            dpop::Reason::Unrecorded,
            assertion::Reason::Unrecorded,
        ),
    ] {
        shared.fail(Some(fault));
        assert_eq!(check(), Err(proof_why), "{fault:?}");
        assert_eq!(assert_(), Err(assertion_why), "{fault:?}");
    }
    assert_eq!(
        (
            dpop::Reason::StoreAway.as_str(),
            assertion::Reason::StoreAway.as_str()
        ),
        ("store_away", "store_away")
    );
    shared.fail(None);
    assert_eq!(check(), Ok(()));
    assert_eq!(check(), Err(dpop::Reason::Replayed));
    assert_eq!(assert_(), Ok(()));
    assert_eq!(assert_(), Err(assertion::Reason::Replayed));
}
