use super::*;
use crate::users::Identity;

fn sign_in(store: &mut Store, sub: &str, email: Option<&str>, verified: bool, at: i64) -> String {
    store
        .upsert_user(
            &Identity {
                issuer: "https://idp.example".into(),
                subject: sub.into(),
                email: email.map(Into::into),
                email_verified: verified,
                name: Some(format!("Name {sub}")),
            },
            at,
        )
        .unwrap()
}

fn settings(roles: &[&str], disabled: bool) -> UserSettings {
    UserSettings {
        roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        disabled,
    }
}

/// People in the store: the list and its search, an edit's grants and
/// audit, and what turning off takes away and turning on gives back.
#[test]
fn people_are_listed_edited_and_turned_off_in_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = sign_in(&mut store, "a", Some("Alice@Example.test"), true, 1);
    let bob = sign_in(&mut store, "b", Some("bob@example.test"), false, 2);
    let carol = sign_in(&mut store, "c", None, true, 3);
    store.grant("alice@example.test", "ops", 1).unwrap();
    store.grant("bob@example.test", "ops", 1).unwrap();

    // The list, by created_at then id, its search and its cursor.
    let ids = |found: Vec<Person>| found.into_iter().map(|p| p.user.id).collect::<Vec<_>>();
    assert_eq!(
        ids(store.people(None, None, 10).unwrap()),
        [alice.clone(), bob.clone(), carol.clone()]
    );
    assert_eq!(
        ids(store.people(Some("EXAMPLE"), None, 10).unwrap()),
        [alice.clone(), bob.clone()]
    );
    assert_eq!(
        ids(store.people(Some("name c"), None, 10).unwrap()),
        std::slice::from_ref(&carol)
    );
    assert!(store.people(Some("%"), None, 10).unwrap().is_empty());
    assert_eq!(
        ids(store.people(None, Some((1, &alice)), 1).unwrap()),
        std::slice::from_ref(&bob)
    );

    // Roles are the verified email's grants; an unverified one has none.
    let a = store.person(&alice).unwrap().unwrap();
    assert_eq!(a.settings, settings(&["ops"], false));
    assert_eq!(a.verified_email().as_deref(), Some("alice@example.test"));
    assert_eq!(
        store.person(&bob).unwrap().unwrap().settings,
        settings(&[], false)
    );
    assert_eq!(store.person("u-none").unwrap(), None);

    // An edit: the email's grants become the set, each change audited as the actor.
    let changed = store
        .put_user_settings(
            &alice,
            &settings(&["lab", "prod"], false),
            "u-admin",
            None,
            5,
            |_, _| Ok::<(), ()>(()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(changed.person.settings, settings(&["lab", "prod"], false));
    assert!(!changed.turned_off);
    assert_eq!(store.roles_of(&alice).unwrap(), ["lab", "prod"]);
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
                "u-admin",
                "role.granted",
                "alice@example.test",
                serde_json::json!({"roles": ["lab", "prod"]})
            ),
            (
                "u-admin",
                "role.revoked",
                "alice@example.test",
                serde_json::json!({"roles": ["ops"]})
            ),
        ]
    );
    // The same set again audits nothing; a refused check writes nothing.
    let n = store.audit_entries(0).unwrap().len();
    store
        .put_user_settings(
            &alice,
            &settings(&["lab", "prod"], false),
            "u-admin",
            None,
            6,
            |_, _| Ok::<(), ()>(()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .put_user_settings(
                &alice,
                &settings(&[], true),
                "u-admin",
                None,
                6,
                |_, _| Err("no")
            )
            .unwrap(),
        Err(NotPut::Refused("no"))
    );
    assert_eq!(
        store
            .put_user_settings(
                "u-none",
                &settings(&[], true),
                "u-admin",
                None,
                6,
                |_, _| { Ok::<(), ()>(()) }
            )
            .unwrap(),
        Err(NotPut::NotFound)
    );
    assert_eq!(store.audit_entries(0).unwrap().len(), n);

    // Turned off: no roles, no session, and the settings still show the roles.
    let token = store
        .create_session(&alice, crate::sessions::Method::Oidc, 600, 6)
        .unwrap();
    let changed = store
        .put_user_settings(
            &alice,
            &settings(&["lab", "prod"], true),
            "u-admin",
            None,
            7,
            |_, _| Ok::<(), ()>(()),
        )
        .unwrap()
        .unwrap();
    assert!(changed.turned_off);
    assert_eq!(changed.person.disabled_at, Some(7));
    assert_eq!(changed.person.settings, settings(&["lab", "prod"], true));
    assert!(store.is_disabled(&alice).unwrap());
    assert!(store.roles_of(&alice).unwrap().is_empty());
    assert_eq!(store.session(token.expose(), 8).unwrap(), None);
    let new = store
        .create_session(&alice, crate::sessions::Method::Oidc, 600, 8)
        .unwrap();
    assert_eq!(
        store.session(new.expose(), 8).unwrap(),
        None,
        "no session while off"
    );
    // The change, then the end of the session it ended, by the admin.
    let mut two = store.audit_entries(2).unwrap();
    let ended = two.remove(1);
    assert_eq!(
        (ended.actor.as_str(), ended.action.as_str(), ended.detail),
        (
            "u-admin",
            "login.ended",
            serde_json::json!({"reason": "turned_off", "method": "oidc", "address": null, "owner": alice})
        )
    );
    assert!(ended.subject.starts_with("ls-"));
    let last = two.remove(0);
    assert_eq!(
        (
            last.actor.as_str(),
            last.action.as_str(),
            last.subject.as_str(),
            last.detail
        ),
        (
            "u-admin",
            "user.disabled",
            alice.as_str(),
            serde_json::json!({"email": "Alice@Example.test"})
        )
    );

    // On again: the roles are back, and a session works.
    let changed = store
        .put_user_settings(
            &alice,
            &settings(&["lab", "prod"], false),
            "u-admin",
            None,
            9,
            |_, _| Ok::<(), ()>(()),
        )
        .unwrap()
        .unwrap();
    assert!(!changed.turned_off);
    assert_eq!(changed.person.disabled_at, None);
    assert_eq!(store.roles_of(&alice).unwrap(), ["lab", "prod"]);
    assert!(store.session(new.expose(), 9).unwrap().is_some());
    assert_eq!(store.audit_entries(1).unwrap()[0].action, "user.enabled");

    // An unverified email's grants are never touched.
    store
        .put_user_settings(&bob, &settings(&[], false), "u-admin", None, 10, |_, _| {
            Ok::<(), ()>(())
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .list_grants()
            .unwrap()
            .iter()
            .filter(|g| g.email == "bob@example.test")
            .count(),
        1
    );
}

/// Admin roles: removing a user deletes the account in one transaction: their email's grants,
/// their passkeys, sign-in sessions, connected apps and connector tokens, and what Salsa kept for
/// them alone, audited as the admin. Another user's rows stay; a refused removal writes nothing;
/// and the person, signing in again through the identity provider, is a new user with no roles.
#[test]
fn removing_a_user_deletes_their_account_and_what_it_held() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = sign_in(&mut store, "a", Some("Alice@Example.test"), true, 1);
    let bob = sign_in(&mut store, "b", Some("bob@example.test"), true, 2);
    for email in ["alice@example.test", "bob@example.test"] {
        store.grant(email, "lab", 1).unwrap();
        store.grant(email, "ops", 1).unwrap();
    }
    // What each of them holds: a row in every table that names a person.
    for (n, user) in [(1, &alice), (2, &bob)] {
        let run = |sql: &str| store.conn.execute(sql, params![user, n]).unwrap();
        run(
            "INSERT INTO passkeys (id, user_id, credential_id, passkey, created_at) \
             VALUES ('pk-' || ?2, ?1, CAST('c' || ?2 AS BLOB), '{}', 1)",
        );
        run(
            "INSERT INTO oauth_clients (id, client_id, kind, name, redirect_uris, refresh, \
             created_at, updated_at) VALUES ('mc-' || ?2, 'app-' || ?2 || ?1, 'hosted', 'App', \
             '[]', 1, 1, 1)",
        );
        run(
            "INSERT INTO oauth_grants (id, user_id, client, assurance, created_at) \
             VALUES ('g-' || ?2, ?1, 'mc-' || ?2, 'low', 1)",
        );
        run(
            "INSERT INTO oauth_refresh_tokens (token_sha256, grant_id, assurance, created_at, \
             expires_at) VALUES (CAST('r' || ?2 || ?1 AS BLOB), 'g-' || ?2, 'low', 1, 9999)",
        );
        run(
            "INSERT INTO connector_tokens (id, token_sha256, user_id, name, audience, tools, \
             targets, created_at, expires_at) VALUES ('ct-' || ?2, CAST('t' || ?2 AS BLOB), ?1, \
             'laptop', 'mcp', '[]', '[]', 1, 9999)",
        );
        run("INSERT INTO preferences (principal, document, updated_at) VALUES (?1, '{}', ?2)");
        run(
            "INSERT INTO push_subscriptions (id, principal, endpoint, p256dh, auth, user_agent, \
             created_at) VALUES ('ps-' || ?2, ?1, 'https://push.example/' || ?2, x'01', x'02', \
             'ua', 1)",
        );
        run(
            "INSERT INTO teams_links (principal, user_id, aad_object_id, name, tenant, \
             service_url, conversation, linked_at) VALUES (?1, 't-' || ?2, 'o', 'n', 't', 's', \
             'c', 1)",
        );
        run(
            "INSERT INTO chat_links (principal, chat, user_id, workspace, name, channel, \
             linked_at) VALUES (?1, 'slack', 'U' || ?2, 'T', 'n', 'D', 1)",
        );
        run("INSERT INTO recent_targets (actor, target, at, seq) VALUES (?1, 'web-1', 'now', ?2)");
        store
            .create_session(user, crate::sessions::Method::Oidc, 600, 3)
            .unwrap();
    }
    const TABLES: [&str; 12] = [
        "users",
        "role_grants",
        "passkeys",
        "oauth_grants",
        "oauth_refresh_tokens",
        "connector_tokens",
        "login_sessions",
        "preferences",
        "push_subscriptions",
        "teams_links",
        "chat_links",
        "recent_targets",
    ];
    let counts = |store: &Store| {
        TABLES.map(|table| {
            store
                .conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        })
    };
    let before = counts(&store);
    assert_eq!(before, [2, 4, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2]);
    let n = store.audit_entries(0).unwrap().len();

    // Refused by the caller's check, which sees the user and the caller's own row: nothing written.
    let refused = store
        .remove_user(&alice, "u-admin", Some(&bob), 4, |person, caller| {
            assert_eq!(person.user.id, alice);
            assert_eq!(caller.map(|c| c.id.clone()), Some(bob.clone()));
            Err("no")
        })
        .unwrap();
    assert_eq!(refused, Err(NotPut::Refused("no")));
    assert_eq!(
        store
            .remove_user("u-nobody", "u-admin", None, 4, |_, _| Ok::<(), ()>(()))
            .unwrap(),
        Err(NotPut::NotFound)
    );
    assert_eq!(counts(&store), before);
    assert_eq!(store.audit_entries(0).unwrap().len(), n);

    // Removed: every row of hers is gone, and each of Bob's stays.
    let removed = store
        .remove_user(&alice, "u-admin", None, 5, |_, _| Ok::<(), ()>(()))
        .unwrap()
        .unwrap();
    assert_eq!(removed.user.id, alice);
    assert_eq!(removed.settings, settings(&["lab", "ops"], false));
    assert_eq!(counts(&store), [1, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]);
    assert_eq!(store.person(&alice).unwrap(), None);
    assert_eq!(store.roles_of(&bob).unwrap(), ["lab", "ops"]);
    assert_eq!(store.people(None, None, 10).unwrap().len(), 1);
    // Audited as the admin: her roles revoked, the removal with what went, her session's end.
    let entries = store.audit_entries(0).unwrap();
    let said: Vec<_> = entries[n..]
        .iter()
        .map(|e| {
            assert_eq!(e.actor, "u-admin");
            (e.action.as_str(), e.subject.clone(), e.detail.clone())
        })
        .collect();
    assert_eq!(said.len(), 3);
    assert_eq!(
        said[0],
        (
            "role.revoked",
            "alice@example.test".to_owned(),
            serde_json::json!({"roles": ["lab", "ops"]})
        )
    );
    assert_eq!(
        said[1],
        (
            "user.removed",
            alice.clone(),
            serde_json::json!({"email": "Alice@Example.test", "passkeys": 1, "apps": 1, "tokens": 1})
        )
    );
    assert_eq!(said[2].0, "login.ended");
    assert_eq!(
        said[2].2,
        serde_json::json!({"reason": "removed", "method": "oidc", "address": null, "owner": alice})
    );

    // She signs in again through the identity provider: a new user, with no roles.
    let again = sign_in(&mut store, "a", Some("Alice@Example.test"), true, 6);
    assert_ne!(again, alice);
    assert!(store.roles_of(&again).unwrap().is_empty());

    // A user with no verified email has no grants to revoke: the removal alone is audited.
    let carol = sign_in(&mut store, "c", None, false, 7);
    let n = store.audit_entries(0).unwrap().len();
    store
        .remove_user(&carol, "u-admin", None, 8, |_, _| Ok::<(), ()>(()))
        .unwrap()
        .unwrap();
    let entries = store.audit_entries(0).unwrap();
    assert_eq!(entries.len(), n + 1);
    assert_eq!(
        (entries[n].action.as_str(), entries[n].detail.clone()),
        (
            "user.removed",
            serde_json::json!({"email": null, "passkeys": 0, "apps": 0, "tokens": 0})
        )
    );
}

