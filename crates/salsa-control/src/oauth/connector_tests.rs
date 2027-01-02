//! Connector tokens, jobs' owners, grants' targets and the rights they narrow.

use std::path::Path;

use crate::db::Connection;

use super::client_token::Subject;
use super::clients::Assurance;
use super::connector::*;
use super::server_tests::{FakeClock, RES, T0, count, strings, user};
use crate::inventory::TargetInput;
use crate::jobs::{JOB_RECORD_TTL_S, JobOwner};
use crate::store::DB_FILE;
use crate::{ClientPrincipal, ConnectorPrincipal, Principal, Store};

fn add_target(store: &mut Store, name: &str, roles: &[&str]) {
    let entry = TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: name.into(),
        kind: crate::inventory::TargetKind::Ssh,
        host: Some("10.0.0.1".into()),
        port: Some(22),
        url: None,
        headers: Vec::new(),
        user: "u".into(),
        host_key_sha256: Some("SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        tags: Vec::new(),
        cert_sha256: None,
        cert_ca: None,
        clipboard: None,
        clipboard_max_bytes: None,
        clipboard_formats: None,
        clipboard_max_image_bytes: None,
        files: None,
        files_via: None,
        class: None,
        audio: None,
        session_hosts: Vec::new(),
        rdp_login: Default::default(),
    }
    .check()
    .unwrap();
    store.add_target(&entry, false, 1).unwrap();
}

/// A store with alice (ops, lab) and bob (lab), and dev-ssh (ops) and lab-ssh (lab).
fn setup(dir: &Path) -> (Store, String, String) {
    let mut store = Store::open(dir).unwrap();
    add_target(&mut store, "dev-ssh", &["ops"]);
    add_target(&mut store, "lab-ssh", &["lab"]);
    let alice = user(&mut store, "alice");
    let bob = user(&mut store, "bob");
    store.grant("alice@example.test", "ops", T0).unwrap();
    store.grant("alice@example.test", "lab", T0).unwrap();
    store.grant("bob@example.test", "lab", T0).unwrap();
    (store, alice, bob)
}

fn mint(name: &str, tools: &[&str], targets: &[&str], ttl_s: i64) -> Mint {
    Mint {
        name: name.into(),
        tools: strings(tools),
        targets: strings(targets),
        ttl_s,
    }
}

