//! `salsa store copy` (store-copy): an instance's whole store, from its SQLite file into an empty
//! Postgres database, so that one machine can become a cluster without starting over.
//!
//! - **With the server stopped.** A node of the store that is up (its row seen within
//!   [`crate::nodes::GONE_AFTER`], not stopped) refuses the copy: what it wrote after would be
//!   lost.
//! - **Every table, as it is.** Each row goes over with its values unchanged, the audit log's
//!   hashes among them, so the chain is the one it was; SQLite's `rowid`, which Postgres keeps as a
//!   column of four tables, goes with its row, and each identity column's next value is set past
//!   the last copied. The schema is the one this build makes on Postgres, at [`SCHEMA_VERSION`]:
//!   the source is first brought to that version as a start of `salsa serve` would.
//!   `access_changes`, a count of changes to who may use what, is each store's own ([`OWN`]).
//! - **Into an empty database only.** A database whose schema holds any table, view or sequence
//!   is refused, naming what it holds (and whose store, when it is one of Salsa's).
//! - **All or nothing.** The whole copy is one Postgres transaction: one interrupted (the process
//!   killed, the connection lost) leaves the database as empty as it was, and the copy can simply
//!   be run again. Before it commits, each table's rows are counted on both sides and the audit
//!   log's head compared.
//! - **One way.** Postgres back to SQLite isn't offered.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::{BUSY_TIMEOUT, Location, SCHEMA_VERSION, Store, migrate_postgres, postgres};
use crate::db::{
    Connection, OptionalExtension, Params, TransactionBehavior, Value, params_from_iter,
};

/// What a copy did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    /// The store copied from, and the one copied to (its URL, without a password).
    pub from: String,
    pub to: String,
    /// The schema version both are at.
    pub version: i64,
    /// Each table, in the order copied, with its rows.
    pub tables: Vec<(String, u64)>,
    /// The audit log's newest entry: its `seq` and hash (hex), the same on both.
    pub audit_head: (u64, String),
    /// The instance's key id (`ik-…`), when a node has started on the store.
    pub instance: Option<String>,
}

impl Copied {
    /// Every row copied.
    pub fn rows(&self) -> u64 {
        self.tables.iter().map(|(_, n)| n).sum()
    }
}

/// A test's hook, called after each table is copied with its name and the copy's transaction.
#[cfg(test)]
pub(crate) type AfterTable<'a> = &'a mut dyn FnMut(&str, &Connection);

/// Copies the SQLite store at `from` into the empty Postgres database at `to`
/// ([`Location::Postgres`]). The module's doc says what it holds to.
pub fn copy_to_postgres(from: &Path, to: &Location) -> Result<Copied> {
    copy(
        from,
        to,
        #[cfg(test)]
        &mut |_, _| {},
    )
}

