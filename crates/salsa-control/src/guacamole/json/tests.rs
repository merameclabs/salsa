//! Guacamole's encrypted JSON: known-answer vectors made by the recipe in Guacamole's manual
//! (`tools/guacamole-json/encrypt-json.sh`, which is that recipe: `openssl dgst -sha256 -mac
//! HMAC` then `openssl enc -aes-128-cbc` with an IV of zeros, then `base64`), and how each
//! part of a blob is checked.

use super::*;

const KEY: &str = "4c0b569e4c96df157eee1b65dd0e4d41";

/// `{"username":"alice@example.test","expires":1893456000000,"connections":{"Web 1":{…ssh…}}}`.
const JSON_1: &str = r#"{"username":"alice@example.test","expires":1893456000000,"connections":{"Web 1":{"protocol":"ssh","parameters":{"hostname":"10.0.0.5","port":"22","username":"deploy","password":"s3cret-pass","host-key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl"}}}}"#;
/// JSON_1 under KEY.
const BLOB_1: &str = "qHsjGTHTywL/+F5RHqU6vpCMh0Sr0kqIas0L2lE9nvUz2HCunyubJFFvupVPQLGeJVu+JApS8sL1IRBiipHHVmny74mh/boEduZUEBuAjPvfx6AM+eGA04TU/aZ1gdCcn4SQFMG1i+4IJXjMuz7L2z1X8/b7ZVM0I2ijlEgtOs/MF2SwOJ2G2kaJiOYVzVW5Do5sNIvj0gIksRdbRjd4kY0SwtD9rtI5fG4BdHfskOzrBIiNZirfZDMo24VFmRYDZ8LwAMfNXGtH6rD0H9j80+cF3kSaRibP7pVaot0xivoXonTcxf7BQrLDVaO8WkSVBUX5Tz1Cm1p5DyESTjE2U/TEKC888MQnbnDF6DG2wQU+O2COlFwG+tNYo2gcrtYgy5JOoBzbfj5BFrk8rfa8GVXdAOjKQsPgofDj2SLTo/xwMeTaY3NurlZNvm1Huwf4";
/// JSON_1 under another key, 00112233445566778899aabbccddeeff.
const BLOB_1_OTHER_KEY: &str = "RplvG7EIEBaKFzIIhr5Y2SkoUCoSZDxnub15PrOLvIRgw9TYYIFzsW71iYOm/JMhuDw0mC8Dh1WIC3rbhzH85AHkmFo/FsXLWOQ4RtIdq3MP2qxGwcwoucZMB1YnEje8sP8GHh+b+5g2rJbYrGvWIA/IbcrDG/mFL4jpPS5HlhnvaHpE0MozmKMDqaPa+UxrI+7EKTSez8LZKOjWN+TDaVpfZ1eQtm73xexNP9seLBRT0GcMT1wTCK5G3Nc1S+qM1aS8qeQkP1kGVDlHmZhDQ+o711ekkzk6EaycZQwafBZvSEgaBd0EXT4aR9mAibeSbuhYdPxIWwf8VL3Yewih0hTAOunC80i7rH1KfgttTDDV9bGOLdiZ+BCeFN9Yo+U5R+whS6KWZAQHgwXez+rsGCAGBAzooX3mpuWPQsh9kPyuLZcScrkY9aGgW7UL5hpz";
/// A JSON with no expires, a vnc connection (its port a number) and an rdp one with no pin.
const JSON_2: &str = r#"{"username":"bob","connections":{"Desk":{"protocol":"vnc","parameters":{"hostname":"desk.example.test","port":5901,"password":"pw"}},"Win":{"protocol":"rdp","parameters":{"hostname":"win.example.test","ignore-cert":"true"}}}}"#;
const BLOB_2: &str = "kT+/l+8wgrCEIybAIwIVvwnrIlaDgq9PZI8ls4FCvsc1KuxFjuB5t+eFcMIJsgkTB+3wvLhmMeqsOwAdXo6DRxtjYQJLAG0DjJA0pNT+tdL0R4H1TQ3qA4gHq4uYK9/1IJ7YsYdaEsNcrHjpDxTgxEu87Plfloq5I9sydH43fS0j+1HSxsb91vCBuRL96bwQKgef19dBEPkW22FbH5CmAfS3727QTTxGhEr7piT01SQ0wFP2OYqCRLqQjG4K3Zk3tvPEPZ4nP5p0fkrREP3h7D27QE70x3djHjKHUqHisOIyOUOsUe4oNlLTY+gfjjRv4cMobq7uhwKkSfwIAJki1hrE09ks7yqx7J/v3A5goM4=";

