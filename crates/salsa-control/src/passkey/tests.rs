use std::sync::atomic::{AtomicI64, Ordering};

use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::users::Identity;

struct FakeClock(AtomicI64);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn passkeys(clock: &Arc<FakeClock>) -> Passkeys {
    Passkeys::new("https://Salsa.Test:8445", clock.clone()).unwrap()
}

fn user(store: &mut Store, sub: &str, email: Option<&str>, name: Option<&str>) -> String {
    store
        .upsert_user(
            &Identity {
                issuer: "https://idp.example".into(),
                subject: sub.into(),
                email: email.map(Into::into),
                email_verified: true,
                name: name.map(Into::into),
            },
            1,
        )
        .unwrap()
}

#[test]
fn passkey_ceremonies_are_single_use() {
    let clock = Arc::new(FakeClock(AtomicI64::new(1000)));
    let pk = passkeys(&clock);
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = user(&mut store, "a", Some("alice@example.test"), None);
    let bob = user(&mut store, "b", Some("bob@example.test"), None);

    // A ceremony id is 43 base64url characters, and is taken once.
    let s = pk.start_sign_in().unwrap().unwrap();
    assert_eq!(s.ceremony.len(), 43);
    assert!(
        s.ceremony
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_some());
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_none());
    assert!(pk.ceremonies.take_sign_in("unknown").is_none());
    assert!(pk.ceremonies.is_empty());

    // It expires after 300 s: live at 299, gone at 300, and removed either way.
    let s = pk.start_sign_in().unwrap().unwrap();
    clock.0.store(1299, Ordering::SeqCst);
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_some());
    let s = pk.start_sign_in().unwrap().unwrap();
    clock.0.store(1599, Ordering::SeqCst);
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_none());
    assert!(pk.ceremonies.is_empty(), "an expired ceremony is removed");

    // A registration ceremony isn't taken by another user, or as a sign-in, and stays for its
    // own user. A sign-in ceremony isn't a registration.
    let r = pk.start_registration(&mut store, &alice).unwrap().unwrap();
    assert!(pk.ceremonies.take_registration(&r.ceremony, &bob).is_none());
    assert!(pk.ceremonies.take_sign_in(&r.ceremony).is_none());
    assert_eq!(pk.ceremonies.len(), 1);
    assert!(
        pk.ceremonies
            .take_registration(&r.ceremony, &alice)
            .is_some()
    );
    assert!(
        pk.ceremonies
            .take_registration(&r.ceremony, &alice)
            .is_none()
    );
    let s = pk.start_sign_in().unwrap().unwrap();
    assert!(
        pk.ceremonies
            .take_registration(&s.ceremony, &alice)
            .is_none()
    );
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_some());

    // At most 10,000 live, both kinds together: the 10,001st is refused…
    let r = pk.start_registration(&mut store, &bob).unwrap().unwrap();
    for _ in 1..MAX_CEREMONIES {
        pk.start_sign_in().unwrap().unwrap();
    }
    assert_eq!(pk.ceremonies.len(), MAX_CEREMONIES);
    assert!(matches!(
        pk.start_sign_in().unwrap(),
        Err(TooManyCeremonies)
    ));
    assert!(matches!(
        pk.start_registration(&mut store, &alice).unwrap(),
        Err(TooManyCeremonies)
    ));
    // …until one is taken, or they expire.
    assert!(pk.ceremonies.take_registration(&r.ceremony, &bob).is_some());
    assert!(pk.start_sign_in().unwrap().is_ok());
    assert!(matches!(
        pk.start_sign_in().unwrap(),
        Err(TooManyCeremonies)
    ));
    clock.0.store(1599 + CEREMONY_TTL_S, Ordering::SeqCst);
    assert!(pk.start_sign_in().unwrap().is_ok());
    assert_eq!(pk.ceremonies.len(), 1);
}