pub(crate) fn copy(
    from: &Path,
    to: &Location,
    #[cfg(test)] after_table: AfterTable<'_>,
) -> Result<Copied> {
    let Location::Postgres(pg) = to else {
        bail!("the copy goes to a Postgres database: give its postgres:// URL");
    };
    if !from.is_file() {
        bail!("{} isn't there: no store to copy", from.display());
    }
    // Brought to this build's version, as `salsa serve` would at its start.
    let source = Store::open_file(from)?;
    for node in source.nodes()? {
        if !node.gone {
            bail!(
                "node {} ({}) is up: its row was written {} s ago. Stop salsa serve first: what it \
                 writes after the copy would be lost (a node killed rather than stopped counts as \
                 up until {} s after its last beat)",
                node.name,
                node.address,
                node.seen_ago_ms / 1000,
                crate::nodes::GONE_AFTER.as_secs()
            );
        }
    }
    let to_name = Connection::postgres_label(&pg.url, None);
    let mut dest = Connection::open_postgres(
        &pg.url,
        pg.password.as_deref(),
        pg.ca.as_ref(),
        None,
        false,
        BUSY_TIMEOUT,
    )
    .with_context(|| format!("opening {to_name}"))?;
    // The writer lock, held to the end: two copies at once can't both find it empty.
    let tx = dest.transaction_with_behavior(TransactionBehavior::Immediate)?;
    refuse_unless_empty(&tx, &to_name, &source)?;
    migrate_postgres(&tx, &to_name)?;

    // One snapshot of the source for every table.
    let read = source.conn.unchecked_transaction()?;
    let tables = tables_in_order(&read)?;
    let on_postgres: BTreeSet<String> = strings(
        &tx,
        "SELECT CAST(table_name AS TEXT) FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name <> ?1",
        [postgres::VERSION_TABLE],
    )?
    .into_iter()
    .collect();
    let on_sqlite: BTreeSet<String> = tables.iter().cloned().collect();
    if on_sqlite != on_postgres {
        bail!(
            "the stores' tables differ: only in SQLite {:?}, only on Postgres {:?}",
            on_sqlite.difference(&on_postgres).collect::<Vec<_>>(),
            on_postgres.difference(&on_sqlite).collect::<Vec<_>>()
        );
    }
    orphans(&read)?;
    let sequences = sqlite_sequences(&read)?;

    let mut copied = Vec::with_capacity(tables.len());
    for table in tables.iter().filter(|t| !OWN.contains(&t.as_str())) {
        let rows = copy_table(&read, &tx, table, sequences.get(table).copied())
            .with_context(|| format!("copying {table}"))?;
        copied.push((table.clone(), rows));
        #[cfg(test)]
        after_table(table, &tx);
    }

    // What went over is what was there.
    for (table, rows) in &copied {
        let there: i64 = tx.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |r| {
            r.get(0)
        })?;
        if there != *rows as i64 {
            bail!("{table}: {rows} rows read, and {there} on Postgres");
        }
    }
    let head = crate::audit::head(&read)?;
    if crate::audit::head(&tx)? != head {
        bail!("the audit log's head differs after the copy");
    }
    let version = super::version(&tx)?;
    if version != SCHEMA_VERSION {
        bail!("{to_name} is at schema version {version} after the copy, not {SCHEMA_VERSION}");
    }
    let instance: Option<String> = read
        .query_row("SELECT key_id FROM instance", [], |r| r.get(0))
        .optional()?;
    drop(read);
    tx.commit()
        .with_context(|| format!("committing the copy to {to_name}"))?;
    Ok(Copied {
        from: source.name.clone(),
        to: to_name,
        version,
        tables: copied,
        audit_head: (head.0, head.1.iter().map(|b| format!("{b:02x}")).collect()),
        instance,
    })
}

/// Refuses a database whose schema holds anything: what it holds, and whose store it is when it
/// is one of Salsa's.
fn refuse_unless_empty(tx: &Connection, name: &str, source: &Store) -> Result<()> {
    let held: Vec<(String, String)> = tx
        .prepare(
            "SELECT CAST(c.relname AS TEXT), CAST(c.relkind AS TEXT) FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f') \
             ORDER BY 1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<crate::db::Result<_>>()?;
    if held.is_empty() {
        return Ok(());
    }
    let schema: String = tx.query_row("SELECT CAST(current_schema() AS TEXT)", [], |r| r.get(0))?;
    let kind = |k: &str| match k {
        "v" | "m" => "view",
        "S" => "sequence",
        _ => "table",
    };
    let shown: Vec<String> = held
        .iter()
        .filter(|(_, k)| k != "S")
        .chain(held.iter().filter(|(_, k)| k == "S"))
        .take(5)
        .map(|(n, k)| format!("{} {n}", kind(k)))
        .collect();
    let more = held.len().saturating_sub(shown.len());
    if held
        .iter()
        .any(|(n, k)| n == postgres::VERSION_TABLE && k == "r")
    {
        let version = super::version(tx)?;
        let theirs: Option<String> = tx
            .query_row("SELECT key_id FROM instance", [], |r| r.get(0))
            .optional()
            .unwrap_or(None);
        let ours: Option<String> = source
            .conn
            .query_row("SELECT key_id FROM instance", [], |r| r.get(0))
            .optional()?;
        let whose = match &theirs {
            Some(id) if theirs == ours => format!(
                ", instance {id}: this instance's, so the copy was made already. Start salsa \
                 serve on it ([store] url)"
            ),
            Some(id) => format!(", instance {id}: another instance's"),
            None => String::new(),
        };
        bail!(
            "{name} isn't empty: it holds a Salsa store at schema version {version}{whose}. The \
             copy goes into an empty database only"
        );
    }
    let what = format!(
        "{name} isn't empty: its schema {schema} holds {}{}",
        shown.join(", "),
        if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        }
    );
    bail!("{what}. The copy goes into an empty database only")
}

/// The tables whose rows are each store's own, which its migration made: not copied. The count
/// of changes to who may use what (`access_changes`), which the copy's own rows move on Postgres.
const OWN: &[&str] = &["access_changes"];

