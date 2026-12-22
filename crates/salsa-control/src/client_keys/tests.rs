use super::*;
use crate::Principal;
use salsa_ipc::keys::Precondition;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const NOW: i64 = 1_000_000;

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

/// alice, a person with `roles`.
fn person(store: &mut Store, roles: &[&str]) -> Principal {
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    store.grant_roles("alice@example.test", &roles, 1).unwrap();
    let id = store
        .upsert_user(
            &crate::users::Identity {
                issuer: "https://idp.example".into(),
                subject: "a".into(),
                email: Some("alice@example.test".into()),
                email_verified: true,
                name: None,
            },
            10,
        )
        .unwrap();
    Principal::User(id)
}

fn grant(store: &mut Store, path: &str, role: &str) {
    let precondition = match store.admin_group(path).unwrap() {
        Some(group) => Precondition::Etag(group.etag()),
        None => Precondition::Absent,
    };
    store
        .put_group_if(path, &[role.to_owned()], &precondition, "u-admin", 2)
        .unwrap();
}

fn input(offers: Offers) -> KeyInput {
    KeyInput {
        folder: "floor-3".into(),
        offers,
        shell_user: offers.shell().then(|| "ops".to_owned()),
        admit: false,
        cap: 1000,
        per_minute: 1000,
        expires_at: NOW + 86_400,
    }
}

fn make(store: &mut Store, input: &KeyInput) -> NewKey {
    store
        .client_key_make(input, "u-admin", NOW)
        .unwrap()
        .unwrap()
}

fn enrol(store: &mut Store, key: &str, hostname: &str, at: i64) -> Result<KeyEnrolled, Refusal> {
    store
        .enrol_with_key(key, hostname, ItsShell::Sshd(Some(PIN)), at)
        .unwrap()
}

fn audit_count(store: &Store) -> u64 {
    store.audit_entries(0).unwrap().len() as u64
}

#[test]
fn a_host_name_gives_a_target_s_name_or_is_refused_with_why() {
    for (hostname, name) in [
        ("pc-01", "pc-01"),
        ("PC-01.corp.example.com", "pc-01"),
        ("  desk7\n", "desk7"),
        (&"a".repeat(63), &"a".repeat(63)),
    ] {
        assert_eq!(computer_name(hostname).as_deref(), Ok(name), "{hostname:?}");
    }
    for bad in [
        "",
        ".corp",
        "-pc",
        "pc_01",
        "sbx-1",
        // A sign-in by Guacamole's encrypted JSON's targets'.
        "gj-1",
        "GJ-pc.corp.example.com",
        &"a".repeat(64),
        "pc 1",
        "é",
    ] {
        let why = computer_name(bad).unwrap_err();
        assert!(why.contains("can't name a target"), "{bad:?}: {why}");
    }
    // A suffix and a shell's fit in 63, with no dash left at the cut.
    assert_eq!(fit("pc-01", "", true), "pc-01");
    assert_eq!(fit("pc-01", "-2", false), "pc-01-2");
    let long = format!("{}-{}", "a".repeat(56), "b".repeat(6));
    assert_eq!(fit(&long, "", true), "a".repeat(56));
    assert_eq!(fit(&long, "-12", false).len(), 63);
}

