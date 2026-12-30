//! The seam for SQL: the one place that owns the store's connection, to SQLite or to Postgres.
//!
//! Every statement of the store's modules goes through here, so a module is written once and
//! runs on both stores. Nothing outside this directory names rusqlite or a Postgres client
//! (`store.seam` holds that).
//!
//! **Its shape is rusqlite's,** because the modules were written to it: [`Connection`],
//! [`Transaction`], [`Statement`], [`Row`], [`params!`], [`OptionalExtension`]. On SQLite a call
//! is rusqlite's own call. On Postgres ([`pg`]) a statement's rows are read whole before the
//! first is handed over, so a row's closure may query again.
//!
//! **One dialect, SQLite's,** kept to what both stores mean alike; [`translate`] spells it for
//! Postgres (`?1`, `INSERT OR IGNORE`, the JSON functions and the rest of its list) and refuses
//! by name what it can't. What a module must mind itself:
//!
//! - `INSERT OR REPLACE` is `ON CONFLICT (…) DO UPDATE`, which both take.
//! - An `ORDER BY` on a column that can be NULL says `NULLS FIRST` (SQLite's order) or `LAST`.
//! - A condition is a comparison (`WHERE x = 1`, never `WHERE x`), and a parameter the
//!   statement gives no type (`?1 IS NULL`) gets a `CAST`.
//! - Text sorts and compares by its bytes on both: the Postgres schema declares every text
//!   column `COLLATE "C"`.
//!
//! **One writer at a time on both.** SQLite lets one writer in; on Postgres every write takes the
//! store's writer lock ([`pg`] says how). So what a module does inside an immediate transaction
//! is as safe with several nodes writing as with one. A wait for the writer that outlasts the
//! busy timeout is [`ErrorKind::Busy`] on both. A write that its rows' own locks make safe may say
//! so and skip the writer lock on Postgres ([`Connection::execute_unlocked`],
//! [`TransactionBehavior::Unlocked`]): SQLite's are as they were.

mod group;
mod pg;
mod sqlite;
#[cfg(test)]
mod tests;
mod translate;
pub mod types;

use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub use group::CommitGroup;
pub use pg::Ca as PostgresCa;
pub(crate) use sqlite::Mode;
pub use types::{FromSql, ToSql, Type, Value, ValueRef};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What kind of refusal a store's error is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Another connection held the write lock for longer than the busy timeout (or, on Postgres,
    /// changed a row under a deferred transaction's snapshot). Trying again later can succeed.
    Busy,
    /// A unique index or a primary key already has the value.
    Unique,
    /// A foreign key names no row, or a row others still name.
    ForeignKey,
    /// Another constraint (`NOT NULL`, a `CHECK`).
    Constraint,
    /// A write through a read-only connection.
    ReadOnly,
    Other,
}

/// What a call to the store failed with.
#[derive(Debug)]
pub enum Error {
    /// `query_row` found no row ([`OptionalExtension::optional`] makes it `None`).
    QueryReturnedNoRows,
    InvalidColumnIndex(usize),
    /// The column's value is of another storage class than the type asked for.
    InvalidColumnType(usize, Type),
    /// The column's value doesn't convert: the column, its storage class and why.
    FromSqlConversionFailure(usize, Type, Box<dyn std::error::Error + Send + Sync>),
    ToSqlConversionFailure(Box<dyn std::error::Error + Send + Sync>),
    /// The parameters given, and the statement's.
    InvalidParameterCount(usize, usize),
    /// The store refused the statement: what kind of refusal, and its own words.
    Database(ErrorKind, String),
    /// SQLite refused the statement: what kind of refusal, its message, and beneath it (the
    /// error's source) its result code's text, so that an error's chain reads as it did when the
    /// modules held rusqlite's own error.
    Sqlite(ErrorKind, String, Cause),
    /// The connection to Postgres failed, or was refused.
    Connection(String),
}

