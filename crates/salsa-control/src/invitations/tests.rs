use super::*;
use crate::first_run::{Code, digest_of};

fn new(email: &str, roles: &[&str]) -> NewInvitation {
    NewInvitation {
        email: email.into(),
        name: "Pat".into(),
        roles: roles.iter().map(|r| (*r).to_owned()).collect(),
    }
}

fn passkey(credential: &[u8]) -> NewPasskey {
    NewPasskey {
        handle: [9; HANDLE_LEN],
        credential_id: credential.to_vec(),
        passkey: "{\"k\":1}".into(),
    }
}

/// The kinds of admin, as the edge passes them: `[admin] roles` alone.
fn admins() -> AdminRoles {
    AdminRoles {
        admins: vec!["admin".into()],
        sysadmins: Vec::new(),
        auditor: "auditor".into(),
        approvers: Vec::new(),
    }
}

/// A store with the admin who invites: `u-admin`, a local user holding `admin`.
fn with_admin(dir: &std::path::Path) -> Store {
    let mut store = Store::open(dir).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at) VALUES ('u-admin', 'local', 'u-admin', 'ada@example.test', 1, \
               'Ada Admin', 0, 0)",
            [],
        )
        .unwrap();
    store.grant("ada@example.test", "admin", 0).unwrap();
    store
}

