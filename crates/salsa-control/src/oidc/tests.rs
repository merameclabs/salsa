//! The OIDC client against a fake IdP: discovery, a JWKS of fixed RSA test keys
//! (`testdata/`), and a token endpoint whose answer each test sets.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};

use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::json;

use super::http::Response;
use super::*;

const ISSUER: &str = "https://idp.example/dex";
const CLIENT: &str = "salsa";
const REDIRECT: &str = "https://localhost:8444/auth/oidc/callback";
/// The fake clock's start.
const T0: i64 = 1_800_000_000;

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl FakeClock {
    fn advance(&self, s: i64) {
        self.0.fetch_add(s, Ordering::Relaxed);
    }
}

/// The fake IdP's state: what it serves, and what it was asked.
struct Idp {
    discovery: Mutex<Value>,
    jwks: Mutex<Value>,
    token: Mutex<(u16, Value)>,
    /// Every URL fetched, and every token request's form and Authorization header.
    gets: Mutex<Vec<String>>,
    posts: Mutex<Vec<(String, String)>>,
}

struct FakeHttp(Arc<Idp>);

impl Http for FakeHttp {
    fn send(
        &self,
        request: Request,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Response, String>> + Send + '_>> {
        let idp = self.0.clone();
        Box::pin(async move {
            let url = request.url.to_string();
            let (status, body) = match request.post {
                Some(form) => {
                    idp.posts.lock().unwrap().push((
                        form.body.as_str().to_owned(),
                        form.authorization.as_str().to_owned(),
                    ));
                    idp.token.lock().unwrap().clone()
                }
                None => {
                    idp.gets.lock().unwrap().push(url.clone());
                    match url.as_str() {
                        "https://idp.example/dex/.well-known/openid-configuration" => {
                            (200, idp.discovery.lock().unwrap().clone())
                        }
                        "https://idp.example/dex/keys" => (200, idp.jwks.lock().unwrap().clone()),
                        _ => (404, json!({})),
                    }
                }
            };
            Ok(Response {
                status,
                body: Zeroizing::new(serde_json::to_vec(&body).unwrap()),
            })
        })
    }
}

fn key_pair(which: &str) -> RsaKeyPair {
    let der: &[u8] = match which {
        "a" => include_bytes!("../../testdata/rsa-2048.der"),
        _ => include_bytes!("../../testdata/rsa-2048-b.der"),
    };
    RsaKeyPair::from_der(der).unwrap()
}

fn jwk(kid: Option<&str>, key: &RsaKeyPair) -> Value {
    let c: ring::rsa::PublicKeyComponents<Vec<u8>> = key.public().into();
    let mut jwk = json!({
        "kty": "RSA",
        "use": "sig",
        "alg": "RS256",
        "n": URL_SAFE_NO_PAD.encode(&c.n),
        "e": URL_SAFE_NO_PAD.encode(&c.e),
    });
    if let Some(kid) = kid {
        jwk["kid"] = json!(kid);
    }
    jwk
}

fn discovery_doc() -> Value {
    json!({
        "issuer": ISSUER,
        "authorization_endpoint": "https://idp.example/dex/auth",
        "token_endpoint": "https://idp.example/dex/token",
        "jwks_uri": "https://idp.example/dex/keys",
        "response_types_supported": ["code"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "code_challenge_methods_supported": ["S256", "plain"],
    })
}

fn sign(header: &Value, claims: &Value, key: &RsaKeyPair) -> String {
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(header).unwrap()),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
    );
    let mut sig = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut sig,
    )
    .unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig))
}

struct Env {
    idp: Arc<Idp>,
    clock: Arc<FakeClock>,
    provider: Provider,
}

fn settings() -> Settings {
    Settings {
        issuer: ISSUER.into(),
        client_id: CLIENT.into(),
        client_secret: ClientSecret(Zeroizing::new(b"s3cret:&=x".to_vec())),
        scopes: DEFAULT_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
        extra_roots: Vec::new(),
    }
}