#[test]
fn a_key_s_rules_are_checked_when_it_is_made() {
    let (_dir, mut store) = store();
    let base = input(Offers::Both);
    let refused = |f: &dyn Fn(&mut KeyInput)| {
        let mut input = base.clone();
        f(&mut input);
        input.check(NOW).unwrap_err()
    };
    assert!(refused(&|i| i.folder = "Floor".into()).contains("folder"));
    assert!(refused(&|i| i.shell_user = None).contains("shell's user"));
    assert!(
        refused(&|i| {
            i.offers = Offers::Desktop;
        })
        .contains("takes no shell user")
    );
    assert!(refused(&|i| i.cap = 0).contains("1 to 100000"));
    assert!(refused(&|i| i.per_minute = MAX_PER_MINUTE + 1).contains("a minute"));
    assert!(refused(&|i| i.expires_at = NOW).contains("a year"));
    assert!(refused(&|i| i.expires_at = NOW + MAX_TTL_S + 1).contains("a year"));
    let before = audit_count(&store);
    let mut bad = base.clone();
    bad.cap = 0;
    assert!(
        store
            .client_key_make(&bad, "u-admin", NOW)
            .unwrap()
            .is_err()
    );
    assert_eq!(audit_count(&store), before, "a refusal writes nothing");

    let made = make(&mut store, &base);
    assert!(made.key.starts_with(KEY_PREFIX) && made.id.starts_with(ID_PREFIX));
    assert!(
        store.admin_group("floor-3").unwrap().is_some(),
        "its folder is made"
    );
    let keys = store.client_keys().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(
        (
            keys[0].made_by.as_str(),
            keys[0].enrolled,
            keys[0].live(NOW)
        ),
        ("u-admin", 0, true)
    );
    // The audit log has the key's id and its settings, never the key.
    let entries = store.audit_entries(10).unwrap();
    let made_entry = entries
        .iter()
        .find(|e| e.action == "client_key.made")
        .unwrap();
    assert_eq!(made_entry.subject, made.id);
    let log = format!("{entries:?}");
    assert!(!log.contains(made.key.as_str()), "{log}");
}

/// The item's first Done-when, at the store: with one key, 200 computers enrol into floor-3,
/// each a client target named from its host name with its shell beside it, and a person with
/// the folder's role may use both.
#[test]
fn one_key_enrols_two_hundred_computers_into_a_folder() {
    let (_dir, mut store) = store();
    grant(&mut store, "floor-3", "ops");
    let alice = person(&mut store, &["ops"]);
    let key = make(&mut store, &input(Offers::Both));
    for i in 0..200 {
        let hostname = format!("PC-{i:03}.corp.example");
        let enrolled = enrol(&mut store, &key.key, &hostname, NOW + 1).unwrap();
        assert_eq!(enrolled.target, format!("pc-{i:03}"));
        assert_eq!(
            enrolled.shell.as_deref(),
            Some(&*format!("pc-{i:03}-shell"))
        );
        assert_eq!(enrolled.shell_user.as_deref(), Some("ops"));
        assert!(!enrolled.waiting);
        assert_eq!(
            store.client_by_token(&enrolled.token).unwrap().as_deref(),
            Some(enrolled.target.as_str())
        );
    }
    let usable = store.usable_targets(&alice).unwrap();
    assert_eq!(usable.len(), 400);
    let pc = store.usable_target(&alice, "pc-123").unwrap().unwrap();
    assert!(pc.client && pc.kind == TargetKind::Vnc);
    let shell = store
        .usable_target(&alice, "pc-123-shell")
        .unwrap()
        .unwrap();
    assert_eq!(shell.kind, TargetKind::Ssh);
    assert_eq!(shell.client_computer(), Some("pc-123"));
    assert_eq!(shell.ssh.user, "ops");
    let state = store.client_state("pc-123", NOW + 2).unwrap().unwrap();
    assert_eq!(
        state.enrolled,
        Some(("PC-123.corp.example".to_owned(), NOW + 1))
    );
    assert_eq!(store.client_key(&key.id).unwrap().unwrap().enrolled, 200);
    // Each enrolment is in the audit log with its key.
    let entries = store.audit_entries(1000).unwrap();
    let enrolled: Vec<_> = entries
        .iter()
        .filter(|e| e.action == "client.enrolled")
        .collect();
    assert_eq!(enrolled.len(), 200);
    assert_eq!(enrolled[0].actor, "client:pc-000");
    assert_eq!(enrolled[0].detail["key"], key.id.as_str());
    assert_eq!(enrolled[0].detail["folder"], "floor-3");
    assert_eq!(enrolled[0].detail["shell"], "pc-000-shell");
    assert_eq!(enrolled[0].detail["waiting"], false);
    assert!(store.audit_verify().unwrap().is_ok());
}