fn count(store: &Store, sql: &str) -> i64 {
    store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// What an invitation writes: (users, passkeys, grants, audit entries).
fn rows(store: &Store) -> [i64; 4] {
    [
        count(store, "SELECT count(*) FROM users"),
        count(store, "SELECT count(*) FROM passkeys"),
        count(store, "SELECT count(*) FROM role_grants"),
        count(store, "SELECT count(*) FROM audit"),
    ]
}

/// An invitation is found by its code's SHA-256 alone (the store holds no code), is used once, in
/// one transaction that makes the local account with its passkey and its roles' grants, and is
/// refused after with how it stands: used, withdrawn or expired.
#[test]
fn an_invitation_makes_a_local_account_once_with_its_roles() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = with_admin(dir.path());
    let code = Code::generate();
    let digest = code.digest();
    assert_eq!(digest_of(&code.display()), Some(digest));
    assert_eq!(digest_of(&code.display().to_lowercase()), Some(digest));
    assert_eq!(digest_of("not a code"), None);

    let made = store
        .create_invitation(
            &new("pat@example.test", &["lab", "ops"]),
            &digest,
            "u-admin",
            100,
        )
        .unwrap()
        .unwrap();
    assert!(crate::is_id(&made.id, "i-"), "{}", made.id);
    assert_eq!(
        (made.expires_at, made.standing(100), made.roles.clone()),
        (
            100 + TTL_S,
            Standing::Live,
            vec!["lab".into(), "ops".into()]
        )
    );
    // No code in any column: its SHA-256 alone.
    let stored: Vec<u8> = store
        .conn
        .query_row("SELECT code_sha256 FROM invitations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, digest.to_vec());
    assert_eq!(
        store.invitation_by_code(&digest).unwrap(),
        Some(made.clone())
    );
    assert_eq!(store.pending_invitations().unwrap(), vec![made.clone()]);
    // Nothing is granted until it is used.
    assert_eq!(
        count(
            &store,
            "SELECT count(*) FROM role_grants WHERE email = 'pat@example.test'"
        ),
        0
    );

    // A second invitation for the email while the first is live: refused, as is one for a user's.
    let other = Code::generate().digest();
    assert_eq!(
        store
            .create_invitation(&new("pat@example.test", &[]), &other, "u-admin", 101)
            .unwrap(),
        Err(NotInvited::Invited(made.id.clone()))
    );

    // Used: the account, its passkey, the grants, and the invitation marked used.
    let before = rows(&store);
    let user = store
        .accept_invitation(
            &made.id,
            &passkey(b"cred-1"),
            &admins(),
            "198.51.100.7",
            200,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        rows(&store),
        [before[0] + 1, before[1] + 1, before[2] + 2, before[3] + 2]
    );
    let person = store.person(&user).unwrap().unwrap();
    assert!(person.is_local());
    assert_eq!(
        (
            person.user.email.as_deref(),
            person.user.email_verified,
            person.user.name.as_deref(),
            person.passkeys
        ),
        (Some("pat@example.test"), true, Some("Pat"), 1)
    );
    assert_eq!(store.roles_of(&user).unwrap(), ["lab", "ops"]);
    let audit: Vec<(String, String, String)> = store
        .audit_entries(0)
        .unwrap()
        .into_iter()
        .map(|e| (e.actor, e.action, e.subject))
        .collect();
    assert_eq!(
        audit,
        [
            (
                "u-admin".into(),
                "invitation.created".into(),
                made.id.clone()
            ),
            (
                "u-admin".into(),
                "role.granted".into(),
                "pat@example.test".into()
            ),
            (user.clone(), "invitation.accepted".into(), made.id.clone()),
        ]
    );
    assert!(store.pending_invitations().unwrap().is_empty());
    assert_eq!(
        store.invitation(&made.id).unwrap().unwrap().standing(201),
        Standing::Used {
            at: 200,
            user_id: user.clone()
        }
    );

    // A second use: refused as used, nothing written.
    let before = rows(&store);
    assert_eq!(
        store
            .accept_invitation(
                &made.id,
                &passkey(b"cred-2"),
                &admins(),
                "198.51.100.7",
                202
            )
            .unwrap(),
        Err(NotAccepted::Gone(Some(Standing::Used {
            at: 200,
            user_id: user
        })))
    );
    assert_eq!(rows(&store), before);
    // And the email is a user's now.
    assert!(matches!(
        store
            .create_invitation(&new("pat@example.test", &[]), &other, "u-admin", 203)
            .unwrap(),
        Err(NotInvited::IsAUser { .. })
    ));
    assert_eq!(
        store
            .accept_invitation(
                "i-000000000000000000000000",
                &passkey(b"cred-3"),
                &admins(),
                "198.51.100.7",
                204
            )
            .unwrap(),
        Err(NotAccepted::Gone(None))
    );
}

/// An admin withdraws a pending invitation (an expired one too), audited; its link is then refused
/// as withdrawn, and a new invitation for the email may be made. An expired one is refused as
/// expired, and doesn't hold its email.
#[test]
fn an_invitation_is_withdrawn_or_expires_before_it_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = with_admin(dir.path());
    let first = Code::generate().digest();
    let made = store
        .create_invitation(&new("sam@example.test", &["lab"]), &first, "u-admin", 100)
        .unwrap()
        .unwrap();

    // The caller's check refuses: nothing changes.
    let refused = store
        .withdraw_invitation(&made.id, "u-admin", 110, |_| Err("stale"))
        .unwrap();
    assert_eq!(refused, Err(NotWithdrawn::Refused("stale")));
    assert!(store.invitation(&made.id).unwrap().unwrap().is_pending());

    let gone = store
        .withdraw_invitation(&made.id, "u-other", 120, |_| Ok::<(), ()>(()))
        .unwrap()
        .unwrap();
    assert_eq!(gone.standing(121), Standing::Withdrawn { at: 120 });
    let last = store.audit_entries(0).unwrap().pop().unwrap();
    assert_eq!(
        (
            last.actor.as_str(),
            last.action.as_str(),
            last.subject.as_str()
        ),
        ("u-other", "invitation.withdrawn", made.id.as_str())
    );
    assert_eq!(
        store
            .withdraw_invitation(&made.id, "u-admin", 130, |_| Ok::<(), ()>(()))
            .unwrap(),
        Err(NotWithdrawn::NotFound)
    );
    let before = rows(&store);
    assert_eq!(
        store
            .accept_invitation(
                &made.id,
                &passkey(b"cred-1"),
                &admins(),
                "198.51.100.7",
                140
            )
            .unwrap(),
        Err(NotAccepted::Gone(Some(Standing::Withdrawn { at: 120 })))
    );
    assert_eq!(rows(&store), before);

    // Expired: refused as such, listed until withdrawn, and the email may be invited again.
    let second = Code::generate().digest();
    let late = store
        .create_invitation(&new("sam@example.test", &[]), &second, "u-admin", 200)
        .unwrap()
        .unwrap();
    let after = 200 + TTL_S;
    assert_eq!(late.standing(after), Standing::Expired);
    assert_eq!(
        store
            .accept_invitation(
                &late.id,
                &passkey(b"cred-2"),
                &admins(),
                "198.51.100.7",
                after
            )
            .unwrap(),
        Err(NotAccepted::Gone(Some(Standing::Expired)))
    );
    assert_eq!(store.pending_invitations().unwrap(), vec![late.clone()]);
    let third = Code::generate().digest();
    assert!(
        store
            .create_invitation(&new("sam@example.test", &[]), &third, "u-admin", after)
            .unwrap()
            .is_ok()
    );
}

