//! `salsa import guacamole` (the Guacamole importer), black-box: a real pg_dump of a Guacamole
//! 1.6 database (salsa-control's testdata) imported into a fresh state directory, then read back
//! with `salsa target list`, `salsa secret list`, `salsa user list` and `salsa audit list`, as an
//! admin would. A second run with `--pin` adds what the first skipped and changes nothing else;
//! `--dry-run` writes nothing; a pin for no connection, or a file that isn't an export, is
//! refused before anything is written.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const PIN: &str = "SHA256:3qdURrP+LhldSe0ovF0OWCdK4sY+2iwwrHdSh3co1bk";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../salsa-control/testdata/guacamole")
        .join(name)
}

/// `postgres.sql` with erin's account valid until `day` (2027-01-31 in the dump): the import
/// grants nothing to an account that expired before the day it runs.
fn erin_valid_until(dir: &Path, day: &str) -> PathBuf {
    let dump = std::fs::read_to_string(fixture("postgres.sql")).unwrap();
    assert_eq!(dump.matches("\t2027-01-31\t").count(), 1);
    let path = dir.join(format!("guacamole-{day}.sql"));
    std::fs::write(&path, dump.replace("\t2027-01-31\t", &format!("\t{day}\t"))).unwrap();
    path
}

fn run(state: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(args)
        .arg("--state-dir")
        .arg(state)
        .output()
        .unwrap()
}