/// The source's tables, each after those its foreign keys name, by name otherwise.
fn tables_in_order(conn: &Connection) -> Result<Vec<String>> {
    let names = strings(
        conn,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
         ORDER BY name",
        [],
    )?;
    let mut needs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in &names {
        let parents = strings(
            conn,
            "SELECT DISTINCT \"table\" FROM pragma_foreign_key_list(?1)",
            [name.as_str()],
        )?;
        needs.insert(
            name.clone(),
            parents.into_iter().filter(|p| p != name).collect(),
        );
    }
    let mut ordered: Vec<String> = Vec::with_capacity(names.len());
    while ordered.len() < names.len() {
        let next = names
            .iter()
            .find(|n| !ordered.contains(n) && needs[*n].iter().all(|p| ordered.contains(p)));
        match next {
            Some(n) => ordered.push(n.clone()),
            None => bail!("the store's foreign keys make a cycle"),
        }
    }
    Ok(ordered)
}

/// Refuses a source with rows whose foreign key names no row: Postgres would refuse them, and
/// they name what was removed.
fn orphans(conn: &Connection) -> Result<()> {
    let found = strings(conn, "SELECT \"table\" FROM pragma_foreign_key_check", [])?;
    if found.is_empty() {
        return Ok(());
    }
    let mut counted: BTreeMap<&str, usize> = BTreeMap::new();
    for table in &found {
        *counted.entry(table).or_default() += 1;
    }
    let list: Vec<String> = counted.iter().map(|(t, n)| format!("{n} in {t}")).collect();
    bail!(
        "the store has rows whose foreign key names a row that isn't there ({}): PRAGMA \
         foreign_key_check in sqlite3 lists them",
        list.join(", ")
    )
}

/// SQLite's last `AUTOINCREMENT` value of each table that has one, which can be past its
/// greatest row's.
fn sqlite_sequences(conn: &Connection) -> Result<BTreeMap<String, i64>> {
    let made: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE name = 'sqlite_sequence'",
        [],
        |r| r.get(0),
    )?;
    if !made {
        return Ok(BTreeMap::new());
    }
    Ok(conn
        .prepare("SELECT name, seq FROM sqlite_sequence")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<crate::db::Result<_>>()?)
}

/// The most parameters one statement takes here (the protocol counts them in 16 bits).
const MAX_PARAMS: usize = 30_000;
/// The most rows one statement inserts.
const MAX_ROWS: usize = 500;
/// The bytes of values past which a statement is sent, whatever its rows.
const MAX_BYTES: usize = 4 << 20;