fn env() -> Env {
    let idp = Arc::new(Idp {
        discovery: Mutex::new(discovery_doc()),
        jwks: Mutex::new(json!({"keys": [jwk(Some("k1"), &key_pair("a"))]})),
        token: Mutex::new((500, json!({}))),
        gets: Mutex::default(),
        posts: Mutex::default(),
    });
    let clock = Arc::new(FakeClock(AtomicI64::new(T0)));
    let provider = Provider::new(
        Arc::new(settings()),
        REDIRECT.into(),
        Box::new(FakeHttp(idp.clone())),
        clock.clone(),
    );
    Env {
        idp,
        clock,
        provider,
    }
}

/// A started flow: its id, and the authorization request's parameters.
struct Started {
    id: Zeroizing<String>,
    params: HashMap<String, String>,
}

impl Env {
    async fn start(&self) -> Started {
        let begin = self.provider.begin().await.unwrap();
        let url = Url::parse(&begin.location).unwrap();
        Started {
            id: begin.flow_id,
            params: url.query_pairs().into_owned().collect(),
        }
    }

    fn claims(&self, started: &Started) -> Value {
        json!({
            "iss": ISSUER,
            "sub": "CiQwOGE4Njg0Yi1kYjg4",
            "aud": CLIENT,
            "exp": T0 + 86_400,
            "iat": T0,
            "nonce": started.params["nonce"],
            "email": "alice@example.test",
            "email_verified": true,
            "name": "Alice",
        })
    }

    /// The callback for `started`, with the token endpoint answering `id_token`.
    async fn finish_with(&self, started: &Started, id_token: &str) -> Result<Identity, Failure> {
        *self.idp.token.lock().unwrap() = (
            200,
            json!({"access_token": "at", "token_type": "bearer", "id_token": id_token}),
        );
        self.provider
            .finish(
                Some(&started.id),
                Callback {
                    state: Some(started.params["state"].clone()),
                    code: Some(Zeroizing::new("the-code".into())),
                    ..Callback::default()
                },
            )
            .await
    }

    /// A whole sign-in whose ID token has `header` and `claims` (changed by `change`), signed
    /// with key `a`.
    async fn sign_in(
        &self,
        header: Value,
        change: impl FnOnce(&mut Value),
    ) -> Result<Identity, Failure> {
        let started = self.start().await;
        let mut claims = self.claims(&started);
        change(&mut claims);
        let token = sign(&header, &claims, &key_pair("a"));
        self.finish_with(&started, &token).await
    }
}

fn rs256() -> Value {
    json!({"alg": "RS256", "kid": "k1"})
}

