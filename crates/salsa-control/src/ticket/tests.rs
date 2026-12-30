use std::sync::atomic::{AtomicI64, Ordering};

use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use serde_json::Value;

use super::*;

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

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn text<'a>(case: &'a Value, name: &str) -> &'a str {
    case[name].as_str().unwrap_or_default()
}

#[test]
fn ticket_paseto_v4_vectors() {
    let vectors = testdata("paseto/v4.json");
    let mut passed = 0;
    for case in vectors["tests"].as_array().unwrap() {
        let name = text(case, "name");
        let token = text(case, "token");
        let footer = text(case, "footer").as_bytes();
        let implicit = text(case, "implicit-assertion").as_bytes();
        let public_key = unhex(case["public-key"].as_str().unwrap_or(
            // The failing v4.public case carries no key of its own: the signing cases' key.
            "1eb9dbbbbc047c03fd70604e0071f0987e16b28b757225c11f00415d0e20b1a2",
        ));
        if case["expect-fail"].as_bool().unwrap() {
            let parsed = paseto::parse(token);
            assert!(
                parsed.is_none_or(|p| p.verify(&public_key, implicit).is_none()),
                "{name} must be refused"
            );
            continue;
        }
        if !token.starts_with(paseto::HEADER) {
            assert!(paseto::parse(token).is_none(), "{name} isn't v4.public");
            continue;
        }
        let payload = text(case, "payload").as_bytes();
        let key = Ed25519KeyPair::from_seed_and_public_key(
            &unhex(text(case, "secret-key-seed")),
            &public_key,
        )
        .unwrap();
        assert_eq!(
            paseto::sign(&key, payload, footer, implicit),
            token,
            "{name}"
        );
        let parsed = paseto::parse(token).unwrap();
        assert_eq!(parsed.footer(), footer, "{name}");
        assert_eq!(
            parsed.verify(&public_key, implicit),
            Some(payload),
            "{name}"
        );
        assert_eq!(parsed.verify(&public_key, b"other"), None, "{name}");
        passed += 1;
    }
    assert_eq!(passed, 3, "4-S-1, 4-S-2 and 4-S-3 sign and verify");
}

fn client_key() -> Jwk {
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        pkcs8.as_ref(),
        &SystemRandom::new(),
    )
    .unwrap();
    Jwk::from_point(pair.public_key().as_ref()).unwrap()
}

fn open(target: &str) -> Attachment {
    Attachment::Open {
        target: target.into(),
    }
}

const ALICE: &str = "u-0123456789abcdef01234567";

/// Signs `claims` as `tickets` signs, with `footer` and `implicit`.
fn forge(tickets: &Tickets, claims: &Value, footer: &[u8], implicit: &[u8]) -> String {
    paseto::sign(
        &tickets.keys().current,
        claims.to_string().as_bytes(),
        footer,
        implicit,
    )
}

fn reason(tickets: &Tickets, ticket: &str) -> Reason {
    tickets.accept(Some(ticket)).unwrap_err().reason
}