/// A live invitation is blocked, refused before and at its use with nothing written, while its
/// email has an account (the person signed in through the identity provider since it was made) or
/// while its author holds no admin role (revoked): Users lists it so, with its author's name.
/// A revoked admin's invitation granted admin.
#[test]
fn an_invitation_is_blocked_while_its_email_is_taken_or_its_author_is_no_admin() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = with_admin(dir.path());
    let erin = store
        .create_invitation(
            &new("erin@example.test", &["lab"]),
            &Code::generate().digest(),
            "u-admin",
            100,
        )
        .unwrap()
        .unwrap();
    let yy = store
        .create_invitation(
            &new("yy@example.test", &["admin"]),
            &Code::generate().digest(),
            "u-admin",
            101,
        )
        .unwrap()
        .unwrap();
    assert_eq!(store.invitation_blocked(&erin, &admins()).unwrap(), None);
    let listed = store.pending_invitations_listed(&admins(), 102).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|p| (p.blocked, p.created_by_name.as_deref()))
            .collect::<Vec<_>>(),
        [(None, Some("Ada Admin")), (None, Some("Ada Admin"))]
    );

    // Erin signs in through the identity provider: her invitation is blocked as taken.
    store
        .upsert_user(
            &crate::users::Identity {
                issuer: "https://idp.example".into(),
                subject: "erin".into(),
                email: Some("Erin@example.test".into()),
                email_verified: true,
                name: Some("Erin".into()),
            },
            110,
        )
        .unwrap();
    assert_eq!(
        store.invitation_blocked(&erin, &admins()).unwrap(),
        Some(Blocked::Taken)
    );
    let before = rows(&store);
    assert_eq!(
        store
            .accept_invitation(
                &erin.id,
                &passkey(b"cred-1"),
                &admins(),
                "198.51.100.7",
                111
            )
            .unwrap(),
        Err(NotAccepted::Blocked(Blocked::Taken))
    );
    assert_eq!(rows(&store), before);
    // A new invitation names her account by her name.
    assert_eq!(
        store
            .create_invitation(
                &new("erin@example.test", &[]),
                &Code::generate().digest(),
                "u-admin",
                112
            )
            .unwrap()
            .map_err(|e| match e {
                NotInvited::IsAUser { name, .. } => name,
                NotInvited::Invited(_) => None,
            }),
        Err(Some("Erin".into()))
    );

    // Ada loses admin: what she made is blocked, and grants nothing.
    store.revoke("ada@example.test", "admin").unwrap();
    assert_eq!(
        store.invitation_blocked(&yy, &admins()).unwrap(),
        Some(Blocked::InviterNotAdmin)
    );
    let before = rows(&store);
    assert_eq!(
        store
            .accept_invitation(&yy.id, &passkey(b"cred-2"), &admins(), "198.51.100.7", 120)
            .unwrap(),
        Err(NotAccepted::Blocked(Blocked::InviterNotAdmin))
    );
    assert_eq!(rows(&store), before);
    let listed = store.pending_invitations_listed(&admins(), 121).unwrap();
    assert_eq!(
        listed.iter().map(|p| p.blocked).collect::<Vec<_>>(),
        [Some(Blocked::Taken), Some(Blocked::InviterNotAdmin)]
    );
    // Holding one of `[admin] roles` is what counts: with `ops` among them, Ada's `ops` will do.
    store.grant("ada@example.test", "ops", 122).unwrap();
    // Admin roles: as a sysadmin, Ada couldn't have made an invitation that gives `admin`, so it
    // stays blocked; one that gives a role of no kind of admin isn't.
    let sysadmin = AdminRoles {
        sysadmins: vec!["ops".into()],
        ..admins()
    };
    assert_eq!(
        store.invitation_blocked(&yy, &sysadmin).unwrap(),
        Some(Blocked::InviterNotAdmin)
    );
    let lab = store
        .create_invitation(
            &new("lee@example.test", &["lab"]),
            &Code::generate().digest(),
            "u-admin",
            122,
        )
        .unwrap()
        .unwrap();
    assert_eq!(store.invitation_blocked(&lab, &sysadmin).unwrap(), None);
    assert!(
        store
            .withdraw_invitation(&lab.id, "u-admin", 122, |_| Ok::<(), ()>(()))
            .unwrap()
            .is_ok()
    );
    let ops = AdminRoles {
        admins: vec!["admin".to_owned(), "ops".to_owned()],
        ..admins()
    };
    assert_eq!(store.invitation_blocked(&yy, &ops).unwrap(), None);
    assert!(
        store
            .accept_invitation(&yy.id, &passkey(b"cred-2"), &ops, "198.51.100.7", 123)
            .unwrap()
            .is_ok()
    );
    // An expired invitation is listed as expired, not blocked.
    let late = 101 + TTL_S;
    assert_eq!(
        store
            .pending_invitations_listed(&admins(), late)
            .unwrap()
            .iter()
            .map(|p| p.blocked)
            .collect::<Vec<_>>(),
        [None]
    );
}