#[test]
fn two_computers_of_one_name_get_two_and_a_desktop_key_makes_no_shell() {
    let (_dir, mut store) = store();
    let both = make(&mut store, &input(Offers::Both));
    let names = |e: KeyEnrolled| (e.target, e.shell);
    assert_eq!(
        names(enrol(&mut store, &both.key, "pc-01", NOW).unwrap()),
        ("pc-01".into(), Some("pc-01-shell".into()))
    );
    assert_eq!(
        names(enrol(&mut store, &both.key, "PC-01.other", NOW).unwrap()),
        ("pc-01-2".into(), Some("pc-01-2-shell".into()))
    );
    // A host name that is another's shell's name: told apart too.
    assert_eq!(
        names(enrol(&mut store, &both.key, "pc-01-shell", NOW).unwrap()),
        ("pc-01-shell-2".into(), Some("pc-01-shell-2-shell".into()))
    );
    // The longest name is cut to leave room for its shell's.
    let long = "a".repeat(63);
    let first = names(enrol(&mut store, &both.key, &long, NOW).unwrap());
    assert_eq!(first.0, "a".repeat(57));
    let second = names(enrol(&mut store, &both.key, &long, NOW).unwrap());
    assert_eq!(second.0, format!("{}-2", "a".repeat(55)));
    assert_eq!(second.1.unwrap().len(), 63);

    let desktop = make(&mut store, &input(Offers::Desktop));
    let alone = enrol(&mut store, &desktop.key, "pc-01", NOW).unwrap();
    assert_eq!((alone.target.as_str(), alone.shell), ("pc-01-3", None));
    // A desktop key needs no host key.
    assert!(
        store
            .enrol_with_key(&desktop.key, "pc-02", ItsShell::Sshd(None), NOW)
            .unwrap()
            .is_ok()
    );

    // A shell key: the computer's own target is in no folder; its shell is.
    let shell = make(&mut store, &input(Offers::Shell));
    let only = enrol(&mut store, &shell.key, "pc-03", NOW).unwrap();
    let groups = |store: &Store, name: &str| store.admin_target(name).unwrap().unwrap().entry.group;
    assert_eq!(groups(&store, "pc-03"), None);
    assert_eq!(
        groups(&store, only.shell.as_deref().unwrap()).as_deref(),
        Some("floor-3")
    );
    assert_eq!(groups(&store, "pc-01").as_deref(), Some("floor-3"));
}