/// Copies `table`'s rows from `read` (SQLite) to `tx` (Postgres): how many. `sequence` is
/// SQLite's last `AUTOINCREMENT` value for it, if any.
fn copy_table(
    read: &Connection,
    tx: &Connection,
    table: &str,
    sequence: Option<i64>,
) -> Result<u64> {
    // Postgres's columns, in its order: each a SQLite column, or `rowid`, SQLite's own.
    let columns: Vec<(String, bool)> = tx
        .prepare(
            "SELECT CAST(column_name AS TEXT), CAST(is_identity AS TEXT) \
             FROM information_schema.columns \
             WHERE table_schema = current_schema() AND table_name = ?1 ORDER BY ordinal_position",
        )?
        .query_map([table], |r| {
            Ok((r.get(0)?, r.get::<_, String>(1)? == "YES"))
        })?
        .collect::<crate::db::Result<_>>()?;
    let sqlite: BTreeSet<String> =
        strings(read, "SELECT name FROM pragma_table_info(?1)", [table])?
            .into_iter()
            .collect();
    let postgres: BTreeSet<&String> = columns.iter().map(|(c, _)| c).collect();
    let missing: Vec<&String> = sqlite.iter().filter(|c| !postgres.contains(c)).collect();
    let extra: Vec<&String> = postgres
        .iter()
        .copied()
        .filter(|c| !sqlite.contains(*c) && *c != "rowid")
        .collect();
    if !missing.is_empty() || !extra.is_empty() {
        bail!("its columns differ: only in SQLite {missing:?}, only on Postgres {extra:?}");
    }
    let quoted: Vec<String> = columns.iter().map(|(c, _)| format!("\"{c}\"")).collect();
    // `rowid` unquoted is SQLite's own, where it isn't a column's name.
    let select: Vec<String> = columns
        .iter()
        .map(|(c, _)| match c.as_str() {
            "rowid" if !sqlite.contains("rowid") => "rowid".to_owned(),
            _ => format!("\"{c}\""),
        })
        .collect();
    let identity: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter(|(_, (_, id))| *id)
        .map(|(i, _)| i)
        .collect();
    let width = columns.len();
    let per_statement = (MAX_PARAMS / width).clamp(1, MAX_ROWS);
    let insert = |rows: usize| -> String {
        let mut sql = format!(
            "INSERT INTO \"{table}\" ({}){} VALUES ",
            quoted.join(", "),
            if identity.is_empty() {
                ""
            } else {
                " OVERRIDING SYSTEM VALUE"
            }
        );
        let mut n = 0;
        for row in 0..rows {
            if row > 0 {
                sql.push_str(", ");
            }
            sql.push('(');
            for col in 0..width {
                if col > 0 {
                    sql.push_str(", ");
                }
                n += 1;
                sql.push_str(&format!("?{n}"));
            }
            sql.push(')');
        }
        sql
    };
    let mut greatest: Vec<Option<i64>> = vec![None; identity.len()];
    let mut batch: Vec<Value> = Vec::with_capacity(per_statement * width);
    let mut bytes = 0usize;
    let mut count = 0u64;
    let send = |batch: &mut Vec<Value>| -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        tx.execute(&insert(batch.len() / width), params_from_iter(batch.iter()))?;
        batch.clear();
        Ok(())
    };
    let mut stmt = read.prepare(&format!("SELECT {} FROM \"{table}\"", select.join(", ")))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for col in 0..width {
            let value: Value = row.get(col)?;
            bytes += match &value {
                Value::Text(s) => s.len(),
                Value::Blob(b) => b.len(),
                _ => 8,
            };
            batch.push(value);
        }
        for (g, &col) in greatest.iter_mut().zip(&identity) {
            if let Value::Integer(v) = batch[batch.len() - width + col] {
                *g = Some(g.map_or(v, |g: i64| g.max(v)));
            }
        }
        count += 1;
        if batch.len() / width >= per_statement || bytes >= MAX_BYTES {
            send(&mut batch)?;
            bytes = 0;
        }
    }
    send(&mut batch)?;
    // Each identity column's next value is past the greatest copied, and past SQLite's last
    // AUTOINCREMENT value of the table (which a removed row can have left above it).
    for (g, &col) in greatest.iter().zip(&identity) {
        let last = match (*g, sequence) {
            (Some(g), Some(s)) => Some(g.max(s)),
            (g, s) => g.or(s),
        };
        let (value, called) = match last {
            Some(v) => (v, true),
            None => (1, false),
        };
        tx.query_row(
            "SELECT setval(pg_get_serial_sequence(?1, ?2), ?3, ?4)",
            crate::db::params![format!("\"{table}\""), columns[col].0, value, called],
            |_| Ok(()),
        )?;
    }
    Ok(count)
}