/// A sign-in link adds a passkey to the local account it names, once, and makes and grants nothing:
/// the first admin's with no email given. The account's next link withdraws it; Users' list has
/// neither; and an account of the identity provider's, one turned off, and an email nobody has
/// get none.
#[test]
fn a_sign_in_link_adds_a_passkey_to_an_account_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = with_admin(dir.path());
    let link = |store: &mut Store, email: Option<&str>, now| {
        store
            .create_sign_in_link(email, &Code::generate().digest(), "cli:0", now)
            .unwrap()
    };
    assert_eq!(link(&mut store, None, 10), Err(NoLink::NoFirstAdmin));
    let first = "INSERT INTO first_run (id, user_id, done_at) VALUES (1, 'u-admin', 1)";
    store.conn.execute(first, []).unwrap();
    let old = link(&mut store, None, 100).unwrap();
    let made = link(&mut store, Some("ada@example.test"), 101).unwrap();
    assert_eq!(made.link_for(), Some("u-admin"));
    assert_eq!(made.expires_at, 101 + LINK_TTL_S);
    assert!(store.pending_invitations().unwrap().is_empty());
    let accept = |store: &mut Store, id: &str, credential: &[u8], now| {
        store
            .accept_invitation(id, &passkey(credential), &admins(), "198.51.100.7", now)
            .unwrap()
    };
    let before = rows(&store);
    assert_eq!(
        accept(&mut store, &old.id, b"c0", 102),
        Err(NotAccepted::Gone(Some(Standing::Withdrawn { at: 101 })))
    );
    assert_eq!(
        accept(&mut store, &made.id, b"c0", 101 + LINK_TTL_S),
        Err(NotAccepted::Gone(Some(Standing::Expired)))
    );
    assert_eq!(rows(&store), before);
    assert_eq!(
        accept(&mut store, &made.id, b"c1", 103),
        Ok("u-admin".into())
    );
    assert_eq!(
        rows(&store),
        [before[0], before[1] + 1, before[2], before[3] + 1]
    );
    let last = store.audit_entries(0).unwrap().pop().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.action.as_str(), &last.detail),
        (
            "u-admin",
            "passkey.added",
            &serde_json::json!({"address": "198.51.100.7"})
        )
    );
    assert!(matches!(
        accept(&mut store, &made.id, b"c2", 104),
        Err(NotAccepted::Gone(Some(Standing::Used { .. })))
    ));

    // Turned off after its link was made: the link is refused, and no other is made.
    let made = link(&mut store, None, 110).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO disabled_users VALUES ('u-admin', 2, 'u-x')",
            [],
        )
        .unwrap();
    assert_eq!(
        accept(&mut store, &made.id, b"c3", 111),
        Err(NotAccepted::Blocked(Blocked::AccountOff))
    );
    assert_eq!(link(&mut store, None, 112), Err(NoLink::Off));
    let erin = crate::users::Identity {
        issuer: "https://idp.example".into(),
        subject: "erin".into(),
        email: Some("erin@example.test".into()),
        email_verified: true,
        name: None,
    };
    store.upsert_user(&erin, 113).unwrap();
    assert_eq!(
        link(&mut store, Some("erin@example.test"), 114),
        Err(NoLink::NotLocal)
    );
    assert_eq!(
        link(&mut store, Some("no@example.test"), 115),
        Err(NoLink::NoAccount)
    );
}