impl Error {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Database(kind, _) | Self::Sqlite(kind, _, _) => *kind,
            _ => ErrorKind::Other,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueryReturnedNoRows => f.write_str("Query returned no rows"),
            Self::InvalidColumnIndex(i) => write!(f, "Invalid column index: {i}"),
            Self::InvalidColumnType(i, t) => write!(f, "Invalid column type {t} at index: {i}"),
            Self::FromSqlConversionFailure(i, t, e) => {
                write!(f, "Conversion error from type {t} at index: {i}, {e}")
            }
            Self::ToSqlConversionFailure(e) => e.fmt(f),
            Self::InvalidParameterCount(got, wanted) => write!(
                f,
                "Wrong number of parameters passed to query. Got {got}, needed {wanted}"
            ),
            Self::Database(_, message)
            | Self::Connection(message)
            | Self::Sqlite(_, message, _) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(_, _, cause) => Some(cause),
            _ => None,
        }
    }
}

/// What lies beneath a SQLite error: its result code, in SQLite's words.
#[derive(Debug)]
pub struct Cause(pub(super) String);

impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Cause {}

/// Which store a connection is to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

/// How a transaction begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionBehavior {
    /// It takes the write lock at its first write, and reads one snapshot until it ends.
    Deferred,
    /// It takes the write lock as it begins: what it reads, no one changes before it commits.
    Immediate,
    /// Its writes are made safe by their rows' own locks, not the write lock: each writes rows
    /// only one writer writes, or one row by its key with its new values made of its old (an
    /// upsert), or checks in its own `WHERE` the row it writes. On Postgres it takes no writer
    /// lock, and each statement reads as the store is when it runs (`READ COMMITTED`): a write
    /// over a row another transaction holds waits for it, and then is made of what that one left.
    /// On SQLite, which lets one writer in, it is [`Self::Immediate`].
    Unlocked,
}

/// A statement's parameters: `params![a, b]`, `[]`, an array of one type, or
/// [`params_from_iter`].
pub trait Params {
    #[doc(hidden)]
    fn bind(self, run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>) -> Result<()>;
}

fn bind_all<'a, T: ToSql + ?Sized + 'a>(
    items: impl Iterator<Item = &'a T>,
    run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>,
) -> Result<()> {
    let values = items.map(ToSql::to_sql).collect::<Result<Vec<_>>>()?;
    run(&values)
}

impl Params for [&dyn ToSql; 0] {
    fn bind(self, run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>) -> Result<()> {
        run(&[])
    }
}

impl<T: ToSql + ?Sized> Params for &[&T] {
    fn bind(self, run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>) -> Result<()> {
        bind_all(self.iter().copied(), run)
    }
}

impl<T: ToSql + ?Sized, const N: usize> Params for &[&T; N] {
    fn bind(self, run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>) -> Result<()> {
        bind_all(self.iter().copied(), run)
    }
}

macro_rules! params_for_arrays {
    ($($n:literal),*) => {$(
        impl<T: ToSql> Params for [T; $n] {
            fn bind(self, run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>) -> Result<()> {
                bind_all(self.iter(), run)
            }
        }
    )*};
}
params_for_arrays!(1, 2, 3, 4, 5, 6, 7, 8);

/// The parameters an iterator gives, in order.
pub struct ParamsFromIter<I>(I);

/// A statement's parameters from an iterator: a `Vec` built for a filter, an `Option`.
pub fn params_from_iter<I>(iter: I) -> ParamsFromIter<I>
where
    I: IntoIterator,
    I::Item: ToSql,
{
    ParamsFromIter(iter)
}

