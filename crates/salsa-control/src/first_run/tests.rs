use super::*;

fn roles(names: &[&str]) -> Vec<String> {
    names.iter().map(|r| (*r).to_owned()).collect()
}

fn jwk() -> crate::ticket::Jwk {
    crate::oauth::client::ClientKey::from_pkcs8(&crate::oauth::client::ClientKey::generate_pkcs8())
        .unwrap()
        .jwk()
        .clone()
}

fn admin(email: &str, credential: &[u8]) -> FirstAdmin {
    FirstAdmin {
        email: email.into(),
        name: "Root".into(),
        handle: [7; HANDLE_LEN],
        credential_id: credential.to_vec(),
        passkey: "{\"k\":1}".into(),
        role: "admin".into(),
    }
}

fn count(store: &Store, sql: &str) -> i64 {
    store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Every table's rows, for "writes nothing".
fn rows(store: &Store) -> [i64; 5] {
    [
        count(store, "SELECT count(*) FROM users"),
        count(store, "SELECT count(*) FROM passkeys"),
        count(store, "SELECT count(*) FROM role_grants"),
        count(store, "SELECT count(*) FROM first_run"),
        count(store, "SELECT count(*) FROM audit"),
    ]
}

/// Open on an empty store; closed by a grant of an admin role (to an email
/// that never signed in) and by a service principal's, not by another role's; done is forever,
/// even with every admin role revoked.
#[test]
fn first_run_is_open_until_an_admin_exists_and_never_after_it_completes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let admins = roles(&["admin", "boss"]);
    assert!(store.first_run_open(&admins).unwrap());

    // Another role leaves it open; a grant of either admin role closes it, and a revoke opens
    // it again while it isn't done.
    store.grant("ops@example.test", "ops", 1).unwrap();
    assert!(store.first_run_open(&admins).unwrap());
    for role in ["admin", "boss"] {
        store.grant("me@example.test", role, 1).unwrap();
        assert!(!store.first_run_open(&admins).unwrap(), "{role}");
        assert!(store.first_run_open(&roles(&["other"])).unwrap(), "{role}");
        store.revoke("me@example.test", role).unwrap();
        assert!(store.first_run_open(&admins).unwrap(), "{role}");
    }

    // A service principal's admin role closes it; another of its roles doesn't.
    store
        .add_principal("ci", &jwk(), &roles(&["ops"]), 1)
        .unwrap();
    assert!(store.first_run_open(&admins).unwrap());
    store
        .add_principal("bot", &jwk(), &roles(&["boss"]), 1)
        .unwrap();
    assert!(!store.first_run_open(&admins).unwrap());
    assert!(store.remove_principal("bot").unwrap());
    assert!(store.first_run_open(&admins).unwrap());

    // Completed: closed, and it stays closed with every admin role revoked.
    let id = store
        .complete_first_run(&admin("root@example.test", b"c1"), &admins, 10)
        .unwrap()
        .unwrap();
    assert!(!store.first_run_open(&admins).unwrap());
    store.revoke("root@example.test", "admin").unwrap();
    assert_eq!(store.roles_of(&id).unwrap(), Vec::<String>::new());
    assert!(!store.first_run_open(&admins).unwrap());
    assert!(!store.first_run_open(&roles(&["other"])).unwrap());
}