/// A query's first column, as text.
fn strings(conn: &Connection, sql: &str, params: impl Params) -> Result<Vec<String>> {
    Ok(conn
        .prepare(sql)?
        .query_map(params, |r| r.get(0))?
        .collect::<crate::db::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Event;
    use crate::db::params;

    /// The Postgres store a test copies into: a schema of the run's server named for `dir`, made
    /// empty, and its [`Location`]. `None` on a run with no Postgres.
    fn postgres_for(dir: &Path) -> Option<(Location, String)> {
        let url = super::super::test_postgres()?;
        let schema = super::super::test_schema(dir);
        let admin = Connection::open_postgres(&url, None, None, None, false, BUSY_TIMEOUT).unwrap();
        admin
            .execute_batch(&format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"
            ))
            .unwrap();
        let sep = if url.contains('?') { '&' } else { '?' };
        let at = Location::postgres(&format!("{url}{sep}schema={schema}"), None, None).unwrap();
        Some((at, schema))
    }

    /// A used SQLite store: an instance, audit entries (a session open), a kill, three runs with
    /// events of which one was removed (a gap in the rowids), and a stopped node.
    fn used_sqlite(file: &Path) -> Store {
        let mut store = Store::open_file(file).unwrap();
        assert_eq!(store.instance_key("ik-copied", 1_000).unwrap(), None);
        let opened = Event::SessionOpened {
            kind: "terminal",
            target: "box".into(),
            ssh_user: "dev".into(),
            handle: None,
            user: None,
        };
        for at in 1..=3 {
            store
                .audit_append("u-0123456789abcdef01234567", "s-1", &opened, at)
                .unwrap();
        }
        store
            .kill("agent-a", "cli:1000", "copy test", 2_000)
            .unwrap();
        for id in ["r-1", "r-2", "r-3"] {
            store
                .conn
                .execute(
                    "INSERT INTO runs (id, owner, spec, state, tokens, created_at, unread, saved) \
                     VALUES (?1, 'u-1', '{}', 'waiting', 0, 1, '[]', x'00ff')",
                    params![id],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO run_events (run, seq, event) VALUES (?1, 1, 'é \u{1F600}')",
                    params![id],
                )
                .unwrap();
        }
        store
            .conn
            .execute("DELETE FROM runs WHERE id = 'r-2'", [])
            .unwrap();
        store
    }

    fn rows_of(conn: &Connection, sql: &str) -> Vec<(String, i64)> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap()
    }

    /// store-copy: every table goes over as it is (the audit chain verifies there with the same
    /// head, the runs keep their rowids and order, a blob and text are the same bytes), the
    /// schema is at this build's version, and the next kill and run come after the copied ones.
    /// A second copy into it is refused as the copy made already; one into a database holding a
    /// table of someone else's names it; one while a node is up names the node.
    #[test]
    fn a_store_copied_to_postgres_is_the_same_there() {
        let dir = tempfile::tempdir().unwrap();
        let Some((to, schema)) = postgres_for(dir.path()) else {
            return;
        };
        let file = dir.path().join("salsa.db");
        let source = used_sqlite(&file);
        let source_runs = rows_of(&source.conn, "SELECT id, rowid FROM runs ORDER BY rowid");
        let (audited, _) = crate::audit::head(&source.conn).unwrap();
        assert!(audited > 3, "{audited}");
        drop(source);

        let copied = copy_to_postgres(&file, &to).unwrap();
        assert_eq!(copied.version, SCHEMA_VERSION);
        assert_eq!(copied.instance.as_deref(), Some("ik-copied"));
        assert_eq!(copied.audit_head.0, audited);
        let count = |t: &str| copied.tables.iter().find(|(n, _)| n == t).unwrap().1;
        assert_eq!(
            (
                count("audit"),
                count("runs"),
                count("run_events"),
                count("kills")
            ),
            (audited, 2, 2, 1)
        );
        let runs_at = copied.tables.iter().position(|(n, _)| n == "runs").unwrap();
        let events_at = copied
            .tables
            .iter()
            .position(|(n, _)| n == "run_events")
            .unwrap();
        assert!(
            runs_at < events_at,
            "a table comes after those its keys name"
        );

        let pg = Store::open_at(&to).unwrap();
        assert_eq!(pg.backend(), crate::db::Backend::Postgres);
        let chain = pg.audit_verify().unwrap().unwrap();
        assert_eq!(chain.last_seq(), audited);
        let head = crate::audit::head(&pg.conn).unwrap();
        let hex: String = head.1.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!((head.0, hex), copied.audit_head);
        assert_eq!(
            rows_of(&pg.conn, "SELECT id, rowid FROM runs ORDER BY rowid"),
            source_runs
        );
        let (event, saved): (String, Vec<u8>) = pg
            .conn
            .query_row(
                "SELECT e.event, r.saved FROM run_events e JOIN runs r ON r.id = e.run \
                 WHERE e.run = 'r-3'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (event.as_str(), saved.as_slice()),
            ("é \u{1F600}", &[0u8, 0xff][..])
        );
        // Identity columns go on after the copied values.
        pg.conn
            .execute(
                "INSERT INTO runs (id, owner, spec, state, tokens, created_at, unread) \
                 VALUES ('r-4', 'u-1', '{}', 'waiting', 0, 1, '[]')",
                [],
            )
            .unwrap();
        let rowid: i64 = pg
            .conn
            .query_row("SELECT rowid FROM runs WHERE id = 'r-4'", [], |r| r.get(0))
            .unwrap();
        assert!(rowid > source_runs.last().unwrap().1, "{rowid}");
        let mut pg = pg;
        let first: i64 = pg
            .conn
            .query_row("SELECT max(seq) FROM kills", [], |r| r.get(0))
            .unwrap();
        pg.kill("agent-b", "cli:1000", "after", 3_000).unwrap();
        let next: i64 = pg
            .conn
            .query_row("SELECT max(seq) FROM kills", [], |r| r.get(0))
            .unwrap();
        assert!(next > first, "{first} then {next}");
        assert_eq!(pg.instance_key_id().unwrap().as_deref(), Some("ik-copied"));

        // Again: refused, as the copy made already, and nothing changed.
        let e = format!("{:#}", copy_to_postgres(&file, &to).unwrap_err());
        assert!(
            e.contains("isn't empty") && e.contains("the copy was made already"),
            "{e}"
        );
        assert!(
            e.contains("schema version") && e.contains("ik-copied"),
            "{e}"
        );
        let runs: i64 = pg
            .conn
            .query_row("SELECT count(*) FROM runs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(runs, 3);

        // A database holding anything else: refused, naming it.
        let other = Connection::open_postgres(
            &super::super::test_postgres().unwrap(),
            None,
            None,
            None,
            false,
            BUSY_TIMEOUT,
        )
        .unwrap();
        other
            .execute_batch(&format!(
                "DROP SCHEMA {schema} CASCADE; CREATE SCHEMA {schema}; \
                 CREATE TABLE {schema}.invoices (id BIGINT)"
            ))
            .unwrap();
        let e = format!("{:#}", copy_to_postgres(&file, &to).unwrap_err());
        assert!(
            e.contains("isn't empty") && e.contains("table invoices"),
            "{e}"
        );
        assert!(!e.contains("Salsa store"), "{e}");

        // A node that is up: refused, naming it, before Postgres is touched.
        other
            .execute_batch(&format!(
                "DROP SCHEMA {schema} CASCADE; CREATE SCHEMA {schema}"
            ))
            .unwrap();
        let mut source = Store::open_file(&file).unwrap();
        let key = crate::nodes::PublicKey {
            kid: "nk-1".into(),
            public_key: vec![1; 32],
        };
        source
            .node_start(
                &crate::nodes::Starting {
                    name: "n1".into(),
                    id: "sd-1".into(),
                    machine: "m".into(),
                    address: "127.0.0.1:8443".into(),
                    version: "test".into(),
                    key,
                },
                crate::store::now_ms() as i64,
            )
            .unwrap();
        let e = format!("{:#}", copy_to_postgres(&file, &to).unwrap_err());
        assert!(
            e.contains("node n1 (127.0.0.1:8443) is up") && e.contains("Stop salsa serve"),
            "{e}"
        );
        assert_eq!(
            other
                .query_row(
                    &format!("SELECT count(*) FROM pg_tables WHERE schemaname = '{schema}'"),
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        // Stopped, it goes.
        assert!(source.node_stopped("n1", "sd-1").unwrap());
        copy_to_postgres(&file, &to).unwrap();
    }

    /// store-copy: a copy whose connection is lost half-way (its backend ended, as when the
    /// process is killed) leaves the database empty, and run again it copies the whole store.
    #[test]
    fn a_copy_cut_off_half_way_leaves_nothing_and_runs_again() {
        let dir = tempfile::tempdir().unwrap();
        let Some((to, schema)) = postgres_for(dir.path()) else {
            return;
        };
        let file = dir.path().join("salsa.db");
        drop(used_sqlite(&file));
        let url = super::super::test_postgres().unwrap();
        let admin = Connection::open_postgres(&url, None, None, None, false, BUSY_TIMEOUT).unwrap();
        let mut seen = 0;
        copy(&file, &to, &mut |table, tx| {
            seen += 1;
            if seen == 10 {
                let pid: i64 = tx
                    .query_row("SELECT pg_backend_pid()", [], |r| r.get(0))
                    .unwrap();
                let ended: bool = admin
                    .query_row(&format!("SELECT pg_terminate_backend({pid})"), [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert!(ended, "{table}");
            }
        })
        .unwrap_err();
        assert!(seen >= 10, "{seen}");
        let tables: i64 = admin
            .query_row(
                &format!("SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{schema}'"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0, "the cut-off copy left something");
        let copied = copy_to_postgres(&file, &to).unwrap();
        let pg = Store::open_at(&to).unwrap();
        let chain = pg.audit_verify().unwrap().unwrap();
        assert_eq!(chain.last_seq(), copied.audit_head.0);
    }

    /// store-copy: what isn't a Postgres URL, and a file that isn't there, are refused with why.
    #[test]
    fn a_copy_needs_a_store_and_a_postgres_url() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("salsa.db");
        let e = format!(
            "{:#}",
            copy_to_postgres(&file, &Location::File(dir.path().join("other.db"))).unwrap_err()
        );
        assert!(e.contains("postgres:// URL"), "{e}");
        let to = Location::postgres("postgres://salsa@%2Fnowhere/salsa", None, None).unwrap();
        let e = format!("{:#}", copy_to_postgres(&file, &to).unwrap_err());
        assert!(e.contains("isn't there"), "{e}");
        assert!(!file.exists());
    }
}