impl<I> Params for ParamsFromIter<I>
where
    I: IntoIterator,
    I::Item: ToSql,
{
    fn bind(self, run: &mut dyn FnMut(&[ValueRef<'_>]) -> Result<()>) -> Result<()> {
        let items: Vec<I::Item> = self.0.into_iter().collect();
        bind_all(items.iter(), run)
    }
}

/// A statement's parameters, each of its own type: `params![name, port, None::<String>]`.
macro_rules! params {
    () => {
        &[] as &[&dyn $crate::db::ToSql]
    };
    ($($param:expr),+ $(,)?) => {
        &[$(&$param as &dyn $crate::db::ToSql),+] as &[&dyn $crate::db::ToSql]
    };
}
pub(crate) use params;

/// A connection to the store.
pub struct Connection {
    inner: Inner,
    /// The group this SQLite connection's commits are synced with ([`Self::join`]), and how many
    /// rows it had changed when it last settled.
    group: Option<(Arc<CommitGroup>, Cell<u64>)>,
}

enum Inner {
    Sqlite(rusqlite::Connection),
    Postgres(RefCell<pg::Client>),
}

impl Connection {
    /// Opens the SQLite file at `path`, which must exist ([`Mode`] says how).
    pub(crate) fn open_sqlite(path: &Path, mode: Mode, busy: Duration) -> Result<Self> {
        Ok(Self {
            inner: Inner::Sqlite(sqlite::open(path, mode, busy)?),
            group: None,
        })
    }

    /// The SQLite file at `path`, which must exist, open to write and moved to no schema: what a test
    /// of another crate holds beside salsa, as another node or an older salsa would.
    #[doc(hidden)]
    pub fn open_beside(path: &Path) -> Result<Self> {
        Self::open_sqlite(path, Mode::ReadWrite, Duration::from_secs(5))
    }

    /// A copy in memory of the SQLite file at `path`, which is read and left as it is.
    pub(crate) fn copy_in_memory(path: &Path, busy: Duration) -> Result<Self> {
        Ok(Self {
            inner: Inner::Sqlite(sqlite::in_memory(path, busy)?),
            group: None,
        })
    }

    /// A connection of a test's own to the SQLite file at `path`, as rusqlite opens one with no
    /// flags given (it makes the file): for a test of what only a SQLite file has.
    #[cfg(test)]
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_sqlite(path.as_ref(), Mode::Plain, Duration::ZERO)
    }

    /// Connects to the Postgres at `url` (`postgres://USER[:PASSWORD]@HOST[:PORT]/DATABASE`; a
    /// host that starts with `/` is a Unix socket's directory). `schema` overrides the URL's
    /// `?schema=`: with neither, the store's tables are in the database's default schema.
    /// `password`, when given, is the login's in place of the URL's (`[store] password_file`'s);
    /// `ca`, when given, makes it TLS, verified against that CA (`[store] ca_file`'s).
    pub(crate) fn open_postgres(
        url: &str,
        password: Option<&str>,
        ca: Option<&PostgresCa>,
        schema: Option<&str>,
        read_only: bool,
        busy: Duration,
    ) -> Result<Self> {
        let mut config = pg::Config::parse(url).map_err(Error::Connection)?;
        if let Some(password) = password {
            config.password = Some(password.to_owned());
        }
        config.ca = ca.cloned();
        if let Some(schema) = schema {
            if !pg::is_identifier(schema) {
                return Err(Error::Connection(format!("a bad schema name: {schema}")));
            }
            config.schema = Some(schema.to_owned());
        }
        config.read_only = read_only;
        config.busy_timeout = busy;
        Ok(Self {
            inner: Inner::Postgres(RefCell::new(pg::Client::connect(&config)?)),
            group: None,
        })
    }

    /// Whether `url` is a Postgres URL this client reads, its `sslmode` with `ca` (`[store]
    /// ca_file`'s) one it can keep: `Ok(true)` when it holds a password. The error names what is
    /// wrong and never the password.
    pub fn check_postgres_url(
        url: &str,
        ca: Option<&PostgresCa>,
    ) -> std::result::Result<bool, String> {
        let mut config = pg::Config::parse(url)?;
        config.ca = ca.cloned();
        config.tls()?;
        Ok(config.password.is_some())
    }

    /// Whether the connection's login was bound to its TLS channel (`SCRAM-SHA-256-PLUS`).
    #[cfg(test)]
    pub(crate) fn channel_bound(&self) -> bool {
        match &self.inner {
            Inner::Postgres(client) => client.borrow().channel_bound(),
            _ => false,
        }
    }

    /// The store at `url`, as an error names it: the URL without its password.
    pub(crate) fn postgres_label(url: &str, schema: Option<&str>) -> String {
        match pg::Config::parse(url) {
            Ok(mut config) => {
                if let Some(schema) = schema {
                    config.schema = Some(schema.to_owned());
                }
                config.label()
            }
            Err(_) => "postgres://".to_owned(),
        }
    }

    /// Whether the connection can't be used again (Postgres's: it failed, or the server closed it
    /// while it sat idle): its holder drops it and opens another. A SQLite file's never is.
    pub fn is_lost(&self) -> bool {
        match &self.inner {
            Inner::Sqlite(_) => false,
            Inner::Postgres(client) => client.borrow_mut().is_lost(),
        }
    }

    pub fn backend(&self) -> Backend {
        match &self.inner {
            Inner::Sqlite(_) => Backend::Sqlite,
            Inner::Postgres(_) => Backend::Postgres,
        }
    }

    /// A group for the commits of this process's connections to this SQLite file ([`group`]):
    /// `None` on Postgres, whose server groups its commits itself.
    pub fn commit_group(&self) -> Option<Arc<CommitGroup>> {
        match &self.inner {
            Inner::Sqlite(conn) => Some(CommitGroup::new(sqlite::wal(conn)?)),
            Inner::Postgres(_) => None,
        }
    }

    /// Joins `group`, which is this SQLite file's: from here on a commit of this connection
    /// writes the log and syncs nothing, and [`Self::settle`] waits for the group's sync. Not for
    /// a statement that changes no row (the schema's, a pragma's), which `settle` doesn't see:
    /// the store migrates before it joins.
    pub fn join(&mut self, group: &Arc<CommitGroup>) -> Result<()> {
        let Inner::Sqlite(conn) = &self.inner else {
            return Ok(());
        };
        if sqlite::wal(conn).as_deref() != Some(group.wal()) {
            return Err(Error::Database(
                ErrorKind::Other,
                format!(
                    "the commit group of {} is another file's",
                    group.wal().display()
                ),
            ));
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        self.group = Some((group.clone(), Cell::new(conn.total_changes())));
        Ok(())
    }

    /// Waits until what this connection committed is on disk, when it joined a group and has
    /// changed a row since it last settled: its caller's last step before it tells anyone of the
    /// change. A connection outside a group has nothing to wait for (each commit synced itself).
    pub fn settle(&self) -> Result<()> {
        let (Inner::Sqlite(conn), Some((group, settled))) = (&self.inner, &self.group) else {
            return Ok(());
        };
        let changes = conn.total_changes();
        if changes != settled.get() {
            group.sync()?;
            settled.set(changes);
        }
        Ok(())
    }

    /// Runs a statement that returns no rows: how many rows it changed.
    pub fn execute<P: Params>(&self, sql: &str, params: P) -> Result<usize> {
        self.prepare(sql)?.execute(params)
    }

    /// Runs `sql`, one statement or several split by `;`, with no parameters.
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        match &self.inner {
            Inner::Sqlite(conn) => Ok(conn.execute_batch(sql)?),
            Inner::Postgres(client) => client.borrow_mut().batch(sql),
        }
    }

    /// The statement's first row, through `f`: [`Error::QueryReturnedNoRows`] when it has none.
    pub fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> Result<T>,
    {
        self.prepare(sql)?.query_row(params, f)
    }

    /// The statement `sql`, to run once.
    pub fn prepare(&self, sql: &str) -> Result<Statement<'_>> {
        Ok(Statement {
            inner: match &self.inner {
                Inner::Sqlite(conn) => StatementInner::Sqlite(conn.prepare(sql)?),
                Inner::Postgres(client) => StatementInner::Postgres {
                    client,
                    sql: sql.to_owned(),
                    for_values: false,
                    unlocked: false,
                },
            },
        })
    }

    /// The statement `sql`, kept by the connection for the next call with the same text.
    pub fn prepare_cached(&self, sql: &str) -> Result<Statement<'_>> {
        Ok(Statement {
            inner: match &self.inner {
                Inner::Sqlite(conn) => StatementInner::SqliteCached(conn.prepare_cached(sql)?),
                Inner::Postgres(client) => StatementInner::Postgres {
                    client,
                    sql: sql.to_owned(),
                    for_values: false,
                    unlocked: false,
                },
            },
        })
    }

    /// Runs a write as [`Self::execute`] does, made safe by its row's own lock
    /// ([`TransactionBehavior::Unlocked`] says how): one statement that writes one row by its
    /// key, its new values made of its old. On Postgres it takes no writer lock, and outside a
    /// transaction is one statement for the server, where a write is otherwise four (`BEGIN`, the
    /// lock, it and `COMMIT`). On SQLite it is [`Self::execute`].
    pub fn execute_unlocked<P: Params>(&self, sql: &str, params: P) -> Result<usize> {
        let mut statement = self.prepare(sql)?;
        if let StatementInner::Postgres { unlocked, .. } = &mut statement.inner {
            *unlocked = true;
        }
        statement.execute(params)
    }

    /// The statement `sql`, to run once, planned for the values it runs with: one whose best plan
    /// turns on them. Postgres plans a statement it keeps once for any values from its sixth run
    /// ([`pg::Client::query_for_values`]); SQLite plans each statement as it is prepared.
    pub fn prepare_for_values(&self, sql: &str) -> Result<Statement<'_>> {
        let mut statement = self.prepare(sql)?;
        if let StatementInner::Postgres { for_values, .. } = &mut statement.inner {
            *for_values = true;
        }
        Ok(statement)
    }

    /// A deferred transaction, rolled back unless it is committed.
    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        self.transaction_with_behavior(TransactionBehavior::Deferred)
    }

    /// A transaction, rolled back unless it is committed.
    pub fn transaction_with_behavior(
        &mut self,
        behavior: TransactionBehavior,
    ) -> Result<Transaction<'_>> {
        self.begin(behavior)?;
        Ok(Transaction {
            conn: self,
            open: true,
        })
    }

    /// A deferred transaction through a shared borrow: the caller sees to it that no other is
    /// open on this connection.
    pub fn unchecked_transaction(&self) -> Result<Transaction<'_>> {
        self.begin(TransactionBehavior::Deferred)?;
        Ok(Transaction {
            conn: self,
            open: true,
        })
    }

    fn begin(&self, behavior: TransactionBehavior) -> Result<()> {
        match &self.inner {
            Inner::Sqlite(conn) => Ok(conn.execute_batch(match behavior {
                TransactionBehavior::Deferred => "BEGIN DEFERRED",
                TransactionBehavior::Immediate | TransactionBehavior::Unlocked => "BEGIN IMMEDIATE",
            })?),
            Inner::Postgres(client) => client.borrow_mut().begin(behavior),
        }
    }

    fn end(&self, commit: bool) -> Result<()> {
        match &self.inner {
            Inner::Sqlite(conn) => {
                Ok(conn.execute_batch(if commit { "COMMIT" } else { "ROLLBACK" })?)
            }
            Inner::Postgres(client) if commit => client.borrow_mut().commit(),
            Inner::Postgres(client) => client.borrow_mut().rollback(),
        }
    }

    /// SQLite's `PRAGMA data_version`: a number that changes whenever a connection other than
    /// this one, in this process or any other, commits a change to the database, and at no other
    /// time. It reads the database's own change counter (in WAL mode, the write-ahead log's
    /// shared index), so it is exact and costs no read of a table. `None` on Postgres, which
    /// has no such counter.
    pub fn data_version(&self) -> Result<Option<i64>> {
        match &self.inner {
            Inner::Sqlite(conn) => Ok(Some(
                conn.prepare_cached("PRAGMA data_version")?
                    .query_row([], |r| r.get(0))?,
            )),
            Inner::Postgres(_) => Ok(None),
        }
    }

    /// How long a call waits for another connection's write lock from here on.
    pub fn busy_timeout(&self, timeout: Duration) -> Result<()> {
        match &self.inner {
            Inner::Sqlite(conn) => Ok(conn.busy_timeout(timeout)?),
            Inner::Postgres(client) => client.borrow_mut().set_busy_timeout(timeout),
        }
    }
}

