//! The importer on real dumps of a Guacamole 1.6 database: `postgres.sql` is `pg_dump`'s (its
//! `COPY` blocks) and `postgres-data-inserts.sql` `pg_dump --data-only --inserts`' (`INSERT`s
//! without their columns or tables), both of a PostgreSQL that ran Guacamole's own schema
//! (`001-create-schema.sql`, `002-create-admin-user.sql`); `mysql.sql` holds the same rows in
//! mysqldump's format; `user-mapping.xml` is in the shape Guacamole's manual gives.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::inventory::Files;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/testdata/guacamole/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// `ssh-keygen -lf` of the key in the fixtures' host-key.
const WEB1_PIN: &str = "SHA256:3qdURrP+LhldSe0ovF0OWCdK4sY+2iwwrHdSh3co1bk";
const WIN_PIN: &str = "27091f7b53350caae222ce7d71628b33ba94d89c427852cc4d0ae7475c1c0f76";

fn target<'a>(plan: &'a Plan, name: &str) -> &'a Planned {
    plan.targets
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no target {name} in {:#?}", plan.targets))
}

fn entry<'a>(plan: &'a Plan, name: &str) -> &'a Entry {
    match &target(plan, name).entry {
        Ok(e) => e,
        Err(why) => panic!("{name} is skipped: {why}"),
    }
}

fn notes_about<'a>(plan: &'a Plan, about: &str) -> Vec<&'a Note> {
    plan.notes
        .iter()
        .filter(|n| n.about.starts_with(about))
        .collect()
}