/// Admin roles: a role is of one kind of admin at most, an admin changes any role, and a sysadmin
/// any that makes no kind of admin.
#[test]
fn only_an_admin_changes_a_role_that_makes_a_kind_of_admin() {
    let kinds = AdminRoles {
        admins: vec!["admin".into(), "boss".into()],
        sysadmins: vec!["ops".into()],
        auditor: "auditor".into(),
        approvers: vec!["approve".into()],
    };
    let roles = |names: &[&str]| names.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>();
    assert_eq!(kinds.kind("boss"), Some(AdminKind::Admin));
    assert_eq!(kinds.kind("ops"), Some(AdminKind::Sysadmin));
    assert_eq!(kinds.kind("auditor"), Some(AdminKind::Auditor));
    assert_eq!(kinds.kind("approve"), Some(AdminKind::Approver));
    assert_eq!(kinds.kind("lab"), None);
    // Approver role: an approver, or an admin, approves; a sysadmin or an auditor doesn't.
    assert!(kinds.approves(&roles(&["lab", "approve"])) && kinds.approves(&roles(&["boss"])));
    assert!(!kinds.approves(&roles(&["ops", "auditor", "lab"])));
    assert!(kinds.admin(&roles(&["lab", "boss"])) && !kinds.admin(&roles(&["ops", "auditor"])));
    assert!(kinds.administers(&roles(&["ops"])) && kinds.administers(&roles(&["admin"])));
    assert!(!kinds.administers(&roles(&["auditor", "lab"])));
    // An admin: any role. A sysadmin (and anyone else): none that makes a kind of admin.
    let every = roles(&["lab", "ops", "auditor", "admin"]);
    assert_eq!(kinds.may_change(&roles(&["admin"]), &every), Ok(()));
    assert_eq!(
        kinds.may_change(&roles(&["ops"]), &roles(&["lab", "web"])),
        Ok(())
    );
    for (changed, kind) in [
        ("admin", AdminKind::Admin),
        ("ops", AdminKind::Sysadmin),
        ("auditor", AdminKind::Auditor),
        ("approve", AdminKind::Approver),
    ] {
        assert_eq!(
            kinds.may_change(&roles(&["ops", "auditor"]), &roles(&["lab", changed])),
            Err(Reserved {
                role: changed.to_owned(),
                kind
            })
        );
    }
}

