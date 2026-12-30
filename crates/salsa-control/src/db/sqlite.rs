//! The seam's SQLite side: rusqlite's connection, values and errors as the seam's.

use std::path::Path;
use std::time::Duration;

use rusqlite::OpenFlags;
use rusqlite::types::{ToSqlOutput, ValueRef as SqliteRef};

use super::types::ValueRef;
use super::{Error, ErrorKind, Result};

/// How a SQLite file is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Read-write, with foreign keys on: the store's own connections.
    ReadWrite,
    /// Read-only: the dialer's.
    ReadOnly,
    /// As rusqlite opens a file with no flags given, creating it: a test's own connection.
    #[cfg(test)]
    Plain,
}

/// Opens the SQLite file at `path`, which waits `busy` for another connection's lock and never
/// makes a temporary file (the sandbox of the edge and the dialer allows none).
pub(super) fn open(path: &Path, mode: Mode, busy: Duration) -> Result<rusqlite::Connection> {
    let flags = match mode {
        Mode::ReadWrite => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        Mode::ReadOnly => OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        #[cfg(test)]
        Mode::Plain => return Ok(rusqlite::Connection::open(path)?),
    };
    let conn = rusqlite::Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(busy)?;
    if mode == Mode::ReadWrite {
        conn.pragma_update(None, "foreign_keys", "ON")?;
    }
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(conn)
}

/// A copy in memory of the SQLite file at `path`, opened read-only and changed in nothing. It is
/// read in one step, so in one read transaction: what others write meanwhile is in it whole or not
/// at all, and none of them waits.
pub(super) fn in_memory(path: &Path, busy: Duration) -> Result<rusqlite::Connection> {
    let from = open(path, Mode::ReadOnly, busy)?;
    let mut copy = rusqlite::Connection::open_in_memory()?;
    // Busy or locked is an error here, as elsewhere, not a copy cut short.
    let done = rusqlite::backup::Backup::new(&from, &mut copy)?.step(-1)?;
    if done != rusqlite::backup::StepResult::Done {
        return Err(Error::Database(
            ErrorKind::Busy,
            format!("copying it didn't finish: {done:?}"),
        ));
    }
    copy.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(copy)
}

/// The write-ahead log of `conn`'s database, as SQLite names it: beside the file it opened, by
/// that file's full name. `None` for a database with no file.
pub(super) fn wal(conn: &rusqlite::Connection) -> Option<std::path::PathBuf> {
    let db = conn.path().filter(|db| !db.is_empty())?;
    Some(format!("{db}-wal").into())
}

/// A parameter on its way into SQLite.
pub(super) struct Param<'a>(pub ValueRef<'a>);

impl rusqlite::ToSql for Param<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::Borrowed(match self.0 {
            ValueRef::Null => SqliteRef::Null,
            ValueRef::Integer(i) => SqliteRef::Integer(i),
            ValueRef::Real(r) => SqliteRef::Real(r),
            ValueRef::Text(s) => SqliteRef::Text(s.as_bytes()),
            ValueRef::Blob(b) => SqliteRef::Blob(b),
        }))
    }
}

/// Binds `values` to `stmt`'s parameters, in order.
pub(super) fn bind(stmt: &mut rusqlite::Statement<'_>, values: &[ValueRef<'_>]) -> Result<()> {
    let wanted = stmt.parameter_count();
    if values.len() != wanted {
        return Err(Error::InvalidParameterCount(values.len(), wanted));
    }
    for (i, value) in values.iter().enumerate() {
        stmt.raw_bind_parameter(i + 1, Param(*value))?;
    }
    Ok(())
}

/// Column `idx` of `row`.
pub(super) fn column<'a>(row: &'a rusqlite::Row<'_>, idx: usize) -> Result<ValueRef<'a>> {
    Ok(match row.get_ref(idx)? {
        SqliteRef::Null => ValueRef::Null,
        SqliteRef::Integer(i) => ValueRef::Integer(i),
        SqliteRef::Real(r) => ValueRef::Real(r),
        SqliteRef::Text(t) => {
            ValueRef::Text(std::str::from_utf8(t).map_err(|e| {
                Error::FromSqlConversionFailure(idx, super::Type::Text, Box::new(e))
            })?)
        }
        SqliteRef::Blob(b) => ValueRef::Blob(b),
    })
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode;
        // SQLite's extended codes for a constraint: a unique index, a primary key, a foreign key.
        const CONSTRAINT_UNIQUE: i32 = 2067;
        const CONSTRAINT_PRIMARYKEY: i32 = 1555;
        const CONSTRAINT_FOREIGNKEY: i32 = 787;
        match e {
            rusqlite::Error::QueryReturnedNoRows => Self::QueryReturnedNoRows,
            rusqlite::Error::InvalidColumnIndex(i) => Self::InvalidColumnIndex(i),
            rusqlite::Error::InvalidParameterCount(got, wanted) => {
                Self::InvalidParameterCount(got, wanted)
            }
            rusqlite::Error::ToSqlConversionFailure(e) => Self::ToSqlConversionFailure(e),
            rusqlite::Error::SqliteFailure(failure, _) => {
                let kind = match failure.code {
                    ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => ErrorKind::Busy,
                    ErrorCode::ReadOnly => ErrorKind::ReadOnly,
                    ErrorCode::ConstraintViolation => match failure.extended_code {
                        CONSTRAINT_UNIQUE | CONSTRAINT_PRIMARYKEY => ErrorKind::Unique,
                        CONSTRAINT_FOREIGNKEY => ErrorKind::ForeignKey,
                        _ => ErrorKind::Constraint,
                    },
                    _ => ErrorKind::Other,
                };
                Self::Sqlite(kind, e.to_string(), super::Cause(failure.to_string()))
            }
            other => Self::Database(ErrorKind::Other, other.to_string()),
        }
    }
}