fn key() -> Key {
    Key::from_hex(KEY).unwrap()
}

/// The JSON `blob` carries under `key`.
fn opened(key: &Key, blob: &str) -> Result<Vec<u8>, Refused> {
    open(key, blob).map(|o| o.json.to_vec())
}

/// The known-answer vectors decode to their JSON, under their key alone.
#[test]
fn known_answer_vectors_decode_to_their_json() {
    assert_eq!(opened(&key(), BLOB_1).unwrap(), JSON_1.as_bytes());
    assert_eq!(opened(&key(), BLOB_2).unwrap(), JSON_2.as_bytes());
    // Uppercase hex is the same key.
    let upper = Key::from_hex(&KEY.to_uppercase()).unwrap();
    assert_eq!(opened(&upper, BLOB_1).unwrap(), JSON_1.as_bytes());
    // Wrapped as base64 -w76 wraps it, or without its padding, it is the same blob.
    let wrapped: String = BLOB_1
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(opened(&key(), &wrapped).unwrap(), JSON_1.as_bytes());
    let unpadded = BLOB_2.trim_end_matches('=');
    assert_eq!(opened(&key(), unpadded).unwrap(), JSON_2.as_bytes());
    // Another key's blob doesn't open.
    assert_eq!(
        opened(&key(), BLOB_1_OTHER_KEY).unwrap_err(),
        Refused::Signature
    );
    // The tests' sealing is the recipe's, byte for byte (its IV is fixed).
    assert_eq!(seal(&key(), JSON_1.as_bytes()), BLOB_1);
    assert_eq!(seal(&key(), JSON_2.as_bytes()), BLOB_2);
}

/// A blob changed anywhere is refused before its JSON is read: a flipped byte in its last block
/// breaks the padding or the JSON's signature; in its first, the signature.
#[test]
fn a_tampered_blob_is_refused() {
    let sealed = base64::engine::general_purpose::STANDARD
        .decode(BLOB_1)
        .unwrap();
    for at in [0, 20, 40, sealed.len() - 17, sealed.len() - 1] {
        let mut changed = sealed.clone();
        changed[at] ^= 0x01;
        let blob = base64::engine::general_purpose::STANDARD.encode(&changed);
        assert_eq!(
            opened(&key(), &blob).unwrap_err(),
            Refused::Signature,
            "byte {at}"
        );
    }
    // Cut short, or not a whole block.
    let short = base64::engine::general_purpose::STANDARD.encode(&sealed[..32]);
    assert_eq!(opened(&key(), &short).unwrap_err(), Refused::Signature);
    let ragged = base64::engine::general_purpose::STANDARD.encode(&sealed[..40]);
    assert_eq!(opened(&key(), &ragged).unwrap_err(), Refused::Signature);
    // Not base64, or over the bound.
    assert_eq!(opened(&key(), "not base64!").unwrap_err(), Refused::Base64);
    assert_eq!(
        opened(&key(), &"A".repeat(MAX_BLOB + 1)).unwrap_err(),
        Refused::Malformed("the data is too long")
    );
}