#[test]
fn store_holds_connector_tokens_and_job_owners() {
    let dir = tempfile::tempdir().unwrap();

    // An empty database becomes version 12, the two tables empty and grants' targets a
    // column.
    let state = dir.path().join("state");
    let (mut store, alice, bob) = setup(&state);
    assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
    assert_eq!(
        (count(&store, "connector_tokens"), count(&store, "jobs")),
        (0, 0)
    );

    // A version 7 database, with a user, a client and a grant, becomes version 12: its rows kept,
    // the grant's targets NULL.
    let v7 = dir.path().join("v7");
    {
        std::fs::create_dir_all(&v7).unwrap();
        let conn = Connection::open(v7.join(DB_FILE)).unwrap();
        crate::store::sqlite_at(&conn, 7);
        conn.execute_batch(
            "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at) VALUES ('u-1', 'https://idp.example', 's', 'old@example.test', 1, \
               NULL, 1, 1);
             INSERT INTO oauth_clients VALUES ('mc-1', 'app', 'registered', 'App', '[]', 1, 1, 1);
             INSERT INTO oauth_grants VALUES ('g-1', 'u-1', 'mc-1', 'registered', 1, NULL);
             INSERT INTO audit VALUES (1, '{}', zeroblob(32));",
        )
        .unwrap();
    }
    let old = Store::open(&v7).unwrap();
    assert_eq!(old.version().unwrap(), crate::store::SCHEMA_VERSION);
    assert_eq!(
        (
            count(&old, "users"),
            count(&old, "oauth_grants"),
            count(&old, "audit"),
            count(&old, "connector_tokens"),
            count(&old, "jobs")
        ),
        (1, 1, 1, 0, 0)
    );
    assert_eq!(old.user_grants("u-1").unwrap()[0].targets, None);
    drop(old);

    // Connector tokens: stored by hash, found, listed newest first, unexpired only.
    let clock = FakeClock::at(T0);
    let tokens = ConnectorTokens::new(clock.clone(), RES);
    let a = tokens
        .mint(
            &mut store,
            &alice,
            &mint(
                "one",
                &["fs_read", "shell_run"],
                &["lab-ssh", "dev-ssh"],
                3600,
            ),
        )
        .unwrap()
        .unwrap();
    assert_eq!(a.row.tools, strings(&["shell_run", "fs_read"]));
    assert_eq!(a.row.targets, strings(&["dev-ssh", "lab-ssh"]));
    assert_eq!(a.row.audience, RES);
    let stored: (Vec<u8>, String, String) = store
        .conn
        .query_row(
            "SELECT token_sha256, tools, targets FROM connector_tokens WHERE id = ?1",
            [&a.row.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(stored.0, hash(&a.token).to_vec());
    assert_eq!(stored.1, r#"["shell_run","fs_read"]"#);
    assert_eq!(stored.2, r#"["dev-ssh","lab-ssh"]"#);
    let text: String = store
        .conn
        .query_row(
            "SELECT group_concat(id || name || audience) FROM connector_tokens",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!text.contains(a.token.as_str()), "only the hash is stored");
    clock.set(T0 + 1);
    let b = tokens
        .mint(
            &mut store,
            &alice,
            &mint("two", &["wait_event"], &["dev-ssh"], 300),
        )
        .unwrap()
        .unwrap();
    let ids = |store: &Store, now| -> Vec<String> {
        store
            .connector_tokens(&alice, now)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect()
    };
    assert_eq!(ids(&store, T0 + 1), [b.row.id.clone(), a.row.id.clone()]);
    assert!(store.connector_tokens(&bob, T0).unwrap().is_empty());
    assert_eq!(
        ids(&store, T0 + 301),
        std::slice::from_ref(&a.row.id),
        "an expired one isn't listed"
    );
    assert_eq!(store.connector_token(&a.row.id).unwrap().unwrap(), a.row);

    // Touched at most once a minute.
    let last = |store: &Store| {
        store
            .connector_token(&a.row.id)
            .unwrap()
            .unwrap()
            .last_used_at
    };
    assert_eq!(last(&store), None);
    clock.set(T0 + 10);
    tokens.check(&mut store, &a.token).unwrap().unwrap();
    assert_eq!(last(&store), Some(T0 + 10));
    clock.set(T0 + 70);
    tokens.check(&mut store, &a.token).unwrap().unwrap();
    assert_eq!(last(&store), Some(T0 + 10), "60 s isn't more than 60 s");
    clock.set(T0 + 71);
    let checked = tokens.check(&mut store, &a.token).unwrap().unwrap();
    assert_eq!(
        (last(&store), checked.last_used_at),
        (Some(T0 + 71), Some(T0 + 71))
    );

    // Revoked: only by its user, and then it is unknown.
    assert_eq!(
        store.revoke_connector_token(&a.row.id, Some(&bob)).unwrap(),
        None
    );
    let revoked = store
        .revoke_connector_token(&a.row.id, Some(&alice))
        .unwrap()
        .unwrap();
    assert_eq!(revoked.id, a.row.id);
    assert_eq!(
        store
            .revoke_connector_token(&a.row.id, Some(&alice))
            .unwrap(),
        None
    );
    assert_eq!(
        tokens
            .check(&mut store, &a.token)
            .unwrap()
            .unwrap_err()
            .reason,
        Reason::Unknown
    );
    store
        .audit_connector_token_revoked(&revoked, &alice, 2, T0 + 72)
        .unwrap();
    let entries = store.audit_entries(0).unwrap();
    let created = &entries[entries.len() - 3];
    assert_eq!(
        (
            created.action.as_str(),
            created.actor.as_str(),
            created.subject.as_str()
        ),
        ("connector_token.created", alice.as_str(), a.row.id.as_str())
    );
    assert_eq!(
        created.detail,
        serde_json::json!({"name": "one", "tools": ["shell_run", "fs_read"],
            "targets": ["dev-ssh", "lab-ssh"], "expires_at": crate::store::rfc3339(T0 + 3600)})
    );
    let last_entry = entries.last().unwrap();
    assert_eq!(
        (
            last_entry.action.as_str(),
            last_entry.actor.as_str(),
            last_entry.subject.as_str()
        ),
        ("connector_token.revoked", alice.as_str(), a.row.id.as_str())
    );
    assert_eq!(
        last_entry.detail,
        serde_json::json!({"name": "one", "sessions": 2})
    );

    // Purged when expired, at start.
    assert_eq!(store.purge_connector_tokens(T0 + 300).unwrap(), 0);
    assert_eq!(store.purge_connector_tokens(T0 + 301).unwrap(), 1);
    assert_eq!(count(&store, "connector_tokens"), 0);

    // Cascaded with their user.
    let c = tokens
        .mint(
            &mut store,
            &bob,
            &mint("bobs", &["shell_run"], &["lab-ssh"], 3600),
        )
        .unwrap()
        .unwrap();
    store
        .conn
        .execute("DELETE FROM users WHERE id = ?1", [&bob])
        .unwrap();
    assert_eq!(store.connector_token(&c.row.id).unwrap(), None);

    // Job owners: recorded, found, and purged 60 days after they were made, not before.
    let owner = |job: &str, at: i64| JobOwner {
        job: job.into(),
        target: "dev-ssh".into(),
        owner: alice.clone(),
        run: "r1".into(),
        created_at: at,
    };
    let j1 = owner("j-000000000000000000000001", T0);
    let j2 = JobOwner {
        run: String::new(),
        ..owner("j-000000000000000000000002", T0 + 100)
    };
    store.record_job(&j1, &[]).unwrap();
    store.record_job(&j2, &[]).unwrap();
    assert!(store.record_job(&j1, &[]).is_err(), "a job has one owner");
    // A record deletes the records of the jobs that ended it is given (a waiting run's checks'),
    // in its transaction: none when it fails.
    let (j4, j5) = (
        owner("j-000000000000000000000004", T0),
        owner("j-000000000000000000000005", T0),
    );
    store.record_job(&j4, &[]).unwrap();
    assert!(
        store
            .record_job(&j1, std::slice::from_ref(&j4.job))
            .is_err()
    );
    assert_eq!(store.job_owner(&j4.job).unwrap(), Some(j4.clone()));
    store
        .record_job(&j5, std::slice::from_ref(&j4.job))
        .unwrap();
    assert_eq!(store.job_owner(&j4.job).unwrap(), None);
    store.forget_jobs(std::slice::from_ref(&j5.job)).unwrap();
    assert_eq!(store.job_owner(&j5.job).unwrap(), None);
    assert_eq!(store.job_owner(&j1.job).unwrap(), Some(j1.clone()));
    assert_eq!(store.job_owner(&j2.job).unwrap(), Some(j2.clone()));
    assert_eq!(store.job_owner("j-000000000000000000000003").unwrap(), None);
    // What a person typed into a job, withheld from the agent:
    // a range opened and ended, a second opened, an ended one not ended again, one
    // from the same byte opened again; none for a job with no record; gone with the record.
    store.withhold_job_output(&j1.job, 100).unwrap();
    assert_eq!(store.job_withheld(&j1.job).unwrap(), [(100, None)]);
    store.end_withheld(&j1.job, 100, 250).unwrap();
    store.withhold_job_output(&j1.job, 300).unwrap();
    store.end_withheld(&j1.job, 100, 999).unwrap();
    assert_eq!(
        store.job_withheld(&j1.job).unwrap(),
        [(100, Some(250)), (300, None)]
    );
    store.withhold_job_output(&j1.job, 100).unwrap();
    assert_eq!(
        store.job_withheld(&j1.job).unwrap(),
        [(100, None), (300, None)]
    );
    assert!(store.job_withheld(&j2.job).unwrap().is_empty());
    assert!(
        store
            .withhold_job_output("j-000000000000000000000003", 0)
            .is_err(),
        "a range of a job with no record"
    );
    assert_eq!(store.purge_jobs(T0 + JOB_RECORD_TTL_S).unwrap(), 0);
    assert_eq!(store.purge_jobs(T0 + JOB_RECORD_TTL_S + 1).unwrap(), 1);
    assert_eq!(store.job_owner(&j1.job).unwrap(), None);
    assert!(store.job_withheld(&j1.job).unwrap().is_empty());
    assert_eq!(store.job_owner(&j2.job).unwrap(), Some(j2));
    // A user's agents' owners: their hosted clients' and connector tokens', each once; not their
    // agent runs' (which stop as runs do), nor another user's.
    for (job, who) in [
        (
            "j-000000000000000000000011",
            format!("ct-{}/for:{alice}", "a".repeat(24)),
        ),
        (
            "j-000000000000000000000012",
            format!("ct-{}/for:{alice}", "a".repeat(24)),
        ),
        (
            "j-000000000000000000000013",
            format!("mc-{}/for:{alice}", "b".repeat(24)),
        ),
        (
            "j-000000000000000000000014",
            format!("ru-{}/for:{alice}", "c".repeat(24)),
        ),
        (
            "j-000000000000000000000015",
            format!("ct-{}/for:{bob}", "d".repeat(24)),
        ),
    ] {
        store
            .record_job(
                &JobOwner {
                    owner: who,
                    ..owner(job, T0)
                },
                &[],
            )
            .unwrap();
    }
    assert_eq!(
        store.job_owners_for(&alice).unwrap(),
        [
            format!("ct-{}/for:{alice}", "a".repeat(24)),
            format!("mc-{}/for:{alice}", "b".repeat(24)),
        ]
    );
    assert_eq!(
        store.job_owners_for("u-000000000000000000000000").unwrap(),
        Vec::<String>::new()
    );

    // A grant's targets: NULL, or a sorted list, set by each consent.
    let client = store
        .add_client("app", "App", &strings(&["https://app.example/cb"]), T0)
        .unwrap();
    let (g, new) = store
        .consent(&alice, &client, Assurance::Registered, None, T0)
        .unwrap();
    assert!(new);
    assert_eq!(g.targets, None);
    let narrowed = strings(&["lab-ssh", "dev-ssh"]);
    let (g2, new) = store
        .consent(
            &alice,
            &client,
            Assurance::Registered,
            Some(&narrowed),
            T0 + 1,
        )
        .unwrap();
    assert!(!new, "a changed scope isn't a new grant");
    assert_eq!(
        (g2.id.as_str(), g2.targets.clone()),
        (g.id.as_str(), Some(strings(&["dev-ssh", "lab-ssh"])))
    );
    assert_eq!(
        store.grant_of(&alice, &client).unwrap().unwrap().targets,
        g2.targets
    );
    let raw: String = store
        .conn
        .query_row(
            "SELECT targets FROM oauth_grants WHERE id = ?1",
            [&g.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, r#"["dev-ssh","lab-ssh"]"#);
    let (g3, _) = store
        .consent(&alice, &client, Assurance::Registered, None, T0 + 2)
        .unwrap();
    assert_eq!(g3.targets, None);
    assert_eq!(store.user_grants(&alice).unwrap()[0].targets, None);
    let granted = store
        .audit_entries(0)
        .unwrap()
        .iter()
        .filter(|e| e.action == "consent.granted")
        .count();
    assert_eq!(granted, 1, "only the first consent is audited");
}

#[test]
fn connector_tokens_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let (mut store, alice, bob) = setup(dir.path());
    let clock = FakeClock::at(T0);
    let tokens = ConnectorTokens::new(clock.clone(), RES);

    // The format, and 32 random bytes each time.
    let a = tokens
        .mint(
            &mut store,
            &alice,
            &mint("a", &["shell_run"], &["dev-ssh"], 300),
        )
        .unwrap()
        .unwrap();
    let b = tokens
        .mint(
            &mut store,
            &alice,
            &mint("b", &["shell_run"], &["dev-ssh"], 86_400),
        )
        .unwrap()
        .unwrap();
    for t in [&a.token, &b.token] {
        assert_eq!(t.len(), 52);
        assert!(well_formed(t), "{}", t.as_str());
    }
    assert_ne!(a.token.as_str(), b.token.as_str());
    assert_ne!(a.token[9..], b.token[9..]);
    assert!(crate::is_id(&a.row.id, "ct-"), "{}", a.row.id);
    assert_ne!(a.row.id, b.row.id);
    let all: Vec<String> = (0..20)
        .map(|i| {
            tokens
                .mint(
                    &mut store,
                    &bob,
                    &mint(&format!("n{i}"), &["shell_run"], &["lab-ssh"], 300),
                )
                .unwrap()
                .unwrap()
                .token
                .to_string()
        })
        .collect();
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), all.len());

    // The form: the prefix and exactly 43 base64url characters.
    let body = &a.token[PREFIX.len()..];
    for bad in [
        String::new(),
        "salsa_ct_".into(),
        format!("salsa_ct_{}", &body[1..]),
        format!("salsa_ct_{body}A"),
        format!("SALSA_CT_{body}"),
        format!("salsa_cx_{body}"),
        format!("salsa_ct_{}+", &body[1..]),
        format!("salsa_ct_{}=", &body[1..]),
        format!(" salsa_ct_{body}"),
    ] {
        assert!(!well_formed(&bad), "{bad}");
        assert_eq!(
            tokens.check(&mut store, &bad).unwrap().unwrap_err(),
            Refused {
                reason: Reason::Malformed,
                id: None
            },
            "{bad}"
        );
    }

    // Each reason in order. Unknown: well formed, no row.
    let unknown = format!("salsa_ct_{}", "A".repeat(43));
    assert_eq!(
        tokens.check(&mut store, &unknown).unwrap().unwrap_err(),
        Refused {
            reason: Reason::Unknown,
            id: None
        }
    );
    // Expired at ttl_s exactly: valid a second before.
    assert_eq!(a.row.expires_at - a.row.created_at, 300);
    clock.set(T0 + 299);
    tokens.check(&mut store, &a.token).unwrap().unwrap();
    clock.set(T0 + 300);
    assert_eq!(
        tokens.check(&mut store, &a.token).unwrap().unwrap_err(),
        Refused {
            reason: Reason::Expired,
            id: Some(a.row.id.clone())
        }
    );
    // Expiry before the audience: an expired token for another cell is expired.
    store
        .conn
        .execute(
            "UPDATE connector_tokens SET audience = 'https://other.example/mcp'",
            [],
        )
        .unwrap();
    assert_eq!(
        tokens
            .check(&mut store, &a.token)
            .unwrap()
            .unwrap_err()
            .reason,
        Reason::Expired
    );
    // The audience, byte for byte.
    for audience in [
        "https://other.example/mcp",
        "https://salsa.example/mcp/",
        "https://SALSA.example/mcp",
        "https://salsa.example:443/mcp",
    ] {
        store
            .conn
            .execute(
                "UPDATE connector_tokens SET audience = ?2 WHERE id = ?1",
                [&b.row.id, audience],
            )
            .unwrap();
        assert_eq!(
            tokens.check(&mut store, &b.token).unwrap().unwrap_err(),
            Refused {
                reason: Reason::Audience,
                id: Some(b.row.id.clone())
            },
            "{audience}"
        );
    }
    store
        .conn
        .execute(
            "UPDATE connector_tokens SET audience = ?2 WHERE id = ?1",
            [&b.row.id, RES],
        )
        .unwrap();
    let row = tokens.check(&mut store, &b.token).unwrap().unwrap();
    assert_eq!(row.id, b.row.id);
    // Another cell's checks refuse it too.
    let other = ConnectorTokens::new(clock.clone(), "https://other.example/mcp");
    assert_eq!(
        other
            .check(&mut store, &b.token)
            .unwrap()
            .unwrap_err()
            .reason,
        Reason::Audience
    );

    // The composite id, and its principal.
    let id = format!("{}/for:{alice}", b.row.id);
    assert_eq!(row.principal(), id);
    let p = Principal::Connector(Box::new(ConnectorPrincipal::new(row.clone())));
    assert_eq!(p.id(), id);
    assert!(p.hosted());
    assert!(salsa_ipc::keys::valid_key_id(&format!(
        "agent:{id}/s:s-0123456789abcdef01234567"
    )));
    for tool in ["session_open", "session_close", "shell_run"] {
        assert!(p.may_call(tool), "{tool}");
    }
    for tool in ["shell_write", "fs_read", "fs_write", "wait_event"] {
        assert!(!p.may_call(tool), "{tool}");
    }
    assert!(Principal::User(alice.clone()).may_call("fs_write"));
    // No Debug of a mint's token: the row's Debug holds no token.
    assert!(!format!("{:?}", b.row).contains(b.token.as_str()));
    assert!(!format!("{p:?}").contains(b.token.as_str()));

    // A mint's refusals: a target the user may not use, existing or not; the cap.
    assert_eq!(
        tokens
            .mint(
                &mut store,
                &bob,
                &mint("x", &["shell_run"], &["dev-ssh"], 300)
            )
            .unwrap()
            .err(),
        Some(MintRefused::Target("dev-ssh".into()))
    );
    assert_eq!(
        tokens
            .mint(
                &mut store,
                &alice,
                &mint("x", &["shell_run"], &["dev-ssh", "nope-ssh"], 300)
            )
            .unwrap()
            .err(),
        Some(MintRefused::Target("nope-ssh".into()))
    );
    clock.set(T0);
    let have = store.connector_tokens(&alice, T0).unwrap().len();
    for i in have..MAX_CONNECTOR_TOKENS {
        tokens
            .mint(
                &mut store,
                &alice,
                &mint(&format!("c{i}"), &["shell_run"], &["dev-ssh"], 300),
            )
            .unwrap()
            .unwrap();
    }
    let before = count(&store, "connector_tokens");
    assert_eq!(
        tokens
            .mint(
                &mut store,
                &alice,
                &mint("one-too-many", &["shell_run"], &["dev-ssh"], 300)
            )
            .unwrap()
            .err(),
        Some(MintRefused::Cap)
    );
    assert_eq!(count(&store, "connector_tokens"), before, "nothing stored");
    // Expired ones don't count.
    clock.set(T0 + 300);
    tokens
        .mint(
            &mut store,
            &alice,
            &mint("later", &["shell_run"], &["dev-ssh"], 300),
        )
        .unwrap()
        .unwrap();
}

#[test]
fn effective_rights_intersect_user_grant_and_token() {
    let dir = tempfile::tempdir().unwrap();
    let (mut store, alice, _bob) = setup(dir.path());
    add_target(&mut store, "nobodys", &[]);
    let names = |store: &Store, p: &Principal| -> Vec<String> {
        store
            .usable_targets(p)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    };
    let may =
        |store: &Store, p: &Principal, name: &str| store.usable_target(p, name).unwrap().is_some();
    let both = strings(&["dev-ssh", "lab-ssh"]);

    // A user's roles.
    let user = Principal::User(alice.clone());
    assert_eq!(names(&store, &user), both);
    assert!(may(&store, &user, "lab-ssh") && !may(&store, &user, "nobodys"));

    // A client: with a NULL grant, its user's; with a narrowed one, the intersection.
    let subject = Subject {
        user: alice.clone(),
        client_id: "app".into(),
        client: "mc-000000000000000000000001".into(),
        grant: "g-000000000000000000000001".into(),
        assurance: Assurance::Registered,
    };
    let client = |targets: Option<&[&str]>| {
        Principal::Client(Box::new(ClientPrincipal::new(
            subject.clone(),
            targets.map(strings),
        )))
    };
    let all = client(None);
    assert_eq!(names(&store, &all), both);
    assert!(may(&store, &all, "lab-ssh"));
    let narrowed = client(Some(&["dev-ssh"]));
    assert_eq!(names(&store, &narrowed), ["dev-ssh"]);
    assert!(may(&store, &narrowed, "dev-ssh"));
    assert!(!may(&store, &narrowed, "lab-ssh"));
    assert!(!may(&store, &client(Some(&["nobodys"])), "nobodys"));

    // A connector token: its user's ∩ its targets.
    let tokens = ConnectorTokens::new(FakeClock::at(T0), RES);
    let minted = tokens
        .mint(
            &mut store,
            &alice,
            &mint("t", &["shell_run"], &["lab-ssh"], 3600),
        )
        .unwrap()
        .unwrap();
    let connector = Principal::Connector(Box::new(ConnectorPrincipal::new(minted.row)));
    assert_eq!(names(&store, &connector), ["lab-ssh"]);
    assert!(may(&store, &connector, "lab-ssh"));
    assert!(!may(&store, &connector, "dev-ssh"));
    assert!(!may(&store, &connector, "nobodys"));

    // A role revoked after minting: the token's target goes, the grant's too.
    store.revoke("alice@example.test", "lab").unwrap();
    assert!(names(&store, &connector).is_empty());
    assert!(!may(&store, &connector, "lab-ssh"));
    assert_eq!(names(&store, &all), ["dev-ssh"]);
    assert!(!may(&store, &all, "lab-ssh"));

    // A narrowed target the user no longer has: nothing.
    let lab_only = client(Some(&["lab-ssh"]));
    assert!(names(&store, &lab_only).is_empty());
    assert!(!may(&store, &lab_only, "lab-ssh"));
    assert!(!may(&store, &lab_only, "dev-ssh"));

    // A service principal and dev are as before.
    assert!(may(&store, &Principal::Dev, "nobodys"));
    assert_eq!(
        names(&store, &Principal::Dev),
        strings(&["dev-ssh", "lab-ssh", "nobodys"])
    );
}