#[test]
fn each_refusal_says_which_and_writes_nothing() {
    let (_dir, mut store) = store();
    let mut capped = input(Offers::Both);
    capped.cap = 2;
    let key = make(&mut store, &capped);
    let first = enrol(&mut store, &key.key, "pc-1", NOW).unwrap();
    enrol(&mut store, &key.key, "pc-2", NOW).unwrap();
    let before = audit_count(&store);
    let refused = |store: &mut Store, key: &str, hostname: &str, host_key: Option<&str>, at| {
        store
            .enrol_with_key(key, hostname, ItsShell::Sshd(host_key), at)
            .unwrap()
            .err()
            .unwrap()
    };
    assert_eq!(
        refused(&mut store, &key.key, "pc-3", Some(PIN), NOW),
        Refusal::Full { cap: 2 }
    );
    assert_eq!(
        refused(&mut store, "sek_nothing", "pc-3", Some(PIN), NOW),
        Refusal::Unknown
    );
    assert_eq!(
        refused(&mut store, "AAAA-BBBB", "pc-3", Some(PIN), NOW),
        Refusal::Unknown
    );
    let other = make(&mut store, &input(Offers::Both));
    assert_eq!(
        refused(&mut store, &other.key, "pc-3", Some(PIN), NOW + 86_400),
        Refusal::Expired
    );
    assert!(matches!(
        refused(&mut store, &other.key, "pc_3", Some(PIN), NOW),
        Refusal::Hostname(_)
    ));
    assert!(matches!(
        refused(&mut store, &other.key, "pc-3", None, NOW),
        Refusal::HostKey(why) if why.contains("--host-key")
    ));
    assert!(matches!(
        refused(&mut store, &other.key, "pc-3", Some("SHA256:short"), NOW),
        Refusal::HostKey(_)
    ));
    // Revoked: the next computer is refused; the one enrolled keeps its token.
    let before_revoke = audit_count(&store);
    assert_eq!(
        store.client_key_revoke(&key.id, "u-admin", NOW).unwrap(),
        Some(true)
    );
    assert_eq!(
        store.client_key_revoke(&key.id, "u-admin", NOW).unwrap(),
        Some(false)
    );
    assert_eq!(
        store.client_key_revoke("ek-none", "u-admin", NOW).unwrap(),
        None
    );
    assert_eq!(audit_count(&store), before_revoke + 1);
    let mut wide = input(Offers::Both);
    wide.cap = 10;
    let revoked = make(&mut store, &wide);
    enrol(&mut store, &revoked.key, "pc-9", NOW).unwrap();
    store
        .client_key_revoke(&revoked.id, "u-admin", NOW)
        .unwrap();
    let before_refused = audit_count(&store);
    assert_eq!(
        refused(&mut store, &revoked.key, "pc-10", Some(PIN), NOW),
        Refusal::Revoked
    );
    assert_eq!(
        audit_count(&store),
        before_refused,
        "a refusal writes nothing"
    );
    assert_eq!(
        store.client_by_token(&first.token).unwrap().as_deref(),
        Some("pc-1")
    );
    assert!(store.target("pc-9").unwrap().is_some());
    let _ = before;
    // Each reason is its own.
    let reasons: std::collections::BTreeSet<_> = [
        Refusal::Unknown,
        Refusal::Revoked,
        Refusal::Expired,
        Refusal::Full { cap: 1 },
        Refusal::RateLimited { retry_after: 1 },
        Refusal::Hostname(String::new()),
        Refusal::HostKey(String::new()),
    ]
    .iter()
    .map(Refusal::reason)
    .collect();
    assert_eq!(reasons.len(), 7);
}

/// A computer with no sshd (`--ssh off`, a Windows fleet without OpenSSH) enrols its desktop
/// alone with a key that offers both, and is refused by one that offers only the shell; one that
/// sends no host key is told about `--ssh off`.
#[test]
fn a_computer_with_no_shell_enrols_its_desktop_alone() {
    let (_dir, mut store) = store();
    let both = make(&mut store, &input(Offers::Both));
    let before = store.client_key(&both.id).unwrap().unwrap().enrolled;
    let alone = store
        .enrol_with_key(&both.key, "win-01", ItsShell::Off, NOW)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            alone.target.as_str(),
            alone.shell.as_deref(),
            alone.shell_user.as_deref()
        ),
        ("win-01", None, None)
    );
    assert!(store.target("win-01-shell").unwrap().is_none());
    let entry = store.admin_target("win-01").unwrap().unwrap().entry;
    assert_eq!(entry.group.as_deref(), Some("floor-3"));
    assert_eq!(
        store.client_key(&both.id).unwrap().unwrap().enrolled,
        before + 1
    );
    // The next one with its sshd has both, beside it.
    let full = enrol(&mut store, &both.key, "lin-01", NOW).unwrap();
    assert_eq!(full.shell.as_deref(), Some("lin-01-shell"));

    // With no host key and no --ssh off, the refusal names both ways out.
    let why = |store: &mut Store, key: &str, its_shell| match store
        .enrol_with_key(key, "win-02", its_shell, NOW)
        .unwrap()
    {
        Err(Refusal::HostKey(why)) => why,
        other => panic!(
            "not refused for its host key: {:?}",
            other.map(|e| e.target)
        ),
    };
    let both_why = why(&mut store, &both.key, ItsShell::Sshd(None));
    assert!(
        both_why.contains("--host-key") && both_why.contains("--ssh off"),
        "{both_why}"
    );
    let shell = make(&mut store, &input(Offers::Shell));
    let shell_why = why(&mut store, &shell.key, ItsShell::Off);
    assert!(
        shell_why.contains("--ssh off") && shell_why.contains("desktop"),
        "{shell_why}"
    );
    let shell_why = why(&mut store, &shell.key, ItsShell::Sshd(None));
    assert!(!shell_why.contains("--ssh off"), "{shell_why}");
    assert!(store.target("win-02").unwrap().is_none());

    // A desktop key takes either.
    let desktop = make(&mut store, &input(Offers::Desktop));
    for (host, its_shell) in [
        ("win-03", ItsShell::Off),
        ("win-04", ItsShell::Sshd(Some(PIN))),
    ] {
        let enrolled = store
            .enrol_with_key(&desktop.key, host, its_shell, NOW)
            .unwrap()
            .unwrap();
        assert_eq!(enrolled.shell, None);
    }
}