#[test]
fn ticket_claims_are_checked() {
    let clock = FakeClock::at(T0);
    let login = Tickets::new(clock.clone(), false);
    let dev = Tickets::new(clock.clone(), true);
    let jwk = client_key();
    let alice = Principal::User(ALICE.into());

    // A minted ticket verifies, with its claims, once.
    let minted = login.mint(&alice, &open("dev-ssh"), &jwk);
    assert_eq!(minted.jkt, jwk.thumbprint());
    assert_eq!(minted.expires_at, T0 + TICKET_TTL_S);
    let claims = claims_unverified(&minted.ticket);
    let keys: Vec<_> = claims.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        ["aud", "sub", "jti", "iat", "exp", "act", "target", "cnf"]
    );
    assert_eq!(claims["aud"], login.edge());
    assert_eq!(claims["iat"], "2026-11-03T22:15:00Z");
    assert_eq!(claims["exp"], "2026-11-03T22:16:00Z");
    assert_eq!(claims["cnf"]["jwk"], jwk.to_value());
    assert_eq!(claims["jti"].as_str().unwrap().len(), 22);
    let ticket = login.accept(Some(&minted.ticket)).unwrap();
    assert_eq!(
        ticket,
        Ticket {
            principal: alice.clone(),
            attachment: open("dev-ssh"),
            jwk: jwk.clone(),
            jti: minted.jti.clone(),
            expires_at: T0 + 60,
            embed: None,
            embed_control: false,
            edge: login.edge().to_owned(),
            login: None,
            unlisted: false,
        }
    );
    let replayed = login.accept(Some(&minted.ticket)).unwrap_err();
    assert_eq!(
        replayed,
        Refused {
            reason: Reason::Replayed,
            jti: Some(minted.jti.clone()),
        }
    );
    for attachment in [
        Attachment::Join {
            session: "s-1".into(),
        },
        Attachment::Resume {
            session: "s-1".into(),
            viewer: "v-1".into(),
        },
    ] {
        let minted = dev.mint(&Principal::Dev, &attachment, &jwk);
        let ticket = dev.accept(Some(&minted.ticket)).unwrap();
        assert_eq!(
            (ticket.principal, ticket.attachment),
            (Principal::Dev, attachment)
        );
    }

    // Steps 1–3.
    assert_eq!(
        login.accept(None).unwrap_err(),
        Refused::new(Reason::Missing)
    );
    let good = claims_unverified(&login.mint(&alice, &open("dev-ssh"), &jwk).ticket);
    let forged = |claims: &Value| forge(&login, claims, b"", IMPLICIT);
    for malformed in [
        String::new(),
        "v4.public.".into(),
        "v4.public.AAAA".into(),
        "v4.local.AAAA".into(),
        "v3.public.".to_owned() + &forged(&good)[10..],
        forge(&login, &good, b"footer", IMPLICIT),
        forged(&good) + "=",
    ] {
        assert_eq!(reason(&login, &malformed), Reason::Malformed, "{malformed}");
    }
    let mut big = good.clone();
    big["target"] = "x".repeat(3100).into();
    assert!(forged(&big).len() > MAX_TICKET_LEN);
    assert_eq!(reason(&login, &forged(&big)), Reason::Malformed);
    let other = Tickets::new(clock.clone(), false);
    assert_eq!(
        reason(&login, &forge(&other, &good, b"", IMPLICIT)),
        Reason::Signature
    );
    assert_eq!(
        reason(&login, &forge(&login, &good, b"", b"salsa-ticket-v2")),
        Reason::Signature
    );
    let mut tampered = forged(&good).into_bytes();
    let i = tampered.len() / 2;
    tampered[i] = if tampered[i] == b'B' { b'C' } else { b'B' };
    let tampered = String::from_utf8(tampered).unwrap();
    assert_eq!(reason(&login, &tampered), Reason::Signature);

    // Step 4: each claim missing, an extra one for each act, and wrong values.
    let refuse_claims = |tickets: &Tickets, claims: &Value| {
        let ticket = forge(tickets, claims, b"", IMPLICIT);
        let refused = tickets.accept(Some(&ticket)).unwrap_err();
        assert_eq!(refused, Refused::new(Reason::Claims), "{claims}");
    };
    let join = claims_unverified(
        &login
            .mint(
                &alice,
                &Attachment::Join {
                    session: "s-1".into(),
                },
                &jwk,
            )
            .ticket,
    );
    let resume = claims_unverified(
        &login
            .mint(
                &alice,
                &Attachment::Resume {
                    session: "s-1".into(),
                    viewer: "v-1".into(),
                },
                &jwk,
            )
            .ticket,
    );
    for claims in [&good, &join, &resume] {
        for member in claims.as_object().unwrap().keys() {
            let mut missing = claims.clone();
            missing.as_object_mut().unwrap().remove(member);
            refuse_claims(&login, &missing);
        }
        for (member, value) in [
            ("target", "dev-ssh"),
            ("sid", "s-1"),
            ("vid", "v-1"),
            ("nbf", "x"),
        ] {
            if claims.get(member).is_none() {
                let mut extra = claims.clone();
                extra[member] = value.into();
                refuse_claims(&login, &extra);
            }
        }
    }
    let changed = |edit: &dyn Fn(&mut Value)| {
        let mut claims = good.clone();
        edit(&mut claims);
        claims
    };
    for claims in [
        changed(&|c| c["act"] = "view".into()),
        changed(&|c| c["sub"] = "dev".into()),
        changed(&|c| c["sub"] = "u-1".into()),
        changed(&|c| c["target"] = "".into()),
        changed(&|c| c["target"] = 7.into()),
        changed(&|c| c["jti"] = "short".into()),
        changed(&|c| c["iat"] = "2026-11-03T22:15:00+00:00".into()),
        changed(&|c| c["exp"] = "2026-11-03T22:16:01Z".into()),
        changed(&|c| c["exp"] = "2026-11-03T22:15:00Z".into()),
        changed(&|c| {
            c["iat"] = "2026-11-03T22:15:06Z".into();
            c["exp"] = "2026-11-03T22:16:06Z".into();
        }),
        changed(&|c| c["cnf"]["jwk"]["crv"] = "P-384".into()),
        changed(&|c| c["cnf"]["jwk"]["d"] = c["cnf"]["jwk"]["x"].clone()),
        changed(&|c| c["cnf"]["jwk"]["x"] = "AAAA".into()),
        changed(&|c| c["cnf"]["jkt"] = "x".into()),
    ] {
        refuse_claims(&login, &claims);
    }
    let mut dev_claims = good.clone();
    dev_claims["sub"] = ALICE.into();
    refuse_claims(&dev, &dev_claims);
    // iat 5 s ahead is allowed.
    let ahead = changed(&|c| {
        c["iat"] = "2026-11-03T22:15:05Z".into();
        c["exp"] = "2026-11-03T22:16:05Z".into();
    });
    assert!(login.accept(Some(&forged(&ahead))).is_ok());

    // Step 6: another edge's audience.
    let mut elsewhere = good.clone();
    elsewhere["aud"] = "e-000000000000000000000000".into();
    let refused = login.accept(Some(&forged(&elsewhere))).unwrap_err();
    assert_eq!(refused.reason, Reason::Audience);
    assert_eq!(refused.jti.as_deref(), good["jti"].as_str());

    // Step 5: at exp it is expired, and a second before, it isn't.
    let late = login.mint(&alice, &open("dev-ssh"), &jwk);
    let early = login.mint(&alice, &open("dev-ssh"), &jwk);
    clock.set(T0 + TICKET_TTL_S);
    assert_eq!(reason(&login, &late.ticket), Reason::Expired);
    clock.set(T0 + TICKET_TTL_S - 1);
    assert!(login.accept(Some(&early.ticket)).is_ok());
}

