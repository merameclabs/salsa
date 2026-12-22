use super::*;
use crate::users::Identity;

/// Recording `n`'s id.
fn rec_id(n: usize) -> String {
    format!("s-{n:024x}")
}

/// Second `s` after 2026-11-01T00:00:00Z, as a header writes it.
fn at(s: i64) -> String {
    crate::store::rfc3339(1_793_491_200 + s)
}

fn ended(id: &str, principal: &str, started_at: &str) -> RecordingRow {
    RecordingRow {
        id: id.into(),
        node: "n1".into(),
        kind: "terminal".into(),
        target: "dev-ssh".into(),
        principal: principal.into(),
        user: None,
        started_at: started_at.into(),
        end: Some(RecordingEnd {
            complete: true,
            duration_ms: 2500,
            bytes: 1234,
        }),
    }
}

/// A row is written as its recording starts, whole as it ends, and a start's write leaves a row
/// that is already there as it is.
#[test]
fn a_recording_s_row_is_written_as_it_starts_and_as_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let id = rec_id(1);
    let mut r = ended(&id, "ct-1/for:u-a", &at(0));
    r.end = None;
    r.user = Some("e@x.test".into());
    store.recording_started(&r).unwrap();
    assert_eq!(store.recording(&id).unwrap(), Some(r.clone()));
    let mut whole = r.clone();
    whole.end = Some(RecordingEnd {
        complete: false,
        duration_ms: 7,
        bytes: 99,
    });
    store.put_recording(&whole).unwrap();
    store.recording_started(&r).unwrap();
    assert_eq!(store.recording(&id).unwrap(), Some(whole.clone()));
    // A whole write moves it to the node whose spool holds it.
    whole.node = "n2".into();
    store.put_recording(&whole).unwrap();
    assert_eq!(store.recording(&id).unwrap().unwrap().node, "n2");
    assert_eq!(
        store.recording_ids().unwrap(),
        [(id.clone(), "n2".to_owned(), true)]
    );
    assert_eq!(store.recording(&rec_id(2)).unwrap(), None);
    // Whose: the user it acts for, by the owner; the principal itself, by its own.
    let page = |whose| {
        store
            .recording_page(&RecordingQuery {
                whose,
                limit: 10,
                ..RecordingQuery::default()
            })
            .unwrap()
            .len()
    };
    assert_eq!(page(Whose::User("u-a")), 1);
    assert_eq!(page(Whose::Own("u-a")), 0);
    assert_eq!(page(Whose::Own("ct-1/for:u-a")), 1);
    assert_eq!(page(Whose::Every), 1);
}

/// A recording whose node an admin removed after it
/// started went with that node; not one of another node's, nor one a node that took the removed
/// one's name made after the removal.
#[test]
fn a_removed_node_took_the_recordings_it_made_before_its_removal() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let r = ended(&rec_id(1), "u-a", &at(0));
    assert!(!store.node_removals().unwrap().took(&r));
    let removed_at = (1_793_491_200_i64 + 60) * 1000;
    for (id, at) in [("dir-1", removed_at - 30_000), ("dir-2", removed_at)] {
        store
            .conn
            .execute(
                "INSERT INTO removed_nodes (id, name, kid, removed_at) VALUES (?1, 'n1', '', ?2)",
                params![id, at],
            )
            .unwrap();
    }
    let removals = store.node_removals().unwrap();
    assert!(removals.took(&r));
    assert!(removals.took(&ended(&rec_id(2), "u-a", &at(60))));
    assert!(
        !removals.took(&ended(&rec_id(3), "u-a", &at(61))),
        "made by the n1 that joined after"
    );
    let mut theirs = r.clone();
    theirs.node = "n2".into();
    assert!(!removals.took(&theirs));
}