/// The key: 32 hex digits, and its id, from which nothing of it is learnt.
#[test]
fn the_key_is_32_hex_digits() {
    assert!(Key::from_hex(&format!(" {KEY}\n")).is_ok());
    for bad in [
        "",
        "4c0b",
        &KEY[..31],
        &format!("{KEY}0"),
        &KEY.replace('c', "g"),
    ] {
        assert!(Key::from_hex(bad).is_err(), "{bad:?}");
    }
    let id = key().id();
    assert!(id.starts_with("gk-") && id.len() == 11, "{id}");
    assert_eq!(id, key().id());
    assert_ne!(
        id,
        Key::from_hex("00112233445566778899aabbccddeeff")
            .unwrap()
            .id()
    );
}

/// The JSON's members: its username, expires and connections, each connection's protocol and
/// parameters (a number as its text); what isn't served refuses the connection, or the blob.
#[test]
fn the_json_gives_its_user_and_connections() {
    let blob = parse(JSON_1.as_bytes()).unwrap();
    assert_eq!(blob.username, "alice@example.test");
    assert_eq!(blob.expires, Some(1_893_456_000_000));
    assert_eq!(blob.connections.len(), 1);
    let web = blob.connections[0]
        .connection
        .as_ref()
        .unwrap()
        .connection()
        .unwrap();
    assert_eq!(blob.connections[0].name, "Web 1");
    assert_eq!(web.protocol, "ssh");
    assert_eq!(web.params["hostname"], "10.0.0.5");

    let blob = parse(JSON_2.as_bytes()).unwrap();
    assert_eq!(blob.expires, None);
    let names: Vec<_> = blob.connections.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Desk", "Win"]);
    assert_eq!(
        blob.connections[0]
            .connection
            .as_ref()
            .unwrap()
            .connection()
            .unwrap()
            .params["port"],
        "5901"
    );

    let bad = |json: &str| parse(json.as_bytes()).unwrap_err();
    assert!(matches!(bad("[]"), Refused::Json(_)));
    assert!(matches!(bad("{\"connections\":{}}"), Refused::Json(_)));
    assert!(matches!(bad("{\"username\":\"\"}"), Refused::Json(_)));
    assert!(matches!(bad("{\"username\":\"a\nb\"}"), Refused::Json(_)));
    assert!(matches!(
        bad("{\"username\":\"a\",\"expires\":\"soon\"}"),
        Refused::Json(_)
    ));
    assert!(matches!(
        bad("{\"username\":\"a\",\"connections\":[]}"),
        Refused::Json(_)
    ));
    // singleUse, as Guacamole's reader takes it (a boolean, or its text).
    assert!(!parse(b"{\"username\":\"a\"}").unwrap().single_use);
    assert!(
        parse(b"{\"username\":\"a\",\"singleUse\":true}")
            .unwrap()
            .single_use
    );
    assert!(
        parse(b"{\"username\":\"a\",\"singleUse\":\"true\"}")
            .unwrap()
            .single_use
    );
    assert!(
        !parse(b"{\"username\":\"a\",\"singleUse\":false}")
            .unwrap()
            .single_use
    );
    let many = format!(
        "{{\"username\":\"a\",\"connections\":{{{}}}}}",
        (0..=MAX_CONNECTIONS)
            .map(|i| format!("\"c{i}\":{{\"protocol\":\"ssh\"}}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    assert!(matches!(bad(&many), Refused::Json(_)));
    // A connection that can't be served is refused by name; the others stand.
    let blob = parse(
        br#"{"username":"a","unknown":1,"connections":{"JS":{"join":"w","singleUse":true},"JN":{"join":7},"I":{"protocol":"ssh","id":""},"N":{"parameters":{}},"P":{"protocol":"ssh","parameters":{"x":[]}},"OK":{"protocol":"vnc"}}}"#,
    )
    .unwrap();
    let why: BTreeMap<_, _> = blob
        .connections
        .iter()
        .map(|c| (c.name.as_str(), c.connection.as_ref().err().cloned()))
        .collect();
    assert!(
        why["JS"]
            .as_deref()
            .unwrap()
            .contains("singleUse on a join")
    );
    assert!(
        why["JN"]
            .as_deref()
            .unwrap()
            .contains("its join isn't a string")
    );
    assert!(
        why["I"]
            .as_deref()
            .unwrap()
            .contains("its id isn't a string")
    );
    assert_eq!(why["N"].as_deref(), Some("it has no protocol"));
    assert!(why["P"].as_deref().unwrap().contains("parameter x"));
    assert_eq!(why["OK"], None);
}

/// A connection's `id` and `singleUse`, and a `join` with its parameters in place of a protocol
/// and a host (Guacamole ignores a join's protocol): read-only as the JSON asks, a watcher's in
/// Salsa either way, and its note says so.
#[test]
fn a_connection_s_id_join_and_single_use() {
    let blob = parse(
        br#"{"username":"t","connections":{"Desk":{"id":"student-1","protocol":"vnc","singleUse":true,"parameters":{"hostname":"10.0.0.6"}},"Watch":{"join":"student-1","protocol":"vnc","parameters":{"read-only":"true"}},"Help":{"join":"student-1"}}}"#,
    )
    .unwrap();
    let by: BTreeMap<_, _> = blob
        .connections
        .iter()
        .map(|c| (c.name.as_str(), c.connection.clone().unwrap()))
        .collect();
    let Ask::Open {
        connection,
        id,
        single_use,
    } = &by["Desk"]
    else {
        panic!("{:?}", by["Desk"]);
    };
    assert_eq!(
        (connection.protocol.as_str(), id.as_deref(), *single_use),
        ("vnc", Some("student-1"), true)
    );
    let watch = Join {
        id: "student-1".into(),
        read_only: true,
    };
    assert_eq!(by["Watch"], Ask::Join(watch.clone()));
    assert!(by["Watch"].connection().is_none());
    assert!(!watch.note().contains("changed"), "{}", watch.note());
    let Ask::Join(help) = &by["Help"] else {
        panic!("{:?}", by["Help"]);
    };
    assert!(!help.read_only);
    assert!(
        help.note().starts_with("changed: ") && help.note().contains("Guacamole would let it type"),
        "{}",
        help.note()
    );
}

/// A connection becomes a target as the import makes one, and an SSH or RDP host only with its
/// pin: ignore-cert doesn't stand in for one.
#[test]
fn a_connection_needs_its_pin() {
    let blob = parse(JSON_1.as_bytes()).unwrap();
    let web = blob.connections[0]
        .connection
        .as_ref()
        .unwrap()
        .connection()
        .unwrap();
    let Mapped {
        input, password, ..
    } = target(web, "gj-1-web-1").unwrap();
    assert_eq!(input.kind, TargetKind::Ssh);
    assert_eq!(input.host.as_deref(), Some("10.0.0.5"));
    assert_eq!(input.user, "deploy");
    assert!(
        input
            .host_key_sha256
            .as_deref()
            .unwrap()
            .starts_with("SHA256:")
    );
    assert_eq!(password.as_deref().map(String::as_str), Some("s3cret-pass"));

    let blob = parse(JSON_2.as_bytes()).unwrap();
    let desk = blob.connections[0]
        .connection
        .as_ref()
        .unwrap()
        .connection()
        .unwrap();
    let input = target(desk, "gj-1-desk").unwrap().input;
    assert_eq!((input.kind, input.port), (TargetKind::Vnc, Some(5901)));
    let win = blob.connections[1]
        .connection
        .as_ref()
        .unwrap()
        .connection()
        .unwrap();
    let why = target(win, "gj-1-win").err().unwrap();
    assert!(
        why.contains("cert-fingerprints") && why.contains("ignore-cert"),
        "{why}"
    );
    // Pinned, with an account and its password: an NTLM rdp target, whose password is the
    // vault secret its password_ref names, and which checks as any target does.
    let mut win = win.clone();
    for (k, v) in [
        ("cert-fingerprints", format!("sha256:{}", "ab".repeat(32))),
        ("username", "salsa".to_owned()),
        ("password", "rdp-pass-0123456789abcdef".to_owned()),
    ] {
        win.params.insert(k.to_owned(), v);
    }
    let Mapped {
        mut input,
        password,
        ..
    } = target(&win, "gj-1-win").unwrap();
    assert_eq!(input.kind, TargetKind::Rdp);
    assert_eq!(input.password_ref.as_deref(), Some("gj-1-win.password"));
    assert_eq!(
        password.as_deref().map(String::as_str),
        Some("rdp-pass-0123456789abcdef")
    );
    input.name = "connection".into();
    let checked = input
        .check_as(&crate::inventory::Labels::API)
        .map_err(|r| r.message)
        .unwrap();
    assert_eq!(
        checked.target.password_ref.as_deref(),
        Some("gj-1-win.password")
    );
    // Without a password, it names none.
    let mut no_password = web.clone();
    no_password.params.remove("password");
    assert!(
        target(&no_password, "gj-1-web-1")
            .unwrap()
            .input
            .password_ref
            .is_none()
    );

    let mut unpinned = web.clone();
    unpinned.params.remove("host-key");
    assert!(
        target(&unpinned, "gj-1-web-1")
            .err()
            .unwrap()
            .contains("host-key")
    );
    let mut telnet = web.clone();
    telnet.protocol = "telnet".into();
    assert!(target(&telnet, "gj-1-t").err().unwrap().contains("telnet"));
}

/// A sign-in's targets: `gj-`, its own 8 hex digits, the connection's slug, numbered when two
/// come out the same, and within a target name's rule.
#[test]
fn a_sign_in_s_targets_are_named_after_its_connections() {
    let id = new_sign_in_id();
    assert!(is_sign_in(&id), "{id}");
    assert!(!is_sign_in("gj-1-web"));
    let long = "x".repeat(200);
    let names = target_names(&id, ["Web 1", "web-1", "", &long]);
    let web = &names["Web 1"];
    assert!(web.starts_with("gj-") && web.ends_with("-web-1"), "{web}");
    assert_eq!(names["web-1"], format!("{web}-2"));
    assert!(names[""].ends_with("-connection"));
    for name in names.values() {
        crate::validate::check_name(name).unwrap();
        assert!(
            salsa_ipc::control::valid_secret_name(&secret_name(name)),
            "{name}"
        );
    }
    // Another sign-in's are others.
    let other = target_names(&new_sign_in_id(), ["Web 1"]);
    assert_ne!(&other["Web 1"], web);
}

/// A blob that spends nothing as it signs in, known by `mark`'s SHA-256, expiring at 1 000 000.
fn blob_of(mark: &[u8]) -> store::Blob {
    store::Blob {
        mark: sha2::Sha256::digest(mark).into(),
        expires_at: Some(1_000_000),
        single_use: false,
    }
}

/// A sign-in under key `key_id`, made at `at`, recorded in `s`: JSON_1's `Web 1` with its `id`
/// and `singleUse` as `web` gives them (none for no target), and `joins`; its target's name and
/// its token.
fn signed_in(
    s: &mut crate::Store,
    at: i64,
    key_id: &str,
    blob: &store::Blob,
    web: Option<(Option<&str>, bool)>,
    joins: &[(&str, Join)],
) -> (store::SignIn, Option<String>, String) {
    use crate::inventory::{Labels, Sandbox};
    let web = web.or(joins.is_empty().then_some((None, false)));
    let id = new_sign_in_id();
    let sign_in = store::SignIn {
        id: id.clone(),
        username: "alice@example.test".into(),
        key_id: key_id.into(),
        address: "192.0.2.1".into(),
        created_at: at,
        expires_at: at + 3600,
    };
    let mut targets = Vec::new();
    let mut name = None;
    if let Some((join_id, single_use)) = web {
        let parsed = parse(JSON_1.as_bytes()).unwrap();
        let c = parsed.connections[0]
            .connection
            .as_ref()
            .unwrap()
            .connection()
            .unwrap();
        let named = target_names(&id, ["Web 1"])["Web 1"].clone();
        let mut input = target(c, &named).unwrap().input;
        input.name = "connection".into();
        let mut t = input.check_as(&Labels::API).unwrap().target;
        t.name.clone_from(&named);
        t.sandbox = Some(Sandbox {
            owner: id.clone(),
            expires_at: sign_in.expires_at,
        });
        targets.push(store::Connected {
            connection: "Web 1".into(),
            target: t,
            id: join_id.map(str::to_owned),
            single_use,
        });
        name = Some(named);
    }
    let joins: Vec<(String, Join)> = joins
        .iter()
        .map(|(c, j)| ((*c).to_owned(), j.clone()))
        .collect();
    let token = s
        .guacamole_json_sign_in(&sign_in, blob, &targets, &joins, &Default::default(), at)
        .unwrap()
        .unwrap_or_else(|why| panic!("{why}"));
    (sign_in, name, token.expose().to_owned())
}

/// A sign-in in the store: its token spent once, its session while it lasts, and its end (an
/// expiry, or a token never spent) taking its targets, its row kept ended to name it, then gone.
#[test]
fn a_sign_in_ends_with_its_targets() {
    use store::{KEPT_S, NotRedeemed, TOKEN_TTL_S};
    let dir = tempfile::tempdir().unwrap();
    let mut s = crate::Store::open(dir.path()).unwrap();
    let make = |s: &mut crate::Store, at: i64| {
        let (sign_in, name, token) = signed_in(s, at, &key().id(), &blob_of(b"a"), None, &[]);
        (sign_in, name.unwrap(), token)
    };
    let (a, a_target, a_token) = make(&mut s, 1000);
    let (b, b_target, b_token) = make(&mut s, 1000);
    // Its target is its own: no one else's, and no agent's sandbox.
    let alice = crate::Principal::User(a.id.clone());
    assert!(s.usable_target(&alice, &a_target).unwrap().is_some());
    assert!(s.usable_target(&alice, &b_target).unwrap().is_none());
    assert!(s.sandbox_targets().unwrap().is_empty());
    // The token, once; a second use, a token never made and one that waited too long are each
    // told by their reason.
    let (cookie, found) = s.guacamole_json_redeem(&a_token, 1001).unwrap().unwrap();
    assert_eq!(found, a);
    let not = |s: &mut crate::Store, token: &str, at: i64| {
        s.guacamole_json_redeem(token, at)
            .unwrap()
            .map(|_| ())
            .unwrap_err()
    };
    assert_eq!(not(&mut s, &a_token, 1002), NotRedeemed::Spent);
    assert_eq!(not(&mut s, "no-such-token", 1002), NotRedeemed::Unknown);
    assert_eq!(
        not(&mut s, &b_token, 1000 + TOKEN_TTL_S),
        NotRedeemed::Expired
    );
    assert_eq!(
        not(&mut s, &b_token, 1000 + TOKEN_TTL_S),
        NotRedeemed::Spent
    );
    let session = s
        .guacamole_json_session(cookie.expose(), 1002)
        .unwrap()
        .unwrap();
    assert_eq!(
        (session.user_id.as_str(), session.method.as_str()),
        (a.id.as_str(), "guacamole_json")
    );
    let ids: std::collections::HashSet<String> = [a.id.clone(), b.id.clone()].into();
    assert_eq!(
        s.guacamole_json_live(&ids, 1002).unwrap(),
        [a.id.clone()].into()
    );
    // b's token wasn't used in time: it ends first, with its target.
    assert_eq!(
        s.guacamole_json_purge(1000 + TOKEN_TTL_S).unwrap(),
        std::slice::from_ref(&b_target)
    );
    assert!(s.target(&b_target).unwrap().is_none());
    // a ends at its expiry: its session with it, its row kept to name it.
    assert_eq!(
        s.guacamole_json_purge(a.expires_at).unwrap(),
        std::slice::from_ref(&a_target)
    );
    assert!(
        s.guacamole_json_session(cookie.expose(), a.expires_at - 1)
            .unwrap()
            .is_none()
    );
    assert!(s.guacamole_json_live(&ids, 1002).unwrap().is_empty());
    assert_eq!(
        s.guacamole_json_find(&a.id).unwrap().unwrap().display(),
        a.display()
    );
    assert!(s.guacamole_json_purge(a.expires_at + 1).unwrap().is_empty());
    s.guacamole_json_purge(a.expires_at + KEPT_S).unwrap();
    assert!(s.guacamole_json_find(&a.id).unwrap().is_none());
    // Each end is audited.
    let ended = s
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "login.ended")
        .count();
    assert_eq!(ended, 2);
}

/// A join, in the store: it watches the session open on the target of a live sign-in of the
/// same key whose connection has the `id` it names, the newest when there are several; an id
/// with no open session, or of another key's sign-in, joins nothing, with why.
#[test]
fn a_join_watches_the_session_its_id_has_open_under_its_key() {
    use crate::audit::Event;
    use store::NoJoin;
    let dir = tempfile::tempdir().unwrap();
    let mut s = crate::Store::open(dir.path()).unwrap();
    let watch = Join {
        id: "student-1".into(),
        read_only: false,
    };
    let (student, desk, _) = signed_in(
        &mut s,
        1000,
        &key().id(),
        &blob_of(b"s"),
        Some((Some("student-1"), false)),
        &[],
    );
    let desk = desk.unwrap();
    let (teacher, _, t_token) = signed_in(
        &mut s,
        1000,
        &key().id(),
        &blob_of(b"t"),
        None,
        &[("Watch", watch.clone())],
    );
    let (other, _, o_token) = signed_in(
        &mut s,
        1000,
        "gk-00000000",
        &blob_of(b"o"),
        None,
        &[("Watch", watch.clone())],
    );
    s.guacamole_json_redeem(&t_token, 1001).unwrap().unwrap();
    s.guacamole_json_redeem(&o_token, 1001).unwrap().unwrap();
    let not_open = Some(Err(NoJoin::NotOpen("student-1".into())));
    // Nothing open yet.
    assert_eq!(
        s.guacamole_json_join(&teacher.id, "Watch", 1002).unwrap(),
        not_open
    );
    assert_eq!(
        s.guacamole_json_join(&teacher.id, "Nothing", 1002).unwrap(),
        None
    );
    assert_eq!(
        s.guacamole_json_joins_of(&teacher.id).unwrap(),
        [("Watch".to_owned(), watch.clone())]
    );
    // The student opens its connection: the teacher joins that session, another key's sign-in
    // doesn't.
    let opened = |session: &str| {
        (
            student.id.clone(),
            session.to_owned(),
            Event::SessionOpened {
                kind: "terminal",
                target: desk.clone(),
                ssh_user: "deploy".into(),
                handle: None,
                user: None,
            },
        )
    };
    let (actor, session, event) = opened("s-1");
    s.audit_append(&actor, &session, &event, 1003).unwrap();
    assert_eq!(
        s.guacamole_json_join(&teacher.id, "Watch", 1004).unwrap(),
        Some(Ok(("s-1".to_owned(), "terminal".to_owned())))
    );
    assert!(
        s.guacamole_json_joins(&teacher.id, &desk, &student.id, 1004)
            .unwrap()
    );
    assert_eq!(
        s.guacamole_json_join(&other.id, "Watch", 1004).unwrap(),
        not_open
    );
    assert!(
        !s.guacamole_json_joins(&other.id, &desk, &student.id, 1004)
            .unwrap()
    );
    // Nor one that names it as another sign-in's.
    assert!(
        !s.guacamole_json_joins(&teacher.id, &desk, &other.id, 1004)
            .unwrap()
    );
    // A newer session of the same connection is the one joined.
    let (actor, session, event) = opened("s-2");
    s.audit_append(&actor, &session, &event, 1005).unwrap();
    assert_eq!(
        s.guacamole_json_join(&teacher.id, "Watch", 1006).unwrap(),
        Some(Ok(("s-2".to_owned(), "terminal".to_owned())))
    );
    // Closed, it is joined no more.
    for session in ["s-1", "s-2"] {
        let closed = Event::SessionClosed {
            kind: "terminal",
            reason: "exited".into(),
        };
        s.audit_append(&student.id, session, &closed, 1007).unwrap();
    }
    assert_eq!(
        s.guacamole_json_join(&teacher.id, "Watch", 1008).unwrap(),
        not_open
    );
    // Nor once the joiner's sign-in has expired.
    let (actor, session, event) = opened("s-3");
    s.audit_append(&actor, &session, &event, 1009).unwrap();
    assert!(
        s.guacamole_json_joins(&teacher.id, &desk, &student.id, 1010)
            .unwrap()
    );
    assert!(
        !s.guacamole_json_joins(&teacher.id, &desk, &student.id, teacher.expires_at)
            .unwrap()
    );
}

/// A singleUse blob is spent as it signs in, and a blob when a singleUse connection of it first
/// opens: refused after, until its expires. A connection that isn't singleUse opens again.
#[test]
fn a_single_use_blob_or_connection_spends_its_blob() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = crate::Store::open(dir.path()).unwrap();
    // A singleUse blob: spent as it signs in, so a second sign-in of it is refused.
    let once = store::Blob {
        single_use: true,
        ..blob_of(b"once")
    };
    assert!(!s.guacamole_json_spent(&once.mark, 1000).unwrap());
    signed_in(&mut s, 1000, &key().id(), &once, None, &[]);
    assert!(s.guacamole_json_spent(&once.mark, 1001).unwrap());
    let again = store::SignIn {
        id: new_sign_in_id(),
        username: "a".into(),
        key_id: key().id(),
        address: "192.0.2.1".into(),
        created_at: 1001,
        expires_at: 4600,
    };
    assert_eq!(
        s.guacamole_json_sign_in(&again, &once, &[], &[], &Default::default(), 1001)
            .unwrap()
            .err(),
        Some(Refused::Spent)
    );
    // Until its expires, after which the purge forgets it.
    assert!(!s.guacamole_json_spent(&once.mark, 1_000_000).unwrap());
    s.guacamole_json_purge(1_000_000).unwrap();
    assert!(!s.guacamole_json_spent(&once.mark, 999_999).unwrap());

    // A singleUse connection: it opens once, and spends its blob as it does.
    let blob = blob_of(b"desk");
    let (_, desk, _) = signed_in(&mut s, 1000, &key().id(), &blob, Some((None, true)), &[]);
    let desk = desk.unwrap();
    assert!(!s.guacamole_json_spent(&blob.mark, 1001).unwrap());
    assert_eq!(s.guacamole_json_open(&desk, 1001).unwrap(), Ok(()));
    assert!(s.guacamole_json_spent(&blob.mark, 1002).unwrap());
    assert_eq!(
        s.guacamole_json_open(&desk, 1002).unwrap(),
        Err(store::NotOpened::Spent)
    );
    // Another connection opens as often as it is asked, and a target that isn't a sign-in's
    // opens as any target does.
    let (_, web, _) = signed_in(
        &mut s,
        1000,
        &key().id(),
        &blob_of(b"web"),
        Some((None, false)),
        &[],
    );
    let web = web.unwrap();
    for at in [1001, 1002] {
        assert_eq!(s.guacamole_json_open(&web, at).unwrap(), Ok(()));
    }
    assert!(!s.guacamole_json_spent(&blob_of(b"web").mark, 1003).unwrap());
    assert_eq!(s.guacamole_json_open("dev-ssh", 1003).unwrap(), Ok(()));
}