/// The finish's writes in one transaction (the local user, the
/// passkey, the grant, `first_run`, `role.granted` and `setup.completed` as the new user); a
/// second finish, or one on a closed server, writes nothing; a credential already registered
/// rolls the rest back.
#[test]
fn the_first_run_makes_a_local_admin_in_one_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let admins = roles(&["admin"]);
    // Someone signed in through the IdP with a passkey: their credential id is taken.
    let other = store
        .upsert_user(
            &crate::users::Identity {
                issuer: "https://idp.example".into(),
                subject: "o".into(),
                email: Some("other@example.test".into()),
                email_verified: true,
                name: None,
            },
            1,
        )
        .unwrap();
    store
        .insert_passkey(&other, b"taken", "{}", 1)
        .unwrap()
        .unwrap();
    let before = rows(&store);
    assert_eq!(
        store
            .complete_first_run(&admin("root@example.test", b"taken"), &admins, 5)
            .unwrap(),
        Err(NotDone::AlreadyRegistered)
    );
    assert_eq!(rows(&store), before, "a refused finish writes nothing");
    assert!(store.first_run_open(&admins).unwrap());

    let id = store
        .complete_first_run(&admin("root@example.test", b"c1"), &admins, 10)
        .unwrap()
        .unwrap();
    assert!(id.starts_with("u-") && id.len() == 26, "{id}");
    let user = store.user(&id).unwrap().unwrap();
    assert_eq!(
        user,
        crate::users::User {
            id: id.clone(),
            issuer: LOCAL_ISSUER.into(),
            subject: id.clone(),
            email: Some("root@example.test".into()),
            email_verified: true,
            name: Some("Root".into()),
            created_at: 10,
            last_login_at: 10,
        }
    );
    assert_eq!(store.passkey_handle(&id).unwrap(), Some([7; HANDLE_LEN]));
    let passkeys = store.passkeys(&id).unwrap();
    assert_eq!(passkeys.len(), 1);
    assert_eq!(store.credential_ids(&id).unwrap(), [b"c1".to_vec()]);
    assert_eq!(store.roles_of(&id).unwrap(), ["admin"]);
    let done: (String, i64) = store
        .conn
        .query_row("SELECT user_id, done_at FROM first_run", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(done, (id.clone(), 10));
    let entries = store.audit_entries(0).unwrap();
    let got: Vec<_> = entries
        .iter()
        .map(|e| {
            (
                e.actor.as_str(),
                e.action.as_str(),
                e.subject.as_str(),
                e.detail.clone(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                id.as_str(),
                "role.granted",
                "root@example.test",
                serde_json::json!({"roles": ["admin"]})
            ),
            (
                id.as_str(),
                "setup.completed",
                id.as_str(),
                serde_json::json!({"email": "root@example.test", "role": "admin"})
            ),
        ]
    );
    assert!(store.audit_verify().unwrap().is_ok());

    // A second finish: closed, and nothing written.
    let before = rows(&store);
    assert_eq!(
        store
            .complete_first_run(&admin("two@example.test", b"c2"), &admins, 11)
            .unwrap(),
        Err(NotDone::Closed)
    );
    assert_eq!(rows(&store), before);

    // On a server closed by a CLI grant, nothing either.
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store.grant("me@example.test", "admin", 1).unwrap();
    let before = rows(&store);
    assert_eq!(
        store
            .complete_first_run(&admin("root@example.test", b"c1"), &admins, 10)
            .unwrap(),
        Err(NotDone::Closed)
    );
    assert_eq!(rows(&store), before);
}

/// The code's alphabet, groups and comparison.
#[test]
fn a_code_is_twenty_symbols_in_five_groups_and_compares_normalized() {
    let code = Code::generate();
    let shown = code.display();
    let groups: Vec<&str> = shown.split('-').collect();
    assert_eq!(groups.len(), 5, "{}", shown.as_str());
    for g in &groups {
        assert_eq!(g.len(), 4);
        assert!(g.bytes().all(|b| ALPHABET.contains(&b)), "{g}");
    }
    let plain: String = groups.concat();
    // A typed code is compared by its digest, which the store keeps.
    let matches = |typed: &str| digest_of(typed) == Some(code.digest());
    assert!(matches(&shown));
    assert!(matches(&plain));
    assert!(matches(&plain.to_ascii_lowercase()));
    assert!(matches(&groups.join(" ")));
    assert!(!matches(&plain[1..]));
    assert!(!matches(""));
    let mut wrong = plain.clone().into_bytes();
    wrong[19] = if wrong[19] == b'0' { b'1' } else { b'0' };
    assert!(!matches(std::str::from_utf8(&wrong).unwrap()));
    assert_ne!(
        Code::generate().display(),
        shown,
        "each start makes its own"
    );
    assert_eq!(
        line("https://salsa.example:8446/", &code).as_str(),
        format!(
            "salsa serve: first run: open https://salsa.example:8446/app/setup#code={} to make \
             the first admin",
            shown.as_str()
        )
    );
    assert!(check_name("Root").is_ok());
    assert!(check_name("").is_err());
    assert!(check_name(&"é".repeat(128)).is_ok());
    assert!(check_name(&"a".repeat(129)).is_err());
    assert!(check_name("a\nb").is_err());
    // A name of only spaces names nobody.
    assert!(check_name("   ").is_err());
    assert!(check_name("\u{a0} \u{2003}").is_err());
    assert!(check_name(" Pat ").is_ok());
}
