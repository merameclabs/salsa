use super::*;
use crate::inventory::tests::input;
use crate::inventory::{Entry, TargetInput, TargetQuery, UsableTarget};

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

fn in_group(name: &str, group: Option<&str>) -> Entry {
    TargetInput {
        group: group.map(str::to_owned),
        ..input(name)
    }
    .check()
    .unwrap()
}

fn add(store: &mut Store, name: &str, group: Option<&str>) {
    store.add_target(&in_group(name, group), true, 1).unwrap();
}

fn grant(store: &mut Store, path: &str, roles: &[&str]) -> AdminGroup {
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    let precondition = match store.admin_group(path).unwrap() {
        Some(group) => Precondition::Etag(group.etag()),
        None => Precondition::Absent,
    };
    store
        .put_group_if(path, &roles, &precondition, "u-admin", 2)
        .unwrap()
        .1
}

fn names(page: Vec<UsableTarget>) -> Vec<String> {
    page.into_iter().map(|t| t.name).collect()
}

fn usable(store: &Store, who: &Principal) -> Vec<String> {
    names(store.usable_targets_shown(who).unwrap())
}

#[test]
fn a_path_is_names_joined_by_slashes_at_most_eight_deep() {
    for ok in ["a", "floor-3", "floor-3/east", "a/b/c/d/e/f/g/h"] {
        assert_eq!(check_path("--group", ok), Ok(()), "{ok}");
    }
    for bad in [
        "",
        "/a",
        "a/",
        "a//b",
        "A",
        "a b",
        "-a",
        "a/b/c/d/e/f/g/h/i",
        "a/%",
        "a/_",
    ] {
        assert!(check_path("--group", bad).is_err(), "{bad:?}");
    }
    let long = format!("{}/{}", "a".repeat(63), "b".repeat(64));
    assert!(check_path("--group", &long).is_err());
    assert_eq!(parent("floor-3/east/2"), "floor-3/east");
    assert_eq!(parent("floor-3"), "");
    assert_eq!(depth("floor-3/east"), 2);
    assert_eq!(MAX_PATH, 511);
}

/// The item's first Done-when: a role granted on `floor-3` lets its people use every target in
/// it and in `floor-3/east`, and none outside (`floor-30`, a name that starts the same, among
/// them); a target moved out is no longer theirs, at once.
#[test]
fn a_folder_s_grant_reaches_its_targets_and_its_subfolders_and_none_outside() {
    let (_dir, mut store) = store();
    add(&mut store, "a", Some("floor-3"));
    add(&mut store, "b", Some("floor-3/east"));
    add(&mut store, "c", Some("floor-3/east/2"));
    add(&mut store, "d", Some("floor-30"));
    add(&mut store, "e", Some("floor-4"));
    add(&mut store, "f", None);
    let alice = person(&mut store, &["ops"]);
    assert!(usable(&store, &alice).is_empty(), "no grant yet");

    let floor = grant(&mut store, "floor-3", &["ops"]);
    assert_eq!(floor.roles, ["ops"]);
    assert_eq!((floor.targets, floor.groups), (1, 1));
    assert_eq!(usable(&store, &alice), ["a", "b", "c"]);
    for name in ["a", "b", "c"] {
        assert!(
            store.usable_target(&alice, name).unwrap().is_some(),
            "{name}"
        );
        assert!(store.target_has_role(name, "ops").unwrap(), "{name}");
    }
    for name in ["d", "e", "f"] {
        assert!(
            store.usable_target(&alice, name).unwrap().is_none(),
            "{name}"
        );
        assert!(!store.target_has_role(name, "ops").unwrap(), "{name}");
    }
    // The list says where each is.
    let shown = store.usable_targets_shown(&alice).unwrap();
    assert_eq!(shown[1].group.as_deref(), Some("floor-3/east"));

    // A grant on a subfolder alone reaches only it.
    let bob_roles = ["lab"];
    grant(&mut store, "floor-3/east", &bob_roles);
    assert!(store.target_has_role("b", "lab").unwrap());
    assert!(!store.target_has_role("a", "lab").unwrap());

    // b moved out of the folder: no longer alice's.
    add(&mut store, "b", Some("floor-4"));
    assert!(store.usable_target(&alice, "b").unwrap().is_none());
    assert_eq!(usable(&store, &alice), ["a", "c"]);
    // A target's own roles still count beside its folder's.
    store
        .add_target(
            &TargetInput {
                roles: vec!["ops".into()],
                ..input("f")
            }
            .check()
            .unwrap(),
            true,
            1,
        )
        .unwrap();
    assert_eq!(usable(&store, &alice), ["a", "c", "f"]);
    // The folder's roles taken away: only f's own.
    grant(&mut store, "floor-3", &[]);
    assert_eq!(usable(&store, &alice), ["f"]);
    // The dev user uses every target, in folders or not.
    assert_eq!(usable(&store, &Principal::Dev).len(), 6);
}