/// With 5,000 people, 201 roles, 400 agents and 1,000 targets, a page of
/// users (with a search or not, after a cursor or not) is two statements and a page of roles four,
/// as with a handful; each reads at most the rows asked for, in its order by an index; and the
/// pages walked one after another are the whole list, once each.
#[test]
fn a_page_of_people_or_roles_is_a_few_statements_whatever_their_number() {
    const PEOPLE: usize = 5_000;
    const ROLES: usize = 200;
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let team = |i: usize| format!("team-{:03}", i % ROLES);
    let statements = |store: &Store, read: &dyn Fn(&Store) -> usize| {
        let before = crate::db::statements_run();
        let rows = read(store);
        (crate::db::statements_run() - before, rows)
    };
    let people_page =
        |q: Option<&'static str>, limit| move |s: &Store| s.people(q, None, limit).unwrap().len();
    let roles_page = |limit| move |s: &Store| s.role_holders(None, limit).unwrap().len();

    // A handful first: the same statements as at thousands.
    sign_in(&mut store, "few", Some("few@example.test"), true, 1);
    store.grant("few@example.test", "ops", 1).unwrap();
    assert_eq!(statements(&store, &people_page(None, 51)), (2, 1));
    assert_eq!(statements(&store, &roles_page(51)), (4, 1));
    store
        .conn
        .execute("DELETE FROM users", [])
        .and_then(|_| store.conn.execute("DELETE FROM role_grants", []))
        .unwrap();

    {
        let tx = store.conn.unchecked_transaction().unwrap();
        for p in 0..PEOPLE {
            let email = format!("person-{p:04}@seed.test");
            tx.execute(
                "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
                 last_login_at) VALUES (?1, 'https://seed.invalid', ?2, ?3, 1, ?4, ?5, ?5)",
                params![
                    format!("u-{p:04}"),
                    format!("person-{p:04}"),
                    email,
                    format!("Person {p:04}"),
                    // Ten people a second, so that a cursor's time is shared and its id decides.
                    (p / 10) as i64
                ],
            )
            .unwrap();
            for role in [team(p), "staff".to_owned()] {
                tx.execute(
                    "INSERT INTO role_grants (email, role, created_at) VALUES (?1, ?2, 1)",
                    params![email, role],
                )
                .unwrap();
            }
        }
        for a in 0..2 * ROLES {
            tx.execute(
                "INSERT INTO service_principals (id, name, jwk, jkt, created_at) \
                 VALUES (?1, ?2, '{}', ?1, 1)",
                params![format!("sp-{a:04}"), format!("agent-{a:04}")],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO principal_roles (principal, role) VALUES (?1, ?2)",
                params![format!("sp-{a:04}"), team(a)],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let entries: Vec<_> = (0..5 * ROLES)
        .map(|i| {
            crate::inventory::TargetInput {
                roles: vec![team(i)],
                ..crate::inventory::tests::input(&format!("zz-{i:04}"))
            }
            .check()
            .unwrap()
        })
        .collect();
    store.add_targets(&entries, 1).unwrap();
    // A role only an agent's sandbox target holds isn't listed.
    let mut sandbox = crate::inventory::Target::vnc(
        "sbx-other".into(),
        "sbx.invalid".into(),
        443,
        None,
        vec!["sbx-only".into()],
    );
    sandbox.sandbox = Some(crate::inventory::Sandbox {
        owner: "sp-other".into(),
        expires_at: i64::MAX,
    });
    store.register_sandbox_target(&sandbox, 1).unwrap();

    // Users: two statements, the page and its people's roles, with a search or not.
    assert_eq!(statements(&store, &people_page(None, 51)), (2, 51));
    assert_eq!(
        statements(&store, &people_page(Some("PERSON-49"), 51)),
        (2, 51)
    );
    assert_eq!(
        statements(&store, &people_page(Some("Person 4999"), 51)),
        (2, 1)
    );
    let first = store.people(None, None, 3).unwrap();
    assert_eq!(first[2].user.id, "u-0002");
    assert_eq!(first[2].settings.roles, ["staff", "team-002"]);
    // Walked page by page from a cursor of (created_at, id), the whole list, once each.
    let mut seen: Vec<String> = Vec::new();
    loop {
        let last = seen.last().map(|id| {
            let p: usize = id["u-".len()..].parse().unwrap();
            ((p / 10) as i64, id.clone())
        });
        let page = store
            .people(None, last.as_ref().map(|(at, id)| (*at, id.as_str())), 200)
            .unwrap();
        assert!(page.len() <= 200);
        if page.is_empty() {
            break;
        }
        seen.extend(page.into_iter().map(|p| p.user.id));
    }
    assert_eq!(seen.len(), PEOPLE);
    assert!(seen.windows(2).all(|w| w[0] < w[1]));

    // Roles: four statements, the page's names and each kind of holder of them.
    assert_eq!(statements(&store, &roles_page(51)), (4, 51));
    let page = store.role_holders(None, 51).unwrap();
    let staff = page.iter().find(|r| r.role == "staff").unwrap();
    assert_eq!(staff.emails.count, PEOPLE as i64);
    assert_eq!(
        staff.emails.first,
        (0..ROLE_SHOWN)
            .map(|p| format!("person-{p:04}@seed.test"))
            .collect::<Vec<_>>()
    );
    assert_eq!((staff.principals.count, staff.targets.count), (0, 0));
    // "staff" is first, then the teams.
    assert_eq!(page[0].role, "staff");
    let t7 = &page[8];
    assert_eq!(t7.role, "team-007");
    assert_eq!(t7.emails.count, (PEOPLE / ROLES) as i64);
    assert_eq!(t7.emails.first.len(), ROLE_SHOWN);
    assert_eq!(t7.principals.count, 2);
    assert_eq!(t7.principals.first, ["agent-0007", "agent-0207"]);
    assert_eq!(t7.targets.count, 5);
    assert_eq!(
        t7.targets.first,
        ["zz-0007", "zz-0207", "zz-0407", "zz-0607", "zz-0807"]
    );
    let mut roles: Vec<String> = Vec::new();
    loop {
        let page = store
            .role_holders(roles.last().map(String::as_str), 51)
            .unwrap();
        if page.is_empty() {
            break;
        }
        roles.extend(page.into_iter().map(|r| r.role));
    }
    assert_eq!(roles.len(), ROLES + 1);
    assert!(roles.windows(2).all(|w| w[0] < w[1]));
    assert!(!roles.iter().any(|r| r == "sbx-only"));

    // The reads' plans, on SQLite: each by an index, in its order, with no scan of a whole table
    // and no sort of every row.
    if store.backend() == crate::db::Backend::Sqlite {
        let plan = |sql: &str, args: &[&dyn crate::db::ToSql]| -> String {
            let rows: Vec<String> = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(args, |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            rows.join("\n")
        };
        let users = plan(&people_sql(), params![1, "u-0010", "%4%", 51]);
        assert!(users.contains("users_created"), "{users}");
        assert!(!users.contains("TEMP B-TREE"), "{users}");
        let mut plans = vec![users, plan(&roles_sql(), params!["team-100", 51])];
        for kind in &HOLDERS {
            plans.push(plan(
                &holders_sql(kind, 2),
                params![10, "staff", "team-007"],
            ));
        }
        // A table is only searched by a key or an index; what is scanned is the statement's own
        // rows: the page's, a subquery's, a constant's.
        for plan in plans {
            for line in plan.lines().filter(|l| l.starts_with("SCAN ")) {
                assert!(
                    [
                        "SCAN page",
                        "SCAN x",
                        "SCAN CONSTANT ROW",
                        "SCAN (subquery-"
                    ]
                    .iter()
                    .any(|own| line.starts_with(own)),
                    "{plan}"
                );
            }
        }
    }
}