/// With 50,000 recordings, a page is at most its limit of rows, newest first,
/// whatever the filter: whose, the principal, the target, the kind, the dates and a search; the
/// pages walk to the oldest; and on SQLite each is read by an index that ends with the list's
/// order, with no sort of the table.
#[test]
fn a_page_of_50_000_recordings_reads_a_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let alice = store
        .upsert_user(
            &Identity {
                issuer: "https://idp.test".into(),
                subject: "alice".into(),
                email: Some("alice@example.test".into()),
                email_verified: true,
                name: Some("Alice".into()),
            },
            0,
        )
        .unwrap();
    const MANY: usize = 50_000;
    let kinds = ["terminal", "agent", "desktop"];
    let rows: Vec<RecordingRow> = (0..MANY)
        .map(|n| {
            // Every tenth is alice's, every hundredth of those through a run of hers; the rest
            // are others'. Two a second, so seconds repeat and the id breaks the tie.
            let principal = match n % 10 {
                0 if n % 100 == 0 => format!("ru-{n}/for:{alice}"),
                0 => alice.clone(),
                _ => format!("u-other{}", n % 7),
            };
            RecordingRow {
                kind: kinds[n % 3].into(),
                target: format!("zz-{:04}", n % 5000),
                ..ended(&rec_id(n), &principal, &at((n / 2) as i64))
            }
        })
        .collect();
    store.put_recordings(&rows).unwrap();
    let newest = |filter: &dyn Fn(&RecordingRow) -> bool, n: usize| -> Vec<String> {
        rows.iter()
            .rev()
            .filter(|r| filter(r))
            .take(n)
            .map(|r| r.id.clone())
            .collect()
    };
    let page = |q: RecordingQuery| -> Vec<String> {
        let got = store.recording_page(&q).unwrap();
        assert!(
            got.len() <= q.limit,
            "{} rows for a limit of {}",
            got.len(),
            q.limit
        );
        got.into_iter().map(|r| r.id).collect()
    };
    let q = |limit| RecordingQuery {
        limit,
        ..RecordingQuery::default()
    };

    // The first page and one more, newest first; seconds tied, by id.
    assert_eq!(page(q(51)), newest(&|_| true, 51));
    let users_own =
        |r: &RecordingRow| r.principal == alice || r.principal.ends_with(&format!("/for:{alice}"));
    assert_eq!(
        page(RecordingQuery {
            whose: Whose::User(&alice),
            ..q(51)
        }),
        newest(&users_own, 51)
    );
    assert_eq!(
        page(RecordingQuery {
            whose: Whose::Own(&alice),
            ..q(51)
        }),
        newest(&|r| r.principal == alice, 51)
    );
    assert_eq!(
        page(RecordingQuery {
            principal: Some(&alice),
            ..q(51)
        }),
        newest(&users_own, 51)
    );
    assert_eq!(
        page(RecordingQuery {
            principal: Some("u-other3"),
            ..q(51)
        }),
        newest(&|r| r.principal == "u-other3", 51)
    );
    assert_eq!(
        page(RecordingQuery {
            target: Some("zz-0042"),
            ..q(51)
        }),
        newest(&|r| r.target == "zz-0042", 51)
    );
    assert_eq!(
        page(RecordingQuery {
            kind: Some("desktop"),
            ..q(51)
        }),
        newest(&|r| r.kind == "desktop", 51)
    );
    let (since, until) = (at(1000), at(1010));
    assert_eq!(
        page(RecordingQuery {
            since: Some(&since),
            until: Some(&until),
            ..q(51)
        }),
        newest(&|r| r.started_at >= since && r.started_at < until, 51)
    );
    // A search: a target, a principal's id, a user's email, an agent run.
    assert_eq!(
        page(RecordingQuery {
            q: Some("ZZ-4999"),
            ..q(51)
        }),
        newest(&|r| r.target == "zz-4999", 51)
    );
    assert_eq!(
        page(RecordingQuery {
            q: Some("other6"),
            ..q(51)
        }),
        newest(&|r| r.principal == "u-other6", 51)
    );
    assert_eq!(
        page(RecordingQuery {
            q: Some("alice@EXAMPLE"),
            ..q(51)
        }),
        newest(&users_own, 51)
    );
    assert_eq!(
        page(RecordingQuery {
            q: Some("agent run"),
            ..q(51)
        }),
        newest(&|r| r.principal.starts_with("ru-"), 51)
    );
    // `%` and `_` match only themselves.
    assert!(
        page(RecordingQuery {
            q: Some("%"),
            ..q(51)
        })
        .is_empty()
    );
    assert!(
        page(RecordingQuery {
            q: Some("zz_"),
            ..q(51)
        })
        .is_empty()
    );

    // The pages of one target walk to its oldest, each once.
    let mut seen = Vec::new();
    let mut after: Option<RecordingRow> = None;
    loop {
        let got = store
            .recording_page(&RecordingQuery {
                kind: Some("agent"),
                after: after
                    .as_ref()
                    .map(|r| (r.started_at.as_str(), r.id.as_str())),
                ..q(1000)
            })
            .unwrap();
        let Some(last) = got.last().cloned() else {
            break;
        };
        seen.extend(got.into_iter().map(|r| r.id));
        after = Some(last);
    }
    assert_eq!(seen, newest(&|r| r.kind == "agent", MANY));

    // The reads' plans, on SQLite: each by an index, with no sort.
    if store.backend() == crate::db::Backend::Sqlite {
        let plan = |q: RecordingQuery| -> String {
            let (sql, args) = q.sql();
            let rows: Vec<String> = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params_from_iter(args), |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            rows.join("\n")
        };
        for (query, index) in [
            (q(51), "recordings_started"),
            (
                RecordingQuery {
                    whose: Whose::User(&alice),
                    ..q(51)
                },
                "recordings_owner",
            ),
            (
                RecordingQuery {
                    whose: Whose::Own(&alice),
                    ..q(51)
                },
                "recordings_principal",
            ),
            (
                RecordingQuery {
                    principal: Some("u-other3"),
                    ..q(51)
                },
                "recordings_owner",
            ),
            (
                RecordingQuery {
                    target: Some("zz-0042"),
                    ..q(51)
                },
                "recordings_target",
            ),
            (
                RecordingQuery {
                    kind: Some("agent"),
                    ..q(51)
                },
                "recordings_kind",
            ),
            (
                RecordingQuery {
                    since: Some(&since),
                    until: Some(&until),
                    ..q(51)
                },
                "recordings_started",
            ),
            (
                RecordingQuery {
                    q: Some("alice"),
                    ..q(51)
                },
                "recordings_started",
            ),
            (
                RecordingQuery {
                    whose: Whose::User(&alice),
                    kind: Some("agent"),
                    after: Some((&since, "s-0")),
                    ..q(51)
                },
                "recordings_",
            ),
        ] {
            let plan = plan(query);
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
            assert!(
                plan.contains(&format!("USING INDEX {index}"))
                    || plan.contains(&format!("USING COVERING INDEX {index}")),
                "{index}: {plan}"
            );
            assert!(!plan.starts_with("SCAN r\n") && plan != "SCAN r", "{plan}");
        }

        // A search's candidates: each arm reads the recordings by an index of the column it
        // names, which holds their start and id, never all of them; its page reads them by key.
        let explain = |(sql, args): (String, Vec<Value>)| -> String {
            let rows: Vec<String> = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params_from_iter(args), |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            rows.join("\n")
        };
        let search = RecordingQuery {
            q: Some("zz-4999"),
            whose: Whose::User(&alice),
            kind: Some("agent"),
            ..q(51)
        };
        let plan = explain(search.candidates(SEARCH_CANDIDATES).unwrap());
        let reads: Vec<&str> = plan.lines().filter(|l| l.contains(" r ")).collect();
        assert_eq!(reads.len(), 10, "{plan}");
        assert!(
            reads
                .iter()
                .all(|l| l.starts_with("SEARCH r USING COVERING INDEX ")),
            "{plan}"
        );
        let (one, two) = (rec_id(1), rec_id(2));
        let ids = [one.as_str(), two.as_str()];
        let plan = explain(search.among(&ids));
        assert!(
            plan.contains("SEARCH r USING INDEX sqlite_autoindex_recordings_1 (id=?)"),
            "{plan}"
        );
        assert!(!plan.lines().any(|l| l.starts_with("SCAN r")), "{plan}");
    }
}