/// A transaction on a [`Connection`], which it derefs to. Dropped without [`Self::commit`], it
/// rolls back.
pub struct Transaction<'conn> {
    conn: &'conn Connection,
    open: bool,
}

impl Transaction<'_> {
    /// The transaction whole: for a caller that ends it at any statement's failure (with `?`).
    /// On Postgres its statements then run without the savepoint each runs in otherwise, which
    /// keeps the transaction usable after one fails: two statements fewer each (`SAVEPOINT`,
    /// `RELEASE`), and a failed one fails the transaction, whose commit fails. SQLite's
    /// transactions are as they were.
    pub fn whole(self) -> Self {
        if let Inner::Postgres(client) = &self.conn.inner {
            client.borrow_mut().make_whole();
        }
        self
    }

    pub fn commit(mut self) -> Result<()> {
        // A commit that fails leaves the transaction for the drop to roll back.
        self.conn.end(true)?;
        self.open = false;
        Ok(())
    }

    pub fn rollback(mut self) -> Result<()> {
        self.open = false;
        self.conn.end(false)
    }
}

impl Deref for Transaction<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.conn.end(false);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many statements this thread has run: [`statements_run`].
    static RUN: Cell<u64> = const { Cell::new(0) };
}

/// How many statements this thread has run, on any connection: a test of how many queries a read
/// makes takes the difference across it.
#[cfg(test)]
pub(crate) fn statements_run() -> u64 {
    RUN.with(Cell::get)
}

