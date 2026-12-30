//! The store: `<state-dir>/salsa.db`, SQLite; or, for nodes on more than
//! one machine, a Postgres database ([`Store::open_postgres`]). Every statement of either goes
//! through [`crate::db`], the seam, so the store's modules are written once.
//!
//! On SQLite:
//!
//! - A read-write connection (the edge, the CLIs) creates the state directory 0700 and the file
//!   0600 when they don't exist, and brings the database to [`SCHEMA_VERSION`] in one
//!   transaction: an empty one gets version 1's tables then each later version's changes, and an
//!   older one the changes after its version.
//!   SQLite gives `-wal` and `-shm` the
//!   database's mode.
//! - A read-only connection (the dialer) never creates anything.
//! - A database with a schema version this build doesn't know is refused, but for a newer one
//!   that takes it (below).
//!
//! On Postgres the same holds of the schema: a read-write connection brings an empty database
//! to [`SCHEMA_VERSION`] in one transaction (its whole schema at once: [`postgres`]) and an older
//! one forward, a read-only one changes nothing, and a version this build doesn't know is
//! refused.
//!
//! **Two adjoining versions on one store**. A store keeps beside its
//! version the oldest whose salsa runs on it ([`takes`]): the version it was at before the upgrade
//! that brought it to its own. So while a cluster is upgraded node by node, the nodes not yet
//! upgraded run on the store that the first upgraded one moved, and one older than that is
//! refused, saying which versions the store takes. A migration keeps the salsa before it running:
//! it adds, and removes only what no salsa since an earlier migration reads, which it says
//! ([`REMOVES`]), raising the oldest version the store takes to that one's.
//!
//! Every call blocks, for up to [`BUSY_TIMEOUT`] while another connection holds the write lock
//! (SQLite's own; on Postgres the seam's writer lock): async callers run them off their workers.
//!
//! **A migration is written for both stores, and takes no number of its own.** It is two files,
//! `store/migrations/NAME.sql` (SQLite) and `NAME.postgres.sql`, named by what they add, and one
//! line at the end of each list: `migration!("NAME")` in [`MIGRATIONS`], `migration!("NAME",
//! postgres)` in [`postgres::MIGRATIONS`]. The build fails until both lists have it. Its version is
//! its place in the list, which the runner writes: no migration writes `user_version` (or the
//! Postgres version's row), and a test asks for the store just before it by its name,
//! [`version_of`]`("NAME") - 1`. Two branches that each add one conflict at the lists' last lines
//! only: keep both, main's first. The migrations up to [`NUMBERED`] (`SCHEMA_V1` to
//! `SCHEMA_V45`) are from before, and keep their numbers. `store.versions` holds all of it.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::db::{Backend, Connection, ErrorKind, Mode, TransactionBehavior};

pub mod copy;
pub(crate) mod postgres;

/// The database's file name in the state directory.
pub const DB_FILE: &str = "salsa.db";

/// The file in a state directory that names its store when that isn't `salsa.db` beside it:
/// `[store] path`'s or `[store] url`'s, written by the server at its start
/// ([`set_store_location`]), so that the CLIs given the state directory open the store its
/// server does. Its first line is the SQLite file's absolute path or the Postgres
/// URL (never with a password); a URL's second line, when there is one, is the absolute path of
/// `[store] password_file`, which the CLI reads (empty for none), and its third `[store]
/// ca_file`'s.
pub const STORE_PATH_FILE: &str = "store-path";

/// Where an instance's store is: a SQLite file (`salsa.db` in the state directory, or `[store]
/// path`), or a Postgres database (`[store] url`). Its `Debug` leaves the password out.
#[derive(Clone, PartialEq, Eq)]
pub enum Location {
    File(std::path::PathBuf),
    Postgres(PostgresAt),
}

/// A Postgres store: its URL, which holds no password, the password, read from `[store]
/// password_file`, and the CA its TLS is verified against, read from `[store] ca_file`, both
/// before the process's sandbox.
#[derive(Clone, PartialEq, Eq)]
pub struct PostgresAt {
    url: String,
    password_file: Option<std::path::PathBuf>,
    password: Option<String>,
    ca: Option<crate::db::PostgresCa>,
}

impl std::fmt::Debug for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(path) => f.debug_tuple("File").field(path).finish(),
            Self::Postgres(pg) => f
                .debug_struct("Postgres")
                .field("url", &pg.url)
                .field("password_file", &pg.password_file)
                .field("password", &pg.password.as_ref().map(|_| "…"))
                .field("ca", &pg.ca)
                .finish(),
        }
    }
}

impl Location {
    /// A Postgres store at `url`, its password read from `password_file` (absolute) when one is
    /// given, and over TLS verified against `ca_file`'s CA (absolute) when one is. Refused: a URL
    /// this client doesn't read, an `sslmode` that doesn't go with `ca_file`, and a URL that
    /// holds a password (a config file and the state directory's `store-path` hold no secret:
    /// `password_file` does).
    pub fn postgres(
        url: &str,
        password_file: Option<&Path>,
        ca_file: Option<&Path>,
    ) -> Result<Self> {
        let ca = match ca_file {
            None => None,
            Some(file) => {
                if !file.is_absolute() {
                    bail!("[store] ca_file {} isn't an absolute path", file.display());
                }
                Some(crate::db::PostgresCa::read(file).map_err(anyhow::Error::msg)?)
            }
        };
        match Connection::check_postgres_url(url, ca.as_ref()) {
            Err(e) => bail!("[store] url: {e}"),
            Ok(true) => bail!(
                "[store] url holds a password: put it in a file of its own, [store] \
                 password_file, which only the server's user can read"
            ),
            Ok(false) => {}
        }
        let password = match password_file {
            None => None,
            Some(file) => {
                if !file.is_absolute() {
                    bail!(
                        "[store] password_file {} isn't an absolute path",
                        file.display()
                    );
                }
                Some(read_password(file)?)
            }
        };
        Ok(Self::Postgres(PostgresAt {
            url: url.to_owned(),
            password_file: password_file.map(Path::to_path_buf),
            password,
            ca,
        }))
    }

    /// The SQLite file, when the store is one.
    pub fn file(&self) -> Option<&Path> {
        match self {
            Self::File(path) => Some(path),
            Self::Postgres(_) => None,
        }
    }

    /// The store, as a message names it: the file's path, or the URL (which holds no password).
    pub fn label(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Postgres(pg) => Connection::postgres_label(&pg.url, None),
        }
    }
}

/// `[store] password_file`'s password: the file's text, less one line ending.
fn read_password(file: &Path) -> Result<String> {
    let text = std::fs::read_to_string(file)
        .with_context(|| format!("reading [store] password_file {}", file.display()))?;
    let password = text
        .strip_suffix('\n')
        .map(|t| t.strip_suffix('\r').unwrap_or(t))
        .unwrap_or(&text);
    if password.is_empty() {
        bail!("[store] password_file {} is empty", file.display());
    }
    Ok(password.to_owned())
}

/// The process's store, when a CLI was given one by `--config` ([`use_location`]).
static CLI_LOCATION: std::sync::OnceLock<Location> = std::sync::OnceLock::new();

/// Makes `location` this process's store, whatever state directory a call names: a CLI given
/// `--config FILE`, whose `[store]` says where the store is. Once a process; a second call
/// changes nothing.
pub fn use_location(location: Location) {
    let _ = CLI_LOCATION.set(location);
}

/// Whether this process's store was given apart from any state directory ([`use_location`]).
pub fn location_given() -> bool {
    CLI_LOCATION.get().is_some()
}

/// Where `state_dir`'s store is: the process's ([`use_location`]), else the one its `store-path`
/// names, else `salsa.db` in it.
pub fn store_location(state_dir: &Path) -> Result<Location> {
    if let Some(location) = CLI_LOCATION.get() {
        return Ok(location.clone());
    }
    let pointer = state_dir.join(STORE_PATH_FILE);
    match std::fs::read_to_string(&pointer) {
        Ok(text) => {
            let mut lines = text.lines();
            let first = lines.next().unwrap_or_default();
            if first.starts_with("postgres://") || first.starts_with("postgresql://") {
                let mut file = || {
                    lines
                        .next()
                        .filter(|l| !l.is_empty())
                        .map(std::path::PathBuf::from)
                };
                let (password_file, ca_file) = (file(), file());
                return Location::postgres(first, password_file.as_deref(), ca_file.as_deref())
                    .with_context(|| format!("the store {} names", pointer.display()));
            }
            let path = std::path::PathBuf::from(first);
            if !path.is_absolute() {
                bail!(
                    "{} names {}, which isn't an absolute path",
                    pointer.display(),
                    path.display()
                );
            }
            Ok(Location::File(path))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(Location::File(state_dir.join(DB_FILE)))
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", pointer.display())),
    }
}

/// The SQLite file that `state_dir`'s store is ([`store_location`]): refused when it is on
/// Postgres.
pub fn store_file(state_dir: &Path) -> Result<std::path::PathBuf> {
    match store_location(state_dir)? {
        Location::File(path) => Ok(path),
        Location::Postgres(_) => bail!(
            "{}'s store is on Postgres, not in a file",
            state_dir.display()
        ),
    }
}

/// Records in `state_dir` where its store is: `location` (a file's path absolute), or with
/// `None` `salsa.db` in it, the default. A rename, so a CLI never reads half a pointer.
pub fn set_store_location(state_dir: &Path, location: Option<&Location>) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let pointer = state_dir.join(STORE_PATH_FILE);
    let mut text = Vec::new();
    match location {
        None => {
            return match std::fs::remove_file(&pointer) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(e).with_context(|| format!("removing {}", pointer.display()))
                }
                _ => Ok(()),
            };
        }
        Some(Location::File(path)) => {
            if !path.is_absolute() {
                bail!("[store] path {} isn't an absolute path", path.display());
            }
            text.extend_from_slice(path.as_os_str().as_bytes());
            text.push(b'\n');
        }
        Some(Location::Postgres(pg)) => {
            text.extend_from_slice(pg.url.as_bytes());
            text.push(b'\n');
            let ca_file = pg.ca.as_ref().map(|ca| ca.file());
            if pg.password_file.is_some() || ca_file.is_some() {
                if let Some(file) = &pg.password_file {
                    text.extend_from_slice(file.as_os_str().as_bytes());
                }
                text.push(b'\n');
            }
            if let Some(file) = ca_file {
                text.extend_from_slice(file.as_os_str().as_bytes());
                text.push(b'\n');
            }
        }
    }
    let new = state_dir.join(format!("{STORE_PATH_FILE}.new"));
    std::fs::write(&new, text).with_context(|| format!("writing {}", new.display()))?;
    std::fs::rename(&new, &pointer).with_context(|| format!("writing {}", pointer.display()))
}

/// [`set_store_location`] for a SQLite file: `path`, or `salsa.db` in the state directory.
pub fn set_store_path(state_dir: &Path, path: Option<&Path>) -> Result<()> {
    set_store_location(
        state_dir,
        path.map(|p| Location::File(p.to_path_buf())).as_ref(),
    )
}

/// The schema version this build reads and writes (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// The last migration that writes its own version (`PRAGMA user_version = N;` ends its SQL) and
/// is named by it (`SCHEMA_VN`). Those after it are [`migration!`]s, named by what they add, and
/// their version is their place in [`MIGRATIONS`]. This never changes.
pub(crate) const NUMBERED: usize = 45;

/// A migration added since [`NUMBERED`]: the SQL of `store/migrations/NAME.sql`, or with
/// `postgres` of `NAME.postgres.sql`, after a first line that names it (`-- migration NAME`),
/// which [`version_of`] finds it by.
macro_rules! migration {
    ($name:literal) => {
        $crate::store::migration!(@ $name, ".sql")
    };
    ($name:literal, postgres) => {
        $crate::store::migration!(@ $name, ".postgres.sql")
    };
    (@ $name:literal, $ext:literal) => {
        concat!(
            "-- migration ",
            $name,
            "\n",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/store/migrations/",
                $name,
                $ext
            ))
        )
    };
}
pub(crate) use migration;

/// The statements that bring version N to N + 1, in order. A new one is a line at the end,
/// `migration!("NAME"),`: one a line, so that two branches' additions merge by keeping both.
#[rustfmt::skip]
pub(crate) const MIGRATIONS: &[&str] = &[
    SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8,
    SCHEMA_V9, SCHEMA_V10, SCHEMA_V11, SCHEMA_V12, SCHEMA_V13, SCHEMA_V14, SCHEMA_V15, SCHEMA_V16,
    SCHEMA_V17, SCHEMA_V18, SCHEMA_V19, SCHEMA_V20, SCHEMA_V21, SCHEMA_V22, SCHEMA_V23, SCHEMA_V24,
    SCHEMA_V25, SCHEMA_V26, SCHEMA_V27, SCHEMA_V28, SCHEMA_V29, SCHEMA_V30, SCHEMA_V31, SCHEMA_V32,
    SCHEMA_V33, SCHEMA_V34, SCHEMA_V35, SCHEMA_V36, SCHEMA_V37, SCHEMA_V38, SCHEMA_V39, SCHEMA_V40,
    SCHEMA_V41, SCHEMA_V42, SCHEMA_V43, SCHEMA_V44, SCHEMA_V45,
    // Named by what they add, one a line, in the order they were added:
    migration!("recordings"),
    migration!("leases"),
    migration!("client_keys"),
    migration!("audit_keys"),
    migration!("node_drains"),
    migration!("recording_names"),
    migration!("instance_files"),
    migration!("chat_links"),
    migration!("rdp_session_hosts"),
    migration!("recording_names_without_runs"),
    migration!("field_templates"),
    migration!("speech"),
    migration!("job_withheld"),
    migration!("access_changes"),
    migration!("run_heads"),
    migration!("target_renames"),
    migration!("guacamole_json"),
    migration!("guacamole_json_join_and_single_use"),
    migration!("rdp_audio_off"),
    migration!("node_urls"),
    migration!("two_versions"),
    migration!("people_pages"),
    migration!("client_updates"),
    migration!("rdp_desks"),
    migration!("skill_versions"),
    migration!("run_keys"),
    migration!("runs_ended"),
];

/// The version that the migration `name` (`migration!("NAME")` in [`MIGRATIONS`]) brings a store
/// to: a test or a check that needs the store just before it asks for `version_of(name) - 1`,
/// never a number, which another branch's migration can take first.
///
/// # Panics
///
/// When [`MIGRATIONS`] lists no migration `name`: a test that asks for a renamed one fails, by
/// name.
pub fn version_of(name: &str) -> i64 {
    let head = format!("-- migration {name}\n");
    MIGRATIONS[NUMBERED..]
        .iter()
        .position(|m| m.starts_with(&head))
        .map(|i| (NUMBERED + i + 1) as i64)
        .unwrap_or_else(|| panic!("the store has no migration {name:?}"))
}

/// The last migration from before the rule that a migration keeps the salsa before it running,
/// which changes no table: a salsa of its version or later runs on a
/// newer store that takes it, and one of an earlier version refuses any newer store, so the
/// version tells them apart. It and each migration before it are taken to break the salsa before
/// it: a store brought across one takes no older salsa, and is refused while a node of one runs.
pub(crate) const ROLLING_AFTER: &str = "two_versions";

/// How a migration that removes something says since when no salsa reads it, on its first line
/// after its name: `-- removes what no salsa since NAME reads`, NAME an earlier migration's. A
/// store it is applied to takes no salsa older than NAME's version. One that only adds says
/// nothing, and keeps every salsa the store took (the checks' README, "Bumps the store's
/// schema"; `store.rolling` holds new migrations to it).
const REMOVES: (&str, &str) = ("-- removes what no salsa since ", " reads");

/// The oldest schema version whose salsa runs on a store after the migration `sql`, the one to
/// version `to`, was applied to it: 0 when it only adds, `to` itself for one from before
/// [`ROLLING_AFTER`]'s rule.
fn breaks_below(to: i64, sql: &str) -> i64 {
    if to <= version_of(ROLLING_AFTER) {
        return to;
    }
    sql.lines()
        .nth(1)
        .and_then(|l| l.strip_prefix(REMOVES.0)?.strip_suffix(REMOVES.1))
        .map_or(0, version_of)
}

/// The oldest schema version whose salsa runs on a store this build brings from version `at`
/// (0: an empty one) to [`SCHEMA_VERSION`], `breaks` being each migration's [`breaks_below`] in
/// order: `at`'s own, the salsa the nodes ran before the upgrade, so that one store takes two
/// adjoining versions for as long as the upgrade takes; or later, when a migration on the way
/// removes what that salsa reads.
fn takes_from_after(at: i64, breaks: impl IntoIterator<Item = i64>) -> i64 {
    if at == 0 {
        return SCHEMA_VERSION;
    }
    breaks.into_iter().skip(at as usize).fold(at, i64::max)
}

/// [`takes_from_after`] with this build's migrations.
fn takes_from(at: i64) -> i64 {
    takes_from_after(
        at,
        (1..).zip(MIGRATIONS).map(|(to, sql)| breaks_below(to, sql)),
    )
}

/// What [`Store::moved`] says of the store `name`, moved from version `at` to this schema, which
/// takes the salsa of the versions from `from` on.
fn moved_words(name: &str, at: i64, from: i64) -> String {
    let back = if from <= at {
        format!("the salsa of version {at} still runs on it, so to go back, run that one again")
    } else {
        format!(
            "the salsa of version {at} no longer runs on it, so to go back, restore the dump \
             taken before"
        )
    };
    format!(
        "{name} moved from schema version {at} to {SCHEMA_VERSION}. Salsa keeps no copy of a store \
         on Postgres: {back} (the operator's guide, \"Going back\")"
    )
}

/// How long a call waits for another connection's lock.
pub const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// Whether `e` is the store's busy error: another connection held the write lock for longer
/// than [`BUSY_TIMEOUT`]. Trying again later can succeed.
pub fn is_busy(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<crate::db::Error>()
            .is_some_and(|e| e.kind() == ErrorKind::Busy)
    })
}

/// Whether `e` says that the store couldn't do its part now and may a moment later: it was busy
/// ([`is_busy`]) or away ([`is_away`]). What the caller asked for didn't happen, and isn't
/// refused: the same request may pass, so its answer says to try again.
pub fn is_passing(e: &anyhow::Error) -> bool {
    is_busy(e) || is_away(e)
}

