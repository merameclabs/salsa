use super::*;
use crate::inventory::{TargetInput, TargetKind};

fn client(store: &mut Store, name: &str) {
    let mut input = TargetInput {
        client: true,
        client_of: None,
        ..crate::inventory::tests::input(name)
    };
    input.kind = TargetKind::Vnc;
    input.host = None;
    input.port = None;
    input.user = String::new();
    input.host_key_sha256 = None;
    store.add_target(&input.check().unwrap(), true, 1).unwrap();
}

fn said(build: char, failed: Option<(char, &str)>) -> ClientSaid {
    ClientSaid {
        version: "0.1.0".into(),
        build: build.to_string().repeat(64),
        platform: "linux-x86_64".into(),
        failed: failed.map(|(b, m)| (b.to_string().repeat(64), m.to_owned())),
    }
}

fn log(store: &Store) -> String {
    store
        .audit_entries(0)
        .unwrap()
        .iter()
        .map(|e| e.to_value().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_mode_is_off_on_or_a_share() {
    assert_eq!(Mode::parse("off").unwrap(), Mode::Off);
    assert_eq!(Mode::parse("on").unwrap(), Mode::On);
    assert_eq!(Mode::parse("10%").unwrap(), Mode::Share(10));
    assert_eq!(Mode::parse("100%").unwrap(), Mode::On);
    // A share says `%`: `10` could as well be ten computers.
    for bad in ["0%", "101%", "-5", "ten", "", "1.5%", "25", "10 %"] {
        assert!(Mode::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(Mode::Share(10).as_string(), "10%");
}

#[test]
fn the_choice_is_off_until_an_admin_makes_it_and_is_audited() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    assert_eq!(store.client_updates().unwrap(), Updates::default());
    store
        .client_updates_set(Mode::Share(10), "cli:root", 50)
        .unwrap();
    let updates = store.client_updates().unwrap();
    assert_eq!(
        (
            updates.mode,
            updates.changed_by.as_str(),
            updates.changed_at
        ),
        (Mode::Share(10), "cli:root", 50)
    );
    // The build key is kept beside it, and set again to the same is no change.
    assert!(store.client_build_key_set("KEY=").unwrap());
    assert!(!store.client_build_key_set("KEY=").unwrap());
    store.client_updates_set(Mode::On, "cli:root", 51).unwrap();
    let updates = store.client_updates().unwrap();
    assert_eq!(updates.mode, Mode::On);
    assert_eq!(updates.build_key.as_deref(), Some("KEY="));
    let log = log(&store);
    assert!(log.contains("\"client_updates.set\""), "{log}");
    assert!(log.contains("\"10%\""), "{log}");
}

#[test]
fn a_link_records_its_build_and_a_failure_halts_the_build_until_an_admin_chooses() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    client(&mut store, "box-1");
    client(&mut store, "box-2");
    store.client_updates_set(Mode::On, "cli:root", 10).unwrap();
    store
        .client_linked("box-1", "l-1", Some(&said('a', None)), "", 20)
        .unwrap()
        .unwrap();
    store
        .client_linked("box-2", "l-2", Some(&said('b', None)), "", 21)
        .unwrap()
        .unwrap();
    let builds = store.client_builds().unwrap();
    assert_eq!(
        builds
            .iter()
            .map(|b| (b.target.as_str(), &b.build[..1], b.seen_at))
            .collect::<Vec<_>>(),
        [("box-1", "a", 20), ("box-2", "b", 21)]
    );
    assert_eq!(store.client_updates().unwrap().halted, None);
    // A target's client state says it, as Connections shows it.
    assert_eq!(
        store.client_state("box-1", 22).unwrap().unwrap().build,
        Some(("0.1.0".to_owned(), "a".repeat(64)))
    );

    // box-2 couldn't take build c: it links again on b, and c is halted.
    store
        .client_linked(
            "box-2",
            "l-3",
            Some(&said('b', Some(('c', "it exited (1)")))),
            "",
            30,
        )
        .unwrap()
        .unwrap();
    let halted = store.client_updates().unwrap().halted.unwrap();
    assert_eq!(
        (
            halted.build,
            halted.target.as_str(),
            halted.message.as_str(),
            halted.at
        ),
        ("c".repeat(64), "box-2", "it exited (1)", 30)
    );
    assert_eq!(store.client_updates().unwrap().mode, Mode::On);
    let log = log(&store);
    assert!(log.contains("\"client.update_failed\""), "{log}");
    assert!(log.contains("it exited (1)"), "{log}");

    // An admin's choice lifts it.
    store
        .client_updates_set(Mode::Share(20), "cli:root", 40)
        .unwrap();
    assert_eq!(store.client_updates().unwrap().halted, None);

    // What a client says that isn't a build is refused, and nothing is written.
    let mut bad = said('d', None);
    bad.build = "not-a-sha".into();
    assert!(
        store
            .client_linked("box-1", "l-4", Some(&bad), "", 50)
            .is_err()
    );
    assert_eq!(store.client_builds().unwrap()[0].build, "a".repeat(64));

    // Removing a target removes its row.
    store.remove_target("box-1").unwrap();
    assert_eq!(store.client_builds().unwrap().len(), 1);
}

#[test]
fn a_share_allows_its_floor_of_a_fleet() {
    assert_eq!(Mode::Off.allowed(53), 0);
    assert_eq!(Mode::On.allowed(53), 53);
    assert_eq!(Mode::Share(10).allowed(53), 5);
    assert_eq!(Mode::Share(20).allowed(53), 10);
    assert_eq!(Mode::Share(10).allowed(9), 0);
}