/// The page a search's walk reads: the statement of every other page, with no candidates.
fn walked(store: &Store, q: &RecordingQuery<'_>) -> Vec<RecordingRow> {
    let (sql, args) = q.sql();
    store
        .conn
        .prepare(&sql)
        .unwrap()
        .query_map(params_from_iter(args), row)
        .unwrap()
        .collect::<crate::db::Result<_>>()
        .unwrap()
}

/// A search read from its candidates finds what the walk
/// finds, whoever recorded: a user (by the email they have now), a service principal, a
/// connector token, a hosted client and a run for a user, while both are there, `dev`, and an
/// embed session's user; `%`, `_` and `\` match only themselves; and with the other filters and a
/// cursor too.
#[test]
fn a_search_from_its_candidates_finds_what_the_walk_finds() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let person = |store: &mut Store, sub: &str, email: Option<&str>, name: Option<&str>| {
        store
            .upsert_user(
                &Identity {
                    issuer: "https://idp.test".into(),
                    subject: sub.into(),
                    email: email.map(Into::into),
                    email_verified: true,
                    name: name.map(Into::into),
                },
                0,
            )
            .unwrap()
    };
    let alice = person(
        &mut store,
        "alice",
        Some("alice@example.test"),
        Some("Alice"),
    );
    let bob = person(&mut store, "bob", Some("bob@example.test"), None);
    let carol = person(&mut store, "carol", None, Some("Carol 100%_x\\y"));
    let jwk = crate::oauth::client::ClientKey::from_pkcs8(
        &crate::oauth::client::ClientKey::generate_pkcs8(),
    )
    .unwrap()
    .jwk()
    .clone();
    let sp = store.add_principal("ci-runner", &jwk, &[], 1).unwrap();
    let client = store
        .add_client("acme", "Acme App", &["https://acme.test/cb".into()], 1)
        .unwrap();
    let token = crate::oauth::connector::ConnectorTokens::new(
        std::sync::Arc::new(crate::oidc::SystemClock),
        "https://salsa.test/mcp",
    )
    .mint(
        &mut store,
        &alice,
        &crate::oauth::connector::Mint {
            name: "laptop".into(),
            tools: vec!["shell_run".into()],
            targets: Vec::new(),
            ttl_s: 3600,
        },
    )
    .unwrap()
    .unwrap()
    .row
    .id;
    let principals = [
        alice.clone(),
        bob.clone(),
        carol.clone(),
        sp,
        format!("{token}/for:{alice}"),
        format!("{client}/for:{bob}"),
        format!("ru-0a1b/for:{carol}"),
        format!("ct-gone/for:{alice}"),
        format!("mc-gone/for:{bob}"),
        "ru-0c2d/for:u-gone".into(),
        "ru-0e3f/for:dev".into(),
        "dev".into(),
        "u-gone".into(),
    ];
    let targets = ["web-1", "db-1", "lab_ssh", "100%-box"];
    let mut rows = Vec::new();
    for (n, principal) in principals.iter().enumerate() {
        for (t, target) in targets.iter().enumerate() {
            let i = n * targets.len() + t;
            rows.push(RecordingRow {
                kind: ["terminal", "agent", "desktop"][i % 3].into(),
                target: (*target).into(),
                user: (principal == "dev" && t % 2 == 0).then(|| format!("visitor{t}@portal.test")),
                ..ended(&rec_id(i), principal, &at((i / 3) as i64))
            });
        }
    }
    // Half written as they start, then whole; half whole at once.
    for r in &rows[..rows.len() / 2] {
        store.recording_started(r).unwrap();
        store.put_recording(r).unwrap();
    }
    store.put_recordings(&rows[rows.len() / 2..]).unwrap();
    // Bob's email changes after his recordings: a search finds them by the new one only.
    assert_eq!(
        person(&mut store, "bob", Some("robert@new.test"), None),
        bob
    );

    let ids = |rows: Vec<RecordingRow>| -> Vec<String> { rows.into_iter().map(|r| r.id).collect() };
    let searches = [
        "alice",
        "ALICE@ex",
        "robert@NEW",
        "bob@example",
        "carol 100",
        "100%",
        "%_x",
        "_",
        "%",
        "\\",
        "\\y",
        "ci-run",
        "acme app",
        "laptop",
        "agent run",
        "run",
        "dev",
        "visitor",
        "PORTAL",
        "web",
        "-1",
        "ssh",
        "u-",
        "ct-",
        "mc-",
        "ru-",
        "/for:",
        "for",
        "e",
        "zzz",
        "",
        // Sessions' codes: the start of the recordings' ids, in either case.
        "s-0000000000000",
        "S-0000000000000",
        "s-00000000000000000000002",
        "s-1000000000000",
    ];
    let mut found = 0;
    for q in searches {
        for (whose, kind, after, limit) in [
            (Whose::Every, None, None, 100),
            (Whose::Every, None, None, 3),
            (Whose::User(&alice), None, None, 100),
            (Whose::Every, Some("agent"), Some((at(8), rec_id(25))), 100),
        ] {
            let query = RecordingQuery {
                whose,
                kind,
                after: after
                    .as_ref()
                    .map(|(a, i): &(String, String)| (a.as_str(), i.as_str())),
                q: Some(q),
                limit,
                ..RecordingQuery::default()
            };
            let walk = ids(walked(&store, &query));
            let from_candidates = ids(store.recording_page_by(&query, usize::MAX).unwrap());
            assert_eq!(from_candidates, walk, "q={q:?} {whose:?} {kind:?} {limit}");
            assert_eq!(ids(store.recording_page(&query).unwrap()), walk, "q={q:?}");
            // With too many candidates, the page is the walk's.
            assert_eq!(
                ids(store.recording_page_by(&query, 0).unwrap()),
                walk,
                "q={q:?}"
            );
            found += walk.len();
        }
    }
    assert!(found > 100, "{found}");

    let search = |q: &str| -> Vec<String> {
        let query = RecordingQuery {
            q: Some(q),
            limit: 100,
            ..RecordingQuery::default()
        };
        let mut got: Vec<String> = store
            .recording_page(&query)
            .unwrap()
            .into_iter()
            .map(|r| r.principal)
            .collect();
        got.dedup();
        got.sort();
        got.dedup();
        got
    };
    let mut bobs = vec![bob.clone(), format!("{client}/for:{bob}")];
    bobs.sort();
    assert_eq!(search("robert@new"), bobs);
    assert!(search("bob@example").is_empty());
    assert_eq!(search("laptop"), [format!("{token}/for:{alice}")]);
    // Carol's own, and her run's: what acts for a user is found by the user's name too.
    let mut carols = vec![carol.clone(), format!("ru-0a1b/for:{carol}")];
    carols.sort();
    assert_eq!(search("100%_x\\"), carols);
    let mut runs = vec![format!("ru-0a1b/for:{carol}"), "ru-0e3f/for:dev".to_owned()];
    runs.sort();
    assert_eq!(search("agent run"), runs);
    assert_eq!(search("visitor2@"), ["dev"]);
    // A session's code finds the recordings whose ids start with it, and nothing else.
    let by_code = |q: &str| -> Vec<String> {
        let query = RecordingQuery {
            q: Some(q),
            limit: 100,
            ..RecordingQuery::default()
        };
        let mut got = ids(store.recording_page(&query).unwrap());
        got.sort();
        got
    };
    assert_eq!(
        by_code("s-00000000000000000000002"),
        (32..48).map(rec_id).collect::<Vec<_>>()
    );
    assert_eq!(by_code("S-0000000000000").len(), rows.len());
    assert!(by_code("s-1000000000000").is_empty());
}