/// A grant to an email no one has signed in with: the roles it didn't hold, audited once as the
/// admin; the person has them at their first sign-in.
#[test]
fn an_admin_grants_roles_to_an_email_before_its_first_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store.grant("kim@example.test", "ops", 1).unwrap();
    let audit = store.audit_entries(0).unwrap().len();
    let roles = |names: &[&str]| names.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        store
            .grant_to_email("kim@example.test", &roles(&["ops", "lab"]), "u-admin", 5)
            .unwrap(),
        ["lab", "ops"]
    );
    let entries = store.audit_entries(0).unwrap();
    assert_eq!(entries.len(), audit + 1);
    let last = entries.last().unwrap();
    assert_eq!(
        (
            last.actor.as_str(),
            last.action.as_str(),
            last.subject.as_str(),
            &last.detail
        ),
        (
            "u-admin",
            "role.granted",
            "kim@example.test",
            &serde_json::json!({"roles": ["lab"]})
        )
    );
    // Nothing new: nothing audited.
    store
        .grant_to_email("kim@example.test", &roles(&["lab"]), "u-admin", 6)
        .unwrap();
    assert_eq!(store.audit_entries(0).unwrap().len(), audit + 1);
}

/// An invitation is good once with several nodes too. Two connections, each a thread's own as a
/// node's is, accept the same invitation at the same moment, with a passkey each: one makes the
/// account, the other is told the invitation is used, and one account, one passkey and one
/// `invitation.accepted` exist. SQLite lets one writer in at a time; on Postgres the seam's
/// writer lock does.
#[test]
fn an_invitation_accepted_on_two_connections_at_once_is_used_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let mut store = with_admin(state);
    for round in 0..25u8 {
        let made = store
            .create_invitation(
                &new(&format!("pat{round}@example.test"), &["ops"]),
                &Code::generate().digest(),
                "u-admin",
                100,
            )
            .unwrap()
            .unwrap();
        let before = rows(&store);
        let start = std::sync::Barrier::new(2);
        let outcomes: Vec<Result<String, NotAccepted>> = std::thread::scope(|scope| {
            let accepting: Vec<_> = (0..2u8)
                .map(|side| {
                    let (start, id) = (&start, made.id.as_str());
                    scope.spawn(move || {
                        let mut store = Store::open(state).unwrap();
                        let passkey = NewPasskey {
                            handle: [1 + round * 2 + side; HANDLE_LEN],
                            credential_id: vec![round, side],
                            passkey: "{\"k\":1}".into(),
                        };
                        start.wait();
                        store
                            .accept_invitation(id, &passkey, &admins(), "198.51.100.7", 200)
                            .unwrap()
                    })
                })
                .collect();
            accepting.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let accepted: Vec<&String> = outcomes.iter().filter_map(|o| o.as_ref().ok()).collect();
        assert_eq!(accepted.len(), 1, "round {round}: {outcomes:?}");
        assert!(
            outcomes
                .iter()
                .any(|o| matches!(o, Err(NotAccepted::Gone(Some(Standing::Used { .. }))))),
            "round {round}: {outcomes:?}"
        );
        // One account, one passkey, the grant, and two entries (role.granted, invitation.accepted).
        assert_eq!(
            rows(&store),
            [before[0] + 1, before[1] + 1, before[2] + 1, before[3] + 2],
            "round {round}"
        );
        assert_eq!(
            store
                .invitation(&made.id)
                .unwrap()
                .unwrap()
                .user_id
                .as_deref(),
            Some(accepted[0].as_str())
        );
    }
    assert!(store.audit_verify().unwrap().is_ok());
}