#[test]
fn passkey_options_ask_for_a_discoverable_credential() {
    let clock = Arc::new(FakeClock(AtomicI64::new(1000)));
    let pk = passkeys(&clock);
    assert_eq!(pk.rp_id(), "salsa.test");
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = user(&mut store, "a", Some("alice@example.test"), Some("Alice"));
    let nameless = user(&mut store, "n", None, None);
    let b64 = |s: &Value, len: usize| {
        let s = s.as_str().unwrap();
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };

    // Registration: the RP, the user (their handle, email and name), a discoverable credential
    // with user verification, no attestation, ES256, ES384 and RS256.
    let r = pk.start_registration(&mut store, &alice).unwrap().unwrap();
    let o = &r.public_key;
    assert_eq!(o["rp"], json!({"name": "Salsa", "id": "salsa.test"}));
    assert!(b64(&o["user"]["id"], 22), "{}", o["user"]["id"]);
    assert_eq!(o["user"]["name"], "alice@example.test");
    assert_eq!(o["user"]["displayName"], "Alice");
    assert!(b64(&o["challenge"], 43), "{}", o["challenge"]);
    let sel = &o["authenticatorSelection"];
    assert_eq!(sel["residentKey"], "required");
    assert_eq!(sel["requireResidentKey"], true);
    assert_eq!(sel["userVerification"], "required");
    assert_eq!(o["attestation"], "none");
    let algs: Vec<i64> = o["pubKeyCredParams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["alg"].as_i64().unwrap())
        .collect();
    for alg in [-7, -35, -257] {
        assert!(algs.contains(&alg), "{algs:?}");
    }
    assert_eq!(o["timeout"], 300_000);
    assert!(o.get("excludeCredentials").is_none(), "{o}");
    // The handle is the stored one, and stays.
    let handle = store.passkey_handle(&alice).unwrap().unwrap();
    use base64::Engine;
    let b64url = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    assert_eq!(o["user"]["id"], b64url.encode(handle));
    let again = pk.start_registration(&mut store, &alice).unwrap().unwrap();
    assert_eq!(again.public_key["user"]["id"], o["user"]["id"]);
    assert_ne!(again.public_key["challenge"], o["challenge"]);

    // The user's own credentials are excluded.
    store
        .insert_passkey(&alice, b"cred-1", "{}", 1)
        .unwrap()
        .unwrap();
    store
        .insert_passkey(&alice, b"cred-2", "{}", 2)
        .unwrap()
        .unwrap();
    let r = pk.start_registration(&mut store, &alice).unwrap().unwrap();
    let mut excluded: Vec<String> = r.public_key["excludeCredentials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    excluded.sort();
    assert_eq!(excluded, [b64url.encode("cred-1"), b64url.encode("cred-2")]);

    // Without an email or a name, the user's id names them.
    let r = pk
        .start_registration(&mut store, &nameless)
        .unwrap()
        .unwrap();
    assert_eq!(r.public_key["user"]["name"], nameless.as_str());
    assert_eq!(r.public_key["user"]["displayName"], nameless.as_str());

    // Sign-in: the RP ID, no allowed credentials, user verification required, no mediation.
    let s = pk.start_sign_in().unwrap().unwrap();
    let o = &s.public_key;
    assert_eq!(o["rpId"], "salsa.test");
    assert_eq!(o["allowCredentials"], json!([]));
    assert_eq!(o["userVerification"], "required");
    assert!(b64(&o["challenge"], 43), "{}", o["challenge"]);
    assert!(
        o.get("mediation").is_none() && o.get("publicKey").is_none(),
        "{o}"
    );

    // An IP address can't be a relying party ID.
    assert!(Passkeys::new("https://10.0.0.5:8445", clock.clone()).is_err());
    assert!(Passkeys::new("https://localhost:8445", clock).is_ok());
}

#[test]
fn passkey_failures_quote_no_credential() {
    let clock = Arc::new(FakeClock(AtomicI64::new(1000)));
    let pk = passkeys(&clock);
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = user(&mut store, "a", Some("alice@example.test"), None);
    // A credential that doesn't parse fails with serde's category alone: its message could quote
    // the credential, which no log line may hold.
    let secret = "AAAAsecretAAAA";
    let r = pk.start_registration(&mut store, &alice).unwrap().unwrap();
    let taken = pk
        .ceremonies
        .take_registration(&r.ceremony, &alice)
        .unwrap();
    let failed = pk
        .finish_registration(
            &mut store,
            &alice,
            taken,
            json!({"id": 7, "rawId": secret}),
            1,
        )
        .unwrap();
    assert_eq!(
        failed,
        Err(RegisterFailure::Unverified(
            "an unreadable credential (Data)".into()
        ))
    );
    let s = pk.start_sign_in().unwrap().unwrap();
    let taken = pk.ceremonies.take_sign_in(&s.ceremony).unwrap();
    let failed = pk
        .finish_sign_in(&mut store, taken, json!({"id": secret, "type": 3}), 1)
        .unwrap();
    assert_eq!(failed, Err("an unreadable credential (Data)".to_owned()));
}

/// A software authenticator completes each ceremony: first run's registration,
/// a user's registration, and a sign-in, whose counter must rise.
#[test]
fn a_soft_authenticator_completes_each_ceremony() {
    use super::soft::SoftPasskey;
    let clock = Arc::new(FakeClock(AtomicI64::new(1000)));
    let pk = passkeys(&clock);
    let origin = "https://salsa.test:8445";
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();

    // First run's registration verifies, for its handle.
    let s = pk
        .start_setup("root@example.test", "Root")
        .unwrap()
        .unwrap();
    let setup = pk.ceremonies.take_setup(&s.ceremony).unwrap();
    let (soft, credential) = SoftPasskey::register(&s.public_key, origin);
    assert_eq!(soft.handle, setup.account.handle);
    let (id, json) = pk
        .verify_setup(&setup, credential.clone())
        .unwrap()
        .unwrap();
    assert_eq!(id, soft.credential_id);
    assert!(json.starts_with('{'));
    // Another origin's doesn't.
    let s = pk
        .start_setup("root@example.test", "Root")
        .unwrap()
        .unwrap();
    let setup = pk.ceremonies.take_setup(&s.ceremony).unwrap();
    let (_, other) = SoftPasskey::register(&s.public_key, "https://evil.test");
    assert!(pk.verify_setup(&setup, other).unwrap().is_err());
    // A setup ceremony isn't a sign-in's or a registration's, and is taken by any take_setup.
    let s = pk
        .start_setup("root@example.test", "Root")
        .unwrap()
        .unwrap();
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_none());
    assert!(pk.ceremonies.take_setup(&s.ceremony).is_some());
    let r = pk.start_sign_in().unwrap().unwrap();
    assert!(pk.ceremonies.take_setup(&r.ceremony).is_none());
    assert!(
        pk.ceremonies.take_sign_in(&r.ceremony).is_none(),
        "taken by take_setup"
    );

    // A user's registration, then sign-ins.
    let alice = user(&mut store, "a", Some("alice@example.test"), Some("Alice"));
    let r = pk.start_registration(&mut store, &alice).unwrap().unwrap();
    let (mut soft, credential) = SoftPasskey::register(&r.public_key, origin);
    let ceremony = pk
        .ceremonies
        .take_registration(&r.ceremony, &alice)
        .unwrap();
    let info = pk
        .finish_registration(&mut store, &alice, ceremony, credential, 1000)
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        let s = pk.start_sign_in().unwrap().unwrap();
        let assertion = soft.sign_in(&s.public_key);
        let ceremony = pk.ceremonies.take_sign_in(&s.ceremony).unwrap();
        let signed_in = pk
            .finish_sign_in(&mut store, ceremony, assertion, 1001)
            .unwrap()
            .unwrap();
        assert_eq!(signed_in.user_id, alice);
        assert_eq!(signed_in.passkey_id, info.id);
    }

    // A step-up, with alice's own passkeys allowed, taken by alice alone.
    let bob = user(&mut store, "b", Some("bob@example.test"), Some("Bob"));
    assert!(
        pk.start_step_up(&store, &bob).unwrap().is_none(),
        "no passkey"
    );
    let s = pk.start_step_up(&store, &alice).unwrap().unwrap().unwrap();
    assert_eq!(
        s.public_key["allowCredentials"],
        json!([{"type": "public-key", "id": URL_SAFE_NO_PAD.encode(&soft.credential_id)}])
    );
    let assertion = soft.sign_in(&s.public_key);
    assert!(pk.ceremonies.take_sign_in(&s.ceremony).is_none());
    assert!(pk.ceremonies.take_step_up(&s.ceremony, &bob).is_none());
    let ceremony = pk.ceremonies.take_step_up(&s.ceremony, &alice).unwrap();
    let stepped = pk
        .finish_step_up(&mut store, &alice, ceremony, assertion, 1002)
        .unwrap()
        .unwrap();
    assert_eq!(stepped.passkey_id, info.id);
    // Bob's passkey doesn't step alice up.
    let r = pk.start_registration(&mut store, &bob).unwrap().unwrap();
    let (mut bobs, credential) = SoftPasskey::register(&r.public_key, origin);
    let ceremony = pk.ceremonies.take_registration(&r.ceremony, &bob).unwrap();
    pk.finish_registration(&mut store, &bob, ceremony, credential, 1003)
        .unwrap()
        .unwrap();
    let s = pk.start_step_up(&store, &alice).unwrap().unwrap().unwrap();
    let assertion = bobs.sign_in(&s.public_key);
    let ceremony = pk.ceremonies.take_step_up(&s.ceremony, &alice).unwrap();
    let refused = pk
        .finish_step_up(&mut store, &alice, ceremony, assertion, 1004)
        .unwrap();
    assert_eq!(refused, Err("another person's passkey".into()));
}