fn ok(state: &Path, args: &[&str]) -> String {
    let out = run(state, args);
    assert!(
        out.status.success(),
        "salsa {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn json(state: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&ok(state, args)).unwrap()
}

/// The targets' names with their roles and password_ref.
fn targets(state: &Path) -> Vec<(String, Vec<String>, Option<String>)> {
    json(state, &["target", "list", "--json"])["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap().to_owned(),
                serde_json::from_value(t["roles"].clone()).unwrap(),
                t["password_ref"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

fn audit_count(state: &Path) -> usize {
    json(state, &["audit", "list", "--json", "--limit", "0"])["entries"]
        .as_array()
        .unwrap()
        .len()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn a_guacamole_dump_becomes_targets_secrets_and_grants_and_a_second_run_adds_the_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let dump = erin_valid_until(dir.path(), "9999-12-31");
    let dump = dump.to_str().unwrap();

    // --dry-run: the plan, and nothing written.
    let dry = json(
        &state,
        &["import", "guacamole", dump, "--dry-run", "--json"],
    );
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["source"], "PostgreSQL dump");
    assert!(
        !state.join("salsa.db").exists(),
        "a dry run wrote the store"
    );

    let text = ok(
        &state,
        &["import", "guacamole", dump, "--email-domain", "example.org"],
    );
    assert!(
        text.starts_with(
            "Guacamole PostgreSQL dump: 7 connections, 6 users, 4 groups, 2 connection groups.\n"
        ),
        "{text}"
    );
    for line in [
        "  added      web-1        ssh    from \"Production/Web 1\": in the folder production\n",
        "\nFolders:\n  made       production  from \"Production\"\n\nGrants:\n",
        "  skipped    db-primary   ssh    from \"Production/DB (primary)\"\n",
        "  added      win-desktop  rdp    from \"Win desktop\": its password in the vault as \
         win-desktop-password\n",
        "  granted guac-engineering, guac-user-bob to bob@example.org (Guacamole's bob)\n",
        "  granted guac-user-carol-example-com to carol@example.com\n",
        "  skipped  connection \"Router\" (router): Salsa doesn't serve telnet",
        "  - Pin the hosts of db-primary, kiosk, pool-member: run the import again with --pin",
    ] {
        assert!(text.contains(line), "no {line:?} in:\n{text}");
    }
    assert_eq!(
        targets(&state),
        [
            (
                "cafe-mac".to_owned(),
                s(&["guac-engineering", "guac-user-bob"]),
                Some("cafe-mac-password".to_owned())
            ),
            ("web-1".to_owned(), s(&["guac-ops", "guac-user-erin"]), None),
            (
                "win-desktop".to_owned(),
                s(&["guac-user-carol-example-com"]),
                Some("win-desktop-password".to_owned())
            ),
        ]
    );
    // Guacamole's disable-audio is the target's sound off: mapped, so the
    // report leaves nothing of it out, and the stored target lists it.
    assert!(!text.contains("disable-audio"), "{text}");
    let listed = json(&state, &["target", "list", "--json"]);
    let audio: Vec<(&str, &serde_json::Value)> = listed["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap(), &t["audio"]))
        .collect();
    assert_eq!(
        audio,
        [
            ("cafe-mac", &serde_json::Value::Null),
            ("web-1", &serde_json::Value::Null),
            ("win-desktop", &serde_json::json!("off")),
        ]
    );
    let secrets = json(&state, &["secret", "list", "--json"]);
    let bound: Vec<(String, Vec<String>)> = secrets["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                serde_json::from_value(s["targets"].clone()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        bound,
        [
            ("cafe-mac-password".to_owned(), s(&["cafe-mac"])),
            ("win-desktop-password".to_owned(), s(&["win-desktop"])),
        ]
    );
    let grants: Vec<(String, String)> = json(&state, &["user", "list", "--json"])["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["email"].as_str().unwrap().to_owned(),
                g["role"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        grants,
        [
            ("alice@example.com", "guac-ops"),
            ("bob@example.org", "guac-engineering"),
            ("bob@example.org", "guac-user-bob"),
            ("carol@example.com", "guac-user-carol-example-com"),
            ("erin@example.org", "guac-engineering"),
            ("erin@example.org", "guac-user-erin"),
        ]
        .map(|(e, r)| (e.to_owned(), r.to_owned()))
    );
    // Audited as the CLI's other changes are: 3 targets, 2 secrets, 4 grants.
    let entries = json(&state, &["audit", "list", "--json", "--limit", "0"]);
    let actions: Vec<&str> = entries["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions.iter().filter(|a| **a == "target.added").count(), 3);
    assert_eq!(actions.iter().filter(|a| **a == "secret.set").count(), 2);
    assert_eq!(actions.iter().filter(|a| **a == "role.granted").count(), 4);

    // A pin for no connection is refused, and nothing is written.
    let before = audit_count(&state);
    let refused = run(
        &state,
        &[
            "import",
            "guacamole",
            dump,
            "--pin",
            &format!("db-prmary={PIN}"),
        ],
    );
    assert_eq!(refused.status.code(), Some(1));
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(
        err.starts_with("salsa import: --pin db-prmary: no connection is imported as db-prmary"),
        "{err}"
    );
    assert_eq!(audit_count(&state), before);

    // Again, with the pin it lacked: db-primary is added with its secret; the rest is kept.
    let again = json(
        &state,
        &[
            "import",
            "guacamole",
            dump,
            "--email-domain",
            "example.org",
            "--pin",
            &format!("db-primary={PIN}"),
            "--json",
        ],
    );
    let results: Vec<(&str, &str)> = again["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap(), t["result"].as_str().unwrap()))
        .collect();
    assert_eq!(
        results,
        [
            ("web-1", "kept"),
            ("db-primary", "added"),
            ("win-desktop", "kept"),
            ("cafe-mac", "kept"),
            ("router", "skipped"),
            ("kiosk", "skipped"),
            ("pool-member", "skipped"),
        ]
    );
    // In the folder the first run made, which is kept.
    assert_eq!(again["targets"][1]["group"], "production");
    assert_eq!(
        again["folders"],
        serde_json::json!([{"path": "production", "from": "Production", "result": "kept", "roles": []}])
    );
    // One target and its secret, and no grant again.
    assert_eq!(audit_count(&state), before + 2);
    let db = targets(&state)
        .into_iter()
        .find(|t| t.0 == "db-primary")
        .unwrap();
    assert_eq!(db.1, s(&["guac-ops"]));
    assert_eq!(db.2.as_deref(), Some("db-primary-password"));
}

/// An account that expired in Guacamole is granted nothing, as one turned off isn't.
#[test]
fn a_user_whose_account_expired_is_granted_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let dump = erin_valid_until(dir.path(), "2000-01-01");
    let plan = json(
        &state,
        &[
            "import",
            "guacamole",
            dump.to_str().unwrap(),
            "--email-domain",
            "example.org",
            "--dry-run",
            "--json",
        ],
    );
    let emails: Vec<&str> = plan["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["email"].as_str().unwrap())
        .collect();
    assert_eq!(
        emails,
        ["alice@example.com", "bob@example.org", "carol@example.com"]
    );
    assert!(
        plan["notes"].as_array().unwrap().iter().any(|n| n["about"] == "user \"erin\""
            && n["level"] == "skipped"
            && n["text"]
                == "the account expired in Guacamole (valid until 2000-01-01): nothing is granted"),
        "{plan:#}"
    );
}

#[test]
fn what_isnt_an_export_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "CREATE TABLE notes (a int);\n").unwrap();
    let out = run(&state, &["import", "guacamole", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "salsa import: no rows of guacamole_connection: not a dump of a Guacamole database \
         (pg_dump's or mysqldump's)\n"
    );
    assert!(!state.join("salsa.db").exists());
    let out = run(&state, &["import", "guacamole", "/nonexistent/dump.sql"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .starts_with("salsa import: reading /nonexistent/dump.sql: "),
    );
}

/// A run cut short after a target and before its secret: the next run keeps the target and sets
/// the secret it names. A target of the same name that names another secret keeps it.
#[test]
fn a_second_run_sets_the_secret_a_run_cut_short_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let dump = fixture("postgres.sql");
    let dump = dump.to_str().unwrap();
    ok(&state, &["import", "guacamole", dump]);
    ok(&state, &["secret", "remove", "win-desktop-password"]);
    // cafe-mac, made again by hand, names a secret of its own. Its removal took the import's
    // cafe-mac-password with it (bound to it alone).
    assert_eq!(
        ok(&state, &["target", "remove", "cafe-mac"]),
        "removed target cafe-mac\nremoved secret cafe-mac-password: it was bound to cafe-mac \
         alone\n"
    );
    assert!(!state.join("keys/vault/cafe-mac-password.json").exists());
    ok(
        &state,
        &[
            "target",
            "add",
            "cafe-mac",
            "--kind",
            "vnc",
            "--host",
            "mac.internal",
            "--port",
            "5900",
            "--password-ref",
            "mine",
        ],
    );
    let again = json(&state, &["import", "guacamole", dump, "--json"]);
    let secrets: Vec<(&str, &str, Option<&str>)> = again["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| !t["secret"].is_null())
        .map(|t| {
            (
                t["name"].as_str().unwrap(),
                t["result"].as_str().unwrap(),
                t["secret_result"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        secrets,
        [
            ("win-desktop", "kept", Some("set")),
            ("cafe-mac", "kept", None)
        ]
    );
    let names: Vec<String> = json(&state, &["secret", "list", "--json"])["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["win-desktop-password"]);
}

fn secrets(state: &Path) -> Vec<(String, Vec<String>)> {
    json(state, &["secret", "list", "--json"])["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                serde_json::from_value(s["targets"].clone()).unwrap(),
            )
        })
        .collect()
}

/// A target an admin made before the import (for a connection the first run skipped for its
/// pin) is kept: it needs no pin, and the report names what it lacks of the connection's, its
/// roles (granted to the connection's people) and its password secret, which the import never
/// gives a target it didn't add. Given those in Connections, a run again puts the password there.
/// A pin for a vnc connection, or one that isn't a pin, is refused as the flag it came in, and
/// nothing is written.
#[test]
fn a_target_made_by_hand_is_kept_and_what_it_lacks_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let dump = erin_valid_until(dir.path(), "9999-12-31");
    let dump = dump.to_str().unwrap();
    let import = [
        "import",
        "guacamole",
        dump,
        "--email-domain",
        "example.test",
    ];
    ok(&state, &import);
    let by_hand = [
        "target",
        "add",
        "db-primary",
        "--host",
        "10.0.0.5",
        "--port",
        "22",
        "--user",
        "postgres",
        "--host-key",
        PIN,
        "--role",
        "ops",
    ];
    ok(&state, &by_hand);
    let pinned = format!("db-primary={PIN}");
    for pin in [&[][..], &["--pin", pinned.as_str()][..]] {
        let text = ok(&state, &[&import[..], pin].concat());
        for line in [
            "  kept       db-primary   ssh    from \"Production/DB (primary)\": a target of this \
             name is there already, and is left as it is; it doesn't admit the import's \
             guac-ops; it doesn't name the secret db-primary-password\n",
            "  - Pin the hosts of kiosk, pool-member: ",
            "  - db-primary is a target already, and is left as it is. If it is the host of \
             Guacamole's \"Production/DB (primary)\", give it in Connections its roles \
             guac-ops (granted to the people Guacamole let use it), and its Password secret \
             db-primary-password (then run the import again, which puts Guacamole's password \
             there); if it isn't, rename one of them.\n",
        ] {
            assert!(text.contains(line), "{pin:?}: no {line:?} in:\n{text}");
        }
        assert!(!text.contains("skipped    db-primary"), "{text}");
    }
    let db = targets(&state)
        .into_iter()
        .find(|t| t.0 == "db-primary")
        .unwrap();
    assert_eq!((db.1, db.2), (s(&["ops"]), None), "left as it is");
    assert!(!secrets(&state).iter().any(|s| s.0 == "db-primary-password"));

    // The admin gives it what the report named; the next run sets its password.
    let mut replace = by_hand.to_vec();
    replace.extend([
        "--role",
        "guac-ops",
        "--password-ref",
        "db-primary-password",
        "--replace",
    ]);
    ok(&state, &replace);
    let again = json(&state, &[&import[..], &["--json"]].concat());
    let db = again["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "db-primary")
        .unwrap();
    assert_eq!(db["result"], "kept", "{db:#}");
    assert_eq!(db["secret_result"], "set", "{db:#}");
    assert_eq!(
        db["lacks"],
        serde_json::json!({"roles": [], "secret": null}),
        "{db:#}"
    );
    assert!(
        secrets(&state).contains(&("db-primary-password".to_owned(), s(&["db-primary"]))),
        "{:?}",
        secrets(&state)
    );

    // Pins that can't be: refused, and nothing written.
    let before = audit_count(&state);
    for (pin, said) in [
        (
            "cafe-mac=abc",
            "salsa import: --pin cafe-mac: it is a vnc connection, and --pin is for ssh and rdp",
        ),
        (
            "db-primary=nonsense",
            "salsa import: --pin db-primary must be SHA256:<43 base64 characters>",
        ),
        (
            "kiosk=abc",
            "salsa import: --pin kiosk must be the certificate's SHA-256",
        ),
    ] {
        let out = run(&state, &[&import[..], &["--pin", pin]].concat());
        assert_eq!(out.status.code(), Some(1), "{pin}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.starts_with(said), "{pin}: {err}");
    }
    assert_eq!(audit_count(&state), before);
}

/// `salsa secret set NAME --target TARGET` with `value` on stdin.
fn set_secret(state: &Path, name: &str, target: &str, value: &str) {
    use std::io::Write as _;
    let mut child = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["secret", "set", name, "--target", target, "--state-dir"])
        .arg(state)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(value.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "secret set {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A vault secret's value and targets, read from its file.
fn vault_file(state: &Path, name: &str) -> (String, Vec<String>) {
    let file: Value = serde_json::from_slice(
        &std::fs::read(state.join(format!("keys/vault/{name}.json"))).unwrap(),
    )
    .unwrap();
    (
        file["value"].as_str().unwrap().to_owned(),
        serde_json::from_value(file["targets"].clone()).unwrap(),
    )
}

/// A secret of the connection's secret name is the connection's only when it is bound to the
/// target and holds Guacamole's password. An earlier target of that name took its secrets with it
/// when it was removed. One set for the target's name ahead of it (another password), or one bound
/// to another target, is left as it is: the password goes to the next free name, which the report
/// says, and a target made by hand that names a secret not bound to it is told the name to give
/// it.
#[test]
fn a_secret_of_the_same_name_is_the_connections_only_when_it_holds_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");

    // (a) A trial target web-1's password went with it when it was removed: the import puts
    // Guacamole's password in the name it had.
    let trial = dir.path().join("state-a");
    ok(
        &trial,
        &[
            "target",
            "add",
            "web-1",
            "--host",
            "10.1.1.1",
            "--port",
            "22",
            "--user",
            "old",
            "--host-key",
            PIN,
            "--password-ref",
            "web-1-password",
        ],
    );
    set_secret(&trial, "web-1-password", "web-1", "trialpassword");
    assert_eq!(
        ok(&trial, &["target", "remove", "web-1"]),
        "removed target web-1\nremoved secret web-1-password: it was bound to web-1 alone\n"
    );
    let mapping = dir.path().join("user-mapping.xml");
    std::fs::write(
        &mapping,
        r#"<user-mapping><authorize username="x" password="y"><connection name="Web 1"><protocol>ssh</protocol><param name="hostname">10.2.2.2</param><param name="username">deploy</param><param name="password">guacpassword1</param></connection></authorize></user-mapping>"#,
    )
    .unwrap();
    let pinned = format!("web-1={PIN}");
    let import = [
        "import",
        "guacamole",
        mapping.to_str().unwrap(),
        "--email-domain",
        "example.test",
        "--pin",
        pinned.as_str(),
    ];
    let text = ok(&trial, &import);
    assert!(
        text.contains(
            "  added      web-1  ssh    from \"Web 1\": its password in the vault as \
             web-1-password\n"
        ),
        "{text}"
    );
    assert!(!text.contains("web-1-password-2"), "{text}");
    assert_eq!(
        vault_file(&trial, "web-1-password"),
        ("guacpassword1".to_owned(), s(&["web-1"]))
    );

    // A secret set for web-1 before any web-1 was there, with another password, isn't the
    // connection's.
    set_secret(&state, "web-1-password", "web-1", "trialpassword");
    let dry = ok(&state, &[&import[..], &["--dry-run"]].concat());
    assert!(
        dry.contains(
            "  would add  web-1  ssh    from \"Web 1\": its password to the vault as \
             web-1-password-2 (the vault's web-1-password isn't it)\n"
        ),
        "{dry}"
    );
    let text = ok(&state, &import);
    for line in [
        "  added      web-1  ssh    from \"Web 1\": its password in the vault as web-1-password-2 \
         (the vault's web-1-password isn't it)\n",
        "  - The vault's web-1-password isn't web-1's password from Guacamole (it is another \
         target's, or holds another password), and is left as it is: web-1's password goes to \
         web-1-password-2. Remove web-1-password (salsa secret remove) if nothing uses it.\n",
    ] {
        assert!(text.contains(line), "no {line:?} in:\n{text}");
    }
    assert_eq!(
        targets(&state),
        [(
            "web-1".to_owned(),
            s(&["guac-user-x"]),
            Some("web-1-password-2".to_owned())
        )]
    );
    assert_eq!(
        vault_file(&state, "web-1-password"),
        ("trialpassword".to_owned(), s(&["web-1"]))
    );
    assert_eq!(
        vault_file(&state, "web-1-password-2"),
        ("guacpassword1".to_owned(), s(&["web-1"]))
    );
    // Again: the target and its secret are the import's, and nothing is written.
    let before = audit_count(&state);
    let again = json(&state, &[&import[..], &["--json"]].concat());
    let web = &again["targets"][0];
    assert_eq!(
        (&web["result"], &web["secret"], &web["secret_result"]),
        (
            &Value::from("kept"),
            &Value::from("web-1-password-2"),
            &Value::from("kept")
        ),
        "{web:#}"
    );
    assert_eq!(
        web["lacks"],
        serde_json::json!({"roles": [], "secret": null}),
        "{web:#}"
    );
    assert_eq!(audit_count(&state), before);

    // (b) win-desktop-password is another target's: win-desktop's password goes beside it.
    // (c) db-primary, made by hand, names db-primary-password, which is another target's.
    let state = dir.path().join("state-b");
    set_secret(&state, "win-desktop-password", "other", "otherhostpw");
    set_secret(&state, "db-primary-password", "other", "otherhostpw");
    ok(
        &state,
        &[
            "target",
            "add",
            "db-primary",
            "--host",
            "10.0.0.5",
            "--port",
            "22",
            "--user",
            "postgres",
            "--host-key",
            PIN,
            "--role",
            "guac-ops",
            "--password-ref",
            "db-primary-password",
        ],
    );
    let dump = erin_valid_until(dir.path(), "9999-12-31");
    let import = [
        "import",
        "guacamole",
        dump.to_str().unwrap(),
        "--email-domain",
        "example.test",
    ];
    let text = ok(&state, &import);
    for line in [
        "  added      win-desktop  rdp    from \"Win desktop\": its password in the vault as \
         win-desktop-password-2 (the vault's win-desktop-password isn't it)\n",
        "  kept       db-primary   ssh    from \"Production/DB (primary)\": a target of this \
         name is there already, and is left as it is; the secret it names, \
         db-primary-password, isn't bound to it; it doesn't name the secret \
         db-primary-password-2\n",
        "  - db-primary is a target already, and is left as it is. If it is the host of \
         Guacamole's \"Production/DB (primary)\", give it in Connections its Password secret \
         db-primary-password-2 (then run the import again, which puts Guacamole's password \
         there); if it isn't, rename one of them.\n",
    ] {
        assert!(text.contains(line), "no {line:?} in:\n{text}");
    }
    assert!(!text.contains("in the vault already"), "{text}");
    let win = targets(&state)
        .into_iter()
        .find(|t| t.0 == "win-desktop")
        .unwrap();
    assert_eq!(win.2.as_deref(), Some("win-desktop-password-2"));
    assert_eq!(
        vault_file(&state, "win-desktop-password"),
        ("otherhostpw".to_owned(), s(&["other"]))
    );
    assert_eq!(
        vault_file(&state, "win-desktop-password-2").1,
        s(&["win-desktop"])
    );
    assert!(!state.join("keys/vault/db-primary-password-2.json").exists());

    // The admin names the secret the report gave; the next run puts the password there.
    ok(
        &state,
        &[
            "target",
            "add",
            "db-primary",
            "--host",
            "10.0.0.5",
            "--port",
            "22",
            "--user",
            "postgres",
            "--host-key",
            PIN,
            "--role",
            "guac-ops",
            "--password-ref",
            "db-primary-password-2",
            "--replace",
        ],
    );
    let again = json(&state, &[&import[..], &["--json"]].concat());
    let db = again["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "db-primary")
        .unwrap();
    assert_eq!(
        (&db["secret"], &db["secret_result"]),
        (&Value::from("db-primary-password-2"), &Value::from("set")),
        "{db:#}"
    );
    assert_eq!(
        vault_file(&state, "db-primary-password-2").1,
        s(&["db-primary"])
    );
    assert_eq!(
        vault_file(&state, "db-primary-password"),
        ("otherhostpw".to_owned(), s(&["other"]))
    );

    // A secret bound to web-1 that holds Guacamole's password is the connection's: the target
    // added names it, and nothing is set.
    let state = dir.path().join("state-c");
    set_secret(&state, "web-1-password", "web-1", "guacpassword1");
    let text = ok(
        &state,
        &[
            "import",
            "guacamole",
            mapping.to_str().unwrap(),
            "--email-domain",
            "example.test",
            "--pin",
            pinned.as_str(),
        ],
    );
    assert!(
        text.contains(
            "  added      web-1  ssh    from \"Web 1\": its password is in the vault already, as \
             web-1-password\n"
        ),
        "{text}"
    );
    assert_eq!(targets(&state)[0].2.as_deref(), Some("web-1-password"));
}

/// A user-mapping.xml with no connections says so under Targets, and a pin for a connection
/// Salsa doesn't import says that, not a vnc connection's reason.
#[test]
fn an_empty_mapping_and_a_pin_for_a_telnet_connection() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let mapping = dir.path().join("user-mapping.xml");
    std::fs::write(&mapping, "<user-mapping></user-mapping>\n").unwrap();
    let text = ok(
        &state,
        &[
            "import",
            "guacamole",
            mapping.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(
        text.contains("\n\nTargets:\n  none\n\nGrants:\n  none\n"),
        "{text}"
    );
    let dump = fixture("postgres.sql");
    let out = run(
        &state,
        &[
            "import",
            "guacamole",
            dump.to_str().unwrap(),
            "--pin",
            "router=abc",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "salsa import: --pin router: it is a telnet connection, which isn't imported (the \
         report says why), and --pin is for ssh and rdp ones\n"
    );
}

/// A dump with nested connection groups puts each connection in its
/// group's folder, and grants a role on a folder where its people could use every connection
/// in it in Guacamole and READ it (the store-level test, on both stores, shows who may use
/// what: `nested_connection_groups_are_folders_whose_grants_their_people_use`). The report says
/// where each went; a second run changes nothing; and an import with no connection groups says
/// nothing of folders, as before them.
#[test]
fn connection_groups_become_folders_and_their_grants() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let dump = fixture("nested.sql");
    let dump = dump.to_str().unwrap();
    let text = ok(&state, &["import", "guacamole", dump]);
    for line in [
        "  added      rack-host  ssh    from \"Floor 3/East/Rack 1/Rack host\": in the folder \
         floor-3/east/rack-1\n",
        "  added      lobby      ssh    from \"Lobby\"\n",
        "  made       floor-3              from \"Floor 3\": guac-facilities granted on it\n",
        "  made       floor-3/east         from \"Floor 3/East\"\n",
        "  made       labs/lab-a-2         from \"Labs/Lab-A\"\n",
        "  granted guac-facilities to frank@example.com (Guacamole's frank)\n",
        "  skipped  user \"otto\": READ on a connection group alone shows it in Guacamole, and \
         none of its connections: nothing is granted\n",
    ] {
        assert!(text.contains(line), "no {line:?} in:\n{text}");
    }
    let entries = json(&state, &["audit", "list", "--json", "--limit", "0"]);
    let actions: Vec<&str> = entries["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions.iter().filter(|a| **a == "target_group.set").count(),
        7
    );
    // The targets' own roles leave out what their folders give them.
    let gateway = targets(&state)
        .into_iter()
        .find(|t| t.0 == "gateway")
        .unwrap();
    assert!(gateway.1.is_empty(), "{gateway:?}");

    // Again: everything is kept, nothing is lacked, and nothing is written.
    let before = audit_count(&state);
    let again = json(&state, &["import", "guacamole", dump, "--json"]);
    for t in again["targets"].as_array().unwrap() {
        assert_eq!(t["result"], "kept", "{t:#}");
        assert_eq!(
            t["lacks"],
            serde_json::json!({"roles": [], "secret": null}),
            "{t:#}"
        );
    }
    assert_eq!(again["targets"][3]["group"], "floor-3/east/rack-1");
    assert!(again.get("folders").is_none(), "no target added: {again:#}");
    assert_eq!(audit_count(&state), before);

    // No connection groups: nothing of folders in the report.
    let state = dir.path().join("state-xml");
    let mapping = fixture("user-mapping.xml");
    let mapping = mapping.to_str().unwrap();
    let args = [
        "import",
        "guacamole",
        mapping,
        "--email-domain",
        "example.test",
    ];
    let text = ok(&state, &args);
    assert!(!text.contains("folder"), "{text}");
    let state = dir.path().join("state-xml-json");
    let report = json(&state, &[&args[..], &["--json"]].concat());
    assert!(report.get("folders").is_none(), "{report:#}");
    for t in report["targets"].as_array().unwrap() {
        assert!(t.get("group").is_none(), "{t:#}");
    }
}