#[test]
fn ticket_keys_rotate_hourly() {
    let clock = FakeClock::at(T0);
    let tickets = Tickets::new(clock.clone(), true);
    let jwk = client_key();
    let first = public(&tickets.keys().current);

    clock.set(T0 + TICKET_KEY_ROTATION_S - 1);
    assert_eq!(public(&tickets.keys().current), first);
    let before = tickets.mint(&Principal::Dev, &open("a"), &jwk);
    let before_too = tickets.mint(&Principal::Dev, &open("a"), &jwk);
    let before_also = tickets.mint(&Principal::Dev, &open("a"), &jwk);

    // After 3,600 s new tickets use a new key.
    clock.set(T0 + TICKET_KEY_ROTATION_S);
    let after = tickets.mint(&Principal::Dev, &open("a"), &jwk);
    let second = public(&tickets.keys().current);
    assert_ne!(second, first);
    assert!(
        paseto::parse(&after.ticket)
            .unwrap()
            .verify(&first, IMPLICIT)
            .is_none()
    );

    // A ticket signed just before the rotation verifies for its remaining life.
    assert!(tickets.accept(Some(&before.ticket)).is_ok());
    clock.set(T0 + TICKET_KEY_ROTATION_S + TICKET_TTL_S - 2);
    assert!(tickets.accept(Some(&before_too.ticket)).is_ok());

    // The old key is dropped 60 s after the rotation: its tickets no longer verify at all.
    clock.set(T0 + TICKET_KEY_ROTATION_S + TICKET_TTL_S);
    assert_eq!(reason(&tickets, &before_also.ticket), Reason::Signature);
    assert!(tickets.keys().previous.is_none());
    assert_eq!(public(&tickets.keys().current), second);

    // Hours with no ticket: one rotation, on the hour, and nothing kept from before.
    clock.set(T0 + 5 * TICKET_KEY_ROTATION_S + 10);
    let keys = tickets.keys();
    assert_ne!(public(&keys.current), second);
    assert_eq!(keys.born, T0 + 5 * TICKET_KEY_ROTATION_S);
    assert!(keys.previous.is_none());
}