#[test]
fn oidc_pkce_s256_vector() {
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[tokio::test]
async fn oidc_id_token_checks() {
    let env = env();

    // A valid token passes, and the authorization request carries everything.
    let started = env.start().await;
    let p = &started.params;
    assert_eq!(p["response_type"], "code");
    assert_eq!(p["client_id"], CLIENT);
    assert_eq!(p["redirect_uri"], REDIRECT);
    assert_eq!(p["scope"], "openid email profile");
    assert_eq!(p["code_challenge_method"], "S256");
    for name in ["state", "nonce", "code_challenge"] {
        assert_eq!(p[name].len(), 43, "{name}");
    }
    assert_ne!(p["state"], p["nonce"]);
    assert_eq!(started.id.len(), 43);
    let token = sign(&rs256(), &env.claims(&started), &key_pair("a"));
    let identity = env.finish_with(&started, &token).await.unwrap();
    assert_eq!(
        identity,
        Identity {
            issuer: ISSUER.into(),
            subject: "CiQwOGE4Njg0Yi1kYjg4".into(),
            email: Some("alice@example.test".into()),
            email_verified: true,
            name: Some("Alice".into()),
        }
    );
    // The token request: the code, the redirect URI and the flow's verifier, with Basic auth of
    // the form-urlencoded id and secret.
    let (form, auth) = env.idp.posts.lock().unwrap().last().cloned().unwrap();
    let form: HashMap<String, String> = url::form_urlencoded::parse(form.as_bytes())
        .into_owned()
        .collect();
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["code"], "the-code");
    assert_eq!(form["redirect_uri"], REDIRECT);
    assert_eq!(pkce_challenge(&form["code_verifier"]), p["code_challenge"]);
    assert_eq!(
        auth,
        format!("Basic {}", STANDARD.encode("salsa:s3cret%3A%26%3Dx"))
    );

    // A key with no kid, when the JWKS has exactly one key.
    assert!(env.sign_in(json!({"alg": "RS256"}), |_| {}).await.is_ok());

    // Each check fails on its own.
    let check = |result: Result<Identity, Failure>, check: &str| {
        let failure = result.expect_err(check);
        assert_eq!(failure.code, LoginError::Failed, "{check}");
        assert_eq!(
            failure.reason,
            format!("the ID token failed its {check} check")
        );
    };
    for alg in ["none", "HS256", "ES256", "RS512"] {
        check(
            env.sign_in(json!({"alg": alg, "kid": "k1"}), |_| {}).await,
            "alg",
        );
    }
    check(
        env.sign_in(
            json!({"alg": "RS256", "kid": "k1", "crit": ["exp"]}),
            |_| {},
        )
        .await,
        "crit",
    );
    check(
        env.sign_in(json!({"alg": "RS256", "kid": "k9"}), |_| {})
            .await,
        "key",
    );
    // A bad signature: signed with another key under k1's kid.
    let started = env.start().await;
    let token = sign(&rs256(), &env.claims(&started), &key_pair("b"));
    check(env.finish_with(&started, &token).await, "signature");
    // A flipped bit in the payload.
    let started = env.start().await;
    let token = sign(&rs256(), &env.claims(&started), &key_pair("a"));
    let mut parts: Vec<String> = token.split('.').map(str::to_owned).collect();
    let mut payload = URL_SAFE_NO_PAD.decode(&parts[1]).unwrap();
    payload[5] ^= 1;
    parts[1] = URL_SAFE_NO_PAD.encode(payload);
    check(
        env.finish_with(&started, &parts.join(".")).await,
        "signature",
    );
    check(
        env.sign_in(rs256(), |c| c["iss"] = json!("https://idp.example/dex/"))
            .await,
        "iss",
    );
    check(
        env.sign_in(rs256(), |c| c["aud"] = json!("other")).await,
        "aud",
    );
    check(
        env.sign_in(rs256(), |c| c["aud"] = json!(["other"])).await,
        "aud",
    );
    check(
        env.sign_in(rs256(), |c| {
            c.as_object_mut().unwrap().remove("aud");
        })
        .await,
        "aud",
    );
    // An array of more than one audience needs azp.
    check(
        env.sign_in(rs256(), |c| c["aud"] = json!([CLIENT, "other"]))
            .await,
        "azp",
    );
    check(
        env.sign_in(rs256(), |c| {
            c["aud"] = json!([CLIENT, "other"]);
            c["azp"] = json!("other");
        })
        .await,
        "azp",
    );
    assert!(
        env.sign_in(rs256(), |c| {
            c["aud"] = json!([CLIENT, "other"]);
            c["azp"] = json!(CLIENT);
        })
        .await
        .is_ok()
    );
    assert!(
        env.sign_in(rs256(), |c| c["aud"] = json!([CLIENT]))
            .await
            .is_ok()
    );
    // exp: 60 s of skew, no more.
    check(
        env.sign_in(rs256(), |c| c["exp"] = json!(T0 - 60)).await,
        "exp",
    );
    assert!(
        env.sign_in(rs256(), |c| c["exp"] = json!(T0 - 59))
            .await
            .is_ok()
    );
    check(
        env.sign_in(rs256(), |c| c["exp"] = json!("never")).await,
        "exp",
    );
    // iat: present, and at most 60 s ahead.
    check(
        env.sign_in(rs256(), |c| c["iat"] = json!(T0 + 61)).await,
        "iat",
    );
    assert!(
        env.sign_in(rs256(), |c| c["iat"] = json!(T0 + 60))
            .await
            .is_ok()
    );
    check(
        env.sign_in(rs256(), |c| {
            c.as_object_mut().unwrap().remove("iat");
        })
        .await,
        "iat",
    );
    check(
        env.sign_in(rs256(), |c| c["nonce"] = json!("other")).await,
        "nonce",
    );
    check(
        env.sign_in(rs256(), |c| {
            c.as_object_mut().unwrap().remove("nonce");
        })
        .await,
        "nonce",
    );
    check(env.sign_in(rs256(), |c| c["sub"] = json!("")).await, "sub");
    check(env.sign_in(rs256(), |c| c["sub"] = json!(7)).await, "sub");
    check(
        env.sign_in(rs256(), |c| c["sub"] = json!("s".repeat(256)))
            .await,
        "sub",
    );
    check(
        env.sign_in(rs256(), |c| {
            c["email"] = json!(format!("{}@x", "e".repeat(253)))
        })
        .await,
        "email",
    );

    // email_verified counts only as JSON true; name is cut to 128 characters.
    let identity = env
        .sign_in(rs256(), |c| {
            c["email_verified"] = json!("true");
            c["name"] = json!("é".repeat(200));
        })
        .await
        .unwrap();
    assert!(!identity.email_verified);
    assert_eq!(identity.name.unwrap().chars().count(), 128);
    let identity = env
        .sign_in(rs256(), |c| {
            let c = c.as_object_mut().unwrap();
            c.remove("email");
            c.remove("email_verified");
            c.remove("name");
        })
        .await
        .unwrap();
    assert_eq!(
        (identity.email, identity.email_verified, identity.name),
        (None, false, None)
    );

    // The callback's earlier steps: a different state, an IdP error, a foreign iss, and a
    // token endpoint that refuses.
    let started = env.start().await;
    let failure = env
        .provider
        .finish(
            Some(&started.id),
            Callback {
                state: Some("other".into()),
                code: Some(Zeroizing::new("c".into())),
                ..Callback::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(failure.code, LoginError::Expired);
    let started = env.start().await;
    let failure = env
        .provider
        .finish(
            Some(&started.id),
            Callback {
                state: Some(started.params["state"].clone()),
                error: Some("access_denied".into()),
                ..Callback::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(failure.code, LoginError::Denied);
    let started = env.start().await;
    let failure = env
        .provider
        .finish(
            Some(&started.id),
            Callback {
                state: Some(started.params["state"].clone()),
                code: Some(Zeroizing::new("c".into())),
                iss: Some("https://evil.example".into()),
                ..Callback::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(failure.code, LoginError::Failed);
    let started = env.start().await;
    *env.idp.token.lock().unwrap() = (400, json!({"error": "invalid_grant"}));
    let failure = env
        .provider
        .finish(
            Some(&started.id),
            Callback {
                state: Some(started.params["state"].clone()),
                code: Some(Zeroizing::new("c".into())),
                ..Callback::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        failure,
        Failure {
            code: LoginError::Failed,
            reason: "the token endpoint answered HTTP 400 invalid_grant".into()
        }
    );
}

#[tokio::test]
async fn oidc_jwks_refetch_is_rate_limited() {
    let env = env();
    let fetches = |env: &Env| {
        env.idp
            .gets
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.ends_with("/keys"))
            .count()
    };
    assert!(env.sign_in(rs256(), |_| {}).await.is_ok());
    assert_eq!(fetches(&env), 1, "the JWKS comes with discovery");

    // The IdP rotates to key b (k2): a token signed with it is accepted after one fetch.
    *env.idp.jwks.lock().unwrap() = json!({"keys": [jwk(Some("k2"), &key_pair("b"))]});
    env.clock.advance(5);
    let started = env.start().await;
    let token = sign(
        &json!({"alg": "RS256", "kid": "k2"}),
        &env.claims(&started),
        &key_pair("b"),
    );
    assert!(env.finish_with(&started, &token).await.is_ok());
    assert_eq!(fetches(&env), 2);
    // A known key needs no fetch.
    let started = env.start().await;
    let token = sign(
        &json!({"alg": "RS256", "kid": "k2"}),
        &env.claims(&started),
        &key_pair("b"),
    );
    assert!(env.finish_with(&started, &token).await.is_ok());
    assert_eq!(fetches(&env), 2);

    // A second unknown kid within 60 s causes no fetch, though the IdP now has it.
    *env.idp.jwks.lock().unwrap() = json!({"keys": [jwk(Some("k3"), &key_pair("a"))]});
    env.clock.advance(59);
    let k3 = json!({"alg": "RS256", "kid": "k3"});
    let started = env.start().await;
    let token = sign(&k3, &env.claims(&started), &key_pair("a"));
    let failure = env.finish_with(&started, &token).await.unwrap_err();
    assert_eq!(failure.reason, "the ID token failed its key check");
    assert_eq!(fetches(&env), 2);
    // After 60 s, one more fetch finds it.
    env.clock.advance(1);
    let started = env.start().await;
    let token = sign(&k3, &env.claims(&started), &key_pair("a"));
    assert!(env.finish_with(&started, &token).await.is_ok());
    assert_eq!(fetches(&env), 3);

    // Discovery is cached for an hour, then fetched again with the JWKS.
    let discoveries = |env: &Env| {
        env.idp
            .gets
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.ends_with("openid-configuration"))
            .count()
    };
    assert_eq!(discoveries(&env), 1);
    env.clock.advance(3600);
    env.start().await;
    assert_eq!((discoveries(&env), fetches(&env)), (2, 4));
}

#[tokio::test]
async fn oidc_login_flows_are_single_use() {
    let env = env();
    // A flow works once: its replay, with the same state and code, finds no flow.
    let started = env.start().await;
    let token = sign(&rs256(), &env.claims(&started), &key_pair("a"));
    assert!(env.finish_with(&started, &token).await.is_ok());
    let replay = env.finish_with(&started, &token).await.unwrap_err();
    assert_eq!(replay.code, LoginError::Expired);
    assert!(env.provider.flows().is_empty());

    // A failure uses the flow up too: its real callback then finds none.
    let started = env.start().await;
    let token = sign(&rs256(), &env.claims(&started), &key_pair("a"));
    let wrong = env
        .provider
        .finish(
            Some(&started.id),
            Callback {
                state: Some("x".into()),
                ..Callback::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(wrong.code, LoginError::Expired);
    assert_eq!(
        env.finish_with(&started, &token).await.unwrap_err().code,
        LoginError::Expired
    );
    // No flow id at all, or an unknown one.
    for id in [None, Some("x".repeat(43))] {
        let failure = env
            .provider
            .finish(id.as_deref(), Callback::default())
            .await
            .unwrap_err();
        assert_eq!(failure.code, LoginError::Expired);
    }

    // It expires after 10 minutes.
    let started = env.start().await;
    env.clock.advance(599);
    let token = sign(&rs256(), &env.claims(&started), &key_pair("a"));
    assert!(env.finish_with(&started, &token).await.is_ok(), "at 599 s");
    let started = env.start().await;
    env.clock.advance(600);
    let token = sign(&rs256(), &env.claims(&started), &key_pair("a"));
    assert_eq!(
        env.finish_with(&started, &token).await.unwrap_err().code,
        LoginError::Expired,
        "at 600 s"
    );

    // At most 10,000 live flows: the 10,001st start is refused (503), until some expire.
    for _ in 0..MAX_FLOWS {
        env.provider.begin().await.unwrap();
    }
    assert!(matches!(
        env.provider.begin().await,
        Err(BeginError::TooMany)
    ));
    assert_eq!(env.provider.flows().len(), MAX_FLOWS);
    env.clock.advance(FLOW_TTL_S);
    assert!(env.provider.begin().await.is_ok());
    assert_eq!(
        env.provider.flows().len(),
        1,
        "the expired flows were dropped"
    );
}

#[tokio::test]
async fn oidc_discovery_checks() {
    // The real document passes.
    let ok = check_discovery(&serde_json::to_vec(&discovery_doc()).unwrap(), ISSUER).unwrap();
    assert_eq!(ok.token_endpoint.as_str(), "https://idp.example/dex/token");
    let refused = |change: &dyn Fn(&mut Value), mention: &str| {
        let mut doc = discovery_doc();
        change(&mut doc);
        let err = check_discovery(&serde_json::to_vec(&doc).unwrap(), ISSUER).unwrap_err();
        assert!(err.contains(mention), "{mention}: {err}");
    };
    // A different issuer, even by a trailing slash.
    refused(
        &|d| d["issuer"] = json!("https://evil.example/dex"),
        "issuer",
    );
    refused(
        &|d| d["issuer"] = json!("https://idp.example/dex/"),
        "issuer",
    );
    // Non-https endpoints.
    for name in ["authorization_endpoint", "token_endpoint", "jwks_uri"] {
        refused(&|d| d[name] = json!("http://idp.example/x"), name);
        refused(&|d| d[name] = json!("not a url"), name);
    }
    // No RS256, no code, no S256.
    refused(
        &|d| d["id_token_signing_alg_values_supported"] = json!(["ES256"]),
        "RS256",
    );
    refused(
        &|d| {
            d.as_object_mut()
                .unwrap()
                .remove("id_token_signing_alg_values_supported");
        },
        "RS256",
    );
    refused(
        &|d| d["response_types_supported"] = json!(["id_token"]),
        "code",
    );
    refused(
        &|d| d["code_challenge_methods_supported"] = json!(["plain"]),
        "S256",
    );
    // code_challenge_methods_supported may be absent.
    let mut doc = discovery_doc();
    doc.as_object_mut()
        .unwrap()
        .remove("code_challenge_methods_supported");
    assert!(check_discovery(&serde_json::to_vec(&doc).unwrap(), ISSUER).is_ok());

    // A refused discovery fails the start, and isn't cached: the next start fetches again.
    let env = env();
    env.idp.discovery.lock().unwrap()["issuer"] = json!("https://evil.example/dex");
    assert!(matches!(
        env.provider.begin().await,
        Err(BeginError::Discovery(_))
    ));
    *env.idp.discovery.lock().unwrap() = discovery_doc();
    assert!(env.provider.begin().await.is_ok());
    assert!(env.provider.begin().await.is_ok());
    assert_eq!(
        env.idp.gets.lock().unwrap().len(),
        3,
        "discovery twice, the JWKS once"
    );

    // The JWKS's unusable keys are skipped: another kty, use or alg, and a short modulus.
    let a = jwk(Some("a"), &key_pair("a"));
    let mut enc = a.clone();
    enc["use"] = json!("enc");
    let mut ps = a.clone();
    ps["alg"] = json!("PS256");
    let mut short = a.clone();
    short["n"] = json!(URL_SAFE_NO_PAD.encode([0xffu8; 128]));
    let mut bare = a.clone();
    bare.as_object_mut().unwrap().remove("use");
    bare.as_object_mut().unwrap().remove("alg");
    bare["kid"] = json!("bare");
    let jwks = json!({"keys": [{"kty": "EC", "kid": "ec"}, enc, ps, short, bare]});
    let keys = jwt::usable_keys(&serde_json::to_vec(&jwks).unwrap()).unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].kid.as_deref(), Some("bare"));
}

#[test]
fn oidc_config_values() {
    assert!(check_issuer("https://127.0.0.1:5556/dex").is_ok());
    for bad in ["http://idp.example", "idp.example", "https://", ""] {
        assert!(check_issuer(bad).is_err(), "{bad}");
    }
    assert!(check_client_id("salsa").is_ok());
    assert!(check_client_id(&"c".repeat(255)).is_ok());
    for bad in ["", "a b", "é", &"c".repeat(256)] {
        assert!(check_client_id(bad).is_err(), "{bad}");
    }
    let scopes = |s: &[&str]| s.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert!(check_scopes(&scopes(&["openid"])).is_ok());
    assert!(check_scopes(&scopes(&["email"])).is_err());
    assert!(check_scopes(&scopes(&["openid", "a b"])).is_err());
    assert!(check_scopes(&scopes(&["openid", ""])).is_err());
}