/// A statement of a [`Connection`].
pub struct Statement<'conn> {
    inner: StatementInner<'conn>,
}

enum StatementInner<'conn> {
    Sqlite(rusqlite::Statement<'conn>),
    SqliteCached(rusqlite::CachedStatement<'conn>),
    /// Postgres parses a statement at its first run, and its client keeps it by its text.
    Postgres {
        client: &'conn RefCell<pg::Client>,
        sql: String,
        /// Planned for each run's values ([`Connection::prepare_for_values`]).
        for_values: bool,
        /// A write without the writer lock ([`Connection::execute_unlocked`]).
        unlocked: bool,
    },
}

impl<'conn> Statement<'conn> {
    /// Runs it with `params`: on SQLite the bound statement, on Postgres its rows and the number
    /// of rows it changed.
    fn run<P: Params>(&mut self, params: P) -> Result<Ran<'_, 'conn>> {
        #[cfg(test)]
        RUN.with(|n| n.set(n.get() + 1));
        match &mut self.inner {
            StatementInner::Sqlite(stmt) => {
                params.bind(&mut |values| sqlite::bind(stmt, values))?;
                Ok(Ran::Sqlite(stmt))
            }
            StatementInner::SqliteCached(stmt) => {
                let stmt: &mut rusqlite::Statement<'conn> = stmt;
                params.bind(&mut |values| sqlite::bind(stmt, values))?;
                Ok(Ran::Sqlite(stmt))
            }
            StatementInner::Postgres {
                client,
                sql,
                for_values,
                unlocked,
            } => {
                let mut ran = None;
                params.bind(&mut |values| {
                    let mut client = client.borrow_mut();
                    ran = Some(match (*for_values, *unlocked) {
                        (_, true) => (Vec::new(), client.execute_unlocked(sql, values)?),
                        (true, false) => client.query_for_values(sql, values)?,
                        (false, false) => client.query(sql, values)?,
                    });
                    Ok(())
                })?;
                let (rows, changed) = ran.unwrap_or_default();
                Ok(Ran::Postgres(rows, changed))
            }
        }
    }

    /// Runs a statement that returns no rows: how many rows it changed.
    pub fn execute<P: Params>(&mut self, params: P) -> Result<usize> {
        match self.run(params)? {
            Ran::Sqlite(stmt) => Ok(stmt.raw_execute()?),
            Ran::Postgres(_, changed) => Ok(changed),
        }
    }

    /// The rows, one at a time.
    pub fn query<P: Params>(&mut self, params: P) -> Result<Rows<'_>> {
        Ok(Rows {
            inner: match self.run(params)? {
                Ran::Sqlite(stmt) => RowsInner::Sqlite(stmt.raw_query()),
                Ran::Postgres(rows, _) => RowsInner::Postgres { rows, next: 0 },
            },
        })
    }

    /// The rows, each through `f`.
    pub fn query_map<T, P, F>(&mut self, params: P, f: F) -> Result<MappedRows<'_, F>>
    where
        P: Params,
        F: FnMut(&Row<'_>) -> Result<T>,
    {
        Ok(MappedRows {
            rows: self.query(params)?,
            map: f,
        })
    }

    /// The first row, through `f`: [`Error::QueryReturnedNoRows`] when there is none.
    pub fn query_row<T, P, F>(&mut self, params: P, f: F) -> Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> Result<T>,
    {
        let mut rows = self.query(params)?;
        match rows.next()? {
            Some(row) => f(&row),
            None => Err(Error::QueryReturnedNoRows),
        }
    }

    /// Whether it has a row.
    pub fn exists<P: Params>(&mut self, params: P) -> Result<bool> {
        Ok(self.query(params)?.next()?.is_some())
    }
}

enum Ran<'stmt, 'conn> {
    Sqlite(&'stmt mut rusqlite::Statement<'conn>),
    Postgres(Vec<Vec<Value>>, usize),
}

/// A statement's rows.
pub struct Rows<'stmt> {
    inner: RowsInner<'stmt>,
}