/// Whether `e` is the store's being away: a connection to Postgres that failed, was refused or got
/// no answer in time. Trying again later can succeed, once it is back; the
/// connection that failed is lost ([`Store::is_lost`]), and the next is opened anew.
pub fn is_away(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<crate::db::Error>()
            .is_some_and(|e| matches!(e, crate::db::Error::Connection(_)))
    })
}

/// Version 1's tables. Times are Unix seconds.
pub(crate) const SCHEMA_V1: &str = "
CREATE TABLE targets (
  name TEXT PRIMARY KEY, kind TEXT NOT NULL,
  host TEXT NOT NULL, port INTEGER NOT NULL, user TEXT NOT NULL,
  private_key_file TEXT NOT NULL,
  host_key_sha256 TEXT NOT NULL, max_sessions INTEGER NOT NULL, sudo_path TEXT NOT NULL,
  osc52 TEXT NOT NULL,
  osc8_schemes TEXT NOT NULL,
  source TEXT NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE target_roles (
  target TEXT NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  role TEXT NOT NULL, PRIMARY KEY (target, role));
CREATE TABLE users (
  id TEXT PRIMARY KEY,
  issuer TEXT NOT NULL, subject TEXT NOT NULL,
  email TEXT, email_verified INTEGER NOT NULL, name TEXT,
  created_at INTEGER NOT NULL, last_login_at INTEGER NOT NULL,
  UNIQUE (issuer, subject));
CREATE TABLE role_grants (
  email TEXT NOT NULL, role TEXT NOT NULL, created_at INTEGER NOT NULL,
  PRIMARY KEY (email, role));
CREATE TABLE login_sessions (
  token_sha256 BLOB PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  method TEXT NOT NULL,
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL);
CREATE INDEX target_roles_role ON target_roles(role);
CREATE INDEX role_grants_role ON role_grants(role);
PRAGMA user_version = 1;
";

/// Version 2's changes to version 1: passkeys, and each user's WebAuthn
/// user handle (16 random bytes, made at their first registration). `ALTER TABLE` can't add a
/// `UNIQUE` column, so the handle has a unique index of its own.
pub(crate) const SCHEMA_V2: &str = "
ALTER TABLE users ADD COLUMN passkey_handle BLOB;
CREATE UNIQUE INDEX users_passkey_handle ON users(passkey_handle);
CREATE TABLE passkeys (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  credential_id BLOB NOT NULL UNIQUE,
  passkey TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  last_used_at INTEGER);
CREATE INDEX passkeys_user ON passkeys(user_id);
PRAGMA user_version = 2;
";

/// Version 3's changes to version 2: service principals, each with a name,
/// a P-256 public key (its JWK's JSON text, and its unique RFC 7638 thumbprint) and roles.
const SCHEMA_V3: &str = "
CREATE TABLE service_principals (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  jwk TEXT NOT NULL,
  jkt TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL);
CREATE TABLE principal_roles (
  principal TEXT NOT NULL REFERENCES service_principals(id) ON DELETE CASCADE,
  role TEXT NOT NULL, PRIMARY KEY (principal, role));
CREATE INDEX principal_roles_role ON principal_roles(role);
PRAGMA user_version = 3;
";

/// Version 4's changes to version 3: targets lose their key files (sessions
/// log in with certificates) and gain a host CA. Exactly one of `host_key_sha256` and `host_ca`
/// is non-empty: the empty string stands for none, because making the old column nullable would
/// rebuild `targets`, and with `foreign_keys = ON` a rebuild cascades into `target_roles`.
const SCHEMA_V4: &str = "
ALTER TABLE targets DROP COLUMN private_key_file;
ALTER TABLE targets ADD COLUMN host_ca TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 4;
";

/// Version 5's changes to version 4: a target may name its account's
/// password, a vault secret. The empty string stands for none.
const SCHEMA_V5: &str = "
ALTER TABLE targets ADD COLUMN password_ref TEXT NOT NULL DEFAULT '';
PRAGMA user_version = 5;
";

/// Version 6's changes to version 5: the audit log, one hash-chained entry
/// per row ([`crate::audit`]).
const SCHEMA_V6: &str = "
CREATE TABLE audit (seq INTEGER PRIMARY KEY, entry TEXT NOT NULL, hash BLOB NOT NULL);
PRAGMA user_version = 6;
";

/// Version 7's changes to version 6: hosted MCP clients ([`crate::oauth`]'s
/// authorization server), each user's consent to one (a grant), and the grants' refresh tokens,
/// stored only as their SHA-256. `redirect_uris` is a JSON array: a registered client's, `[]` for
/// a CIMD client, whose document is fetched each time.
const SCHEMA_V7: &str = "
CREATE TABLE oauth_clients (
  id TEXT PRIMARY KEY,
  client_id TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  redirect_uris TEXT NOT NULL,
  refresh INTEGER NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE oauth_grants (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  client TEXT NOT NULL REFERENCES oauth_clients(id) ON DELETE CASCADE,
  assurance TEXT NOT NULL,
  created_at INTEGER NOT NULL, last_used_at INTEGER,
  UNIQUE (user_id, client));
CREATE TABLE oauth_refresh_tokens (
  token_sha256 BLOB PRIMARY KEY,
  grant_id TEXT NOT NULL REFERENCES oauth_grants(id) ON DELETE CASCADE,
  assurance TEXT NOT NULL,
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, used_at INTEGER);
CREATE INDEX oauth_refresh_tokens_grant ON oauth_refresh_tokens(grant_id);
PRAGMA user_version = 7;
";

/// Version 8's changes to version 7: connector tokens, stored only as their
/// SHA-256 ([`crate::oauth::connector`]); each job's owner, run and target ([`crate::jobs`]); and
/// the targets a consent narrowed a grant to. `tools` and `targets` are JSON arrays;
/// `oauth_grants.targets` is a sorted JSON array, or NULL for every target the user may use.
/// `jobs.run` is `""` for the unnamed run.
pub(crate) const SCHEMA_V8: &str = "
CREATE TABLE connector_tokens (
  id TEXT PRIMARY KEY,
  token_sha256 BLOB NOT NULL UNIQUE,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  audience TEXT NOT NULL,
  tools TEXT NOT NULL,
  targets TEXT NOT NULL,
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, last_used_at INTEGER);
CREATE INDEX connector_tokens_user ON connector_tokens(user_id);
CREATE TABLE jobs (
  job TEXT PRIMARY KEY,
  target TEXT NOT NULL,
  owner TEXT NOT NULL,
  run TEXT NOT NULL,
  created_at INTEGER NOT NULL);
CREATE INDEX jobs_created ON jobs(created_at);
ALTER TABLE oauth_grants ADD COLUMN targets TEXT;
PRAGMA user_version = 8;
";

/// Version 9's changes to version 8: targets' tags, a sorted JSON array,
/// and the policy versions `salsa policy set` stores ([`crate::policy`]). The newest version is
/// the policy in force; with none, the built-in is.
pub(crate) const SCHEMA_V9: &str = "
ALTER TABLE targets ADD COLUMN tags TEXT NOT NULL DEFAULT '[]';
CREATE TABLE policies (
  version INTEGER PRIMARY KEY,
  sha256 TEXT NOT NULL,
  text TEXT NOT NULL,
  set_at INTEGER NOT NULL,
  set_by TEXT NOT NULL);
PRAGMA user_version = 9;
";

/// Version 10's changes to version 9: the kill log ([`crate::kills`]), a
/// kill or a lift a row, never deleted; and jobs' records by owner, which a kill reads.
pub(crate) const SCHEMA_V10: &str = "
CREATE TABLE kills (
  seq INTEGER PRIMARY KEY,
  principal TEXT NOT NULL,
  action TEXT NOT NULL,
  at INTEGER NOT NULL,
  by TEXT NOT NULL,
  reason TEXT NOT NULL,
  done_at INTEGER,
  outcome TEXT);
CREATE INDEX kills_principal ON kills(principal, seq);
CREATE INDEX jobs_owner ON jobs(owner);
PRAGMA user_version = 10;
";

/// Version 11's changes to version 10: a desktop target's clipboard
/// policy. Every target that exists reads `both` and 1 MiB; an ssh target's row holds the
/// defaults, unused.
pub(crate) const SCHEMA_V11: &str = "
ALTER TABLE targets ADD COLUMN clipboard TEXT NOT NULL DEFAULT 'both';
ALTER TABLE targets ADD COLUMN clipboard_max_bytes INTEGER NOT NULL DEFAULT 1048576;
PRAGMA user_version = 11;
";

/// Version 12's changes to version 11: an rdp target's login. Every rdp
/// target that exists reads `ntlm`, `vault` and `delegate`, what it did; an ssh or vnc row holds
/// the defaults, unused.
pub(crate) const SCHEMA_V12: &str = "
ALTER TABLE targets ADD COLUMN rdp_auth TEXT NOT NULL DEFAULT 'ntlm';
ALTER TABLE targets ADD COLUMN rdp_kdc TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN rdp_kdc_cert_sha256 TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN rdp_realm TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN rdp_spn_host TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN rdp_credentials TEXT NOT NULL DEFAULT 'vault';
ALTER TABLE targets ADD COLUMN rdp_logon TEXT NOT NULL DEFAULT 'delegate';
PRAGMA user_version = 12;
";

/// Version 13's changes to version 12: a WebSocket target's URL, its
/// headers (a JSON array of `{"name", "secret"}`, `secret` `''` for a value the edge holds) and its
/// certificate pin; a sandbox target's owner and expiry (unix seconds). Every target that exists
/// reads none of them (`''`, `[]` and 0).
pub(crate) const SCHEMA_V13: &str = "
ALTER TABLE targets ADD COLUMN ws_url TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN ws_headers TEXT NOT NULL DEFAULT '[]';
ALTER TABLE targets ADD COLUMN ws_cert_sha256 TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN owner TEXT NOT NULL DEFAULT '';
ALTER TABLE targets ADD COLUMN expires_at INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 13;
";

/// Version 14's changes to version 13: the sessions whose `session.opened`
/// the audit log holds and whose `session.closed` it doesn't, kept in the transaction of each of
/// those entries ([`Store::audit_append`]), so that a start after an unclean shutdown closes them
/// reading only these rows. The upgrade fills it from the log: each subject whose newest
/// `session.opened` came after its newest `session.closed`, with that open's actor and kind. (It
/// keeps a table a database lowered to an older version by hand still has.)
pub(crate) const SCHEMA_V14: &str = "
CREATE TABLE IF NOT EXISTS open_sessions (
  session TEXT PRIMARY KEY, actor TEXT NOT NULL, kind TEXT NOT NULL,
  opened_seq INTEGER NOT NULL);
INSERT OR REPLACE INTO open_sessions (session, actor, kind, opened_seq)
WITH s AS (
  SELECT seq, json_extract(entry, '$.action') AS action, json_extract(entry, '$.subject') AS subject
  FROM audit
  WHERE json_extract(entry, '$.action') IN ('session.opened', 'session.closed')),
last AS (
  SELECT subject,
    MAX(CASE WHEN action = 'session.opened' THEN seq END) AS opened,
    MAX(CASE WHEN action = 'session.closed' THEN seq END) AS closed
  FROM s GROUP BY subject)
SELECT last.subject, json_extract(a.entry, '$.actor'), json_extract(a.entry, '$.detail.kind'),
  last.opened
FROM last JOIN audit a ON a.seq = last.opened
WHERE last.opened IS NOT NULL AND (last.closed IS NULL OR last.closed < last.opened);
PRAGMA user_version = 14;
";

/// Version 15's changes to version 14: each principal's preferences, one
/// `Preferences` document per principal id (`dev`, `u-…` or `sp-…`), compact JSON in the schema's
/// member order ([`crate::preferences`]). A principal with no row has the defaults. (It keeps a
/// table a database lowered to an older version by hand still has, as version 14 does.)
pub(crate) const SCHEMA_V15: &str = "
CREATE TABLE IF NOT EXISTS preferences (
  principal TEXT PRIMARY KEY NOT NULL,
  document TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
PRAGMA user_version = 15;
";

/// Version 16's changes to version 15: the users an admin turned off, and
/// first run's completion, once. A local account is a `users` row whose issuer is `local`: no
/// column changes. (It keeps tables a database lowered to an older version by hand still has.)
pub(crate) const SCHEMA_V16: &str = "
CREATE TABLE IF NOT EXISTS disabled_users (
  user_id TEXT PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  disabled_at INTEGER NOT NULL,
  disabled_by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS first_run (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  user_id TEXT NOT NULL,
  done_at INTEGER NOT NULL
);
PRAGMA user_version = 16;
";

/// Version 17's changes to version 16 (Agents in the app): LLM providers and the roles that may use each.
/// A provider's key is the keys process's; the row keeps when it was last written. (It keeps
/// tables a database lowered to an older version by hand still has.)
pub(crate) const SCHEMA_V17: &str = "
CREATE TABLE IF NOT EXISTS providers (
  name TEXT PRIMARY KEY NOT NULL,
  kind TEXT NOT NULL,
  model TEXT NOT NULL,
  base_url TEXT NOT NULL,
  run_tokens INTEGER NOT NULL,
  key_updated_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS provider_roles (
  provider TEXT NOT NULL REFERENCES providers(name) ON DELETE CASCADE,
  role TEXT NOT NULL,
  PRIMARY KEY (provider, role)
);
PRAGMA user_version = 17;
";

/// Version 18's changes to version 17: invitations to a local account, each
/// found by its code's SHA-256 (never the code), with the roles it grants when it is used. A row
/// stays once used or withdrawn, so that its link is refused with the reason. (It keeps tables a
/// database lowered to an older version by hand still has.)
pub(crate) const SCHEMA_V18: &str = "
CREATE TABLE IF NOT EXISTS invitations (
  id TEXT PRIMARY KEY NOT NULL,
  code_sha256 BLOB NOT NULL UNIQUE,
  email TEXT NOT NULL,
  name TEXT NOT NULL,
  roles TEXT NOT NULL,
  created_by TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  used_at INTEGER,
  user_id TEXT,
  withdrawn_at INTEGER,
  withdrawn_by TEXT
);
PRAGMA user_version = 18;
";

/// Version 19's changes to version 18: agent runs, kept so that a restart
/// leaves them going. A run's row holds what it is to do (`spec`, JSON), where it is, its tokens,
/// the person's messages the model hasn't had, its wait and its runner's conversation (`saved`,
/// the runner's own bytes); its events are rows of their own. (It keeps tables a database lowered
/// to an older version by hand still has.)
pub(crate) const SCHEMA_V19: &str = "
CREATE TABLE IF NOT EXISTS runs (
  id TEXT PRIMARY KEY NOT NULL,
  owner TEXT NOT NULL,
  spec TEXT NOT NULL,
  state TEXT NOT NULL,
  tokens INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  ended_at INTEGER,
  stopped_by TEXT,
  unread TEXT NOT NULL,
  wait TEXT,
  saved BLOB
);
CREATE TABLE IF NOT EXISTS run_events (
  run TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  event TEXT NOT NULL,
  PRIMARY KEY (run, seq)
);
PRAGMA user_version = 19;
";

/// Version 20's changes to version 19: skills, each a task a person taught in
/// writing (its instructions, the targets it may use and its inputs' names, JSON lists), its
/// owner and version, and the roles it is shared with. (It keeps tables a database lowered to an
/// older version by hand still has.)
pub(crate) const SCHEMA_V20: &str = "
CREATE TABLE IF NOT EXISTS skills (
  name TEXT PRIMARY KEY NOT NULL,
  owner TEXT NOT NULL,
  description TEXT NOT NULL,
  instructions TEXT NOT NULL,
  targets TEXT NOT NULL,
  inputs TEXT NOT NULL,
  version INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS skill_roles (
  skill TEXT NOT NULL REFERENCES skills(name) ON DELETE CASCADE,
  role TEXT NOT NULL,
  PRIMARY KEY (skill, role)
);
PRAGMA user_version = 20;
";

/// Version 21's changes to version 20: a person's push subscriptions, one row per
/// browser: its endpoint (a capability URL, never shown or logged whole), its keys, and who made
/// it when.
pub(crate) const SCHEMA_V21: &str = "
CREATE TABLE IF NOT EXISTS push_subscriptions (
  id TEXT PRIMARY KEY NOT NULL,
  principal TEXT NOT NULL,
  endpoint TEXT NOT NULL UNIQUE,
  p256dh BLOB NOT NULL,
  auth BLOB NOT NULL,
  user_agent TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS push_subscriptions_principal ON push_subscriptions (principal);
PRAGMA user_version = 21;
";

/// Version 22's changes to version 21: a person's Microsoft Teams account, linked
/// to their principal: the Teams user, and the conversation the bot has with them, where Salsa
/// sends what it tells them.
pub(crate) const SCHEMA_V22: &str = "
CREATE TABLE IF NOT EXISTS teams_links (
  principal TEXT PRIMARY KEY NOT NULL,
  user_id TEXT NOT NULL UNIQUE,
  aad_object_id TEXT NOT NULL,
  name TEXT NOT NULL,
  tenant TEXT NOT NULL,
  service_url TEXT NOT NULL,
  conversation TEXT NOT NULL,
  linked_at INTEGER NOT NULL
);
PRAGMA user_version = 22;
";

/// Version 23's changes to version 22: a provider's CA certificates, PEM
/// text trusted for its connection alone beside the web PKI's roots; no row for none. A table of
/// its own, not a column of `providers`, so that a store lowered by hand (which keeps its tables)
/// migrates again.
pub(crate) const SCHEMA_V23: &str = "
CREATE TABLE IF NOT EXISTS provider_cas (
  provider TEXT PRIMARY KEY NOT NULL REFERENCES providers(name) ON DELETE CASCADE,
  certificates TEXT NOT NULL
);
PRAGMA user_version = 23;
";

/// Version 24's changes to version 23: the vnc targets reached through the
/// Salsa client, one row each, which marks it. Its one-time enrolment code's SHA-256 and end
/// (`NULL` and 0 for none), and once a client has enrolled, its token's SHA-256, the computer's
/// host name and when. A table of its own, not a column of `targets`, so that a store lowered by
/// hand (which keeps its tables) migrates again.
pub(crate) const SCHEMA_V24: &str = "
CREATE TABLE IF NOT EXISTS clients (
  target TEXT PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE,
  code_sha256 BLOB,
  code_expires_at INTEGER NOT NULL DEFAULT 0,
  token_sha256 BLOB UNIQUE,
  hostname TEXT NOT NULL DEFAULT '',
  enrolled_at INTEGER NOT NULL DEFAULT 0
);
PRAGMA user_version = 24;
";

/// Version 25's changes to version 24: an ssh target's file transfers for
/// people, `upload`, `download` or `off`, one row for each target that isn't `both` (no row is
/// `both`). A table of its own, as version 24's is.
pub(crate) const SCHEMA_V25: &str = "
CREATE TABLE IF NOT EXISTS target_files (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  mode TEXT NOT NULL
);
PRAGMA user_version = 25;
";

/// Version 26's changes to version 25: the ssh targets reached through
/// another target's Salsa client, one row each, which marks it. Its `targets` row names that
/// target, the computer's, as its `host` with port 0. A table of its own, as version 24's is.
pub(crate) const SCHEMA_V26: &str = "
CREATE TABLE IF NOT EXISTS client_shells (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE
);
PRAGMA user_version = 26;
";

/// Version 27's changes to version 26: the mail server
/// an admin set in the app, one row at most (`id` 1): its host, port, security, user (empty for
/// none) and from address, when its password was last written to the vault (0 for none), and when
/// it was written (the audit says by whom). A table of its own, as version 24's is.
pub(crate) const SCHEMA_V27: &str = "
CREATE TABLE IF NOT EXISTS mail_server (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  host TEXT NOT NULL,
  port INTEGER NOT NULL,
  security TEXT NOT NULL,
  user_name TEXT NOT NULL DEFAULT '',
  from_address TEXT NOT NULL,
  password_updated_at INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL
);
PRAGMA user_version = 27;
";

/// Version 28's changes to version 27: an rdp target's class, one row for each
/// target that is `lean` (no row is `full`); and what `salsa rdp probe` learnt of an rdp target's
/// host, one row each, for the address it probed: whether a Video probe found AVC allowed
/// (`avc`) and H.264 sent (`h264`), and whether a re-advertise asked as Text or as Video reset
/// in-channel (`reset_text`, `reset_video`); `NULL` for what no probe has asked yet, else 0 or 1.
/// Tables of their own, as version 24's is.
pub(crate) const SCHEMA_V28: &str = "
CREATE TABLE IF NOT EXISTS target_rdp_class (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  class TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rdp_readiness (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  host TEXT NOT NULL,
  port INTEGER NOT NULL,
  avc INTEGER,
  h264 INTEGER,
  reset_text INTEGER,
  reset_video INTEGER,
  probed_at INTEGER NOT NULL
);
PRAGMA user_version = 28;
";

/// Version 29's changes to version 28: the address a login session
/// signed in from, for the audit entry of its end; no row for one made before it was kept, or by a
/// test. A table of its own, as version 24's is, gone with its session.
pub(crate) const SCHEMA_V29: &str = "
CREATE TABLE IF NOT EXISTS login_session_addresses (
  token_sha256 BLOB PRIMARY KEY NOT NULL
    REFERENCES login_sessions(token_sha256) ON DELETE CASCADE,
  address TEXT NOT NULL
);
PRAGMA user_version = 29;
";

/// Version 30's changes to version 29: the instance's nodes, one row each
/// ([`crate::nodes`]), and whose each row that is one node's own is: an open session's, a run's
/// (its driver) and an agent's sandbox target's, each in a table of its own, as version 24's is,
/// gone with its row. A row with none (written before this version) is whichever node tidies
/// first. Times in `nodes` are Unix milliseconds by the store's clock; `stopped_at` is 0 but for a
/// node that stopped cleanly.
pub(crate) const SCHEMA_V30: &str = "
CREATE TABLE IF NOT EXISTS nodes (
  name TEXT PRIMARY KEY NOT NULL,
  id TEXT NOT NULL,
  machine TEXT NOT NULL,
  address TEXT NOT NULL,
  version TEXT NOT NULL,
  schema_version INTEGER NOT NULL,
  started_at INTEGER NOT NULL,
  seen_at INTEGER NOT NULL,
  clock_offset_ms INTEGER NOT NULL,
  sessions INTEGER NOT NULL,
  desktops INTEGER NOT NULL,
  encode_units INTEGER NOT NULL,
  stopped_at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS session_nodes (
  session TEXT PRIMARY KEY NOT NULL
    REFERENCES open_sessions(session) ON DELETE CASCADE,
  node TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS run_nodes (
  run TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  node TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sandbox_nodes (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  node TEXT NOT NULL
);
PRAGMA user_version = 30;
";

/// Version 31's changes to version 30 ([`crate::instance`]): the instance key's id,
/// one row; the vault's files as every node keeps them, each sealed under the instance key (no
/// `sealed`: removed), with the order the nodes take them in (`seq`); and the join tokens, each
/// with its bundle sealed under the token (gone once it is used). Times are Unix seconds.
pub(crate) const SCHEMA_V31: &str = "
CREATE TABLE IF NOT EXISTS instance (
  one INTEGER PRIMARY KEY NOT NULL CHECK (one = 1),
  key_id TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS vault_entries (
  name TEXT PRIMARY KEY NOT NULL,
  sealed BLOB,
  seq INTEGER NOT NULL,
  node TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS vault_entries_seq ON vault_entries(seq);
CREATE TABLE IF NOT EXISTS join_tokens (
  id TEXT PRIMARY KEY NOT NULL,
  bundle BLOB,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  used_at INTEGER,
  used_by TEXT
);
PRAGMA user_version = 31;
";

/// Version 32's changes to version 31 (the rich clipboard): a vnc or rdp target's clipboard
/// formats beyond its directions and text size, one row for each target whose formats aren't
/// every one (`text-html-image`) or whose image limit isn't the most (8 MiB). A table of its own,
/// as version 24's is.
pub(crate) const SCHEMA_V32: &str = "
CREATE TABLE IF NOT EXISTS target_clipboard (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  formats TEXT NOT NULL,
  max_image_bytes INTEGER NOT NULL
);
PRAGMA user_version = 32;
";

/// Version 33's tables: each node's public key, by the node's name, which
/// the other nodes check its hellos against; and the nodes an admin removed, by their state
/// directory's id and their key's, which never start again. Times are Unix milliseconds.
pub(crate) const SCHEMA_V33: &str = "
CREATE TABLE IF NOT EXISTS node_keys (
  name TEXT PRIMARY KEY NOT NULL,
  id TEXT NOT NULL,
  kid TEXT NOT NULL,
  public_key BLOB NOT NULL,
  added_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS removed_nodes (
  id TEXT PRIMARY KEY NOT NULL,
  name TEXT NOT NULL,
  kid TEXT NOT NULL,
  removed_at INTEGER NOT NULL
);
PRAGMA user_version = 33;
";

/// Version 34's changes to version 33 ([`crate::shared`]): what one node begins
/// and another finishes. The public halves of each node's signing keys, by what they sign
/// (`ticket`, `access`), with the node's edge id that tokens of the key name as their audience,
/// and the second they stop verifying; what was used once, by kind (a ticket's `jti`, a DPoP
/// proof's, a client assertion's), until it would be refused by its own time anyway; and what a
/// sign-in or a launch holds between its requests (a launch code, an OIDC flow, a passkey
/// ceremony, an authorization request or code), by kind and the SHA-256 of its id, until it
/// ends. Times are Unix seconds.
pub(crate) const SCHEMA_V34: &str = "
CREATE TABLE IF NOT EXISTS signing_keys (
  purpose TEXT NOT NULL,
  public_key BLOB NOT NULL,
  owner TEXT NOT NULL,
  ends_at INTEGER NOT NULL,
  PRIMARY KEY (purpose, public_key)
);
CREATE TABLE IF NOT EXISTS spent_once (
  kind TEXT NOT NULL,
  id BLOB NOT NULL,
  ends_at INTEGER NOT NULL,
  PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS held (
  kind TEXT NOT NULL,
  id BLOB NOT NULL,
  body BLOB NOT NULL,
  ends_at INTEGER NOT NULL,
  PRIMARY KEY (kind, id)
);
PRAGMA user_version = 34;
";

/// Version 35's table: where each agent session is, by its handle, so that
/// a call that reaches another node is carried to it. The node that holds it, its owner's id, its
/// run (`""` for the unnamed one) and its `open_key`, so that an open with the key is carried to
/// the session it reuses; its target, idle TTL and when it opened (Unix seconds), so that any
/// node lists an agent's sessions. A row is written before its open answers and deleted when the session
/// ends (a suspended session keeps its row, as it keeps its handle).
pub(crate) const SCHEMA_V35: &str = "
CREATE TABLE IF NOT EXISTS agent_nodes (
  handle TEXT PRIMARY KEY NOT NULL,
  node TEXT NOT NULL,
  principal TEXT NOT NULL,
  run TEXT NOT NULL,
  open_key TEXT,
  target TEXT NOT NULL,
  idle_ttl_ms INTEGER NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_nodes_open_key ON agent_nodes(open_key);
CREATE INDEX IF NOT EXISTS agent_nodes_principal ON agent_nodes(principal);
PRAGMA user_version = 35;
";

/// Version 36's changes: each run's card, the API's `Run` as its node last wrote it
/// with the run's row, so that any node lists a person's runs a page at a time without reading
/// their events; and the indexes a page of a person's runs and the runs that haven't ended are
/// read by (`runs_owner`: a person's, newest first; `runs_state`: by state, then owner).
pub(crate) const SCHEMA_V36: &str = "
CREATE TABLE IF NOT EXISTS run_cards (
  run TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  card TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS runs_owner ON runs(owner, created_at);
CREATE INDEX IF NOT EXISTS runs_state ON runs(state, owner);
PRAGMA user_version = 36;
";

/// Version 37's table ([`crate::approvals`]): the held confirmations, one row
/// each, which every node reads and decides. In the clear what finds and orders one (its id, its
/// approver, its binding, its status, its times in Unix milliseconds, and the node its call is
/// parked on); sealed by the edge, the call and its screen.
pub(crate) const SCHEMA_V37: &str = "
CREATE TABLE IF NOT EXISTS approvals (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  approver TEXT NOT NULL,
  principal TEXT NOT NULL,
  run TEXT NOT NULL,
  handle TEXT NOT NULL,
  tool TEXT NOT NULL,
  args TEXT NOT NULL,
  node TEXT NOT NULL,
  status TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  decided_ms INTEGER,
  body BLOB NOT NULL,
  screen BLOB
);
CREATE INDEX IF NOT EXISTS approvals_approver ON approvals(approver, status);
CREATE INDEX IF NOT EXISTS approvals_principal ON approvals(principal, status);
CREATE INDEX IF NOT EXISTS approvals_node ON approvals(node, status);
PRAGMA user_version = 37;
";

/// Version 38's tables ([`crate::embed_events`]): the embed kit's events stream,
/// which every node writes what happens on it to and reads what happened on any. Each event (its
/// `seq`, the store's; its owner; the node that wrote it; its body, sealed by the edge); each
/// owner's sessions open now (the `session.started` of each, by its session); and the marks (the
/// newest `seq` given, the newest restart's, each node's last start's, each owner's newest event
/// dropped for room).
pub(crate) const SCHEMA_V38: &str = "
CREATE TABLE IF NOT EXISTS embed_events (
  seq INTEGER PRIMARY KEY,
  owner TEXT NOT NULL,
  node TEXT NOT NULL,
  body BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS embed_events_owner ON embed_events(owner, seq);
CREATE TABLE IF NOT EXISTS embed_sessions (
  session TEXT PRIMARY KEY NOT NULL,
  owner TEXT NOT NULL,
  node TEXT NOT NULL,
  seq INTEGER NOT NULL,
  body BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS embed_sessions_owner ON embed_sessions(owner, seq);
CREATE INDEX IF NOT EXISTS embed_sessions_node ON embed_sessions(node);
CREATE TABLE IF NOT EXISTS embed_marks (
  name TEXT PRIMARY KEY NOT NULL,
  seq INTEGER NOT NULL
);
PRAGMA user_version = 38;
";

/// Version 39's table: each agent session's card, what a person's list of
/// their agents' sessions shows of it (`AgentSession`, less the agent's own name), as the node
/// that holds the session last wrote it, so that any node lists a person's agents' sessions by
/// one read of their rows. The person is the user the agent acts for (`dev` for `--dev`'s).
/// A card goes with its session's place.
pub(crate) const SCHEMA_V39: &str = "
CREATE TABLE IF NOT EXISTS agent_cards (
  handle TEXT PRIMARY KEY NOT NULL REFERENCES agent_nodes(handle) ON DELETE CASCADE,
  person TEXT NOT NULL,
  card TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_cards_person ON agent_cards(person);
PRAGMA user_version = 39;
";

/// Version 40's tables ([`crate::salsa_client`]): which node holds each client
/// target's link, and the clients' events, numbered, which every node reads in order. A link's row
/// is its node's (`link`, the link's own id, and `seq`, its `linked` event's number) and goes with
/// its client target. An event is a link made (`linked`, by its node and link), a target removed
/// or no longer a client's (`removed`), or enrolled again (`enrolled`); the old ones are pruned.
pub(crate) const SCHEMA_V40: &str = "
CREATE TABLE IF NOT EXISTS client_links (
  target TEXT PRIMARY KEY NOT NULL REFERENCES clients(target) ON DELETE CASCADE,
  node TEXT NOT NULL,
  link TEXT NOT NULL,
  seq INTEGER NOT NULL,
  since INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS client_links_node ON client_links(node);
CREATE TABLE IF NOT EXISTS client_events (
  seq INTEGER PRIMARY KEY,
  target TEXT NOT NULL,
  kind TEXT NOT NULL,
  node TEXT NOT NULL,
  link TEXT NOT NULL,
  at INTEGER NOT NULL
);
PRAGMA user_version = 40;
";

/// Version 41's tables ([`crate::nodes`]): the nodes the others gave up, one
/// row each, by name: the start it was given up in (its `started_at`), when (Unix milliseconds),
/// and by which node; a node's start deletes its own, as it is a node again. And the sessions
/// each such node held, closed `node_lost` by the node that gave it up: by session, with its
/// owner, for a page that comes back to one (kept a day).
pub(crate) const SCHEMA_V41: &str = "
CREATE TABLE IF NOT EXISTS node_losses (
  name TEXT PRIMARY KEY NOT NULL,
  started_at INTEGER NOT NULL,
  given_up_at INTEGER NOT NULL,
  by_node TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS lost_sessions (
  session TEXT PRIMARY KEY NOT NULL,
  actor TEXT NOT NULL,
  node TEXT NOT NULL,
  lost_at INTEGER NOT NULL
);
PRAGMA user_version = 41;
";

/// Version 42's changes: the targets each actor opened last, one row for
/// each target, with its newest open's `at` and `seq`, kept in the transaction of each
/// `session.opened` of kind `terminal` or `desktop` ([`Store::audit_append`]), so that recent
/// targets read a person's rows, never the audit log back. The upgrade fills it from the log, once.
/// And the index a page of one kind's targets is read by, in name order.
pub(crate) const SCHEMA_V42: &str = "
CREATE TABLE IF NOT EXISTS recent_targets (
  actor TEXT NOT NULL,
  target TEXT NOT NULL,
  at TEXT NOT NULL,
  seq INTEGER NOT NULL,
  PRIMARY KEY (actor, target)
);
CREATE INDEX IF NOT EXISTS recent_targets_actor ON recent_targets(actor, seq);
CREATE INDEX IF NOT EXISTS targets_kind ON targets(kind, name);
INSERT OR IGNORE INTO recent_targets (actor, target, at, seq)
WITH opened AS (
  SELECT seq, json_extract(entry, '$.actor') AS actor,
    json_extract(entry, '$.detail.target') AS target
  FROM audit
  WHERE json_extract(entry, '$.action') = 'session.opened'
    AND json_extract(entry, '$.detail.kind') IN ('terminal', 'desktop')),
last AS (
  SELECT actor, target, MAX(seq) AS seq FROM opened
  WHERE actor IS NOT NULL AND target IS NOT NULL GROUP BY actor, target)
SELECT last.actor, last.target, json_extract(a.entry, '$.at'), last.seq
FROM last JOIN audit a ON a.seq = last.seq;
PRAGMA user_version = 42;
";

/// Version 43's tables: an agent's `[limits]` across the nodes. Its opens in
/// progress, each a claim of one of its sessions by the node it opens on, which its sessions'
/// places (`agent_nodes`) and these count together; and its calls' bucket, in thousandths of a
/// call, as the store's clock last refilled it. A bucket untouched for a minute is full, and goes.
pub(crate) const SCHEMA_V43: &str = "
CREATE TABLE IF NOT EXISTS agent_claims (
  id TEXT PRIMARY KEY NOT NULL,
  principal TEXT NOT NULL,
  node TEXT NOT NULL,
  at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_claims_principal ON agent_claims(principal);
CREATE TABLE IF NOT EXISTS agent_buckets (
  principal TEXT PRIMARY KEY NOT NULL,
  left_milli INTEGER NOT NULL,
  at INTEGER NOT NULL
);
PRAGMA user_version = 43;
";

/// Version 44's changes: targets in a tree of folders. A folder is its path,
/// segments joined by `/` (`floor-3/east`), with its parent's path (`''` at the top), which every
/// folder but a top one has as a row too. A folder's roles are granted on every target in it and
/// in its subfolders, at any depth ([`crate::inventory`]'s may-use condition). A target is in at
/// most one folder. Tables of their own, so that `targets`' columns stay as they are.
pub(crate) const SCHEMA_V44: &str = "
CREATE TABLE IF NOT EXISTS target_groups (
  path TEXT PRIMARY KEY NOT NULL,
  parent TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS target_groups_parent ON target_groups(parent, path);
CREATE TABLE IF NOT EXISTS target_group_roles (
  path TEXT NOT NULL REFERENCES target_groups(path) ON DELETE CASCADE ON UPDATE CASCADE,
  role TEXT NOT NULL,
  PRIMARY KEY (path, role)
);
CREATE INDEX IF NOT EXISTS target_group_roles_role ON target_group_roles(role, path);
CREATE TABLE IF NOT EXISTS target_group_members (
  target TEXT PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  path TEXT NOT NULL REFERENCES target_groups(path) ON UPDATE CASCADE
);
CREATE INDEX IF NOT EXISTS target_group_members_path ON target_group_members(path, target);
PRAGMA user_version = 44;
";

/// Version 45's table (xrdp hosts): whether an rdp target's host draws without the graphics
/// pipeline (`legacy` 1) or with it (0), for the address it was seen at: a probe's finding, or a
/// lean session's open that met such a host. A lean target whose host is legacy opens full. A
/// table of its own, as version 24's is, gone with its target.
pub(crate) const SCHEMA_V45: &str = "
CREATE TABLE IF NOT EXISTS rdp_legacy (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  host TEXT NOT NULL,
  port INTEGER NOT NULL,
  legacy INTEGER NOT NULL,
  seen_at INTEGER NOT NULL
);
PRAGMA user_version = 45;
";

/// A connection to the store: `salsa.db`, or a Postgres database.
pub struct Store {
    pub(crate) conn: Connection,
    /// What an error calls it: the SQLite file's path, or the Postgres URL without its password.
    pub(crate) name: String,
    /// Who the CLIs' changes through this connection are audited as.
    pub(crate) actor: Option<String>,
    /// What [`Store::moved`] says.
    moved: Option<String>,
    /// The node whose connection this is: the rows it writes that are one node's
    /// own (an open session, a run, a sandbox target) say so. `None` for the CLIs'.
    pub(crate) node: Option<String>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("store", &self.name).finish()
    }
}

/// Unix seconds now.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub use salsa_ipc::time::{parse_rfc3339, rfc3339};

/// The Postgres a test run's stores are on, when it is on one: `SALSA_TEST_POSTGRES`, which
/// `tools/pg-scratch run` sets. Every store a test of this crate opens by its state directory is
/// then a schema of that server, named for the directory, so that each test of a store module
/// runs on both stores with nothing written for it.
#[cfg(test)]
pub(crate) fn test_postgres() -> Option<String> {
    std::env::var("SALSA_TEST_POSTGRES")
        .ok()
        .filter(|url| !url.is_empty())
}

/// Makes the SQLite database `conn` is on a store at `version`, as an older build left it: the
/// migrations up to it, and the version each writes. A test that needs the store just before a
/// migration asks for it by name: `sqlite_at(&conn, version_of("NAME") - 1)`.
#[cfg(test)]
pub(crate) fn sqlite_at(conn: &Connection, version: i64) {
    for (to, step) in (1..).zip(&MIGRATIONS[..version as usize]) {
        conn.execute_batch(step).unwrap();
        conn.execute_batch(&format!("PRAGMA user_version = {to}"))
            .unwrap();
    }
}

#[cfg(test)]
impl Store {
    /// Writes the store's version, on either store: a test that lowers a store to before a
    /// migration, having undone what it made, then sees the upgrade make it again. Ask for the
    /// version by the migration's name: `set_version(version_of("NAME") - 1)`.
    pub(crate) fn set_version(&self, version: i64) -> Result<()> {
        Ok(self.conn.execute_batch(&match self.conn.backend() {
            Backend::Sqlite => format!("PRAGMA user_version = {version}"),
            Backend::Postgres => {
                format!("UPDATE {} SET version = {version}", postgres::VERSION_TABLE)
            }
        })?)
    }
}

/// The Postgres store that a test's `state_dir` names, when the run is on Postgres: its URL and
/// schema. A directory that holds a `salsa.db` is a SQLite store on any run: an older version's
/// database that a test made by hand, to see SQLite's migrations bring it forward.
#[cfg(test)]
fn test_store(state_dir: &Path) -> Option<(String, String)> {
    if state_dir.join(DB_FILE).is_file() {
        return None;
    }
    Some((test_postgres()?, test_schema(state_dir)))
}

/// The schema of the test store that `state_dir` names.
#[cfg(test)]
fn test_schema(state_dir: &Path) -> String {
    use sha2::Digest;
    use std::os::unix::ffi::OsStrExt;
    let hash = sha2::Sha256::digest(state_dir.as_os_str().as_bytes());
    let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
    format!("t_{hex}")
}

impl Store {
    /// This connection as one that only watches for other connections' commits
    /// ([`Self::data_version`]): it waits for no lock, so that a look never blocks its caller.
    pub fn watching(self) -> Result<Self> {
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        Ok(self)
    }

    /// SQLite's `PRAGMA data_version` on this connection: it changes exactly when another
    /// connection, of this process or of any other, has committed a change since it was last
    /// asked. `None` for a store that has no such counter (Postgres).
    pub fn data_version(&self) -> Result<Option<i64>> {
        Ok(self.conn.data_version()?)
    }

    /// Runs `sql` as it is, for tests that hold locks or change rows behind the store's back.
    #[cfg(any(test, feature = "test-support"))]
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        Ok(self.conn.execute_batch(sql)?)
    }

    /// A connection of a test's own to the store that `state_dir` names, with no migration: to
    /// change rows behind the store's back as someone with the database would, or to hold its
    /// write lock.
    #[cfg(test)]
    pub(crate) fn test_connection(state_dir: &Path) -> Connection {
        match test_store(state_dir) {
            Some((url, schema)) => {
                Connection::open_postgres(&url, None, None, Some(&schema), false, BUSY_TIMEOUT)
                    .unwrap()
            }
            None => Connection::open(state_dir.join(DB_FILE)).unwrap(),
        }
    }

    /// Which store this is.
    pub fn backend(&self) -> Backend {
        self.conn.backend()
    }

    /// Whether this connection can't be used again: on Postgres, it failed, or the server closed it
    /// while it sat idle (a restart). A pool drops such a one rather than keep it, so that the next
    /// call connects anew. A SQLite file's never is.
    pub fn is_lost(&self) -> bool {
        self.conn.is_lost()
    }

    /// A group for the commits of this process's connections to this store, on SQLite
    /// ([`crate::db::CommitGroup`]): its syncs of the write-ahead log, shared. `None` on Postgres.
    pub fn commit_group(&self) -> Option<std::sync::Arc<crate::db::CommitGroup>> {
        self.conn.commit_group()
    }

    /// Joins `group`, this store's: a commit of this connection no longer syncs, and whoever
    /// holds the connection calls [`Self::settle`] before it tells anyone of a change.
    pub fn join(&mut self, group: &std::sync::Arc<crate::db::CommitGroup>) -> Result<()> {
        Ok(self.conn.join(group)?)
    }

    /// Waits until what this connection committed is on disk: at once unless it joined a group
    /// and has changed something since.
    pub fn settle(&self) -> Result<()> {
        Ok(self.conn.settle()?)
    }

    /// `f`'s reads in one read transaction: one snapshot, and on Postgres one transaction
    /// where each read alone would be one of its own,
    /// whole: a read that fails is `f`'s failure.
    pub fn in_one_read<T>(&self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let tx = self.conn.unchecked_transaction()?.whole();
        let read = f(self);
        tx.rollback()?;
        read
    }

    /// Opens `state_dir`'s store read-write ([`store_location`]: `<state_dir>/salsa.db`, creating
    /// the directory (0700) and the file (0600) as needed, unless its `store-path` names another),
    /// migrating it to [`SCHEMA_VERSION`].
    pub fn open(state_dir: &Path) -> Result<Self> {
        #[cfg(test)]
        if let Some((url, schema)) = test_store(state_dir) {
            return Self::postgres(&url, None, None, Some(&schema));
        }
        Self::open_at(&store_location(state_dir)?)
    }

    /// [`Self::open`], on SQLite whatever store the tests run on.
    #[cfg(test)]
    pub(crate) fn open_sqlite(state_dir: &Path) -> Result<Self> {
        Self::open_file(&store_file(state_dir)?)
    }

    /// Opens the store at `location` read-write, as [`Self::open_file`] or
    /// [`Self::open_postgres`] does.
    pub fn open_at(location: &Location) -> Result<Self> {
        match location {
            Location::File(path) => Self::open_file(path),
            Location::Postgres(pg) => {
                Self::postgres(&pg.url, pg.password.as_deref(), pg.ca.as_ref(), None)
            }
        }
    }

    /// [`Self::open_at`] for the node `node`'s own start: a migration is refused
    /// while another node runs on the store, as for a CLI, but not for `node`'s own row, which a
    /// node that ended unasked leaves live for a while.
    pub fn open_at_as(location: &Location, node: &str) -> Result<Self> {
        match location {
            Location::File(path) => Self::open_file_as(path, Some(node)),
            Location::Postgres(pg) => Self::postgres_as(
                &pg.url,
                pg.password.as_deref(),
                pg.ca.as_ref(),
                None,
                Some(node),
            ),
        }
    }

    /// Opens the store at `location` read-only, as [`Self::open_file_read_only`] or
    /// [`Self::open_postgres_read_only`] does: `None` when it holds no store yet.
    pub fn open_at_read_only(location: &Location) -> Result<Option<Self>> {
        match location {
            Location::File(path) => Self::open_file_read_only(path),
            Location::Postgres(pg) => {
                Self::postgres_read_only(&pg.url, pg.password.as_deref(), pg.ca.as_ref(), None)
            }
        }
    }

    /// Opens the SQLite store at `path` read-write, as [`Self::open`] opens a state directory's:
    /// its directory made (0700) and the file (0600) as needed, and migrated. `[store] path`'s
    /// store, which several nodes on one machine share.
    pub fn open_file(path: &Path) -> Result<Self> {
        Self::open_file_as(path, None)
    }

    /// [`Self::open_file`], for the node `node`'s start when it is given ([`Self::open_at_as`]).
    fn open_file_as(path: &Path, node: Option<&str>) -> Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
            && !dir.is_dir()
        {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
        }
        let path = path.to_path_buf();
        // SQLite would create the file 0644; an empty file is an empty database.
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .with_context(|| format!("creating {}", path.display()))?;
        let conn = Connection::open_sqlite(&path, Mode::ReadWrite, BUSY_TIMEOUT)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut store = Self {
            conn,
            name: path.display().to_string(),
            actor: None,
            moved: None,
            node: node.map(str::to_owned),
        };
        store.migrate_sqlite()?;
        // After the version check: a newer database's journal mode isn't ours to change.
        let mode: String = store
            .conn
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            bail!("{}: SQLite refused WAL mode ({mode})", store.name);
        }
        // A read in WAL mode: the -wal and -shm exist from here while this connection is open,
        // so a sandboxed edge never has to make them.
        store
            .conn
            .query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok(store)
    }

    /// Opens `state_dir`'s store ([`store_location`]) read-only: `None` when it doesn't exist. It never creates
    /// the file, and refuses a schema version other than [`SCHEMA_VERSION`], but for a newer one
    /// that takes it ([`takes`]).
    pub fn open_read_only(state_dir: &Path) -> Result<Option<Self>> {
        #[cfg(test)]
        if let Some((url, schema)) = test_store(state_dir) {
            return Self::postgres_read_only(&url, None, None, Some(&schema));
        }
        Self::open_at_read_only(&store_location(state_dir)?)
    }

    /// [`Self::open_read_only`], on SQLite whatever store the tests run on.
    #[cfg(test)]
    pub(crate) fn open_sqlite_read_only(state_dir: &Path) -> Result<Option<Self>> {
        Self::open_file_read_only(&store_file(state_dir)?)
    }

    /// Opens `state_dir`'s store to read it, whatever salsa made it, and moves nothing: `None` when
    /// there is none. A SQLite store at an older schema is copied into memory, and the copy brought
    /// to this schema (so nothing of it is ever on a disk); one at this schema, or a newer one that
    /// takes this salsa, is read as it is. An older one on Postgres is refused.
    pub fn open_to_read(state_dir: &Path) -> Result<Option<Self>> {
        if let Some((file, _)) = older_file(state_dir)? {
            return Self::copy_to_read(&file).map(Some);
        }
        Self::open_read_only(state_dir)
    }

    /// The SQLite store at `file`, which an older salsa made, as a copy in memory at this schema:
    /// what is written to it is gone with it.
    pub fn copy_to_read(file: &Path) -> Result<Self> {
        let conn = Connection::copy_in_memory(file, BUSY_TIMEOUT)
            .with_context(|| format!("reading {}", file.display()))?;
        migrate_from(&conn, version(&conn)?)?;
        Ok(Self {
            conn,
            name: file.display().to_string(),
            actor: None,
            moved: None,
            node: None,
        })
    }

    /// Opens the SQLite store at `path` read-only, as [`Self::open_read_only`] opens a state
    /// directory's: `None` when it doesn't exist.
    pub fn open_file_read_only(path: &Path) -> Result<Option<Self>> {
        let path = path.to_path_buf();
        if !path.is_file() {
            return Ok(None);
        }
        let conn = Connection::open_sqlite(&path, Mode::ReadOnly, BUSY_TIMEOUT)
            .with_context(|| format!("opening {}", path.display()))?;
        let store = Self {
            conn,
            name: path.display().to_string(),
            actor: None,
            moved: None,
            node: None,
        };
        match store.version()? {
            0 => Ok(None),
            _ if runs_on(&store.conn, &store.name)? => Ok(Some(store)),
            v => Err(newer(&store.name, v, v)),
        }
    }

    /// Connects read-write to the Postgres database at `url`
    /// (`postgres://USER[:PASSWORD]@HOST[:PORT]/DATABASE`; a host that starts with `/`, written
    /// `%2F`, is the directory of a Unix socket), and brings its schema to [`SCHEMA_VERSION`]:
    /// an empty database gets the whole schema, an older one the changes after its version.
    pub fn open_postgres(url: &str) -> Result<Self> {
        Self::postgres(url, None, None, None)
    }

    /// Connects read-only to the Postgres database at `url`: `None` when it holds no store yet.
    /// It changes nothing, and refuses a schema version other than [`SCHEMA_VERSION`], but for a
    /// newer one that takes it ([`takes`]).
    pub fn open_postgres_read_only(url: &str) -> Result<Option<Self>> {
        Self::postgres_read_only(url, None, None, None)
    }

    /// [`Self::open_postgres`], with the store's tables in `schema` (made when it doesn't
    /// exist) when one is given: a test's store.
    fn postgres(
        url: &str,
        password: Option<&str>,
        ca: Option<&crate::db::PostgresCa>,
        schema: Option<&str>,
    ) -> Result<Self> {
        Self::postgres_as(url, password, ca, schema, None)
    }

    /// [`Self::postgres`], for the node `node`'s start when it is given ([`Self::open_at_as`]).
    fn postgres_as(
        url: &str,
        password: Option<&str>,
        ca: Option<&crate::db::PostgresCa>,
        schema: Option<&str>,
        node: Option<&str>,
    ) -> Result<Self> {
        let name = Connection::postgres_label(url, schema);
        let conn = Connection::open_postgres(url, password, ca, schema, false, BUSY_TIMEOUT)
            .with_context(|| format!("opening {name}"))?;
        let mut store = Self {
            conn,
            name,
            actor: None,
            moved: None,
            node: node.map(str::to_owned),
        };
        store.migrate_postgres(schema)?;
        Ok(store)
    }

    fn postgres_read_only(
        url: &str,
        password: Option<&str>,
        ca: Option<&crate::db::PostgresCa>,
        schema: Option<&str>,
    ) -> Result<Option<Self>> {
        let name = Connection::postgres_label(url, schema);
        let conn = Connection::open_postgres(url, password, ca, schema, true, BUSY_TIMEOUT)
            .with_context(|| format!("opening {name}"))?;
        let store = Self {
            conn,
            name,
            actor: None,
            moved: None,
            node: None,
        };
        match store.version()? {
            0 => Ok(None),
            _ if runs_on(&store.conn, &store.name)? => Ok(Some(store)),
            v => Err(newer(&store.name, v, v)),
        }
    }

    /// What to tell the person when opening this store moved it to this schema on Postgres, which
    /// keeps no copy of it.
    pub fn moved(&self) -> Option<&str> {
        self.moved.as_deref()
    }

    /// Audits the changes made through this connection as `actor` (the CLIs: `cli:UID`):
    /// adding and removing targets, granting and revoking roles, and adding and
    /// removing principals each append their entry in the change's own transaction, so that
    /// neither exists without the other.
    pub fn audited_as(mut self, actor: String) -> Self {
        self.actor = Some(actor);
        self
    }

    /// This connection is `node`'s: an open session, a run or a sandbox target
    /// it writes is that node's.
    pub fn on_node(mut self, node: String) -> Self {
        self.node = Some(node);
        self
    }

    /// The schema version the store is at: 0 for one with no schema yet.
    pub(crate) fn version(&self) -> Result<i64> {
        version(&self.conn)
    }

    /// Brings an empty or older SQLite database to [`SCHEMA_VERSION`], in one transaction;
    /// refuses a newer one that doesn't take this build ([`runs_on`]).
    fn migrate_sqlite(&mut self) -> Result<()> {
        // A current database needs no write lock: each new connection of the edge's pool opens
        // it, and shouldn't wait behind a CLI's write.
        if runs_on(&self.conn, &self.name)? {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if runs_on(&tx, &self.name)? {
            return Ok(());
        }
        let version = version(&tx)?;
        let from = takes_from(version);
        refuse_under_older_nodes(&tx, &self.name, version, from, self.node.as_deref())?;
        migrate_from(&tx, version)?;
        set_takes_from(&tx, from)?;
        tx.commit()?;
        Ok(())
    }

    /// Brings an empty or older Postgres database to [`SCHEMA_VERSION`], in one transaction
    /// (Postgres rolls a schema change back with the rest); refuses a newer one that doesn't take
    /// this build ([`runs_on`]). `schema` is made first when it is given and doesn't exist.
    fn migrate_postgres(&mut self, schema: Option<&str>) -> Result<()> {
        if runs_on(&self.conn, &self.name)? {
            return Ok(());
        }
        // The writer lock: of several nodes that start on an empty database, one makes the schema.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(schema) = schema {
            tx.execute_batch(&format!("CREATE SCHEMA IF NOT EXISTS {schema}"))?;
        }
        if runs_on(&tx, &self.name)? {
            return Ok(());
        }
        let at = version(&tx)?;
        refuse_under_older_nodes(&tx, &self.name, at, takes_from(at), self.node.as_deref())?;
        migrate_postgres(&tx, &self.name)?;
        tx.commit()?;
        if at != 0 {
            let moved = moved_words(&self.name, at, takes_from(at));
            tracing::info!("{moved}");
            self.moved = Some(moved);
        }
        Ok(())
    }
}

/// Applies to the SQLite database `conn` is to, at `version`, each migration after it.
fn migrate_from(conn: &Connection, version: i64) -> Result<()> {
    for (to, schema) in (version + 1..).zip(&MIGRATIONS[version as usize..]) {
        conn.execute_batch(schema).context(migrating(to))?;
        // A migration's version is its place in the list: none writes its own.
        conn.execute_batch(&format!("PRAGMA user_version = {to}"))
            .context(migrating(to))?;
    }
    Ok(())
}

/// Brings the Postgres schema that `conn` (a transaction holding the writer lock) is on, empty or
/// older, to [`SCHEMA_VERSION`]; refuses a newer one that doesn't take this build. `name` is the
/// store's, for an error.
fn migrate_postgres(conn: &Connection, name: &str) -> Result<()> {
    let baseline = postgres::BASELINE_VERSION as i64;
    if runs_on(conn, name)? {
        return Ok(());
    }
    let mut at = version(conn)?;
    let from = takes_from(at);
    if at == 0 {
        conn.execute_batch(postgres::BASELINE)
            .context(migrating(1))?;
        conn.execute_batch(&format!(
            "CREATE TABLE {table} (version BIGINT NOT NULL, takes_from BIGINT); \
             INSERT INTO {table} (version) VALUES ({baseline})",
            table = postgres::VERSION_TABLE
        ))?;
        at = baseline;
    }
    if at < baseline {
        return Err(newer(name, at, at));
    }
    for (to, schema) in (at + 1..).zip(&postgres::MIGRATIONS[(at - baseline) as usize..]) {
        conn.execute_batch(schema).context(migrating(to))?;
    }
    conn.execute_batch(&format!(
        "UPDATE {} SET version = {SCHEMA_VERSION}",
        postgres::VERSION_TABLE
    ))?;
    set_takes_from(conn, from)
}

/// What a copy of a store holds ([`snapshot`]'s, or [`Held`]'s): its schema version and its audit
/// log's head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub version: i64,
    pub audit_head: (u64, crate::audit::Hash),
}

/// The version that brought the audit log ([`SCHEMA_V6`]).
const AUDITED: i64 = 6;

/// Writes a consistent copy of the SQLite store at `from` to the new file `to`:
/// SQLite's `VACUUM INTO`, which reads the store in one read
/// transaction, so what servers write meanwhile is in it whole or not at all, and nobody waits on
/// it. The store is opened read-only and changed in nothing, at whatever schema version it is
/// (a backup before an update is taken by the newer `salsa`): only one with no schema is refused.
pub fn snapshot(from: &Path, to: &Path) -> Result<Snapshot> {
    if !from.is_file() {
        bail!("there is no store at {}", from.display());
    }
    let conn = Connection::open_sqlite(from, Mode::ReadOnly, BUSY_TIMEOUT)
        .with_context(|| format!("opening {}", from.display()))?;
    if version(&conn)? == 0 {
        bail!(
            "{} holds no store yet: there is nothing to back up",
            from.display()
        );
    }
    let Some(into) = to.to_str() else {
        bail!("{} isn't a UTF-8 path", to.display());
    };
    conn.execute("VACUUM INTO ?1", crate::db::params![into])
        .with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
    drop(conn);
    let copy = Connection::open_sqlite(to, Mode::ReadOnly, BUSY_TIMEOUT)
        .with_context(|| format!("opening {}", to.display()))?;
    holds(&copy)
}

/// What the store `conn` is to holds.
fn holds(conn: &Connection) -> Result<Snapshot> {
    let version = version(conn)?;
    Ok(Snapshot {
        version,
        // None from before the audit log.
        audit_head: if version < AUDITED {
            (0, crate::audit::ZERO)
        } else {
            crate::audit::head(conn)?
        },
    })
}

/// A SQLite store held still: until this is dropped its file is the whole store, and no byte of it
/// changes, so a plain read of [`Self::file`] is a copy of it.
pub struct Held {
    // Before `file`: closing any of this process's descriptors of a SQLite file drops the locks its
    // connections hold on it (POSIX's rule), so the connection goes first.
    _conn: Connection,
    pub file: std::fs::File,
    pub snapshot: Snapshot,
}

/// How long [`hold`] waits for others to close the store.
const HOLD_WAIT: Duration = Duration::from_secs(1);

/// Holds the SQLite store at `path` still, when nobody else has it open: it is locked for this
/// connection alone, then what its write-ahead log has is moved into the file and synced, and the
/// log emptied. `None` when another connection has it open, a node or a command: that one's writes
/// would wait for as long as this holds it, so [`snapshot`] copies such a store.
pub fn hold(path: &Path) -> Result<Option<Held>> {
    let locking = || format!("locking {}", path.display());
    let conn = Connection::open_sqlite(path, Mode::ReadWrite, HOLD_WAIT)
        .with_context(|| format!("opening {}", path.display()))?;
    // Before the file is first read: every connection to a store in WAL mode holds a shared lock on
    // it while it is open, and with this pragma SQLite asks for the exclusive one, and keeps it.
    conn.query_row("PRAGMA locking_mode = EXCLUSIVE", [], |_| Ok(()))
        .with_context(locking)?;
    match conn.execute_batch("BEGIN EXCLUSIVE; COMMIT") {
        Err(e) if e.kind() == ErrorKind::Busy => return Ok(None),
        locked => locked.with_context(locking)?,
    }
    // (busy, …): 0 once the log is in the file and empty.
    let busy: i64 = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .with_context(|| format!("emptying the write-ahead log of {}", path.display()))?;
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    let left = match std::fs::metadata(&log) {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e).context("reading the write-ahead log's size"),
    };
    if busy != 0 || left != 0 {
        return Ok(None);
    }
    let snapshot = holds(&conn)?;
    let file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(Some(Held {
        _conn: conn,
        file,
        snapshot,
    }))
}

/// The SQLite store of `state_dir` that an older salsa made, and its schema version: opened to
/// write, it moves to [`SCHEMA_VERSION`]. `None` for one at that schema or a newer one, one with no
/// schema yet, none, and one on Postgres.
pub fn older_file(state_dir: &Path) -> Result<Option<(std::path::PathBuf, i64)>> {
    let location = store_location(state_dir)?;
    let Location::File(file) = &location else {
        return Ok(None);
    };
    Ok(older_at(&location)?.map(|version| (file.clone(), version)))
}

/// The schema version of the store at `location` when an older salsa made it: opened to write, it
/// moves to [`SCHEMA_VERSION`]. `None` for one at that schema or a newer one, one with no schema
/// yet, and none.
pub fn older_at(location: &Location) -> Result<Option<i64>> {
    let version = match location {
        Location::File(file) if !file.is_file() => return Ok(None),
        Location::File(file) => file_version(file)?,
        Location::Postgres(pg) => version(
            &Connection::open_postgres(
                &pg.url,
                pg.password.as_deref(),
                pg.ca.as_ref(),
                None,
                true,
                BUSY_TIMEOUT,
            )
            .with_context(|| format!("opening {}", location.label()))?,
        )?,
    };
    Ok((1..SCHEMA_VERSION).contains(&version).then_some(version))
}

/// The schema version of the SQLite store at `path`, read-only and at any version: 0 with no
/// schema yet.
pub fn file_version(path: &Path) -> Result<i64> {
    let conn = Connection::open_sqlite(path, Mode::ReadOnly, BUSY_TIMEOUT)
        .with_context(|| format!("opening {}", path.display()))?;
    version(&conn)
}

/// The schema version of the store `conn` is to (a transaction's, too): 0 with no schema yet.
fn version(conn: &Connection) -> Result<i64> {
    match conn.backend() {
        Backend::Sqlite => Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?),
        Backend::Postgres => {
            let table = postgres::VERSION_TABLE;
            let made: bool = conn.query_row(
                &format!("SELECT to_regclass('{table}') IS NOT NULL"),
                [],
                |r| r.get(0),
            )?;
            if !made {
                return Ok(0);
            }
            Ok(conn.query_row(&format!("SELECT version FROM {table}"), [], |r| r.get(0))?)
        }
    }
}

/// The schema versions whose salsa runs on the store `conn` is to, as (oldest, its own): the
/// version it was at before the upgrade that brought it to its own, kept beside it ([`takes_from`]:
/// SQLite's `PRAGMA application_id`, Postgres's `salsa_schema.takes_from`), or its own alone
/// when none is kept (a store an older salsa made or moved).
pub(crate) fn takes(conn: &Connection) -> Result<(i64, i64)> {
    let at = version(conn)?;
    let from: i64 = match conn.backend() {
        Backend::Sqlite => conn.query_row("PRAGMA application_id", [], |r| r.get(0))?,
        Backend::Postgres => {
            let kept: bool = conn.query_row(
                "SELECT count(*) > 0 FROM information_schema.columns \
                 WHERE table_schema = current_schema() AND table_name = ?1 \
                   AND column_name = 'takes_from'",
                [postgres::VERSION_TABLE],
                |r| r.get(0),
            )?;
            if kept {
                conn.query_row(
                    &format!(
                        "SELECT COALESCE(takes_from, 0) FROM {}",
                        postgres::VERSION_TABLE
                    ),
                    [],
                    |r| r.get(0),
                )?
            } else {
                0
            }
        }
    };
    Ok((if (1..=at).contains(&from) { from } else { at }, at))
}

/// Keeps beside the store `conn` is to the oldest schema version whose salsa runs on it
/// ([`takes`]), in the transaction that migrated it.
fn set_takes_from(conn: &Connection, from: i64) -> Result<()> {
    Ok(conn.execute_batch(&match conn.backend() {
        Backend::Sqlite => format!("PRAGMA application_id = {from}"),
        Backend::Postgres => format!(
            "ALTER TABLE {table} ADD COLUMN IF NOT EXISTS takes_from BIGINT; \
             UPDATE {table} SET takes_from = {from}",
            table = postgres::VERSION_TABLE
        ),
    })?)
}

/// Whether this build runs on the store `conn` is to as it is: it is at [`SCHEMA_VERSION`], or
/// newer and takes this build's version ([`takes`]: the newer salsa of an upgrade under way moved
/// it). A newer one that doesn't is refused, saying which versions it takes. `false`: it is older
/// (or empty), and this build migrates it first.
fn runs_on(conn: &Connection, name: &str) -> Result<bool> {
    let at = version(conn)?;
    if at < SCHEMA_VERSION {
        return Ok(false);
    }
    if at > SCHEMA_VERSION {
        let (from, at) = takes(conn)?;
        if from > SCHEMA_VERSION {
            return Err(newer(name, at, from));
        }
    }
    Ok(true)
}

/// Refuses to bring the store `store`, at version `at`, to [`SCHEMA_VERSION`] while a node other
/// than `me` runs on it with a salsa that the store would no longer take, older than `from`
/// ([`takes_from`]): its build reads what the store would no longer have. The nodes of the version
/// before the upgrade run on beside the upgraded ones; one older than that must be upgraded (or
/// stopped) first. A store from before the nodes' table has no node to ask about.
pub(crate) fn refuse_under_older_nodes(
    conn: &Connection,
    store: &str,
    at: i64,
    from: i64,
    me: Option<&str>,
) -> Result<()> {
    let made: bool = match conn.backend() {
        Backend::Sqlite => conn.query_row(
            "SELECT count(*) > 0 FROM sqlite_schema WHERE type = 'table' AND name = 'nodes'",
            [],
            |r| r.get(0),
        )?,
        Backend::Postgres => {
            conn.query_row("SELECT to_regclass('nodes') IS NOT NULL", [], |r| r.get(0))?
        }
    };
    if at == 0 || !made {
        return Ok(());
    }
    let since = crate::nodes::clock_ms(conn)? - crate::nodes::GONE_AFTER.as_millis() as i64;
    let older: Vec<String> = conn
        .prepare(
            "SELECT name, address, schema_version FROM nodes \
             WHERE stopped_at = 0 AND seen_at >= ?1 AND schema_version < ?2 ORDER BY name",
        )?
        .query_map(crate::db::params![since, from], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<crate::db::Result<Vec<_>>>()?
        .into_iter()
        .filter(|(name, ..)| Some(name.as_str()) != me)
        .map(|(name, address, v)| format!("{name} at {address}, schema version {v}"))
        .collect();
    if older.is_empty() {
        return Ok(());
    }
    bail!(
        "{store} is at schema version {at}, and this salsa's is {SCHEMA_VERSION}: brought to it, \
         the store would take {}, and these nodes run on it with an older one ({}). Upgrade them \
         to {} first, or stop them (the operator's guide, \"Upgrading a cluster\")",
        versions(from, SCHEMA_VERSION),
        older.join("; "),
        if from == at {
            format!("schema version {at}'s salsa or a later one")
        } else {
            format!("a salsa of schema version {from} or later")
        },
    )
}

/// The salsa of schema versions `from` to `to`, said.
pub(crate) fn versions(from: i64, to: i64) -> String {
    if from == to {
        format!("the salsa of schema version {to} alone")
    } else {
        format!("the salsa of schema versions {from} to {to}")
    }
}

/// What a migration's failure says it was doing.
fn migrating(to: i64) -> String {
    if to == 1 {
        "creating the store's tables".to_owned()
    } else {
        format!("migrating the store to version {to}")
    }
}

/// What the refusal of a store that a newer salsa moved says to do.
/// On a cluster the other nodes run on the store, so going back is no answer there: this node
/// is upgraded to their release (the operator's guide, "Upgrading a cluster").
const MOVED: &str = ": a newer salsa moved it, and this one can't run on it. Run a salsa the store \
                     takes: on a cluster, the release the other nodes run (the operator's guide, \
                     \"Upgrading a cluster\"); on one server, that salsa again, or restore the \
                     backup taken before the update (\"Going back\"): before-update/ in the state directory \
                     holds the one Salsa kept";

/// What a reading says of a store that an older salsa made, which it moves nothing of.
const OLDER: &str = ": an older salsa made it, and reading it doesn't move it. salsa serve of this \
                     version does, as it starts; until then, read it with the salsa that runs on it";

/// The refusal of a database with a schema version this build doesn't know. One a newer salsa
/// moved (an update gone back from), which takes the salsa of schema versions `from` to `version`
/// alone, says so and what to do.
fn newer(store: &str, version: i64, from: i64) -> anyhow::Error {
    if version <= SCHEMA_VERSION {
        return anyhow::anyhow!(
            "{store} has schema version {version}; this salsa knows {SCHEMA_VERSION}{OLDER}"
        );
    }
    anyhow::anyhow!(
        "{store} has schema version {version}; this salsa knows {SCHEMA_VERSION}, and the store \
         takes {}{MOVED}",
        versions(from, version)
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A version 1 database in `dir`, as the salsa of its time made it, with a row in every table.
    fn make_v1(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(DB_FILE);
        let conn = Connection::open(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO targets VALUES ('old-ssh', 'ssh', '127.0.0.1', 22, 'u', '/k', \
               'SHA256:x', 10, '/usr/bin/sudo', 'deny', '[]', 'cli', 1, 1);
             INSERT INTO target_roles VALUES ('old-ssh', 'ops');
             INSERT INTO users VALUES ('u-1', 'https://idp.example', 's', 'old@example.test', 1, \
               NULL, 1, 1);
             INSERT INTO role_grants VALUES ('old@example.test', 'ops', 1);
             INSERT INTO login_sessions VALUES (zeroblob(32), 'u-1', 'oidc', 1, 4102444800);",
        )
        .unwrap();
    }

    /// The store's tables at `SCHEMA_VERSION`, sorted: the one copy of the list.
    /// `store_creates_and_migrates_schema` compares SQLite's with it, and the Postgres tests
    /// (`schema_is_the_same_on_both_stores`, `a_store_opens_on_a_postgres_database_by_its_url`)
    /// count theirs by it, Postgres's with its version's table.
    const TABLES: &[&str] = &[
        "access_changes",
        "agent_buckets",
        "agent_cards",
        "agent_claims",
        "agent_nodes",
        "approvals",
        "audit",
        "audit_keys",
        "chat_links",
        "client_builds",
        "client_events",
        "client_key_enrolments",
        "client_keys",
        "client_links",
        "client_shells",
        "client_updates",
        "clients",
        "connector_tokens",
        "disabled_users",
        "embed_events",
        "embed_marks",
        "embed_sessions",
        "field_templates",
        "first_run",
        "guacamole_json_blobs",
        "guacamole_json_joins",
        "guacamole_json_sign_ins",
        "guacamole_json_spent",
        "guacamole_json_target_uses",
        "guacamole_json_targets",
        "held",
        "instance",
        "instance_files",
        "invitations",
        "job_withheld",
        "jobs",
        "join_tokens",
        "kills",
        "leases",
        "login_session_addresses",
        "login_sessions",
        "lost_sessions",
        "mail_server",
        "node_drains",
        "node_keys",
        "node_losses",
        "node_urls",
        "nodes",
        "oauth_clients",
        "oauth_grants",
        "oauth_refresh_tokens",
        "open_sessions",
        "passkeys",
        "policies",
        "preferences",
        "principal_roles",
        "provider_cas",
        "provider_roles",
        "providers",
        "push_subscriptions",
        "rdp_desks",
        "rdp_legacy",
        "rdp_readiness",
        "recent_targets",
        "recording_names",
        "recordings",
        "removed_nodes",
        "role_grants",
        "run_events",
        "run_heads",
        "run_keys",
        "runs",
        "sandbox_nodes",
        "service_principals",
        "session_nodes",
        "siem_cursor",
        "signing_keys",
        "skill_roles",
        "skill_versions",
        "skills",
        "speech",
        "spent_once",
        "target_clipboard",
        "target_files",
        "target_group_members",
        "target_group_roles",
        "target_groups",
        "target_rdp_audio_off",
        "target_rdp_class",
        "target_rdp_session_hosts",
        "target_renames",
        "target_roles",
        "targets",
        "teams_links",
        "users",
        "vault_entries",
    ];

    /// A migration takes no number of its own: those after [`NUMBERED`] write no version, on
    /// either store, and the runner writes each one's place in the list. A store at the version
    /// just before one, asked for by its name, is brought to it and past.
    #[test]
    fn a_migration_s_version_is_its_place_in_the_list() {
        for (i, step) in MIGRATIONS.iter().enumerate() {
            let to = i + 1;
            if i < NUMBERED {
                assert!(
                    step.trim_end()
                        .ends_with(&format!("PRAGMA user_version = {to};")),
                    "SCHEMA_V{to} ends by writing its own version"
                );
            } else {
                assert!(step.starts_with("-- migration "), "{to}: {step:.60}");
                assert!(!step.contains("user_version"), "{to} writes a version");
                let name = step["-- migration ".len()..].lines().next().unwrap();
                assert_eq!(version_of(name), to as i64);
                let pg = postgres::MIGRATIONS[i - postgres::BASELINE_VERSION];
                assert!(
                    pg.starts_with(&format!("-- migration {name}\n")),
                    "{to}: {pg:.60}"
                );
                assert!(
                    !pg.contains(postgres::VERSION_TABLE),
                    "{name}'s Postgres half writes a version"
                );
            }
        }
        assert_eq!(version_of("recordings"), 46);
        let unknown = std::panic::catch_unwind(|| version_of("no-such-migration"));
        assert!(unknown.is_err());

        let dir = tempfile::tempdir().unwrap();
        let before = dir.path().join("before");
        std::fs::create_dir_all(&before).unwrap();
        {
            let conn = Connection::open(before.join(DB_FILE)).unwrap();
            sqlite_at(&conn, version_of("recordings") - 1);
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, version_of("recordings") - 1);
            let made: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'recordings'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(made, 0);
        }
        let store = Store::open(&before).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let rows: i64 = store
            .conn
            .query_row("SELECT count(*) FROM recordings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);

        // Lowered to before it again, on whichever store the run is on, it is made again.
        let lowered = dir.path().join("lowered");
        let store = Store::open(&lowered).unwrap();
        store.execute_batch("DROP TABLE recordings").unwrap();
        store.set_version(version_of("recordings") - 1).unwrap();
        assert_eq!(store.version().unwrap(), version_of("recordings") - 1);
        drop(store);
        let store = Store::open(&lowered).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        // On Postgres, which keeps no copy, the move is said, once; a new store's making isn't.
        let was = format!(
            "moved from schema version {} to",
            version_of("recordings") - 1
        );
        assert_eq!(
            store.moved().is_some_and(|m| m.contains(&was)),
            store.backend() == Backend::Postgres,
            "{:?}",
            store.moved()
        );
        assert_eq!(Store::open(&lowered).unwrap().moved(), None);
        assert_eq!(Store::open(&dir.path().join("new")).unwrap().moved(), None);
        let rows: i64 = store
            .conn
            .query_row("SELECT count(*) FROM recordings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    /// A move on Postgres names the way back: the older salsa, or the dump when that one can't run.
    #[test]
    fn a_move_on_postgres_says_how_to_go_back() {
        let stays = moved_words("the store", 68, 68);
        assert!(
            stays.contains("the salsa of version 68 still runs on it"),
            "{stays}"
        );
        let gone = moved_words("the store", 68, 69);
        assert!(gone.contains("restore the dump taken before"), "{gone}");
    }

    /// A store an older salsa made is read as this schema has it, a server's committed writes in it
    /// and the one under way not, and is left at its version, byte for byte; one at this schema is
    /// read where it is.
    #[test]
    fn a_store_an_older_salsa_made_is_read_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(DB_FILE);
        let old = version_of("rdp_desks") - 1;
        let server = Connection::open(&file).unwrap();
        sqlite_at(&server, old);
        server
            .execute_batch(
                "PRAGMA journal_mode = WAL; \
                 INSERT INTO role_grants (email, role, created_at) VALUES ('a@example.com', 'ops', 1); \
                 BEGIN IMMEDIATE; \
                 INSERT INTO role_grants (email, role, created_at) VALUES ('b@example.com', 'ops', 1);",
            )
            .unwrap();
        let bytes = || {
            let wal = std::fs::read(dir.path().join("salsa.db-wal")).unwrap();
            (std::fs::read(&file).unwrap(), wal)
        };
        let before = bytes();
        assert_eq!(older_file(dir.path()).unwrap(), Some((file.clone(), old)));
        let read = Store::open_to_read(dir.path()).unwrap().unwrap();
        assert_eq!(read.version().unwrap(), SCHEMA_VERSION);
        let grants = read.list_grants().unwrap();
        assert_eq!(grants.len(), 1, "{grants:?}");
        assert!(bytes() == before, "reading it changed the store");
        server.execute_batch("COMMIT").unwrap();
        assert_eq!(file_version(&file).unwrap(), old);

        // At this schema: read where it is, so a later write shows.
        drop(Store::open_file(&file).unwrap());
        assert_eq!(older_file(dir.path()).unwrap(), None);
        let read = Store::open_to_read(dir.path()).unwrap().unwrap();
        server
            .execute_batch("DELETE FROM role_grants WHERE email = 'a@example.com'")
            .unwrap();
        assert_eq!(read.list_grants().unwrap().len(), 1);
        assert!(
            Store::open_to_read(&dir.path().join("none"))
                .unwrap()
                .is_none()
        );
    }

    /// A store an upgrade moves takes the salsa of the version it was
    /// at, so the nodes not yet upgraded run on; one that only adds keeps it there, and one that
    /// removes what an older salsa reads raises it to the version it names. An empty store takes
    /// this salsa's alone, and so does one brought across a migration from before the rule.
    #[test]
    fn a_store_an_upgrade_moves_takes_the_salsa_of_the_version_before() {
        let m = SCHEMA_VERSION;
        // Three migrations to come, from m - 3: two that add, and one that removes what no salsa
        // since m - 2 reads.
        let mut breaks = vec![0; m as usize];
        assert_eq!(takes_from_after(m - 3, breaks.clone()), m - 3);
        breaks[m as usize - 2] = m - 2;
        assert_eq!(takes_from_after(m - 3, breaks.clone()), m - 2);
        assert_eq!(takes_from_after(m - 1, breaks.clone()), m - 1);
        assert_eq!(takes_from_after(0, breaks), m);

        // How a migration says what it removes.
        let rolling = version_of(ROLLING_AFTER);
        let since = format!("{}{ROLLING_AFTER}{}", REMOVES.0, REMOVES.1);
        let removes = format!("-- migration x\n{since}\nDROP TABLE t;\n");
        assert_eq!(breaks_below(rolling + 1, &removes), rolling);
        assert_eq!(
            breaks_below(rolling + 1, "-- migration x\nCREATE TABLE t (a);\n"),
            0
        );
        assert_eq!(
            breaks_below(rolling, "-- migration x\nCREATE TABLE t (a);\n"),
            rolling
        );
        // Each of this build's that says so names an earlier migration.
        for (to, sql) in (1..).zip(MIGRATIONS) {
            assert!(breaks_below(to, sql) <= to, "migration {to}");
        }

        // A new store takes this salsa's alone; one an upgrade moved from before the rule, too.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_sqlite(dir.path()).unwrap();
        assert_eq!(takes(&store.conn).unwrap(), (m, m));
        store.set_version(m - 1).unwrap();
        store
            .conn
            .execute_batch("PRAGMA application_id = 0")
            .unwrap();
        assert_eq!(takes(&store.conn).unwrap(), (m - 1, m - 1));
        drop(store);
        let store = Store::open_sqlite(dir.path()).unwrap();
        let (from, at) = takes(&store.conn).unwrap();
        assert_eq!(at, m);
        if m <= rolling {
            assert_eq!(from, m);
        } else {
            assert!((m - 1..=m).contains(&from), "{from}");
        }

        // A store one version on that takes this salsa's: read-write and read-only run on it as it
        // is, and change nothing.
        store
            .conn
            .execute_batch(&format!(
                "PRAGMA user_version = {}; PRAGMA application_id = {m}",
                m + 1
            ))
            .unwrap();
        drop(store);
        let store = Store::open_sqlite(dir.path()).unwrap();
        assert_eq!(takes(&store.conn).unwrap(), (m, m + 1));
        assert!(Store::open_sqlite_read_only(dir.path()).unwrap().is_some());
        drop(store);
        assert_eq!(file_version(&dir.path().join(DB_FILE)).unwrap(), m + 1);
    }

    #[test]
    fn store_creates_and_migrates_schema() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("a/state");

        // A read-only open never creates the file, or the directory.
        assert!(Store::open_sqlite_read_only(&state).unwrap().is_none());
        assert!(!state.exists());

        // An empty state: the directory 0700, the file 0600, version 1's tables, then each later
        // version's changes.
        let store = Store::open_sqlite(&state).unwrap();
        assert_eq!(mode(&state), 0o700);
        assert_eq!(mode(&state.join(DB_FILE)), 0o600);
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let tables: Vec<String> = store
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        assert_eq!(tables, TABLES);
        let indexes: Vec<String> = store
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        assert_eq!(
            indexes,
            [
                "agent_cards_person",
                "agent_claims_principal",
                "agent_nodes_open_key",
                "agent_nodes_principal",
                "approvals_approver",
                "approvals_node",
                "approvals_principal",
                "audit_keys_action",
                "audit_keys_at_max",
                "audit_keys_family",
                "audit_keys_subject",
                "audit_keys_who",
                "client_key_enrolments_waiting",
                "client_keys_made",
                "client_links_node",
                "connector_tokens_user",
                "embed_events_owner",
                "embed_sessions_node",
                "embed_sessions_owner",
                "guacamole_json_sign_ins_expires",
                "guacamole_json_spent_expires",
                "guacamole_json_target_uses_join",
                "guacamole_json_target_uses_sign_in",
                "guacamole_json_targets_sign_in",
                "jobs_created",
                "jobs_owner",
                "kills_principal",
                "oauth_refresh_tokens_grant",
                "passkeys_user",
                "principal_roles_role",
                "push_subscriptions_principal",
                "recent_targets_actor",
                "recordings_actor",
                "recordings_embed_user",
                "recordings_kind",
                "recordings_node",
                "recordings_owner",
                "recordings_principal",
                "recordings_started",
                "recordings_target",
                "role_grants_role",
                "role_grants_role_email",
                "run_keys_run",
                "runs_ended",
                "runs_owner",
                "runs_state",
                "target_group_members_path",
                "target_group_roles_role",
                "target_groups_parent",
                "target_roles_role",
                "targets_kind",
                "users_created",
                "users_passkey_handle",
                "vault_entries_seq"
            ]
        );
        let columns = |table: &str| -> Vec<String> {
            store
                .conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap()
        };
        assert_eq!(
            columns("targets"),
            [
                "name",
                "kind",
                "host",
                "port",
                "user",
                "host_key_sha256",
                "max_sessions",
                "sudo_path",
                "osc52",
                "osc8_schemes",
                "source",
                "created_at",
                "updated_at",
                "host_ca",
                "password_ref",
                "tags",
                "clipboard",
                "clipboard_max_bytes",
                "rdp_auth",
                "rdp_kdc",
                "rdp_kdc_cert_sha256",
                "rdp_realm",
                "rdp_spn_host",
                "rdp_credentials",
                "rdp_logon",
                "ws_url",
                "ws_headers",
                "ws_cert_sha256",
                "owner",
                "expires_at"
            ]
        );
        assert_eq!(
            columns("policies"),
            ["version", "sha256", "text", "set_at", "set_by"]
        );
        assert_eq!(
            columns("kills"),
            [
                "seq",
                "principal",
                "action",
                "at",
                "by",
                "reason",
                "done_at",
                "outcome"
            ]
        );
        assert_eq!(columns("target_roles"), ["target", "role"]);
        assert_eq!(
            columns("users"),
            [
                "id",
                "issuer",
                "subject",
                "email",
                "email_verified",
                "name",
                "created_at",
                "last_login_at",
                "passkey_handle"
            ]
        );
        assert_eq!(
            columns("passkeys"),
            [
                "id",
                "user_id",
                "credential_id",
                "passkey",
                "created_at",
                "last_used_at"
            ]
        );
        assert_eq!(columns("role_grants"), ["email", "role", "created_at"]);
        assert_eq!(
            columns("service_principals"),
            ["id", "name", "jwk", "jkt", "created_at"]
        );
        assert_eq!(columns("principal_roles"), ["principal", "role"]);
        assert_eq!(columns("audit"), ["seq", "entry", "hash"]);
        assert_eq!(
            columns("oauth_clients"),
            [
                "id",
                "client_id",
                "kind",
                "name",
                "redirect_uris",
                "refresh",
                "created_at",
                "updated_at"
            ]
        );
        assert_eq!(
            columns("oauth_grants"),
            [
                "id",
                "user_id",
                "client",
                "assurance",
                "created_at",
                "last_used_at",
                "targets"
            ]
        );
        assert_eq!(
            columns("connector_tokens"),
            [
                "id",
                "token_sha256",
                "user_id",
                "name",
                "audience",
                "tools",
                "targets",
                "created_at",
                "expires_at",
                "last_used_at"
            ]
        );
        assert_eq!(
            columns("jobs"),
            ["job", "target", "owner", "run", "created_at"]
        );
        assert_eq!(
            columns("oauth_refresh_tokens"),
            [
                "token_sha256",
                "grant_id",
                "assurance",
                "created_at",
                "expires_at",
                "used_at"
            ]
        );
        assert_eq!(
            columns("login_sessions"),
            [
                "token_sha256",
                "user_id",
                "method",
                "created_at",
                "expires_at"
            ]
        );
        let journal: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        let fk: i64 = store
            .conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
        for side in ["-wal", "-shm"] {
            let p = state.join(format!("{DB_FILE}{side}"));
            if p.exists() {
                assert_eq!(mode(&p), 0o600, "{side}");
            }
        }
        // Opening again keeps the tables; a read-only open works.
        drop(store);
        assert_eq!(
            Store::open_sqlite(&state).unwrap().version().unwrap(),
            SCHEMA_VERSION
        );
        let ro = Store::open_sqlite_read_only(&state).unwrap().unwrap();
        assert!(
            ro.conn.execute("DELETE FROM targets", []).is_err(),
            "a read-only store can't write"
        );

        // A higher version is refused, read-write and read-only, when it doesn't take this
        // salsa's (a newer salsa moved it from its own).
        let newer = dir.path().join("newer");
        let store = Store::open_sqlite(&newer).unwrap();
        store
            .conn
            .execute_batch(&format!(
                "PRAGMA user_version = {0}; PRAGMA application_id = {0}",
                SCHEMA_VERSION + 1
            ))
            .unwrap();
        drop(store);
        let want = format!(
            "{} has schema version {}; this salsa knows {SCHEMA_VERSION}, and the store takes the \
             salsa of schema version {} alone{MOVED}",
            newer.join(DB_FILE).display(),
            SCHEMA_VERSION + 1,
            SCHEMA_VERSION + 1
        );
        assert_eq!(
            format!("{:#}", Store::open_sqlite(&newer).unwrap_err()),
            want
        );
        assert_eq!(
            format!("{:#}", Store::open_sqlite_read_only(&newer).unwrap_err()),
            want
        );

        // Two versions on, too: a store that takes the salsa of the version before its own.
        let ten = dir.path().join("ten");
        Store::open_sqlite(&ten)
            .unwrap()
            .conn
            .execute_batch(&format!(
                "PRAGMA user_version = {}; PRAGMA application_id = {}",
                SCHEMA_VERSION + 2,
                SCHEMA_VERSION + 1
            ))
            .unwrap();
        let want = format!(
            "{} has schema version {}; this salsa knows {SCHEMA_VERSION}, and the store takes the \
             salsa of schema versions {} to {}{MOVED}",
            ten.join(DB_FILE).display(),
            SCHEMA_VERSION + 2,
            SCHEMA_VERSION + 1,
            SCHEMA_VERSION + 2
        );
        assert_eq!(format!("{:#}", Store::open_sqlite(&ten).unwrap_err()), want);
        assert_eq!(
            format!("{:#}", Store::open_sqlite_read_only(&ten).unwrap_err()),
            want
        );

        // A version 1 database, as its salsa made it, with a row in every table: migrated, every
        // row kept. A read-only open refuses it until then.
        let v1 = dir.path().join("v1");
        make_v1(&v1);
        assert_eq!(
            format!("{:#}", Store::open_sqlite_read_only(&v1).unwrap_err()),
            format!(
                "{} has schema version 1; this salsa knows {SCHEMA_VERSION}{OLDER}",
                v1.join(DB_FILE).display()
            )
        );
        let store = Store::open_sqlite(&v1).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        assert_eq!(mode(&v1.join(DB_FILE)), 0o600);
        for (table, n) in [
            ("targets", 1),
            ("target_roles", 1),
            ("users", 1),
            ("role_grants", 1),
            ("login_sessions", 1),
            ("passkeys", 0),
            ("service_principals", 0),
            ("principal_roles", 0),
            ("audit", 0),
            ("oauth_clients", 0),
            ("oauth_grants", 0),
            ("oauth_refresh_tokens", 0),
            ("connector_tokens", 0),
            ("jobs", 0),
            ("policies", 0),
            ("kills", 0),
            ("preferences", 0),
            ("disabled_users", 0),
            ("first_run", 0),
        ] {
            let count: i64 = store
                .conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, n, "{table}");
        }
        let (email, handle): (String, Option<Vec<u8>>) = store
            .conn
            .query_row("SELECT email, passkey_handle FROM users", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((email.as_str(), handle), ("old@example.test", None));
        // The target keeps its pin, loses its key file, names no password and has no tags.
        let trust: (String, String, String, String) = store
            .conn
            .query_row(
                "SELECT host_key_sha256, host_ca, password_ref, tags FROM targets",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            trust,
            ("SHA256:x".into(), String::new(), String::new(), "[]".into())
        );
        drop(store);
        assert!(Store::open_sqlite_read_only(&v1).unwrap().is_some());

        // A version 3 database, as its salsa made it: versions 4 and 5 keep its rows, pins, roles
        // and principals.
        let v3 = dir.path().join("v3");
        make_v1(&v3);
        {
            let conn = Connection::open(v3.join(DB_FILE)).unwrap();
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute_batch(SCHEMA_V3).unwrap();
            conn.execute_batch(
                "INSERT INTO target_roles VALUES ('old-ssh', 'lab');
                 INSERT INTO service_principals VALUES ('sp-1', 'ci', '{}', 'jkt', 1);
                 INSERT INTO principal_roles VALUES ('sp-1', 'ops');",
            )
            .unwrap();
        }
        let store = Store::open_sqlite(&v3).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let roles: Vec<(String, String)> = store
            .conn
            .prepare("SELECT target, role FROM target_roles ORDER BY role")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        assert_eq!(
            roles,
            [
                ("old-ssh".to_owned(), "lab".to_owned()),
                ("old-ssh".to_owned(), "ops".to_owned())
            ]
        );
        let kept: (String, String, i64) = store
            .conn
            .query_row(
                "SELECT host_key_sha256, host_ca, \
                   (SELECT count(*) FROM principal_roles) FROM targets",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, ("SHA256:x".into(), String::new(), 1));
        drop(store);

        // A version 4 database, as its salsa made it: version 5 adds password_ref, empty, and
        // version 6 the audit table.
        let v4 = dir.path().join("v4");
        make_v1(&v4);
        {
            let conn = Connection::open(v4.join(DB_FILE)).unwrap();
            for step in [SCHEMA_V2, SCHEMA_V3, SCHEMA_V4] {
                conn.execute_batch(step).unwrap();
            }
            conn.execute_batch(
                "UPDATE targets SET host_key_sha256 = '', host_ca = 'ssh-ed25519 AAAA'",
            )
            .unwrap();
        }
        let store = Store::open_sqlite(&v4).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let kept: (String, String, String) = store
            .conn
            .query_row(
                "SELECT host_key_sha256, host_ca, password_ref FROM targets",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            kept,
            (String::new(), "ssh-ed25519 AAAA".into(), String::new())
        );
        drop(store);

        // A version 5 database, as its salsa made it: version 6 adds the audit table, empty, and
        // keeps the targets.
        let v5 = dir.path().join("v5");
        make_v1(&v5);
        {
            let conn = Connection::open(v5.join(DB_FILE)).unwrap();
            for step in [SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5] {
                conn.execute_batch(step).unwrap();
            }
        }
        let store = Store::open_sqlite(&v5).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let (targets, entries): (i64, i64) = store
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM targets), (SELECT count(*) FROM audit)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((targets, entries), (1, 0));
        drop(store);

        // A version 6 database, as its salsa made it, with an audit entry: version 7 adds the
        // OAuth tables, empty, and keeps the rest.
        let v6 = dir.path().join("v6");
        make_v1(&v6);
        {
            let conn = Connection::open(v6.join(DB_FILE)).unwrap();
            for step in [SCHEMA_V2, SCHEMA_V3, SCHEMA_V4, SCHEMA_V5, SCHEMA_V6] {
                conn.execute_batch(step).unwrap();
            }
            conn.execute_batch("INSERT INTO audit VALUES (1, '{}', zeroblob(32))")
                .unwrap();
        }
        let store = Store::open_sqlite(&v6).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let counts: (i64, i64, i64, i64, i64) = store
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM targets), (SELECT count(*) FROM audit), \
                   (SELECT count(*) FROM oauth_clients), (SELECT count(*) FROM oauth_grants), \
                   (SELECT count(*) FROM oauth_refresh_tokens)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 1, 0, 0, 0));
        drop(store);

        // The migration is one transaction: when a step fails, nothing of versions 2 and 3 stays.
        let broken = dir.path().join("broken");
        make_v1(&broken);
        Connection::open(broken.join(DB_FILE))
            .unwrap()
            .execute_batch("CREATE TABLE passkeys (x)")
            .unwrap();
        assert!(Store::open_sqlite(&broken).is_err());
        let conn = Connection::open(broken.join(DB_FILE)).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        let handle_columns: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('users') WHERE name = 'passkey_handle'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(handle_columns, 0, "the ALTER TABLE was rolled back");
        // …and when a later step fails, version 2's changes go too.
        let broken3 = dir.path().join("broken3");
        make_v1(&broken3);
        Connection::open(broken3.join(DB_FILE))
            .unwrap()
            .execute_batch("CREATE TABLE principal_roles (x)")
            .unwrap();
        assert!(Store::open_sqlite(&broken3).is_err());
        let conn = Connection::open(broken3.join(DB_FILE)).unwrap();
        let (version, passkeys): (i64, i64) = conn
            .query_row(
                "SELECT (SELECT user_version FROM pragma_user_version), \
                   (SELECT count(*) FROM sqlite_master WHERE name = 'passkeys')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((version, passkeys), (1, 0));

        // An existing directory keeps its mode.
        let existing = dir.path().join("existing");
        std::fs::create_dir(&existing).unwrap();
        std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o750)).unwrap();
        Store::open_sqlite(&existing).unwrap();
        assert_eq!(mode(&existing), 0o750);
        assert_eq!(mode(&existing.join(DB_FILE)), 0o600);
    }

    /// What a store's schema is, read from the store itself: each table's columns in order (name,
    /// storage class, whether it refuses NULL, its default), its primary key, its unique column
    /// sets, its foreign keys (column, the table and column it names, what a delete and an update
    /// of that row do), and each named index's columns.
    /// A column: its name, storage class, whether it refuses NULL, and its default.
    type Column = (String, String, bool, Option<String>);

    #[derive(Debug, Default, PartialEq, Eq)]
    struct Schema {
        columns: Vec<(String, Vec<Column>)>,
        keys: Vec<(String, Vec<String>)>,
        unique: Vec<(String, Vec<String>)>,
        foreign: Vec<(String, String, String, String, String, String)>,
        indexes: Vec<(String, String, Vec<String>)>,
    }

    fn rows<T>(
        conn: &Connection,
        sql: &str,
        f: impl FnMut(&crate::db::Row<'_>) -> crate::db::Result<T>,
    ) -> Vec<T> {
        conn.prepare(sql)
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .query_map([], f)
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap()
    }

    fn schema_of(store: &Store) -> Schema {
        let conn = &store.conn;
        let mut schema = Schema::default();
        match store.backend() {
            Backend::Sqlite => {
                let tables: Vec<String> = rows(
                    conn,
                    "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
                    |r| r.get(0),
                );
                for table in tables {
                    let columns: Vec<(String, String, bool, Option<String>, i64)> = rows(
                        conn,
                        &format!(
                            "SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info('{table}') ORDER BY cid"
                        ),
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    );
                    let mut key: Vec<(i64, String)> = columns
                        .iter()
                        .filter(|c| c.4 > 0)
                        .map(|c| (c.4, c.0.clone()))
                        .collect();
                    key.sort();
                    let key: Vec<String> = key.into_iter().map(|(_, name)| name).collect();
                    schema.columns.push((
                        table.clone(),
                        columns
                            .iter()
                            // A primary key refuses NULL on Postgres, and in SQLite's every use here.
                            .map(|c| (c.0.clone(), c.1.to_lowercase(), c.2 || c.4 > 0, c.3.clone()))
                            .collect(),
                    ));
                    let indexes: Vec<(String, bool, String)> = rows(
                        conn,
                        &format!(
                            "SELECT name, \"unique\", origin FROM pragma_index_list('{table}')"
                        ),
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    );
                    // An INTEGER PRIMARY KEY is the rowid, with no index of its own.
                    let mut unique = vec![key.clone()];
                    for (name, is_unique, origin) in indexes {
                        let cols: Vec<String> = rows(
                            conn,
                            &format!("SELECT name FROM pragma_index_info('{name}') ORDER BY seqno"),
                            |r| r.get(0),
                        );
                        if is_unique {
                            unique.push(cols.clone());
                        }
                        if origin == "c" {
                            schema.indexes.push((table.clone(), name, cols));
                        }
                    }
                    unique.sort();
                    unique.dedup();
                    schema
                        .unique
                        .extend(unique.into_iter().map(|u| (table.clone(), u)));
                    schema.keys.push((table.clone(), key));
                    schema.foreign.extend(rows(
                        conn,
                        &format!("SELECT \"from\", \"table\", \"to\", on_delete, on_update FROM pragma_foreign_key_list('{table}')"),
                        |r| Ok((table.clone(), r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    ));
                }
            }
            Backend::Postgres => {
                let tables: Vec<String> = rows(
                    conn,
                    "SELECT CAST(tablename AS TEXT) FROM pg_tables WHERE schemaname = current_schema() ORDER BY 1",
                    |r| r.get(0),
                );
                for table in tables {
                    let columns: Vec<(String, String, bool, Option<String>)> = rows(
                        conn,
                        &format!(
                            "SELECT CAST(column_name AS TEXT), CAST(data_type AS TEXT), is_nullable = 'NO', \
                               CAST(column_default AS TEXT) FROM information_schema.columns \
                             WHERE table_schema = current_schema() AND table_name = '{table}' \
                             ORDER BY ordinal_position"
                        ),
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    );
                    schema.columns.push((
                        table.clone(),
                        columns
                            .into_iter()
                            .map(|(name, kind, notnull, default)| {
                                let kind = match kind.as_str() {
                                    "bigint" => "integer".to_owned(),
                                    "bytea" => "blob".to_owned(),
                                    other => other.to_owned(),
                                };
                                // `'[]'::text` is SQLite's `'[]'`.
                                let default =
                                    default.map(|d| d.trim_end_matches("::text").to_owned());
                                (name, kind, notnull, default)
                            })
                            .collect(),
                    ));
                    // Each index: its name, whether it is unique, the primary key's or a
                    // constraint's, and its columns in order.
                    let indexes: Vec<(String, bool, bool, bool, String)> = rows(
                        conn,
                        &format!(
                            "SELECT CAST(c.relname AS TEXT), i.indisunique, i.indisprimary, \
                               EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid), \
                               (SELECT string_agg(CAST(a.attname AS TEXT), ',' ORDER BY k.n) \
                                  FROM unnest(i.indkey) WITH ORDINALITY AS k(attnum, n) \
                                  JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum) \
                             FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                             WHERE i.indrelid = to_regclass('{table}') ORDER BY 1"
                        ),
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    );
                    let mut unique = Vec::new();
                    for (name, is_unique, primary, constraint, cols) in indexes {
                        let cols: Vec<String> = cols.split(',').map(str::to_owned).collect();
                        if primary {
                            schema.keys.push((table.clone(), cols.clone()));
                        }
                        if is_unique {
                            unique.push(cols.clone());
                        }
                        if !constraint {
                            schema.indexes.push((table.clone(), name, cols));
                        }
                    }
                    unique.sort();
                    unique.dedup();
                    schema
                        .unique
                        .extend(unique.into_iter().map(|u| (table.clone(), u)));
                    schema.foreign.extend(rows(
                        conn,
                        &format!(
                            "SELECT CAST(a.attname AS TEXT), CAST(f.relname AS TEXT), CAST(b.attname AS TEXT), \
                               CASE k.confdeltype WHEN 'c' THEN 'CASCADE' WHEN 'a' THEN 'NO ACTION' WHEN 'n' THEN 'SET NULL' ELSE CAST(k.confdeltype AS TEXT) END, \
                               CASE k.confupdtype WHEN 'c' THEN 'CASCADE' WHEN 'a' THEN 'NO ACTION' WHEN 'n' THEN 'SET NULL' ELSE CAST(k.confupdtype AS TEXT) END \
                             FROM pg_constraint k JOIN pg_class f ON f.oid = k.confrelid \
                               JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1] \
                               JOIN pg_attribute b ON b.attrelid = k.confrelid AND b.attnum = k.confkey[1] \
                             WHERE k.contype = 'f' AND k.conrelid = to_regclass('{table}')"
                        ),
                        |r| Ok((table.clone(), r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    ));
                }
            }
        }
        schema.keys.sort();
        schema.unique.sort();
        schema.foreign.sort();
        schema.indexes.sort();
        schema
    }

    /// A migration is one for each store: the two lists are one length, and what they leave is
    /// one schema. The same tables, the same columns in the same order with the same class,
    /// NOT NULL and default, the same keys, unique sets, foreign keys and indexes; but for what
    /// `store/postgres.rs` says Postgres spells its own way (the `rowid` four tables order by,
    /// `kills.seq` as an identity, and the version's table).
    ///
    /// The lists' lengths are checked in every build. The comparison needs a Postgres, which a
    /// run by `tools/pg-scratch run` has (`store.postgres`, in `just gate`).
    #[test]
    fn schema_is_the_same_on_both_stores() {
        assert_eq!(
            MIGRATIONS.len(),
            postgres::BASELINE_VERSION + postgres::MIGRATIONS.len(),
            "each migration after the baseline has a Postgres half"
        );
        if test_postgres().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let sqlite = schema_of(&Store::open_sqlite(&dir.path().join("sqlite")).unwrap());
        let store = Store::open(&dir.path().join("postgres")).unwrap();
        assert_eq!(store.backend(), Backend::Postgres);
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let mut on_postgres = schema_of(&store);

        // Postgres's own: the version's table, and the four rowid columns, each last.
        let version = on_postgres
            .columns
            .iter()
            .position(|(table, _)| table == postgres::VERSION_TABLE)
            .expect("the version's table");
        assert_eq!(
            on_postgres.columns.remove(version).1,
            [
                ("version".to_owned(), "integer".to_owned(), true, None),
                ("takes_from".to_owned(), "integer".to_owned(), false, None)
            ]
        );
        let mut with_rowid = Vec::new();
        for (table, columns) in &mut on_postgres.columns {
            if let Some(rowid) = columns.pop_if(|c| c.0 == "rowid") {
                assert_eq!(
                    rowid,
                    ("rowid".to_owned(), "integer".to_owned(), true, None)
                );
                with_rowid.push(table.clone());
            }
            assert!(columns.iter().all(|c| c.0 != "rowid"), "{table}");
        }
        assert_eq!(
            with_rowid,
            [
                "connector_tokens",
                "oauth_grants",
                "push_subscriptions",
                "runs"
            ]
        );
        on_postgres
            .unique
            .retain(|(table, _)| table != postgres::VERSION_TABLE);

        assert_eq!(sqlite.columns.len(), TABLES.len());
        for (a, b) in sqlite.columns.iter().zip(&on_postgres.columns) {
            assert_eq!(a, b, "the columns of {}", a.0);
        }
        assert_eq!(sqlite, on_postgres);

        // Every text column sorts by its bytes, whatever the database's collation.
        let collated: Vec<(String, String, Option<String>)> = rows(
            &store.conn,
            "SELECT CAST(table_name AS TEXT), CAST(column_name AS TEXT), CAST(collation_name AS TEXT) \
             FROM information_schema.columns \
             WHERE table_schema = current_schema() AND data_type = 'text' ORDER BY 1, 2",
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        );
        assert!(collated.len() > 100);
        for (table, column, collation) in collated {
            assert_eq!(collation.as_deref(), Some("C"), "{table}.{column}");
        }

        // A second node that opens the same store changes nothing, and reads the version; one
        // that is read-only too. A version this build doesn't know is refused by both.
        let again = Store::open(&dir.path().join("postgres")).unwrap();
        assert_eq!(again.version().unwrap(), SCHEMA_VERSION);
        assert!(
            Store::open_read_only(&dir.path().join("postgres"))
                .unwrap()
                .is_some()
        );
        // One version on, which takes this salsa's: both run on it as
        // it is.
        again
            .execute_batch(&format!(
                "UPDATE salsa_schema SET version = {}",
                SCHEMA_VERSION + 1
            ))
            .unwrap();
        let on = Store::open(&dir.path().join("postgres")).unwrap();
        assert_eq!(on.version().unwrap(), SCHEMA_VERSION + 1);
        assert_eq!(
            takes(&on.conn).unwrap(),
            (SCHEMA_VERSION, SCHEMA_VERSION + 1)
        );
        assert!(
            Store::open_read_only(&dir.path().join("postgres"))
                .unwrap()
                .is_some()
        );
        // One that doesn't is refused.
        again
            .execute_batch(&format!(
                "UPDATE salsa_schema SET takes_from = {}",
                SCHEMA_VERSION + 1
            ))
            .unwrap();
        let want = format!(
            "has schema version {}; this salsa knows {SCHEMA_VERSION}, and the store takes the \
             salsa of schema version {} alone{MOVED}",
            SCHEMA_VERSION + 1,
            SCHEMA_VERSION + 1
        );
        let refused = format!(
            "{:#}",
            Store::open(&dir.path().join("postgres")).unwrap_err()
        );
        assert!(
            refused.starts_with("postgres://salsa@") && refused.ends_with(&want),
            "{refused}"
        );
        let refused = format!(
            "{:#}",
            Store::open_read_only(&dir.path().join("postgres")).unwrap_err()
        );
        assert!(refused.ends_with(&want), "{refused}");
    }

    /// On a run with Postgres (`tools/pg-scratch run`, whose server has a second database, empty
    /// when it starts): a store opened by its URL alone, as a server will open one. Its tables are
    /// in the database's default schema, a second and a read-only connection find it there, two
    /// connections that append at once leave one chain (the writer lock of a store with no schema
    /// of its own), and what names the store holds no password. A run on SQLite has no server.
    #[test]
    fn a_store_opens_on_a_postgres_database_by_its_url() {
        let Ok(url) = std::env::var("SALSA_TEST_POSTGRES_PLAIN") else {
            return;
        };
        // Read-only, before anything is made: no store yet, and none made by asking.
        let fresh = Store::open_postgres_read_only(&url).unwrap().is_none();
        let tables = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT count(*) FROM pg_tables WHERE schemaname = 'public'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        if fresh {
            let none =
                Connection::open_postgres(&url, None, None, None, true, BUSY_TIMEOUT).unwrap();
            assert_eq!(tables(&none), 0, "a read-only open made nothing");
        }
        let store = Store::open_postgres(&url).unwrap();
        assert_eq!(store.backend(), Backend::Postgres);
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let schema: String = store
            .conn
            .query_row("SELECT CAST(current_schema() AS TEXT)", [], |r| r.get(0))
            .unwrap();
        assert_eq!(schema, "public");
        // The store's tables and the version's.
        assert_eq!(tables(&store.conn), TABLES.len() as i64 + 1);
        let named = format!("{store:?}");
        assert!(
            named.contains("postgres://salsa@") && named.ends_with("/salsa_plain\" }"),
            "{named}"
        );

        // Two connections append at once: one chain, each entry once.
        let before = store.audit_head().unwrap().0;
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for writer in 0..2 {
                let (start, url) = (&start, url.as_str());
                scope.spawn(move || {
                    let mut store = Store::open_postgres(url).unwrap();
                    start.wait();
                    for n in 0..100 {
                        let event = crate::audit::Event::RoleGranted {
                            roles: vec![format!("r{n}")],
                        };
                        store
                            .audit_append(&format!("u-{writer}"), "a@example.test", &event, n)
                            .unwrap();
                    }
                });
            }
        });
        assert_eq!(store.audit_head().unwrap().0, before + 200);
        let chain = store.audit_verify().unwrap().unwrap();
        assert_eq!(chain.last_seq(), before + 200);

        // A read-only connection reads it and writes nothing.
        let reader = Store::open_postgres_read_only(&url).unwrap().unwrap();
        assert_eq!(reader.audit_head().unwrap().0, before + 200);
        let refused = reader.conn.execute("DELETE FROM audit", []).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::ReadOnly, "{refused}");
        // A URL that is none is refused with why, and never echoed whole.
        let bad = format!(
            "{:#}",
            Store::open_postgres("postgres://salsa:secret@db.invalid/x?sslmode=require")
                .unwrap_err()
        );
        assert!(
            bad.contains("needs [store] ca_file") && !bad.contains("secret"),
            "{bad}"
        );
    }

    /// A state directory names a Postgres store for its CLIs as it names a
    /// file: the URL and the password file's path, never the password, which is read from the
    /// file each time. A URL with a password in it, and a password file that isn't there, are
    /// refused; `store_file` says the store isn't a file.
    #[test]
    fn a_state_directory_names_a_postgres_store_by_its_url_and_password_file() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let pw = dir.path().join("pw");
        std::fs::write(&pw, "first\r\n").unwrap();
        let url = "postgres://salsa@db.example:6432/salsa";
        let at = Location::postgres(url, Some(&pw), None).unwrap();
        set_store_location(&state, Some(&at)).unwrap();
        let text = std::fs::read_to_string(state.join(STORE_PATH_FILE)).unwrap();
        assert_eq!(text, format!("{url}\n{}\n", pw.display()));
        assert_eq!(store_location(&state).unwrap(), at);
        let Location::Postgres(read) = store_location(&state).unwrap() else {
            panic!("not Postgres");
        };
        assert_eq!(read.password.as_deref(), Some("first"));
        // A new password is read anew, by the next CLI.
        std::fs::write(&pw, "second").unwrap();
        let Location::Postgres(read) = store_location(&state).unwrap() else {
            panic!("not Postgres");
        };
        assert_eq!(read.password.as_deref(), Some("second"));
        assert!(!format!("{:?}", Location::Postgres(read)).contains("second"));
        let e = format!("{:#}", store_file(&state).unwrap_err());
        assert!(e.contains("on Postgres"), "{e}");
        assert_eq!(at.file(), None);
        assert_eq!(at.label(), "postgres://salsa@db.example:6432/salsa");
        // No password file: none read, and none written.
        let none = Location::postgres(url, None, None).unwrap();
        set_store_location(&state, Some(&none)).unwrap();
        assert_eq!(
            std::fs::read_to_string(state.join(STORE_PATH_FILE)).unwrap(),
            format!("{url}\n")
        );
        assert_eq!(store_location(&state).unwrap(), none);
        // Refused, never echoing a password.
        let e = format!(
            "{:#}",
            Location::postgres("postgres://salsa:hunter2@db/salsa", None, None).unwrap_err()
        );
        assert!(
            e.contains("holds a password") && !e.contains("hunter2"),
            "{e}"
        );
        let e = format!(
            "{:#}",
            Location::postgres(url, Some(&dir.path().join("none")), None).unwrap_err()
        );
        assert!(e.contains("password_file"), "{e}");
        assert!(Location::postgres(url, Some(Path::new("rel")), None).is_err());
        std::fs::remove_file(&pw).unwrap();
        set_store_location(&state, Some(&at)).unwrap();
        let e = format!("{:#}", store_location(&state).unwrap_err());
        assert!(
            e.contains(STORE_PATH_FILE) && e.contains("password_file"),
            "{e}"
        );

        // `[store] ca_file` is the pointer's third line, after the password
        // file's (empty for none), and read anew by each CLI, as the password is.
        let ca = dir.path().join("ca.pem");
        let issuer = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        std::fs::write(&ca, params.self_signed(&issuer).unwrap().pem()).unwrap();
        let tls_url = "postgres://salsa@db.example:6432/salsa?sslmode=verify-full";
        let tls = Location::postgres(tls_url, None, Some(&ca)).unwrap();
        set_store_location(&state, Some(&tls)).unwrap();
        assert_eq!(
            std::fs::read_to_string(state.join(STORE_PATH_FILE)).unwrap(),
            format!("{tls_url}\n\n{}\n", ca.display())
        );
        assert_eq!(store_location(&state).unwrap(), tls);
        std::fs::write(&pw, "first").unwrap();
        let both = Location::postgres(tls_url, Some(&pw), Some(&ca)).unwrap();
        set_store_location(&state, Some(&both)).unwrap();
        assert_eq!(
            std::fs::read_to_string(state.join(STORE_PATH_FILE)).unwrap(),
            format!("{tls_url}\n{}\n{}\n", pw.display(), ca.display())
        );
        assert_eq!(store_location(&state).unwrap(), both);
        // A CA file that isn't there, or holds no certificate, or is relative; an sslmode that
        // doesn't go with it, or needs it: each refused with why.
        for (url, file, want) in [
            (tls_url, dir.path().join("none.pem"), "[store] ca_file"),
            (tls_url, pw.clone(), "holds no PEM certificate"),
            (
                tls_url,
                std::path::PathBuf::from("ca.pem"),
                "isn't an absolute path",
            ),
            (
                "postgres://salsa@db.example/salsa?sslmode=prefer",
                ca.clone(),
                "would let a server that refuses TLS in",
            ),
            (
                "postgres://salsa@%2Frun%2Fpg/salsa",
                ca.clone(),
                "where Postgres speaks no TLS",
            ),
        ] {
            let e = format!(
                "{:#}",
                Location::postgres(url, None, Some(&file)).unwrap_err()
            );
            assert!(e.contains(want), "{url} {}: {e}", file.display());
        }
        let e = format!("{:#}", Location::postgres(tls_url, None, None).unwrap_err());
        assert!(e.contains("needs [store] ca_file"), "{e}");
        std::fs::remove_file(&ca).unwrap();
        let e = format!("{:#}", store_location(&state).unwrap_err());
        assert!(e.contains(STORE_PATH_FILE) && e.contains("ca_file"), "{e}");

        // Back to the state directory's own.
        set_store_location(&state, None).unwrap();
        assert_eq!(
            store_location(&state).unwrap(),
            Location::File(state.join(DB_FILE))
        );
    }

    /// Every test of this crate, again, on Postgres: each store module is written once and has to
    /// hold on both stores, and a test added to any of them tomorrow is in this run with nothing
    /// written for it. It starts a throwaway server (`tools/pg-scratch`, which needs the dev
    /// shell's Postgres) and runs this test binary under it: with `SALSA_TEST_POSTGRES` set, a
    /// store a test opens by its state directory is a schema of that server. The server also
    /// listens over TLS (`--tls`), for the client's test of TLS. The run on Postgres
    /// skips this test alone, which is the run itself.
    #[test]
    fn every_test_of_this_crate_passes_on_postgres() {
        if test_postgres().is_some() {
            return;
        }
        let helper = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/pg-scratch");
        let output = std::process::Command::new(helper)
            .args(["run", "--tls", "--"])
            .arg(std::env::current_exe().unwrap())
            .output()
            .unwrap_or_else(|e| panic!("{helper}: {e}"));
        let (out, err) = (
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        // libtest's last line: `test result: ok. 123 passed; 0 failed; 0 ignored; …`.
        let result = out
            .lines()
            .rev()
            .find(|line| line.starts_with("test result:"))
            .unwrap_or_default();
        let number = |what: &str| -> Option<usize> {
            let before = result.split(what).next()?;
            before
                .rsplit([' ', ';'])
                .find(|w| !w.is_empty())?
                .parse()
                .ok()
        };
        assert!(
            output.status.success() && result.starts_with("test result: ok."),
            "the tests on Postgres ({}):\n{out}\n{err}",
            output.status
        );
        // All of them ran: none filtered out or ignored, and as many as the stores' tests are.
        assert_eq!(
            (
                number(" failed"),
                number(" ignored"),
                number(" filtered out")
            ),
            (Some(0), Some(0), Some(0)),
            "{result}"
        );
        assert!(number(" passed").is_some_and(|n| n >= 120), "{result}");
    }

    /// A version 10 store's targets, of every kind, read `both` and 1 MiB
    /// after the upgrade, and keep everything else.
    #[test]
    fn store_migrates_v10_targets_to_clipboard_both() {
        let dir = tempfile::tempdir().unwrap();
        let v10 = dir.path().join("v10");
        std::fs::create_dir_all(&v10).unwrap();
        {
            let conn = Connection::open(v10.join(DB_FILE)).unwrap();
            crate::store::sqlite_at(&conn, 10);
            let pin = "0123456789abcdef".repeat(4);
            conn.execute_batch(&format!(
                "INSERT INTO targets (name, kind, host, port, user, host_key_sha256, host_ca, \
                   max_sessions, sudo_path, osc52, osc8_schemes, source, created_at, updated_at, \
                   password_ref, tags) VALUES \
                 ('s', 'ssh', '10.0.0.1', 22, 'alice', 'SHA256:{key}', '', 10, '/usr/bin/sudo', \
                   'deny', '[\"https\"]', 'cli', 1, 1, '', '[]'), \
                 ('v', 'vnc', '10.0.0.2', 5900, '', '', '', 10, '/usr/bin/sudo', 'deny', \
                   '[\"http\",\"https\"]', 'cli', 1, 1, 'v-pw', '[\"lab\"]'), \
                 ('r', 'rdp', '10.0.0.3', 3389, 'CORP\\bob', '{pin}', '', 10, '/usr/bin/sudo', \
                   'deny', '[\"http\",\"https\"]', 'config', 1, 1, 'r-pw', '[]');",
                key = "R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg",
            ))
            .unwrap();
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, 10);
        }
        assert_eq!(
            format!("{:#}", Store::open_sqlite_read_only(&v10).unwrap_err()),
            format!(
                "{} has schema version 10; this salsa knows {SCHEMA_VERSION}{OLDER}",
                v10.join(DB_FILE).display()
            )
        );
        let store = Store::open_sqlite(&v10).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let rows: Vec<(String, String, i64)> = store
            .conn
            .prepare("SELECT name, clipboard, clipboard_max_bytes FROM targets ORDER BY name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                ("r".to_owned(), "both".to_owned(), 1_048_576),
                ("s".to_owned(), "both".to_owned(), 1_048_576),
                ("v".to_owned(), "both".to_owned(), 1_048_576),
            ]
        );
        // Read as targets: the desktops share the clipboard both ways, and an ssh target has no
        // policy; the rest of each row is as it was.
        let listed = store.list_targets().unwrap();
        let by_name = |name: &str| {
            &listed
                .iter()
                .find(|e| e.target.name == name)
                .unwrap()
                .target
        };
        for name in ["v", "r"] {
            let policy = by_name(name).clipboard_policy().unwrap();
            assert_eq!((policy.mode(), policy.max_bytes), ("both", 1_048_576));
            assert!(policy.to_remote && policy.from_remote);
        }
        assert_eq!(by_name("s").clipboard_policy(), None);
        assert_eq!(by_name("v").tags, ["lab"]);
        assert_eq!(by_name("v").password_ref.as_deref(), Some("v-pw"));
        assert_eq!(by_name("r").ssh.user, "CORP\\bob");
        assert_eq!(by_name("s").terminal.hyperlink_schemes, ["https"]);
    }

    /// A version 14 store upgrades to 15, keeps its rows, and has the
    /// `preferences` table, empty, which reads the defaults until a write.
    #[test]
    fn the_store_upgrades_to_15_with_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let v14 = dir.path().join("v14");
        std::fs::create_dir_all(&v14).unwrap();
        {
            let conn = Connection::open(v14.join(DB_FILE)).unwrap();
            crate::store::sqlite_at(&conn, 14);
            conn.execute_batch(
                "INSERT INTO users (id, issuer, subject, email, email_verified, name, \
                   created_at, last_login_at) \
                 VALUES ('u-1', 'https://idp.example', 's1', 'a@example.test', 1, 'A', 1, 1); \
                 INSERT INTO open_sessions (session, actor, kind, opened_seq) \
                 VALUES ('s-1', 'u-1', 'terminal', 1);",
            )
            .unwrap();
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, 14);
            let tables: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = 'preferences'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(tables, 0);
        }
        assert_eq!(
            format!("{:#}", Store::open_sqlite_read_only(&v14).unwrap_err()),
            format!(
                "{} has schema version 14; this salsa knows {SCHEMA_VERSION}{OLDER}",
                v14.join(DB_FILE).display()
            )
        );
        let mut store = Store::open_sqlite(&v14).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let kept: (i64, i64, i64) = store
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM users WHERE id = 'u-1'), \
                   (SELECT count(*) FROM open_sessions WHERE session = 's-1'), \
                   (SELECT count(*) FROM preferences)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, (1, 1, 0));
        let columns: Vec<(String, String, i64, i64)> = store
            .conn
            .prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info('preferences')")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        assert_eq!(
            columns,
            [
                ("principal".to_owned(), "TEXT".to_owned(), 1, 1),
                ("document".to_owned(), "TEXT".to_owned(), 1, 0),
                ("updated_at".to_owned(), "INTEGER".to_owned(), 1, 0),
            ]
        );
        // The table works: the defaults, then a write, which a reopened store reads.
        use crate::preferences::Preferences;
        let read = store.preferences("u-1").unwrap();
        assert_eq!(
            (read.preferences, read.updated_at),
            (Preferences::default(), None)
        );
        let mine = Preferences {
            keyboard_layout: "de".into(),
            ..Preferences::default()
        };
        store
            .put_preferences_if("u-1", &mine, &salsa_ipc::keys::Precondition::Exists, 7)
            .unwrap();
        drop(store);
        let read = Store::open_sqlite(&v14)
            .unwrap()
            .preferences("u-1")
            .unwrap();
        assert_eq!((read.preferences, read.updated_at), (mine, Some(7)));
    }

    /// A version 15 store upgrades to 16, keeps its rows, and has
    /// `disabled_users` and `first_run`, empty: first run is open and nobody is turned off.
    #[test]
    fn the_store_upgrades_to_16_with_first_run_and_disabled_users() {
        let dir = tempfile::tempdir().unwrap();
        let v15 = dir.path().join("v15");
        std::fs::create_dir_all(&v15).unwrap();
        {
            let conn = Connection::open(v15.join(DB_FILE)).unwrap();
            crate::store::sqlite_at(&conn, 15);
            conn.execute_batch(
                "INSERT INTO users (id, issuer, subject, email, email_verified, name, \
                   created_at, last_login_at) \
                 VALUES ('u-1', 'https://idp.example', 's1', 'a@example.test', 1, 'A', 1, 1); \
                 INSERT INTO role_grants VALUES ('a@example.test', 'ops', 1); \
                 INSERT INTO preferences VALUES ('u-1', '{}', 1);",
            )
            .unwrap();
        }
        assert_eq!(
            format!("{:#}", Store::open_sqlite_read_only(&v15).unwrap_err()),
            format!(
                "{} has schema version 15; this salsa knows {SCHEMA_VERSION}{OLDER}",
                v15.join(DB_FILE).display()
            )
        );
        let store = Store::open_sqlite(&v15).unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
        let kept: (i64, i64, i64, i64, i64) = store
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM role_grants), \
                   (SELECT count(*) FROM preferences), (SELECT count(*) FROM disabled_users), \
                   (SELECT count(*) FROM first_run)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(kept, (1, 1, 1, 0, 0));
        let columns = |table: &str| -> Vec<(String, String, i64, i64)> {
            store
                .conn
                .prepare(&format!(
                    "SELECT name, type, \"notnull\", pk FROM pragma_table_info('{table}')"
                ))
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap()
        };
        let col = |n: &str, t: &str, nn: i64, pk: i64| (n.to_owned(), t.to_owned(), nn, pk);
        assert_eq!(
            columns("disabled_users"),
            [
                col("user_id", "TEXT", 1, 1),
                col("disabled_at", "INTEGER", 1, 0),
                col("disabled_by", "TEXT", 1, 0),
            ]
        );
        assert_eq!(
            columns("first_run"),
            [
                col("id", "INTEGER", 0, 1),
                col("user_id", "TEXT", 1, 0),
                col("done_at", "INTEGER", 1, 0),
            ]
        );
        // The tables work: first run is open, the user holds their role until turned off, and
        // first_run takes one row.
        let admins = ["admin".to_owned()];
        assert!(store.first_run_open(&admins).unwrap());
        assert_eq!(store.roles_of("u-1").unwrap(), ["ops"]);
        store
            .conn
            .execute_batch("INSERT INTO disabled_users VALUES ('u-1', 2, 'u-admin')")
            .unwrap();
        assert!(store.roles_of("u-1").unwrap().is_empty());
        store
            .conn
            .execute_batch("INSERT INTO first_run VALUES (1, 'u-1', 3)")
            .unwrap();
        assert!(
            store
                .conn
                .execute_batch("INSERT INTO first_run VALUES (2, 'u-1', 3)")
                .is_err()
        );
        assert!(!store.first_run_open(&admins).unwrap());
        // Deleting the user deletes their row.
        store
            .conn
            .execute_batch("PRAGMA foreign_keys = ON; DELETE FROM users")
            .unwrap();
        assert!(!store.is_disabled("u-1").unwrap());
        drop(store);
        assert_eq!(
            Store::open_sqlite(&v15).unwrap().version().unwrap(),
            SCHEMA_VERSION
        );
    }
}