#[test]
fn a_folder_made_named_moved_and_removed() {
    let (_dir, mut store) = store();
    // Made with its parents.
    let (added, made) = store
        .put_group_if(
            "floor-3/east",
            &["ops".into(), "lab".into(), "ops".into()],
            &Precondition::Absent,
            "u-admin",
            5,
        )
        .unwrap();
    assert_eq!(added, Added::Added);
    assert_eq!(made.roles, ["lab", "ops"]);
    assert_eq!(made.name(), "east");
    let top = store.admin_groups_page("", None, 50).unwrap();
    assert_eq!(top.len(), 1);
    assert_eq!((top[0].path.as_str(), top[0].groups), ("floor-3", 1));
    assert!(top[0].roles.is_empty());
    // Made again: exists. A stale tag: stale. No such folder: not found.
    assert!(matches!(
        store.put_group_if("floor-3/east", &[], &Precondition::Absent, "u", 6),
        Err(GroupRefusal::Exists)
    ));
    assert!(matches!(
        store.put_group_if(
            "floor-3/east",
            &[],
            &Precondition::Etag("\"0\"".into()),
            "u",
            6
        ),
        Err(GroupRefusal::Stale)
    ));
    assert!(matches!(
        store.put_group_if("nowhere", &[], &Precondition::Exists, "u", 6),
        Err(GroupRefusal::NotFound)
    ));
    let (replaced, _) = store
        .put_group_if(
            "floor-3/east",
            &["ops".into()],
            &Precondition::Etag(made.etag()),
            "u",
            6,
        )
        .unwrap();
    assert_eq!(replaced, Added::Replaced);

    add(&mut store, "a", Some("floor-3/east"));
    add(&mut store, "b", Some("floor-3/east/2"));
    let alice = person(&mut store, &["ops"]);
    assert_eq!(usable(&store, &alice), ["a", "b"]);

    // Renamed: its targets, its subfolders and its grant go with it.
    let moved = store
        .move_group("floor-3/east", "floor-3/west", "u", 7)
        .unwrap();
    assert_eq!(
        (moved.path.as_str(), moved.targets, moved.groups),
        ("floor-3/west", 1, 1)
    );
    assert_eq!(moved.roles, ["ops"]);
    assert!(store.admin_group("floor-3/east").unwrap().is_none());
    assert!(store.admin_group("floor-3/west/2").unwrap().is_some());
    let a = store.admin_target("a").unwrap().unwrap();
    assert_eq!(a.entry.group.as_deref(), Some("floor-3/west"));
    let b = store.admin_target("b").unwrap().unwrap();
    assert_eq!(b.entry.group.as_deref(), Some("floor-3/west/2"));
    assert_eq!(usable(&store, &alice), ["a", "b"]);
    // Moved under another parent, made for it.
    store
        .move_group("floor-3/west", "site/floor-9", "u", 8)
        .unwrap();
    assert_eq!(
        store
            .admin_groups_page("", None, 50)
            .unwrap()
            .iter()
            .map(|g| g.path.as_str())
            .collect::<Vec<_>>(),
        ["floor-3", "site"]
    );
    assert_eq!(
        store
            .admin_target("b")
            .unwrap()
            .unwrap()
            .entry
            .group
            .as_deref(),
        Some("site/floor-9/2")
    );
    // Into itself, onto a folder that is there, too deep, or from nowhere: refused.
    assert!(matches!(
        store.move_group("site", "site/x", "u", 9),
        Err(GroupRefusal::IntoItself)
    ));
    assert!(matches!(
        store.move_group("site/floor-9", "floor-3", "u", 9),
        Err(GroupRefusal::Exists)
    ));
    assert!(matches!(
        store.move_group("site", "a/b/c/d/e/f/g", "u", 9),
        Err(GroupRefusal::TooDeep(9))
    ));
    assert!(matches!(
        store.move_group("nowhere", "x", "u", 9),
        Err(GroupRefusal::NotFound)
    ));

    // Removed: refused while it holds anything, saying what.
    let refused = store.delete_group_if("site", &Precondition::Exists, false, "u", 10);
    let Err(GroupRefusal::NotEmpty(holds)) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(
        holds,
        Holds {
            targets: 2,
            groups: 2
        }
    );
    assert_eq!(holds.to_string(), "2 targets and 2 folders");
    // A subfolder removed with what it holds: its targets go up to its parent, not away.
    let held = store
        .delete_group_if("site/floor-9", &Precondition::Exists, true, "u", 11)
        .unwrap();
    assert_eq!(
        held,
        Holds {
            targets: 2,
            groups: 1
        }
    );
    for name in ["a", "b"] {
        let entry = store.admin_target(name).unwrap().unwrap().entry;
        assert_eq!(entry.group.as_deref(), Some("site"), "{name}");
    }
    // The grant went with the folder: alice has nothing.
    assert!(usable(&store, &alice).is_empty());
    // A top folder removed with what it holds: its targets are in none.
    store
        .delete_group_if("site", &Precondition::Exists, true, "u", 12)
        .unwrap();
    assert_eq!(store.admin_target("a").unwrap().unwrap().entry.group, None);
    // An empty folder needs no asking.
    store
        .delete_group_if("floor-3", &Precondition::Exists, false, "u", 13)
        .unwrap();
    assert!(store.admin_groups_page("", None, 50).unwrap().is_empty());
    assert_eq!(store.list_targets().unwrap().len(), 2);

    // Each change is audited as its actor, the folder its subject.
    let actions: Vec<String> = store
        .conn
        .prepare("SELECT entry FROM audit ORDER BY seq")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|e| {
            let e: serde_json::Value = serde_json::from_str(&e.unwrap()).unwrap();
            e["action"].as_str().unwrap().to_owned()
        })
        .filter(|a| a.starts_with("target_group."))
        .collect();
    assert_eq!(
        actions,
        [
            "target_group.set",
            "target_group.set",
            "target_group.moved",
            "target_group.moved",
            "target_group.removed",
            "target_group.removed",
            "target_group.removed",
        ]
    );
}