#[test]
fn launch_codes_are_single_use() {
    let clock = FakeClock::at(T0);
    let launches = Launches::new(clock.clone());
    let launch = Launch {
        principal: Principal::Dev,
        attachment: open("dev-ssh"),
        login: None,
        unlisted: false,
    };

    // A code is taken once.
    let (code, expires_at) = launches.issue(launch.clone()).unwrap();
    assert_eq!(expires_at, T0 + LAUNCH_CODE_TTL_S);
    assert_eq!(code.len(), 43);
    assert!(
        code.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert_eq!(launches.redeem(&code), Some(launch.clone()));
    assert_eq!(launches.redeem(&code), None);
    assert_eq!(
        launches.redeem("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        None
    );

    // It lives 29 s, but not 30.
    let (live, _) = launches.issue(launch.clone()).unwrap();
    let (dead, _) = launches.issue(launch.clone()).unwrap();
    clock.set(T0 + LAUNCH_CODE_TTL_S - 1);
    assert_eq!(launches.redeem(&live), Some(launch.clone()));
    clock.set(T0 + LAUNCH_CODE_TTL_S);
    assert_eq!(launches.redeem(&dead), None);

    // The 10,001st live code is refused; once they expire, there is room again.
    for _ in 0..MAX_LAUNCHES {
        launches.issue(launch.clone()).unwrap();
    }
    assert!(launches.issue(launch.clone()).is_err());
    clock.set(T0 + 2 * LAUNCH_CODE_TTL_S);
    assert!(launches.issue(launch).is_ok());
}

#[test]
fn pop_vectors_verify() {
    let vectors = testdata("swp/pop.json");
    let cases = vectors["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 4);
    for case in cases {
        let name = text(case, "name");
        let jwk = Jwk::from_value(&case["jwk"]).unwrap();
        assert_eq!(jwk.to_value(), case["jwk"], "{name}");
        assert_eq!(jwk.thumbprint(), text(case, "jkt"), "{name}");
        let nonce = URL_SAFE_NO_PAD.decode(text(case, "nonce")).unwrap();
        let input = pop_input(
            &nonce,
            text(case, "ticket"),
            text(case, "edge"),
            text(case, "transport"),
        );
        assert_eq!(input, text(case, "input"), "{name}");
        let signature = URL_SAFE_NO_PAD.decode(text(case, "signature")).unwrap();
        assert_eq!(
            jwk.verifies(input.as_bytes(), &signature),
            case["valid"].as_bool().unwrap(),
            "{name}"
        );
    }
    // A point moved off the curve verifies nothing.
    let valid = &cases[0];
    let mut off = valid["jwk"].clone();
    let mut x = URL_SAFE_NO_PAD.decode(text(&off, "x")).unwrap();
    x[31] ^= 1;
    off["x"] = URL_SAFE_NO_PAD.encode(x).into();
    let signature = URL_SAFE_NO_PAD.decode(text(valid, "signature")).unwrap();
    assert!(
        !Jwk::from_value(&off)
            .unwrap()
            .verifies(text(valid, "input").as_bytes(), &signature)
    );
}

const PORTAL: &str = "sp-0123456789abcdef01234567";

#[test]
fn an_embed_ticket_carries_its_principal_user_and_key() {
    let clock = FakeClock::at(T0);
    let login = Tickets::new(clock.clone(), false);
    let dev = Tickets::new(clock.clone(), true);
    let jwk = client_key();
    let portal = Principal::Service(PORTAL.into());
    let user = "ana@example.com 👩‍💻";

    // An open: the common claims, `target`, and `embed` last, with exactly `user`.
    let minted = login
        .mint_embed(&portal, &open("dev-ssh"), &jwk, user, false)
        .unwrap();
    assert_eq!(minted.jkt, jwk.thumbprint());
    let claims = claims_unverified(&minted.ticket);
    let keys: Vec<_> = claims.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "aud", "sub", "jti", "iat", "exp", "act", "target", "cnf", "embed"
        ]
    );
    assert_eq!(claims["sub"], PORTAL);
    assert_eq!(claims["act"], "open");
    assert_eq!(claims["embed"], serde_json::json!({ "user": user }));
    assert_eq!(claims["cnf"]["jwk"], jwk.to_value());
    let ticket = login.accept(Some(&minted.ticket)).unwrap();
    assert_eq!(
        ticket,
        Ticket {
            principal: portal.clone(),
            attachment: open("dev-ssh"),
            jwk: jwk.clone(),
            jti: minted.jti.clone(),
            expires_at: T0 + TICKET_TTL_S,
            embed: Some(user.into()),
            embed_control: false,
            edge: login.edge().to_owned(),
            login: None,
            unlisted: false,
        }
    );
    // Single use, as every ticket.
    assert_eq!(
        reason(&login, &minted.ticket),
        Reason::Replayed,
        "an embed ticket is spent at first use"
    );

    // A resume, and `--dev`'s principal.
    let resume = Attachment::Resume {
        session: "s-1".into(),
        viewer: "v-1".into(),
    };
    let minted = dev
        .mint_embed(&Principal::Dev, &resume, &jwk, "demo@plain.example", false)
        .unwrap();
    let ticket = dev.accept(Some(&minted.ticket)).unwrap();
    assert_eq!(
        (ticket.principal, ticket.attachment, ticket.embed),
        (
            Principal::Dev,
            resume.clone(),
            Some("demo@plain.example".into())
        )
    );

    // A ticket without the claim has none.
    let plain = login.mint(&Principal::User(ALICE.into()), &open("dev-ssh"), &jwk);
    assert_eq!(login.accept(Some(&plain.ticket)).unwrap().embed, None);

    // A view: the principal's, to watch a session its agent drives.
    let view = Attachment::View {
        session: "sh-1".into(),
    };
    for (tickets, p) in [(&login, &portal), (&dev, &Principal::Dev)] {
        let minted = tickets.mint_embed(p, &view, &jwk, user, false).unwrap();
        let claims = claims_unverified(&minted.ticket);
        assert_eq!(claims["act"], "view");
        assert_eq!(claims["sid"], "sh-1");
        let ticket = tickets.accept(Some(&minted.ticket)).unwrap();
        assert_eq!(
            (ticket.principal, ticket.attachment, ticket.embed),
            (p.clone(), view.clone(), Some(user.into()))
        );
    }

    // With control of what it views, which the claim says beside the user: a view, or its resume.
    for attachment in [&view, &resume] {
        let minted = login
            .mint_embed(&portal, attachment, &jwk, user, true)
            .unwrap();
        let claims = claims_unverified(&minted.ticket);
        assert_eq!(
            claims["embed"],
            serde_json::json!({"user": user, "control": true})
        );
        let ticket = login.accept(Some(&minted.ticket)).unwrap();
        assert_eq!(
            (ticket.embed.as_deref(), ticket.embed_control),
            (Some(user), true)
        );
    }
    assert!(
        login
            .mint_embed(&portal, &open("dev-ssh"), &jwk, user, true)
            .is_none()
    );

    // Nothing to mint for a join, or a user out of form.
    let join = Attachment::Join {
        session: "s-1".into(),
    };
    assert!(
        login
            .mint_embed(&portal, &join, &jwk, user, false)
            .is_none()
    );
    for bad in [
        "",
        "a\u{0}b",
        "tab\tbed",
        "del\u{7f}",
        "c1\u{85}",
        &"x".repeat(129),
    ] {
        assert!(
            login
                .mint_embed(&portal, &open("dev-ssh"), &jwk, bad, false)
                .is_none(),
            "{bad:?}"
        );
    }
    assert!(
        login
            .mint_embed(&portal, &open("dev-ssh"), &jwk, &"é".repeat(64), false)
            .is_some(),
        "128 bytes of UTF-8 is the most"
    );
}

#[test]
fn an_embed_claim_is_refused_on_join_and_view_tickets() {
    let clock = FakeClock::at(T0);
    let login = Tickets::new(clock.clone(), false);
    let dev = Tickets::new(clock.clone(), true);
    let jwk = client_key();
    let portal = Principal::Service(PORTAL.into());
    let refused = |tickets: &Tickets, claims: &Value| {
        let ticket = forge(tickets, claims, b"", IMPLICIT);
        assert_eq!(
            tickets.accept(Some(&ticket)).unwrap_err(),
            Refused::new(Reason::Claims),
            "{claims}"
        );
    };
    let good = claims_unverified(
        &login
            .mint_embed(&portal, &open("dev-ssh"), &jwk, "ana", false)
            .unwrap()
            .ticket,
    );
    // The good claims pass when forged afresh, so each refusal below is its change's.
    let mut fresh = good.clone();
    fresh["jti"] = crate::oauth::new_jti().into();
    login
        .accept(Some(&forge(&login, &fresh, b"", IMPLICIT)))
        .unwrap();

    // On a join ticket, in login mode and in --dev. A view ticket takes the claim since the embed
    // kit, but only as the embedder's: in login mode its `sub` is a service
    // principal's, never a person's or an agent's composite (which a live view's `sub` may be).
    let sub_for = |tickets: &Tickets| {
        if std::ptr::eq(tickets, &dev) {
            "dev"
        } else {
            PORTAL
        }
    };
    let as_act = |tickets: &Tickets, act: &str, sub: &str| {
        let mut claims = good.clone();
        let object = claims.as_object_mut().unwrap();
        object.remove("target");
        object.insert("act".into(), act.into());
        object.insert("sub".into(), sub.into());
        object.insert("aud".into(), tickets.edge().into());
        object.insert("jti".into(), crate::oauth::new_jti().into());
        object.insert("sid".into(), "s-1".into());
        claims
    };
    for tickets in [&login, &dev] {
        refused(tickets, &as_act(tickets, "join", sub_for(tickets)));
        let view = forge(
            tickets,
            &as_act(tickets, "view", sub_for(tickets)),
            b"",
            IMPLICIT,
        );
        assert!(tickets.accept(Some(&view)).is_ok(), "the embedder's view");
    }
    for sub in [
        ALICE,
        "mc-0123456789abcdef01234567/for:u-0123456789abcdef01234567",
    ] {
        refused(&login, &as_act(&login, "view", sub));
    }

    // A malformed claim: not an object, no user, another member, a user out of form.
    for embed in [
        serde_json::json!("ana"),
        serde_json::json!(null),
        serde_json::json!({}),
        serde_json::json!({ "user": 7 }),
        serde_json::json!({ "user": "ana", "role": "drive" }),
        serde_json::json!({ "user": "ana", "control": false }),
        serde_json::json!({ "user": "ana", "control": true }),
        serde_json::json!({ "name": "ana" }),
        serde_json::json!({ "user": "" }),
        serde_json::json!({ "user": "a\nb" }),
        serde_json::json!({ "user": "x".repeat(129) }),
    ] {
        let mut claims = good.clone();
        claims["embed"] = embed;
        claims["jti"] = crate::oauth::new_jti().into();
        refused(&login, &claims);
    }

    // In login mode, an embed ticket's sub is a service principal's, never a user's (or dev, or
    // an agent's composite).
    for sub in [
        ALICE,
        "dev",
        "mc-0123456789abcdef01234567/for:u-0123456789abcdef01234567",
        "sp-short",
    ] {
        let mut claims = good.clone();
        claims["sub"] = sub.into();
        claims["jti"] = crate::oauth::new_jti().into();
        refused(&login, &claims);
    }
    // In --dev, only dev.
    let mut claims = good.clone();
    claims["aud"] = dev.edge().into();
    claims["jti"] = crate::oauth::new_jti().into();
    refused(&dev, &claims);
}

/// A ticket redeemed while the store can't record its use is refused with that reason, never as
/// replayed: `store_away` while the store is away, `unrecorded` when it failed otherwise. Its use
/// isn't recorded, so the same ticket is taken once the store is back, and then only once.
#[test]
fn a_ticket_whose_use_the_store_cant_record_is_refused_as_that() {
    use crate::shared::{Fault, Faulty};
    let clock = FakeClock::at(T0);
    let shared = Arc::new(Faulty::default());
    let tickets = Tickets::on(shared.clone(), clock.clone(), false);
    let minted = tickets.mint(
        &Principal::User(ALICE.into()),
        &open("dev-ssh"),
        &client_key(),
    );
    for (fault, why) in [
        (Fault::Away, Reason::StoreAway),
        (Fault::Busy, Reason::StoreAway),
        (Fault::Other, Reason::Unrecorded),
    ] {
        shared.fail(Some(fault));
        assert_eq!(
            tickets.accept(Some(&minted.ticket)).unwrap_err(),
            Refused {
                reason: why,
                jti: Some(minted.jti.clone()),
            }
        );
    }
    assert_eq!(Reason::StoreAway.as_str(), "store_away");
    shared.fail(None);
    assert!(tickets.accept(Some(&minted.ticket)).is_ok());
    assert_eq!(reason(&tickets, &minted.ticket), Reason::Replayed);
}

/// A person's launch from the app names its sign-in, and
/// its ticket carries it as `login`; no other ticket may.
#[test]
fn a_launched_ticket_carries_its_sign_in() {
    let clock = FakeClock::at(T0);
    let login = Tickets::new(clock.clone(), false);
    let dev = Tickets::new(clock.clone(), true);
    let jwk = client_key();
    let alice = Principal::User(ALICE.into());
    let launch = |principal: &Principal, signed_in: Option<&str>| Launch {
        principal: principal.clone(),
        attachment: open("dev-ssh"),
        login: signed_in.map(str::to_owned),
        unlisted: false,
    };
    const LS: &str = "ls-0123456789abcdef";

    let minted = login.mint_launched(&launch(&alice, Some(LS)), &jwk);
    let claims = claims_unverified(&minted.ticket);
    let keys: Vec<_> = claims.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "aud", "sub", "jti", "iat", "exp", "act", "target", "cnf", "login"
        ]
    );
    let ticket = login.accept(Some(&minted.ticket)).unwrap();
    assert_eq!(ticket.login.as_deref(), Some(LS));
    assert_eq!(ticket.principal, alice);

    // A sign-in by Guacamole's encrypted JSON: it is its own sign-in, and
    // its ticket names none other.
    const GJ: &str = "gj-0123456789abcdef01234567";
    let json = Principal::User(GJ.into());
    let ticket = login
        .accept(Some(
            &login.mint_launched(&launch(&json, Some(GJ)), &jwk).ticket,
        ))
        .unwrap();
    assert_eq!(
        (ticket.principal, ticket.login.as_deref()),
        (json.clone(), Some(GJ))
    );
    let other = login.mint_launched(&launch(&json, Some(LS)), &jwk);
    assert!(login.accept(Some(&other.ticket)).is_err());

    // A launch with no sign-in (a token's), one whose id isn't a sign-in's, and dev's: none.
    for (tickets, launched) in [
        (&login, launch(&alice, None)),
        (&login, launch(&alice, Some("ls-0123"))),
        (&login, launch(&Principal::Service(PORTAL.into()), Some(LS))),
        (&dev, launch(&Principal::Dev, Some(LS))),
    ] {
        let minted = tickets.mint_launched(&launched, &jwk);
        assert!(claims_unverified(&minted.ticket).get("login").is_none());
        // A service principal's ticket is an embed ticket or none: the claims refuse it anyway.
        if !matches!(launched.principal, Principal::Service(_)) {
            assert_eq!(tickets.accept(Some(&minted.ticket)).unwrap().login, None);
        }
    }

    // A `login` anywhere else, or of another form, fails the claims.
    let good = claims_unverified(&login.mint_launched(&launch(&alice, Some(LS)), &jwk).ticket);
    let mut bad = Vec::new();
    for value in [
        serde_json::json!("ls-0123456789ABCDEF"),
        serde_json::json!("ls-0123456789abcde"),
        serde_json::json!("xx-0123456789abcdef"),
        serde_json::json!(7),
        serde_json::json!({"id": LS}),
    ] {
        let mut claims = good.clone();
        claims["login"] = value;
        bad.push(claims);
    }
    let mut service = good.clone();
    service["sub"] = PORTAL.into();
    bad.push(service);
    let mut embedded = good.clone();
    embedded["sub"] = PORTAL.into();
    embedded["embed"] = serde_json::json!({"user": "u"});
    bad.push(embedded);
    for claims in bad {
        let forged = forge(&login, &claims, b"", IMPLICIT);
        assert_eq!(reason(&login, &forged), Reason::Claims, "{claims}");
    }
    let mut on_dev = good.clone();
    on_dev["sub"] = "dev".into();
    on_dev["aud"] = dev.edge().into();
    let forged = forge(&dev, &on_dev, b"", IMPLICIT);
    assert_eq!(reason(&dev, &forged), Reason::Claims);
}