fn grants(plan: &Plan) -> BTreeMap<&str, Vec<&str>> {
    plan.grants
        .iter()
        .map(|g| {
            (
                g.email.as_str(),
                g.roles.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

#[test]
fn the_three_dumps_hold_the_same_guacamole() {
    let pg = read(&fixture("postgres.sql")).unwrap();
    assert_eq!(pg.source, Source::Postgres);
    assert_eq!(
        pg.summary,
        "7 connections, 6 users, 4 groups, 2 connection groups"
    );
    for other in ["postgres-data-inserts.sql", "mysql.sql"] {
        let o = read(&fixture(other)).unwrap();
        assert_eq!(o.connections, pg.connections, "{other}");
        assert_eq!(o.users, pg.users, "{other}");
        assert_eq!(o.groups, pg.groups, "{other}");
        assert_eq!(o.connection_groups, pg.connection_groups, "{other}");
        assert_eq!(o.notes, pg.notes, "{other}");
    }
    assert_eq!(read(&fixture("mysql.sql")).unwrap().source, Source::Mysql);

    let db = pg
        .connections
        .iter()
        .find(|c| c.name == "DB (primary)")
        .unwrap();
    assert_eq!(db.params["password"], r#"it's "a" \back\slash"#);
    assert_eq!(db.folder.as_deref(), Some("Production"));
    let win = pg
        .connections
        .iter()
        .find(|c| c.name == "Win desktop")
        .unwrap();
    assert_eq!(win.params["password"], "P@ss\tword!");
    let web = pg.connections.iter().find(|c| c.name == "Web 1").unwrap();
    assert_eq!(
        web.settings,
        [("max-connections".to_owned(), "2".to_owned())]
    );
    let pool = pg
        .connections
        .iter()
        .find(|c| c.name == "Pool member")
        .unwrap();
    assert!(pool.balancing);

    assert_eq!(pool.group.as_deref(), Some("2"));
    assert_eq!(
        pg.connection_groups[1],
        ConnectionGroup {
            key: "2".into(),
            name: "Pool".into(),
            parent: None,
            balancing: true,
        }
    );
    let alice = pg.users.iter().find(|u| u.name == "alice").unwrap();
    assert_eq!(
        alice.connection_groups.iter().collect::<Vec<_>>(),
        ["2"],
        "READ on Pool"
    );
    assert_eq!(alice.email.as_deref(), Some("Alice@Example.com"));
    assert_eq!(
        alice.groups.iter().map(String::as_str).collect::<Vec<_>>(),
        ["Ops", "Retired"]
    );
    let admin = pg.users.iter().find(|u| u.name == "guacadmin").unwrap();
    assert!(admin.system.contains("ADMINISTER"));
    assert!(pg.users.iter().find(|u| u.name == "dave").unwrap().disabled);
    assert_eq!(
        pg.users
            .iter()
            .find(|u| u.name == "erin")
            .unwrap()
            .restrictions,
        "valid_until"
    );
    assert_eq!(
        pg.users
            .iter()
            .find(|u| u.name == "erin")
            .unwrap()
            .valid_until
            .as_deref(),
        Some("2027-01-31")
    );
    let dev = pg.groups.iter().find(|g| g.name == "Developers").unwrap();
    assert_eq!(
        dev.groups.iter().map(String::as_str).collect::<Vec<_>>(),
        ["Engineering"]
    );
    assert!(
        pg.groups
            .iter()
            .find(|g| g.name == "Retired")
            .unwrap()
            .disabled
    );
}

#[test]
fn a_dump_maps_to_targets_secrets_and_grants() {
    let plan = plan(
        &read(&fixture("postgres.sql")).unwrap(),
        &Options::default(),
    );

    let web = entry(&plan, "web-1");
    assert_eq!(web.target.kind, TargetKind::Ssh);
    assert_eq!(web.target.ssh.user, "deploy");
    // Erin's own role too: she has no email here, but the report says how to grant it.
    assert_eq!(web.roles, ["guac-ops", "guac-user-erin"]);
    // SFTP with uploads off: downloads only.
    assert_eq!(web.target.files, Files::Download);
    assert_eq!(target(&plan, "web-1").from, "Production/Web 1");
    assert!(target(&plan, "web-1").secret.is_none());

    let win = entry(&plan, "win-desktop");
    assert_eq!(win.target.kind, TargetKind::Rdp);
    // disable-audio true: the target's sound is off.
    assert_eq!(win.target.rdp_audio, RdpAudio::Off);
    assert_eq!(win.target.ssh.user, "CORP\\Administrator");
    // Carol's own role; the Retired group's is turned off.
    assert_eq!(win.roles, ["guac-user-carol-example-com"]);
    let (secret, value) = target(&plan, "win-desktop").secret.as_ref().unwrap();
    assert_eq!(secret, "win-desktop-password");
    assert_eq!(value.as_str(), "P@ss\tword!");
    assert_eq!(
        win.target.password_ref.as_deref(),
        Some("win-desktop-password")
    );

    let mac = entry(&plan, "cafe-mac");
    assert_eq!(mac.target.kind, TargetKind::Vnc);
    // Bob has no email here: his role is made, and the report says to grant it.
    assert_eq!(mac.roles, ["guac-engineering", "guac-user-bob"]);
    assert_eq!(
        target(&plan, "cafe-mac")
            .secret
            .as_ref()
            .unwrap()
            .1
            .as_str(),
        "vncpass"
    );

    for (name, why) in [
        ("db-primary", "no host-key"),
        ("router", "telnet"),
        ("kiosk", "cert-fingerprints"),
        ("pool-member", "no host-key"),
    ] {
        let skipped = target(&plan, name).entry.as_ref().unwrap_err();
        assert!(skipped.contains(why), "{name}: {skipped}");
        assert!(
            skipped.contains(&format!("--pin {name}=")) || name == "router",
            "{name}: {skipped}"
        );
    }

    // Bob and erin have no email, dave is turned off, guacadmin has none.
    assert_eq!(
        grants(&plan),
        BTreeMap::from([
            ("alice@example.com", vec!["guac-ops"]),
            ("carol@example.com", vec!["guac-user-carol-example-com"]),
        ])
    );
    let bob = notes_about(&plan, "user \"bob\"");
    assert!(bob.iter().any(|n| {
        n.level == Level::Skipped
            && n.text
                .ends_with("salsa user grant EMAIL guac-engineering guac-user-bob")
    }));
    let dave = notes_about(&plan, "user \"dave\"");
    assert!(dave.iter().any(|n| n.text.contains("turned off")));
    let admin = notes_about(&plan, "user \"guacadmin\"");
    assert!(
        admin.iter().any(|n| n.text.starts_with("ADMINISTER")),
        "{admin:?}"
    );
    assert!(
        admin.iter().any(|n| n.text.contains("CREATE_CONNECTION")),
        "{admin:?}"
    );
    let carol = notes_about(&plan, "user \"carol@example.com\"");
    assert!(
        carol.iter().any(|n| n.text.starts_with("AUDIT")),
        "{carol:?}"
    );

    // The parameters it leaves out, each named with why.
    let web_notes = notes_about(&plan, "connection \"Production/Web 1\" (web-1)");
    let text: Vec<&str> = web_notes.iter().map(|n| n.text.as_str()).collect();
    assert!(
        text.iter()
            .any(|t| t.starts_with("color-scheme, font-size: ")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|t| t.starts_with("recording-path: ")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|t| t.starts_with("max-connections 2: ")),
        "{text:?}"
    );
    let win_notes = notes_about(&plan, "connection \"Win desktop\"");
    let text: Vec<&str> = win_notes.iter().map(|n| n.text.as_str()).collect();
    // disable-audio is the target's sound off: mapped, so no note.
    assert!(
        !text.iter().any(|t| t.contains("disable-audio")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|t| t.starts_with("enable-wallpaper: ")),
        "{text:?}"
    );
    assert!(
        text.iter()
            .any(|t| t.contains("sharing profile (\"Watch\")")),
        "{text:?}"
    );
    assert!(
        notes_about(&plan, "group \"Retired\"")
            .iter()
            .any(|n| n.level == Level::Skipped)
    );
    // Its connection group is a folder, with no grant: no one may READ it.
    assert_eq!(web.group.as_deref(), Some("production"));
    assert_eq!(
        plan.folders,
        [Folder {
            path: "production".into(),
            from: "Production".into(),
            exists: false,
            roles: Vec::new(),
        }]
    );
    // READ on a balancing group lets alice use its connection: her role admits it, in the
    // group's folder (once it has its pin).
    let pool = target(&plan, "pool-member");
    assert_eq!(pool.roles, ["guac-user-alice"]);
    assert_eq!(pool.group.as_deref(), Some("pool"));
    assert!(
        notes_about(&plan, "user \"alice\"")
            .iter()
            .any(|n| n.text.contains("UPDATE on connection \"Web 1\""))
    );
}

#[test]
fn pins_and_an_email_domain_import_the_rest() {
    let options = Options {
        email_domain: Some("example.org".into()),
        pins: BTreeMap::from([
            ("db-primary".to_owned(), WEB1_PIN.to_owned()),
            ("kiosk".to_owned(), WIN_PIN.to_owned()),
        ]),
        today: Some("2026-12-07".into()),
        ..Options::default()
    };
    let plan = plan(&read(&fixture("mysql.sql")).unwrap(), &options);
    let db = entry(&plan, "db-primary");
    assert_eq!(
        db.target.ssh.host_trust,
        salsa_ipc::HostTrust::Pin(WEB1_PIN.into())
    );
    let (secret, value) = target(&plan, "db-primary").secret.as_ref().unwrap();
    assert_eq!(
        (secret.as_str(), value.as_str()),
        ("db-primary-password", r#"it's "a" \back\slash"#)
    );
    // A kiosk with no account: whoever opens it types their own.
    let kiosk = entry(&plan, "kiosk");
    assert!(kiosk.target.password_ref.is_none());
    assert_eq!(kiosk.roles, ["guac-engineering"]);
    assert_eq!(
        grants(&plan),
        BTreeMap::from([
            ("alice@example.com", vec!["guac-ops"]),
            ("bob@example.org", vec!["guac-engineering", "guac-user-bob"]),
            ("carol@example.com", vec!["guac-user-carol-example-com"]),
            // Through Developers, a member of Engineering; and Web 1 of her own.
            (
                "erin@example.org",
                vec!["guac-engineering", "guac-user-erin"]
            ),
        ])
    );
}

#[test]
fn a_user_whose_account_expired_is_granted_nothing() {
    let export = read(&fixture("postgres.sql")).unwrap();
    let on = |today: &str| {
        plan(
            &export,
            &Options {
                email_domain: Some("example.org".into()),
                today: Some(today.into()),
                ..Options::default()
            },
        )
    };
    // Erin's account is valid until 2027-01-31, that day included.
    let last_day = on("2027-01-31");
    assert!(grants(&last_day).contains_key("erin@example.org"));
    assert!(
        notes_about(&last_day, "user \"erin\"")
            .iter()
            .all(|n| n.level != Level::Skipped)
    );
    let after = on("2027-02-01");
    assert!(!grants(&after).contains_key("erin@example.org"));
    assert!(
        notes_about(&after, "user \"erin\"").iter().any(|n| n.level == Level::Skipped
            && n.text == "the account expired in Guacamole (valid until 2027-01-31): nothing is granted"),
        "{:#?}",
        after.notes
    );
    // Nor is a role of her own made: Web 1 admits Ops alone. Bob, in her group, keeps his.
    let web = |plan: &Plan| target(plan, "web-1").entry.as_ref().unwrap().roles.clone();
    assert_eq!(web(&last_day), ["guac-ops", "guac-user-erin"]);
    assert_eq!(web(&after), ["guac-ops"]);
    assert!(grants(&after).contains_key("bob@example.org"));

    assert_eq!(
        expired(Some("2027-01-31 00:00:00"), Some("2027-02-01")),
        Some("2027-01-31")
    );
    assert_eq!(expired(Some("someday"), Some("2027-02-01")), None);
    assert_eq!(expired(Some("2027-01-31"), None), None);
}

#[test]
fn user_mapping_xml_maps_its_users_connections() {
    let export = read(&fixture("user-mapping.xml")).unwrap();
    assert_eq!(export.source, Source::UserMapping);
    assert_eq!(export.summary, "4 connections, 3 users");
    let plan = plan(&export, &Options::default());

    let kiosk = entry(&plan, "default");
    assert_eq!(kiosk.target.kind, TargetKind::Vnc);
    assert_eq!(kiosk.roles, ["guac-user-frank-example-com"]);
    assert_eq!(
        target(&plan, "default").secret.as_ref().unwrap().1.as_str(),
        "short"
    );

    // grace's and heidi's connection is one target, with each one's role; both have no email.
    let build = entry(&plan, "build-test");
    assert_eq!(
        build.target.ssh.host_trust,
        salsa_ipc::HostTrust::Pin(WEB1_PIN.into())
    );
    assert_eq!(build.roles, ["guac-user-grace", "guac-user-heidi"]);
    assert_eq!(
        target(&plan, "build-test")
            .secret
            .as_ref()
            .unwrap()
            .1
            .as_str(),
        "<pa&ss word>"
    );
    // The sha1 fingerprint is passed over for the sha256 one.
    let windows = entry(&plan, "windows");
    assert_eq!(windows.target.ssh.host.as_str(), "win.internal");
    assert!(
        windows.target.password_ref.is_none(),
        "the token isn't kept"
    );
    assert_eq!(
        entry(&plan, "windows-2").target.ssh.host.as_str(),
        "win2.internal"
    );
    // xrdp hosts: a connection Guacamole made by TLS alone is a tls target; the rest are NTLM.
    use crate::rdp_login::Auth;
    assert_eq!(entry(&plan, "windows-2").target.rdp.auth, Auth::Tls);
    assert_eq!(windows.target.rdp.auth, Auth::Ntlm);
    assert!(
        notes_about(&plan, "connection \"Windows\" (windows-2)")
            .iter()
            .any(|n| n
                .text
                .starts_with("security \"tls\": Salsa signs in over TLS alone too")),
        "{:?}",
        notes_about(&plan, "connection \"Windows\" (windows-2)")
    );
    let text: Vec<String> = notes_about(&plan, "connection \"Windows\" (windows)")
        .iter()
        .map(|n| n.text.clone())
        .collect();
    assert!(
        text.iter()
            .any(|t| t.starts_with("drive-path: a session's drive is named Salsa")),
        "{text:?}"
    );
    // Its drive was on, and the other's wasn't.
    assert_eq!(windows.target.files, Files::Both);
    assert_eq!(entry(&plan, "windows-2").target.files, Files::Off);
    assert!(
        text.iter().any(|t| t.contains("parameter token")),
        "{text:?}"
    );
    assert_eq!(
        grants(&plan),
        BTreeMap::from([("frank@example.com", vec!["guac-user-frank-example-com"])])
    );

    let plan = super::plan(
        &export,
        &Options {
            email_domain: Some("example.com".into()),
            ..Options::default()
        },
    );
    assert_eq!(
        entry(&plan, "build-test").roles,
        ["guac-user-grace", "guac-user-heidi"]
    );
    assert_eq!(entry(&plan, "windows-2").roles, ["guac-user-heidi"]);
}

#[test]
fn names_pins_and_refusals() {
    assert_eq!(slug("Web 1 (prod)"), "web-1-prod");
    assert_eq!(slug("Café Mac"), "cafe-mac");
    assert_eq!(slug("--Ünïcode__Straße--"), "unicode-strasse");
    assert_eq!(slug(&"x".repeat(80)).len(), 63);
    let mut taken = BTreeSet::new();
    assert_eq!(target_name("A", &mut taken), "a");
    assert_eq!(target_name("a!", &mut taken), "a-2");
    assert_eq!(target_name("日本", &mut taken), "connection");
    assert_eq!(target_name("sbx-1", &mut taken), "guac-sbx-1");
    let long = "y".repeat(63);
    assert_eq!(target_name(&long, &mut taken), long);
    let second = target_name(&long, &mut taken);
    assert_eq!((second.len(), second.ends_with("-2")), (63, true));
    assert_eq!(secret_name(&long, &mut taken).len(), 63);

    let key = "AAAAC3NzaC1lZDI1NTE5AAAAIEaeeM/ilTcbn/RLr9b16yN9PvSW/DW3C0w0m7aBxJS/";
    for line in [
        format!("ssh-ed25519 {key}"),
        format!("web1.internal,10.0.0.1 ssh-ed25519 {key} a comment"),
        format!("[web1]:2222 ssh-ed25519 {key}"),
    ] {
        assert_eq!(ssh_pin(&line).as_deref(), Some(WEB1_PIN), "{line}");
    }
    assert_eq!(
        ssh_pin(&format!("ssh-rsa {key}")),
        None,
        "the blob names its own type"
    );
    assert_eq!(ssh_pin("not a key"), None);
    assert_eq!(
        rdp_pin(&format!("SHA256:{}", WIN_PIN.to_uppercase())).as_deref(),
        Some(WIN_PIN)
    );
    assert_eq!(rdp_pin("sha1:0011"), None);

    assert!(
        read(b"CREATE TABLE other (a int); INSERT INTO other VALUES (1);")
            .unwrap_err()
            .contains("not a dump of a Guacamole database")
    );
    let old = b"CREATE TABLE guacamole_connection (connection_id int, connection_name text, \
                parent_id int, protocol text);\nCREATE TABLE guacamole_user (user_id int, \
                username text);\nINSERT INTO guacamole_connection VALUES (1,'a',NULL,'ssh');";
    assert!(read(old).unwrap_err().contains("Guacamole 0.9"));
    assert!(
        read(b"\x1f\x8b\x08\x00")
            .unwrap_err()
            .contains("gunzip it first")
    );
    assert!(
        read(b"PGDMP\x01\x0e")
            .unwrap_err()
            .contains("custom format")
    );
    assert!(
        read(b"<config/>")
            .unwrap_err()
            .contains("not a user-mapping.xml")
    );
    assert!(
        read(b"<user-mapping><authorize/></user-mapping>")
            .unwrap_err()
            .contains("without its username")
    );
}

/// A target of a connection's name that Salsa has already is kept, so the connection needs no
/// pin, and the roles that would admit it are still granted (the admin gives them to it). One
/// that lacks a pin and has no such target is skipped, and is all `--pin` is said to need.
#[test]
fn a_connection_whose_target_exists_needs_no_pin_and_its_roles_are_granted() {
    let export = read(&fixture("postgres.sql")).unwrap();
    let options = Options {
        today: Some("2026-12-07".into()),
        ..Options::default()
    };
    let fresh = plan(&export, &options);
    let db = target(&fresh, "db-primary");
    assert!(db.needs_pin && db.entry.is_err());
    assert_eq!(db.roles, ["guac-ops"]);
    assert_eq!(db.secret.as_ref().unwrap().0, "db-primary-password");
    assert_eq!(
        notes_about(&fresh, "connection \"Production/DB (primary)\"").len(),
        1
    );
    // Telnet isn't a pin away from a target.
    let router = target(&fresh, "router");
    assert!(!router.needs_pin && router.secret.is_none());

    let kept = plan(
        &export,
        &Options {
            existing: BTreeSet::from(["db-primary".to_owned()]),
            ..options
        },
    );
    let db = target(&kept, "db-primary");
    assert!(db.needs_pin && db.entry.is_err());
    assert_eq!(db.roles, ["guac-ops"]);
    assert!(
        notes_about(&kept, "connection \"Production/DB (primary)\"").is_empty(),
        "a kept target isn't skipped"
    );
    assert_eq!(grants(&kept)["alice@example.com"], ["guac-ops"]);

    // A person whose only connection is the kept one is still granted its role.
    let xml = read(
        b"<user-mapping><authorize username=\"x@example.com\" password=\"y\"><connection \
          name=\"a\"><protocol>ssh</protocol><param name=\"hostname\">h</param><param \
          name=\"username\">u</param></connection></authorize></user-mapping>",
    )
    .unwrap();
    assert!(plan(&xml, &Options::default()).grants.is_empty());
    let kept = plan(
        &xml,
        &Options {
            existing: BTreeSet::from(["a".to_owned()]),
            ..Options::default()
        },
    );
    assert_eq!(
        grants(&kept),
        BTreeMap::from([("x@example.com", vec!["guac-user-x-example-com"])])
    );
}

/// `--pin`: an ssh connection's `SHA256:…`, an rdp one's hex SHA-256, a vnc one's none; each
/// refusal names the flag as it was given.
#[test]
fn a_pin_is_checked_as_the_flag_it_came_in() {
    assert_eq!(check_pin("db", "ssh", WEB1_PIN), Ok(()));
    assert_eq!(check_pin("win", "rdp", &WIN_PIN.to_uppercase()), Ok(()));
    let err = check_pin("db", "ssh", "nonsense").unwrap_err();
    assert!(err.starts_with("--pin db must be SHA256:"), "{err}");
    let err = check_pin("win", "rdp", "abc").unwrap_err();
    assert!(
        err.starts_with("--pin win must be the certificate's SHA-256"),
        "{err}"
    );
    let err = check_pin("cafe-mac", "vnc", "abc").unwrap_err();
    assert!(
        err.starts_with("--pin cafe-mac: it is a vnc connection, and --pin is for ssh and rdp"),
        "{err}"
    );
}

/// A user-mapping.xml cut short is refused, also after a whole element, where the XML read so
/// far is well-formed: imported, it would be part of the users.
#[test]
fn a_user_mapping_xml_cut_short_is_refused() {
    let whole = std::str::from_utf8(&fixture("user-mapping.xml"))
        .unwrap()
        .to_owned();
    let cut_after_user = "<user-mapping><authorize username=\"x\" password=\"y\"><connection \
         name=\"a\"><protocol>ssh</protocol><param name=\"hostname\">h</param></connection>\
         </authorize><authorize username=\"z\" password=\"q\"><connection name=\"b\">";
    let err = read(cut_after_user.as_bytes()).err().unwrap();
    assert!(
        err.starts_with(
            "user-mapping.xml ends inside <connection>: its <user-mapping> never closes"
        ),
        "{err}"
    );
    // Cut at each element's end but the root's: every one is refused.
    for (i, _) in whole.match_indices("</") {
        let end = i + whole[i..].find('>').unwrap() + 1;
        let cut = &whole[..end];
        if whole[end..].trim().is_empty() {
            assert!(read(cut.as_bytes()).is_ok());
        } else {
            let err = read(cut.as_bytes()).err();
            assert!(
                err.as_deref().is_some_and(|e| e.contains("never closes")),
                "cut after {:?}: {err:?}",
                &whole[i..end]
            );
        }
    }
}

#[test]
fn the_dump_reader_reads_each_dumpers_quoting() {
    let pg =
        b"-- PostgreSQL database dump\nSET standard_conforming_strings = on;\n\\restrict abc\n\
        CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; 'x' $body$ LANGUAGE sql;\n\
        INSERT INTO public.guacamole_connection_parameter (connection_id, parameter_name, \
        parameter_value) VALUES (1, 'a', 'x\\y;''z'), (1, 'b', E'tab\\there'), \
        (1, 'c', '\\x00'::bytea), (-1, 'd', NULL);\n";
    let d = sql::parse(pg).unwrap();
    assert_eq!(d.dialect, sql::Dialect::Postgres);
    let t = &d.tables["guacamole_connection_parameter"];
    let row = |i: usize| t.rows[i].clone();
    assert_eq!(
        row(0),
        [Some("1".into()), Some("a".into()), Some("x\\y;'z".into())]
    );
    assert_eq!(row(1)[2].as_deref(), Some("tab\there"));
    assert_eq!(row(2)[2].as_deref(), Some("\\x00"));
    assert_eq!(row(3), [Some("-1".into()), Some("d".into()), None]);

    let my = b"-- MySQL dump 10.13\n/*!40101 SET NAMES utf8 */;\n\
        INSERT INTO `guacamole_connection_parameter` VALUES (1,'a','it\\'s \\\\ \\n;'),\
        (2,'b',_binary 'q\\0'),(3,'c','a''b');\n";
    let d = sql::parse(my).unwrap();
    assert_eq!(d.dialect, sql::Dialect::Mysql);
    let t = &d.tables["guacamole_connection_parameter"];
    assert_eq!(t.rows[0][2].as_deref(), Some("it's \\ \n;"));
    assert_eq!(t.rows[1][2].as_deref(), Some("q\0"));
    assert_eq!(t.rows[2][2].as_deref(), Some("a'b"));

    let copy = b"-- PostgreSQL database dump\nCOPY public.guacamole_connection_parameter \
        (connection_id, parameter_name, parameter_value) FROM stdin;\n\
        1\ta\tx\\\\y\\tz\\101\\x42\n2\tb\t\\N\n\\.\n";
    let d = sql::parse(copy).unwrap();
    let t = &d.tables["guacamole_connection_parameter"];
    assert_eq!(t.rows[0][2].as_deref(), Some("x\\y\tzAB"));
    assert_eq!(t.rows[1][2], None);

    // Another table's rows (the history's can be millions) are passed over, not kept.
    let other = b"-- PostgreSQL database dump\nCOPY public.guacamole_connection_history (a, b) \
        FROM stdin;\n1\tx';\n2\ty\n\\.\nINSERT INTO guacamole_user_history VALUES ('a;b');\n\
        COPY public.guacamole_entity (entity_id, name, type) FROM stdin;\n1\tgus\tUSER\n\\.\n";
    let d = sql::parse(other).unwrap();
    assert_eq!(d.tables.keys().collect::<Vec<_>>(), ["guacamole_entity"]);
    assert_eq!(d.tables["guacamole_entity"].rows.len(), 1);

    assert!(
        sql::parse(b"COPY guacamole_entity (entity_id) FROM stdin;\n1\n")
            .unwrap_err()
            .contains("never end")
    );
    assert!(sql::parse(b"INSERT INTO guacamole_entity VALUES ('a").is_err());
}

/// `email`, signed in: what Salsa's lists give them.
fn signed_in(store: &mut crate::store::Store, email: &str) -> crate::Principal {
    let id = store
        .upsert_user(
            &crate::users::Identity {
                issuer: "https://idp.example".into(),
                subject: email.into(),
                email: Some(email.into()),
                email_verified: true,
                name: None,
            },
            10,
        )
        .unwrap();
    crate::Principal::User(id)
}

/// What the CLI does with a plan's folders, targets and grants (crates/salsa/src/import.rs).
fn apply(store: &mut crate::store::Store, plan: &Plan) -> BTreeSet<String> {
    let made = plan.make_folders(store, "cli:1000", 1).unwrap();
    for (_, entry) in plan.importable() {
        store.add_target(entry, false, 1).unwrap();
    }
    for g in &plan.grants {
        store
            .grant_to_email(&g.email, &g.roles, "cli:1000", 1)
            .unwrap();
    }
    made
}

/// Nested connection groups are folders, each connection in its own;
/// a role that may READ a group and use every connection in it and below it is granted on its
/// folder (the topmost such), and its people use those connections through that grant, not a
/// role of each target's. One that may use some of them keeps them as the targets' own roles,
/// and READ on a group alone (otto's) gives nothing, as in Guacamole. A second run changes
/// nothing. On both stores (`every_test_of_this_crate_passes_on_postgres`).
#[test]
fn nested_connection_groups_are_folders_whose_grants_their_people_use() {
    let export = read(&fixture("nested.sql")).unwrap();
    assert_eq!(
        export.summary,
        "8 connections, 6 users, 3 groups, 7 connection groups"
    );
    let plan = plan(&export, &Options::default());
    let placed: Vec<(&str, Option<&str>, Vec<&str>)> = plan
        .targets
        .iter()
        .map(|t| {
            let e = t.entry.as_ref().unwrap();
            assert_eq!(e.group, t.group, "{}", t.name);
            (
                t.name.as_str(),
                t.group.as_deref(),
                e.roles.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        placed,
        [
            ("gateway", Some("floor-3"), vec![]),
            ("east-1", Some("floor-3/east"), vec!["guac-east-team"]),
            ("east-2", Some("floor-3/east"), vec!["guac-east-team"]),
            ("rack-host", Some("floor-3/east/rack-1"), vec![]),
            ("west-1", Some("floor-3/west"), vec![]),
            // Two groups whose names make one folder name: the second is numbered.
            ("bench", Some("labs/lab-a"), vec![]),
            ("bench-2", Some("labs/lab-a-2"), vec![]),
            ("lobby", None, vec!["guac-user-lea"]),
        ]
    );
    // Every role that admits a target, its folders' too.
    assert_eq!(
        target(&plan, "rack-host").roles,
        ["guac-facilities", "guac-user-nina"]
    );
    let folders: Vec<(&str, &str, Vec<&str>)> = plan
        .folders
        .iter()
        .map(|f| {
            assert!(!f.exists, "{}", f.path);
            (
                f.path.as_str(),
                f.from.as_str(),
                f.roles.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        folders,
        [
            ("floor-3", "Floor 3", vec!["guac-facilities"]),
            ("floor-3/east", "Floor 3/East", vec![]),
            (
                "floor-3/east/rack-1",
                "Floor 3/East/Rack 1",
                vec!["guac-user-nina"]
            ),
            ("floor-3/west", "Floor 3/West", vec![]),
            ("labs", "Labs", vec!["guac-lab-users"]),
            ("labs/lab-a", "Labs/Lab A", vec![]),
            ("labs/lab-a-2", "Labs/Lab-A", vec![]),
        ]
    );
    assert_eq!(
        grants(&plan),
        BTreeMap::from([
            ("eve@example.com", vec!["guac-east-team"]),
            ("frank@example.com", vec!["guac-facilities"]),
            ("lea@example.com", vec!["guac-lab-users", "guac-user-lea"]),
            ("nina@example.com", vec!["guac-user-nina"]),
        ])
    );
    assert!(
        notes_about(&plan, "user \"otto\"")
            .iter()
            .any(|n| n.level == Level::Skipped
                && n.text.starts_with("READ on a connection group alone")),
        "{:?}",
        plan.notes
    );

    let dir = tempfile::tempdir().unwrap();
    let mut store = crate::store::Store::open(dir.path()).unwrap();
    let made = apply(&mut store, &plan);
    assert_eq!(made.len(), 7);
    let usable = |store: &crate::store::Store, who: &crate::Principal| -> Vec<String> {
        store
            .usable_targets_shown(who)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    let mut people = BTreeMap::new();
    for email in ["eve", "frank", "lea", "nina", "otto"] {
        let who = signed_in(&mut store, &format!("{email}@example.com"));
        people.insert(email, who);
    }
    assert_eq!(
        usable(&store, &people["frank"]),
        ["east-1", "east-2", "gateway", "rack-host", "west-1"]
    );
    assert_eq!(usable(&store, &people["eve"]), ["east-1", "east-2"]);
    assert_eq!(usable(&store, &people["nina"]), ["rack-host"]);
    assert_eq!(
        usable(&store, &people["lea"]),
        ["bench", "bench-2", "lobby"]
    );
    assert!(usable(&store, &people["otto"]).is_empty());
    // Through the folder's grant: a target the admin puts in floor-3 later is frank's too.
    let later = crate::inventory::TargetInput {
        group: Some("floor-3/west".into()),
        ..crate::inventory::tests::input("printer")
    }
    .check()
    .unwrap();
    store.add_target(&later, false, 2).unwrap();
    assert!(usable(&store, &people["frank"]).contains(&"printer".to_owned()));
    assert!(!usable(&store, &people["eve"]).contains(&"printer".to_owned()));

    // Again, as the CLI plans a second run: every folder is there with its grants, and the
    // targets' own roles are as they were.
    let options = Options {
        existing: store
            .list_targets()
            .unwrap()
            .into_iter()
            .map(|e| e.target.name)
            .collect(),
        existing_groups: store.group_roles().unwrap(),
        ..Options::default()
    };
    let again = super::plan(&export, &options);
    assert!(
        again.folders.is_empty(),
        "no target is added: {:?}",
        again.folders
    );
    for t in &again.targets {
        let first = target(&plan, &t.name).entry.as_ref().unwrap();
        assert_eq!(t.entry.as_ref().unwrap().roles, first.roles, "{}", t.name);
    }
    assert!(
        again
            .make_folders(&mut store, "cli:1000", 3)
            .unwrap()
            .is_empty()
    );
}

/// A folder of a connection group's path that is in Salsa already may hold what the admin put
/// there: the import puts its connections in it and grants nothing on it, so the roles that
/// would have been granted there are its connections' own, and the report says so, and names
/// the roles granted on it that reach them. One that holds the role already counts as granted.
#[test]
fn a_folder_there_already_gets_no_grant() {
    let export = read(&fixture("nested.sql")).unwrap();
    let options = Options {
        existing_groups: BTreeMap::from([
            ("labs".to_owned(), BTreeSet::from(["ops".to_owned()])),
            (
                "floor-3".to_owned(),
                BTreeSet::from(["guac-facilities".to_owned()]),
            ),
        ]),
        ..Options::default()
    };
    let plan = plan(&export, &options);
    // Not on labs, but on the folders the import makes in it.
    assert!(entry(&plan, "bench").roles.is_empty());
    let lab = plan
        .folders
        .iter()
        .find(|f| f.path == "labs/lab-a")
        .unwrap();
    assert_eq!(
        (lab.exists, &lab.roles[..]),
        (false, &["guac-lab-users".to_owned()][..])
    );
    // floor-3 holds guac-facilities already: its targets don't need it.
    assert!(entry(&plan, "gateway").roles.is_empty());
    let labs = plan.folders.iter().find(|f| f.path == "labs").unwrap();
    assert!(labs.exists && labs.roles.is_empty(), "{labs:?}");
    let floor = plan.folders.iter().find(|f| f.path == "floor-3").unwrap();
    assert!(floor.exists, "{floor:?}");
    assert_eq!(floor.roles, ["guac-facilities"]);
    let said: Vec<&str> = notes_about(&plan, "connection group \"Labs\"")
        .iter()
        .map(|n| n.text.as_str())
        .collect();
    assert_eq!(
        said,
        [
            "a folder labs is in Salsa already, so the import grants nothing on it: \
             guac-lab-users is granted on the folders it makes in it, else on its connections",
            "a folder labs is in Salsa already: the roles granted on it there (ops) reach the \
             connections put in it",
        ]
    );
    assert!(notes_about(&plan, "connection group \"Floor 3\"").is_empty());
}

/// Connection groups deeper than Salsa's folders go are in their ancestor's folder at the
/// deepest, and the report says so; a group in a cycle of parents (a database edited by hand)
/// is no folder.
#[test]
fn connection_groups_deeper_than_a_folder_goes_are_in_the_deepest() {
    let mut export = read(&fixture("nested.sql")).unwrap();
    let rack = export
        .connection_groups
        .iter()
        .find(|g| g.name == "Rack 1")
        .unwrap()
        .key
        .clone();
    let mut parent = rack;
    for n in 0..7 {
        let key = format!("deep-{n}");
        export.connection_groups.push(ConnectionGroup {
            key: key.clone(),
            name: format!("Level {n}"),
            parent: Some(parent),
            balancing: false,
        });
        parent = key;
    }
    export.connection_groups.push(ConnectionGroup {
        key: "loop-a".into(),
        name: "A".into(),
        parent: Some("loop-b".into()),
        balancing: false,
    });
    export.connection_groups.push(ConnectionGroup {
        key: "loop-b".into(),
        name: "B".into(),
        parent: Some("loop-a".into()),
        balancing: false,
    });
    for (key, name) in [("deep-6", "Deep"), ("loop-a", "Looped")] {
        let mut c = export.connections[0].clone();
        c.key = format!("c-{key}");
        c.name = name.into();
        c.group = Some(key.into());
        export.connections.push(c);
    }
    let plan = plan(&export, &Options::default());
    assert_eq!(
        target(&plan, "deep").group.as_deref(),
        Some("floor-3/east/rack-1/level-0/level-1/level-2/level-3/level-4")
    );
    assert!(target(&plan, "looped").group.is_none());
    let deep = notes_about(
        &plan,
        "connection group \"Floor 3/East/Rack 1/Level 0/Level 1/Level 2/Level 3/Level 4/Level 5\"",
    );
    assert_eq!(deep.len(), 1, "{:?}", plan.notes);
    assert!(
        deep[0]
            .text
            .starts_with("Salsa's folders are at most 8 deep"),
        "{deep:?}"
    );
}

/// READ on a balancing group lets its holders use its own connections, which Guacamole balances
/// over, and not those of the groups in it: otto's READ on Floor 3, made a balancing group,
/// admits him to its gateway alone, and grants him nothing on its folder.
#[test]
fn read_on_a_balancing_group_admits_its_own_connections_alone() {
    let mut export = read(&fixture("nested.sql")).unwrap();
    let floor = export
        .connection_groups
        .iter_mut()
        .find(|g| g.name == "Floor 3")
        .unwrap();
    floor.balancing = true;
    let floor = floor.key.clone();
    for c in &mut export.connections {
        c.balancing = c.group.as_deref() == Some(floor.as_str());
    }
    let plan = plan(&export, &Options::default());
    let otto = "guac-user-otto".to_owned();
    assert!(entry(&plan, "gateway").roles.contains(&otto));
    for name in ["east-1", "east-2", "rack-host", "west-1"] {
        assert!(!target(&plan, name).roles.contains(&otto), "{name}");
    }
    assert!(
        plan.folders.iter().all(|f| !f.roles.contains(&otto)),
        "{:?}",
        plan.folders
    );
    assert_eq!(grants(&plan)["otto@example.com"], ["guac-user-otto"]);
}

/// Guacamole's SFTP beside a desktop is an SSH target of its own, which the desktop names as its
/// files connection; an SSH connection to the same account serves, and one that can't be a target
/// yet is left out of the desktop, which says so.
#[test]
fn sftp_beside_a_desktop_is_its_files_connection() {
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj";
    let connection = |name: &str, protocol: &str, params: &[(&str, &str)]| Connection {
        key: name.to_owned(),
        name: name.to_owned(),
        folder: None,
        group: None,
        balancing: false,
        protocol: protocol.to_owned(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        settings: Vec::new(),
    };
    let export = Export {
        source: Source::UserMapping,
        connections: vec![
            connection(
                "Desk",
                "vnc",
                &[
                    ("hostname", "desk.example.com"),
                    ("password", "vnc-password"),
                    ("enable-sftp", "true"),
                    ("sftp-username", "alice"),
                    ("sftp-password", "sftp-password"),
                    ("sftp-port", "2222"),
                    ("sftp-host-key", key),
                    ("sftp-disable-upload", "true"),
                ],
            ),
            // The same account as the SSH connection's, whose target serves.
            connection(
                "Web desk",
                "vnc",
                &[
                    ("hostname", "web.example.com"),
                    ("username", "bob"),
                    ("password", "bobs-password"),
                    ("enable-sftp", "true"),
                ],
            ),
            connection(
                "Web",
                "ssh",
                &[
                    ("hostname", "web.example.com"),
                    ("username", "bob"),
                    ("host-key", key),
                    ("enable-sftp", "true"),
                ],
            ),
            // The same account as an SSH connection whose people move no files: it stays so, and
            // the desktop's go over a target of their own.
            connection(
                "Ops desk",
                "rdp",
                &[
                    ("hostname", "ops.example.com"),
                    ("username", "carol"),
                    ("password", "carols-password"),
                    ("enable-sftp", "true"),
                    ("sftp-host-key", key),
                    ("sftp-disable-download", "true"),
                ],
            ),
            connection(
                "Ops",
                "ssh",
                &[
                    ("hostname", "ops.example.com"),
                    ("username", "carol"),
                    ("host-key", key),
                ],
            ),
            // No host key yet.
            connection(
                "Lab",
                "vnc",
                &[
                    ("hostname", "lab.example.com"),
                    ("enable-sftp", "true"),
                    ("sftp-username", "alice"),
                ],
            ),
        ],
        summary: String::new(),
        users: Vec::new(),
        groups: Vec::new(),
        connection_groups: Vec::new(),
        notes: Vec::new(),
    };
    let plan = plan(&export, &Options::default());
    let names: Vec<&str> = plan.targets.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "desk",
            "web-desk",
            "web",
            "ops-desk",
            "ops",
            "lab",
            "desk-files",
            "ops-desk-files",
            "lab-files"
        ]
    );
    let via = |name| entry(&plan, name).target.files_via.as_deref();
    assert_eq!(via("desk"), Some("desk-files"));
    assert_eq!(entry(&plan, "desk").target.files, Files::Download);
    assert_eq!(via("web-desk"), Some("web"));
    assert_eq!(entry(&plan, "web-desk").target.files, Files::Both);
    assert_eq!(via("lab"), None);
    let ssh = entry(&plan, "desk-files");
    assert_eq!(ssh.target.kind, TargetKind::Ssh);
    assert_eq!(
        (
            ssh.target.ssh.host.as_str(),
            ssh.target.ssh.port,
            ssh.target.ssh.user.as_str()
        ),
        ("desk.example.com", 2222, "alice")
    );
    assert!(ssh.roles.is_empty() && ssh.group.is_none());
    // Both must allow a direction: each has its desktop's.
    assert_eq!(ssh.target.files, Files::Download);
    assert_eq!(entry(&plan, "ops").target.files, Files::Off);
    let ops = entry(&plan, "ops-desk-files");
    assert_eq!(ops.target.files, Files::Upload);
    let secret = target(&plan, "desk-files").secret.as_ref().unwrap();
    assert_eq!(
        (secret.0.as_str(), secret.1.as_str()),
        ("desk-files-password", "sftp-password")
    );
    assert!(target(&plan, "lab-files").needs_pin);
    let lab = notes_about(&plan, "connection \"Lab\" (lab)");
    assert!(
        lab.iter()
            .any(|n| n.level == Level::LeftOut && n.text.starts_with("its SFTP: lab-files")),
        "{lab:?}"
    );
}