/// What a person browses: the folders that hold a target they may use, at any depth below.
#[test]
fn a_person_browses_the_folders_that_hold_their_targets() {
    let (_dir, mut store) = store();
    add(&mut store, "a", Some("floor-3/east/2"));
    add(&mut store, "b", Some("floor-4"));
    store
        .put_group_if("empty", &["ops".into()], &Precondition::Absent, "u", 1)
        .unwrap();
    grant(&mut store, "floor-3", &["ops"]);
    let alice = person(&mut store, &["ops"]);
    assert_eq!(
        store.usable_groups_page(&alice, "", None, 50).unwrap(),
        ["floor-3"]
    );
    assert_eq!(
        store
            .usable_groups_page(&alice, "floor-3", None, 50)
            .unwrap(),
        ["floor-3/east"]
    );
    assert!(
        store
            .usable_groups_page(&alice, "floor-3", Some("floor-3/east"), 50)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .usable_groups_page(&Principal::Dev, "", None, 50)
            .unwrap(),
        ["floor-3", "floor-4"]
    );
    assert_eq!(
        store
            .usable_groups_page(&Principal::Dev, "", None, 1)
            .unwrap(),
        ["floor-3"]
    );
}

/// The item's third Done-when: 5,000 targets in 200 folders four deep, roles granted on
/// folders. A folder's page and a person's page are at most the rows asked for, read in the
/// names' order by an index (no sort of every row), and walked page by page they are the whole
/// list, once each.
#[test]
fn a_page_of_a_folder_and_of_a_person_s_targets_reads_a_page() {
    const TARGETS: usize = 5_000;
    let (_dir, mut store) = store();
    // 200 folders four deep: 5 sites, 5 floors each, 4 wings each, 2 rooms each; target i is in
    // room i % 200.
    let rooms: Vec<String> = (0..200)
        .map(|r| {
            format!(
                "site-{}/floor-{}/wing-{}/room-{}",
                r / 40,
                (r / 8) % 5,
                (r / 2) % 4,
                r % 2
            )
        })
        .collect();
    let entries: Vec<Entry> = (0..TARGETS)
        .map(|i| in_group(&format!("zz-{i:04}"), Some(&rooms[i % 200])))
        .collect();
    store.add_targets(&entries, 1).unwrap();
    let folders: i64 = store
        .conn
        .query_row("SELECT count(*) FROM target_groups", [], |r| r.get(0))
        .unwrap();
    assert_eq!(folders, 5 + 25 + 100 + 200);
    // alice's roles are granted on site-0 (1,000 targets) and on one room of site-1 (25).
    grant(&mut store, "site-0", &["ops"]);
    grant(&mut store, &rooms[41], &["ops"]);
    let alice = person(&mut store, &["ops"]);
    fn page<'a>(group: Option<&'a str>, deep: bool, after: Option<&'a str>) -> TargetQuery<'a> {
        TargetQuery {
            group,
            deep,
            after,
            limit: 51,
            ..TargetQuery::default()
        }
    }

    // alice's first page: 51 asked, 51 read, by name, each in a folder of hers.
    let first = store
        .usable_targets_page(&alice, &page(None, false, None))
        .unwrap();
    assert_eq!(first.len(), 51);
    assert_eq!(first[0].name, "zz-0000");
    assert_eq!(first[1].name, "zz-0001");
    assert_eq!(first[0].group.as_deref(), Some(rooms[0].as_str()));
    // Walked: her 1,025, once each, in order.
    let mut seen = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let query = TargetQuery {
            limit: 200,
            ..page(None, false, after.as_deref())
        };
        let rows = store.usable_targets_page(&alice, &query).unwrap();
        let Some(last) = rows.last() else { break };
        after = Some(last.name.clone());
        seen.extend(names(rows));
    }
    assert_eq!(seen.len(), 1_025);
    assert!(seen.windows(2).all(|w| w[0] < w[1]));

    // A folder's own page: 25 targets in a room; its targets, by name, after a cursor too.
    let room = rooms[41].as_str();
    let own = store
        .usable_targets_page(&alice, &page(Some(room), false, None))
        .unwrap();
    assert_eq!(own.len(), 25);
    assert!(own.iter().all(|t| t.group.as_deref() == Some(room)));
    assert_eq!(own[0].name, "zz-0041");
    let rest = store
        .usable_targets_page(&alice, &page(Some(room), false, Some("zz-2441")))
        .unwrap();
    assert_eq!(rest.len(), 12);
    // A folder that holds none directly (a floor) has none of its own; deep, its rooms'.
    let floor = "site-0/floor-0";
    assert!(
        store
            .usable_targets_page(&alice, &page(Some(floor), false, None))
            .unwrap()
            .is_empty()
    );
    let deep = store
        .usable_targets_page(&alice, &page(Some(floor), true, None))
        .unwrap();
    assert_eq!(deep.len(), 51);
    assert!(
        deep.iter()
            .all(|t| t.group.as_deref().unwrap().starts_with("site-0/floor-0/"))
    );
    // A folder of hers isn't another's: a room of site-2 has none for alice, 25 for the admin.
    let theirs = rooms[81].as_str();
    assert!(
        store
            .usable_targets_page(&alice, &page(Some(theirs), false, None))
            .unwrap()
            .is_empty()
    );
    let admin = store
        .admin_targets_page(&page(Some(theirs), false, None))
        .unwrap();
    assert_eq!(admin.len(), 25);
    assert_eq!(admin[0].entry.group.as_deref(), Some(theirs));

    // The reads' plans, on SQLite: a folder's page by the folder's index in the names' order, a
    // person's by the names' index, with no sort of every row.
    if store.backend() == crate::db::Backend::Sqlite {
        let plan = |sql: &str, args: Vec<Value>| -> String {
            let rows: Vec<String> = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(crate::db::params_from_iter(args), |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            rows.join("\n")
        };
        for query in [
            page(None, false, None),
            page(Some(room), false, Some("zz-1000")),
        ] {
            let (sql, args) = crate::inventory::usable_page_sql(&alice, &query);
            let usable = plan(&sql, args);
            assert!(!usable.contains("TEMP B-TREE"), "{usable}");
        }
        let (sql, args) = crate::inventory::usable_page_sql(&alice, &page(Some(room), false, None));
        let usable = plan(&sql, args);
        assert!(
            usable.contains("USING COVERING INDEX target_group_members_path (path=?"),
            "{usable}"
        );
        let (sql, args) = crate::inventory::admin_page_sql(&page(Some(room), false, None));
        let admin = plan(&sql, args);
        assert!(!admin.contains("TEMP B-TREE"), "{admin}");
        assert!(
            admin.contains("USING COVERING INDEX target_group_members_path (path=?"),
            "{admin}"
        );
    }
}