enum RowsInner<'stmt> {
    Sqlite(rusqlite::Rows<'stmt>),
    Postgres { rows: Vec<Vec<Value>>, next: usize },
}

impl Rows<'_> {
    /// The next row, `None` after the last.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Row<'_>>> {
        Ok(match &mut self.inner {
            RowsInner::Sqlite(rows) => rows.next()?.map(|row| Row {
                inner: RowInner::Sqlite(row),
            }),
            RowsInner::Postgres { rows, next } => {
                let row = rows.get(*next);
                *next += 1;
                row.map(|row| Row {
                    inner: RowInner::Postgres(row),
                })
            }
        })
    }
}

/// A statement's rows, each through a closure.
pub struct MappedRows<'stmt, F> {
    rows: Rows<'stmt>,
    map: F,
}

impl<T, F> Iterator for MappedRows<'_, F>
where
    F: FnMut(&Row<'_>) -> Result<T>,
{
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        match self.rows.next() {
            Ok(Some(row)) => Some((self.map)(&row)),
            Ok(None) => None,
            Err(e) => Some(Err(e)),
        }
    }
}

/// A row of a statement's result.
pub struct Row<'a> {
    inner: RowInner<'a>,
}

enum RowInner<'a> {
    Sqlite(&'a rusqlite::Row<'a>),
    Postgres(&'a [Value]),
}

/// What names a row's column: its index, from 0.
pub trait RowIndex {
    #[doc(hidden)]
    fn index(&self) -> usize;
}

impl RowIndex for usize {
    fn index(&self) -> usize {
        *self
    }
}

impl Row<'_> {
    /// Column `idx` as a `T`.
    pub fn get<I: RowIndex, T: FromSql>(&self, idx: I) -> Result<T> {
        let idx = idx.index();
        let value = match &self.inner {
            RowInner::Sqlite(row) => sqlite::column(row, idx)?,
            RowInner::Postgres(row) => row.get(idx).ok_or(Error::InvalidColumnIndex(idx))?.as_ref(),
        };
        T::column_result(value).map_err(|e| match e {
            types::FromSqlError::InvalidType => Error::InvalidColumnType(idx, value.data_type()),
            other => Error::FromSqlConversionFailure(idx, value.data_type(), Box::new(other)),
        })
    }
}

/// `query_row`'s answer with no row as `None`.
pub trait OptionalExtension<T> {
    fn optional(self) -> Result<Option<T>>;
}

impl<T> OptionalExtension<T> for Result<T> {
    fn optional(self) -> Result<Option<T>> {
        match self {
            Ok(value) => Ok(Some(value)),
            Err(Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