/// A flood from a leaked key is bounded: no more than its rate a minute, and never past its cap.
#[test]
fn a_key_enrols_at_most_its_rate_a_minute_and_its_cap_in_all() {
    let (_dir, mut store) = store();
    let mut slow = input(Offers::Desktop);
    slow.per_minute = 3;
    slow.cap = 5;
    let key = make(&mut store, &slow);
    for i in 0..3 {
        store
            .enrol_with_key(&key.key, &format!("pc-{i}"), ItsShell::Sshd(None), NOW + 10)
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        store
            .enrol_with_key(&key.key, "pc-3", ItsShell::Sshd(None), NOW + 30)
            .unwrap()
            .err(),
        Some(Refusal::RateLimited { retry_after: 40 })
    );
    // The next minute allows three more, of which the cap takes two.
    for i in 3..5 {
        store
            .enrol_with_key(&key.key, &format!("pc-{i}"), ItsShell::Sshd(None), NOW + 70)
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        store
            .enrol_with_key(&key.key, "pc-5", ItsShell::Sshd(None), NOW + 71)
            .unwrap()
            .err(),
        Some(Refusal::Full { cap: 5 })
    );
    assert_eq!(store.client_key(&key.id).unwrap().unwrap().enrolled, 5);
}

/// A key that asks for admission: the computer waits, usable by nobody, until an admin admits
/// it; refused, it is gone and its client's token with it.
#[test]
fn a_computer_waits_for_an_admin_until_admitted_or_refused() {
    let (_dir, mut store) = store();
    grant(&mut store, "floor-3", "ops");
    let alice = person(&mut store, &["ops"]);
    let mut asks = input(Offers::Both);
    asks.admit = true;
    let key = make(&mut store, &asks);
    let a = enrol(&mut store, &key.key, "pc-a", NOW).unwrap();
    let b = enrol(&mut store, &key.key, "pc-b", NOW).unwrap();
    assert!(a.waiting && b.waiting);
    assert!(store.usable_targets(&alice).unwrap().is_empty());
    assert!(store.client_waiting("pc-a").unwrap());
    let waiting = store.waiting_clients().unwrap();
    assert_eq!(
        waiting
            .iter()
            .map(|w| (w.target.as_str(), w.shell.as_deref(), w.folder.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("pc-a", Some("pc-a-shell"), Some("floor-3")),
            ("pc-b", Some("pc-b-shell"), Some("floor-3"))
        ]
    );

    assert!(store.client_admit("pc-a", "u-admin", NOW + 1).unwrap());
    assert!(
        !store.client_admit("pc-a", "u-admin", NOW + 1).unwrap(),
        "once"
    );
    assert!(!store.client_waiting("pc-a").unwrap());
    let mut usable: Vec<String> = store
        .usable_targets(&alice)
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    usable.sort();
    assert_eq!(usable, ["pc-a", "pc-a-shell"]);
    // An admitted computer isn't refused: that is a removal.
    assert!(!store.client_refuse("pc-a", "u-admin", NOW + 1).unwrap());

    assert!(store.client_refuse("pc-b", "u-admin", NOW + 2).unwrap());
    assert!(store.target("pc-b").unwrap().is_none());
    assert!(store.target("pc-b-shell").unwrap().is_none());
    assert_eq!(store.client_by_token(&b.token).unwrap(), None);
    assert!(store.waiting_clients().unwrap().is_empty());
    let events = store.client_events_after(0).unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.target == "pc-b" && e.kind == crate::salsa_client::ClientEventKind::Removed),
        "its link ends: {events:?}"
    );
    let actions: Vec<String> = store
        .audit_entries(100)
        .unwrap()
        .into_iter()
        .map(|e| e.action)
        .filter(|a| a.starts_with("client."))
        .collect();
    assert_eq!(
        actions,
        [
            "client.enrolled",
            "client.enrolled",
            "client.admitted",
            "client.refused"
        ]
    );
}