/// Invisible monitoring: a person's launched join asked unlisted carries `unlisted: true`, which
/// its ticket reads back; no other launch's ticket has it, and the claims refuse it anywhere else.
#[test]
fn an_unlisted_join_s_ticket_says_so_and_no_other_does() {
    let clock = FakeClock::at(T0);
    let login = Tickets::new(clock.clone(), false);
    let dev = Tickets::new(clock.clone(), true);
    let jwk = client_key();
    let alice = Principal::User(ALICE.into());
    let join = Attachment::Join {
        session: "s-x".into(),
    };
    let launch = |principal: &Principal, attachment: &Attachment| Launch {
        principal: principal.clone(),
        attachment: attachment.clone(),
        login: None,
        unlisted: true,
    };

    let minted = login.mint_launched(&launch(&alice, &join), &jwk);
    let good = claims_unverified(&minted.ticket);
    assert_eq!(good["unlisted"], true);
    let ticket = login.accept(Some(&minted.ticket)).unwrap();
    assert!(ticket.unlisted);
    assert_eq!(ticket.attachment, join);

    // An open, a service principal's join and dev's: never unlisted.
    for (tickets, launched) in [
        (&login, launch(&alice, &open("dev-ssh"))),
        (&login, launch(&Principal::Service(PORTAL.into()), &join)),
        (&dev, launch(&Principal::Dev, &join)),
    ] {
        let minted = tickets.mint_launched(&launched, &jwk);
        assert!(claims_unverified(&minted.ticket).get("unlisted").is_none());
    }
    // A plain join isn't.
    let plain = Launch {
        unlisted: false,
        ..launch(&alice, &join)
    };
    let minted = login.mint_launched(&plain, &jwk);
    assert!(!login.accept(Some(&minted.ticket)).unwrap().unlisted);

    // `unlisted` of another value, on another act or another principal fails the claims.
    let mut bad = Vec::new();
    for value in [
        serde_json::json!(false),
        serde_json::json!("true"),
        serde_json::json!(1),
    ] {
        let mut claims = good.clone();
        claims["unlisted"] = value;
        bad.push(claims);
    }
    let mut opened = good.clone();
    opened["act"] = "open".into();
    opened.as_object_mut().unwrap().remove("sid");
    opened["target"] = "dev-ssh".into();
    bad.push(opened);
    let mut service = good.clone();
    service["sub"] = PORTAL.into();
    bad.push(service);
    for claims in bad {
        let forged = forge(&login, &claims, b"", IMPLICIT);
        assert_eq!(reason(&login, &forged), Reason::Claims, "{claims}");
    }
    let mut on_dev = good.clone();
    on_dev["sub"] = "dev".into();
    on_dev["aud"] = dev.edge().into();
    let forged = forge(&dev, &on_dev, b"", IMPLICIT);
    assert_eq!(reason(&dev, &forged), Reason::Claims);
}

/// A ticket node A minted, redeemed at node B, which
/// never read A's key, while the store is away is refused `store_away`, never `signature`: B
/// couldn't read A's key. A store that failed otherwise stays `signature`. Back: B takes it.
#[test]
fn another_node_s_ticket_while_the_store_is_away_is_store_away_not_a_bad_signature() {
    use crate::shared::{Fault, Faulty};
    let clock = FakeClock::at(T0);
    let shared = Arc::new(Faulty::default());
    let a = Tickets::on(shared.clone(), clock.clone(), false);
    let b = Tickets::on(shared.clone(), clock.clone(), false);
    let minted = a.mint(
        &Principal::User(ALICE.into()),
        &open("dev-ssh"),
        &client_key(),
    );
    for (fault, why) in [
        (Fault::Away, Reason::StoreAway),
        (Fault::Busy, Reason::StoreAway),
        (Fault::Other, Reason::Signature),
    ] {
        shared.fail(Some(fault));
        assert_eq!(
            b.accept(Some(&minted.ticket)).unwrap_err(),
            Refused::new(why),
            "{fault:?}"
        );
    }
    shared.fail(None);
    assert!(b.accept(Some(&minted.ticket)).is_ok());
}