/// A store from before the search's names lists its recordings' names at its first start, and its
/// searches find them.
#[test]
fn a_store_from_before_the_names_finds_its_recordings_by_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut r = ended(&rec_id(1), "ct-1/for:u-a", &at(0));
    r.user = Some("embedded@x.test".into());
    r.target = "rare-box".into();
    store.put_recording(&r).unwrap();
    store
        .execute_batch(
            "DROP TABLE recording_names; DROP INDEX recordings_actor; \
             DROP INDEX recordings_embed_user",
        )
        .unwrap();
    store
        .set_version(crate::store::version_of("recording_names") - 1)
        .unwrap();
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
    for q in ["RARE-b", "ct-1/for", "embedded@"] {
        let query = RecordingQuery {
            q: Some(q),
            limit: 10,
            ..RecordingQuery::default()
        };
        let got = store.recording_page_by(&query, usize::MAX).unwrap();
        assert_eq!(got, [r.clone()], "{q}");
    }
}

/// A principal that acts for a user names the user and
/// what acts for them, but no run: a thousand recordings by runs of their own add no name, and a
/// store from before, whose names held every principal's id whole, is left with these at its
/// first start.
#[test]
fn the_names_are_people_machines_and_clients_not_runs() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let mut rows: Vec<RecordingRow> = (0..1000)
        .map(|n| RecordingRow {
            target: ["web-1", "db-1"][n % 2].into(),
            ..ended(
                &rec_id(n),
                &format!("ru-{n:024x}/for:u-{}", n % 3),
                &at(n as i64),
            )
        })
        .collect();
    rows.push(ended(&rec_id(1000), "ct-1/for:u-0", &at(1000)));
    rows.push(ended(&rec_id(1001), "sp-ci", &at(1001)));
    // Not a run's id as Salsa makes them: a name, as any other actor is.
    rows.push(ended(&rec_id(1002), "ru-Odd/for:u-0", &at(1002)));
    rows[0].user = Some("visitor@portal.test".into());
    store.put_recordings(&rows).unwrap();
    let names = |store: &Store| -> Vec<String> {
        store
            .conn
            .prepare("SELECT name FROM recording_names ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap()
    };
    let want = [
        "ct-1",
        "db-1",
        "dev-ssh",
        "ru-Odd",
        "sp-ci",
        "u-0",
        "u-1",
        "u-2",
        "visitor@portal.test",
        "web-1",
    ];
    assert_eq!(names(&store), want);

    // The names as the store before wrote them: every principal's id whole.
    store
        .execute_batch(
            "DELETE FROM recording_names; \
             INSERT INTO recording_names (name) \
               SELECT target FROM recordings UNION SELECT principal FROM recordings \
               UNION SELECT embed_user FROM recordings WHERE embed_user IS NOT NULL",
        )
        .unwrap();
    assert!(names(&store).len() > 1000);
    // On Postgres, the bytes of the names' table (its heap, not its index).
    let heap_bytes = |store: &Store| -> i64 {
        store
            .conn
            .query_row("SELECT pg_relation_size('recording_names')", [], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let postgres = store.backend() == crate::db::Backend::Postgres;
    if postgres {
        assert!(heap_bytes(&store) > 8192, "{}", heap_bytes(&store));
    }
    store
        .set_version(crate::store::version_of("recording_names_without_runs") - 1)
        .unwrap();
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
    assert_eq!(names(&store), want);
    // The few names left are all the table holds: one page, as a store that never held a run's
    // name has, not the pages the old names filled, which a search's scan would go on reading.
    if postgres {
        assert_eq!(heap_bytes(&store), 8192);
    }
}

/// The parts of every principal, in either case, find
/// from the candidates what the walk finds: within a run's id, its user's or what acts for them,
/// and across the `/for:` between them.
#[test]
fn every_part_of_a_principal_finds_what_the_walk_finds() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let principals = [
        "u-5eed0000000000000000002a",
        "sp-5eed0000000000000000000c",
        "dev",
        "ct-5eed000000000000000000c7/for:u-5eed0000000000000000002a",
        "mc-5eed000000000000000000ab/for:u-5eed0000000000000000003b",
        "ru-5eed00000000000000000ba5/for:u-5eed0000000000000000002a",
        "ru-5eed00000000000000000f00/for:dev",
        "ru-0a1b/for:u-5eed0000000000000000003b",
        "ru-Odd/for:u-5eed0000000000000000003b",
        "/for:u-5eed0000000000000000004c",
        "ru-5eed000000000000000000e1/for:u-x/for:y",
    ];
    let rows: Vec<RecordingRow> = principals
        .iter()
        .enumerate()
        .map(|(n, p)| ended(&rec_id(n), p, &at(n as i64)))
        .collect();
    store.put_recordings(&rows).unwrap();
    // Each one's parts of up to 12 bytes, and its starts and ends.
    let mut searches = std::collections::BTreeSet::new();
    for p in principals {
        for start in 0..p.len() {
            for end in start + 1..=p.len() {
                if end - start <= 12 || start == 0 || end == p.len() {
                    searches.insert(p[start..end].to_owned());
                    searches.insert(p[start..end].to_ascii_uppercase());
                }
            }
        }
    }
    let ids = |rows: Vec<RecordingRow>| -> Vec<String> { rows.into_iter().map(|r| r.id).collect() };
    for q in &searches {
        let query = RecordingQuery {
            q: Some(q),
            limit: 100,
            ..RecordingQuery::default()
        };
        let walk = ids(walked(&store, &query));
        assert!(!walk.is_empty(), "q={q:?}");
        assert_eq!(
            ids(store.recording_page_by(&query, usize::MAX).unwrap()),
            walk,
            "q={q:?}"
        );
    }
    // On Postgres, which arms read anything turns on `q`: no run of the candidates' statements,
    // each run hundreds of times, was planned once for any `q`.
    if store.backend() == crate::db::Backend::Postgres {
        let (statements, generic, custom): (i64, i64, i64) = store
            .conn
            .query_row(
                "SELECT count(*), sum(generic_plans), max(custom_plans) \
                 FROM pg_prepared_statements WHERE statement LIKE 'WITH m (name) AS %'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(statements > 0 && custom > 100, "{statements} {custom}");
        assert_eq!(generic, 0);
    }
}