/// A key goes with its folder; a folder renamed takes its keys and its waiting computers along.
#[test]
fn a_key_follows_its_folder() {
    let (_dir, mut store) = store();
    let mut asks = input(Offers::Desktop);
    asks.admit = true;
    let key = make(&mut store, &asks);
    enrol(&mut store, &key.key, "pc-a", NOW).unwrap();
    store
        .move_group("floor-3", "floor-4", "u-admin", NOW)
        .unwrap();
    assert_eq!(
        store.client_key(&key.id).unwrap().unwrap().folder,
        "floor-4"
    );
    assert!(store.client_admit("pc-a", "u-admin", NOW).unwrap());
    assert_eq!(
        store
            .admin_target("pc-a")
            .unwrap()
            .unwrap()
            .entry
            .group
            .as_deref(),
        Some("floor-4")
    );
}

/// A key's enrolment never takes over a target that is there: a computer whose host name is an
/// admin's target's (or whose shell's name would be) gets a name of its own, and the admin's
/// target, its roles and its folder stay as they were. A leaked key can't hijack `prod-db`.
#[test]
fn a_key_s_enrolment_never_takes_over_a_target_that_is_there() {
    let (_dir, mut store) = store();
    for name in ["prod-db", "web-shell"] {
        let entry = TargetInput {
            host: Some("10.0.0.5".into()),
            port: Some(22),
            user: "root".into(),
            host_key_sha256: Some(PIN.into()),
            roles: vec!["dba".into()],
            ..TargetInput::empty(name)
        }
        .check()
        .unwrap();
        store.add_target(&entry, false, NOW).unwrap();
    }
    let before: Vec<_> = ["prod-db", "web-shell"]
        .iter()
        .map(|n| store.admin_target(n).unwrap().unwrap())
        .collect();
    let both = make(&mut store, &input(Offers::Both));
    let db = enrol(&mut store, &both.key, "PROD-DB.corp", NOW).unwrap();
    assert_eq!(
        (db.target.as_str(), db.shell.as_deref()),
        ("prod-db-2", Some("prod-db-2-shell"))
    );
    // `web` is free, its shell's name isn't: both move on.
    let web = enrol(&mut store, &both.key, "web", NOW).unwrap();
    assert_eq!(
        (web.target.as_str(), web.shell.as_deref()),
        ("web-2", Some("web-2-shell"))
    );
    let after: Vec<_> = ["prod-db", "web-shell"]
        .iter()
        .map(|n| store.admin_target(n).unwrap().unwrap())
        .collect();
    assert_eq!(before, after, "the admin's targets are untouched");
    for t in &after {
        assert!(!t.entry.target.client && t.entry.target.ssh.host == "10.0.0.5");
        assert_eq!(t.entry.roles, ["dba"]);
        assert_eq!(t.entry.group, None);
    }
}
