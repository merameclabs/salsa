//! `salsa store copy` (store-copy): an instance's store, from SQLite into an empty Postgres, so
//! that one machine can become a cluster without starting over (`salsa_control::store::copy`
//! says what the copy holds to). The state directory stays the node's: its keys, recordings and
//! anchors don't move. `salsa store backup` and `restore`: [`crate::backup`].
//!
//! Refusals are `salsa store: MESSAGE` lines with exit 1, as the other admin CLIs'.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, bail};
use salsa_control::store::{self, Location, copy::Copied};

use crate::admin::{StateArgs, finish};

#[derive(clap::Args, Debug)]
pub struct StoreArgs {
    #[command(subcommand)]
    command: StoreCommand,
}

#[derive(clap::Subcommand, Debug)]
enum StoreCommand {
    /// Copy the instance's whole store from SQLite (salsa.db, or [store] path) into an empty
    /// Postgres database, to run on Postgres from then on ([store] url): every table, the audit
    /// chain as it is, the schema's version.
    ///
    /// Run it with salsa serve stopped. It refuses a database that holds anything, naming what. It
    /// is one transaction: interrupted, it leaves the database empty, and can be run again.
    /// salsa.db is left as it was. There is no way back: nothing copies a Postgres store to SQLite.
    Copy {
        /// The state directory of the instance to copy, whose salsa.db (or [store] path) is the
        /// store [default: $SALSA_STATE_DIR, else salsa serve's default].
        #[arg(long, value_name = "STATE_DIR")]
        from: Option<PathBuf>,
        /// The Postgres database: postgres://USER@HOST[:PORT]/DATABASE, as [store] url takes it
        /// (no password in it).
        #[arg(long, value_name = "URL")]
        to: String,
        /// The file that holds the database user's password, as [store] password_file.
        #[arg(long, value_name = "FILE")]
        password_file: Option<PathBuf>,
        /// The CA that the database's TLS certificate is verified against, as [store] ca_file.
        #[arg(long, value_name = "FILE")]
        ca_file: Option<PathBuf>,
    },
    /// Back up a server on SQLite while it runs: one archive (a tar) of what a restore needs, to
    /// standard output or --out.
    ///
    /// It holds the store, copied consistently while the server writes, and keys/, tls/, anchors/,
    /// the recordings (spool/) and node; the flight records are left out. Whoever holds it can log
    /// in to every host that trusts the CA: keep it as you keep the state directory. It works on a
    /// store of any schema version, an older salsa's too.
    Backup {
        /// Write it to this new file, mode 0600, rather than to standard output.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Leave the recordings out: a large spool, or one [storage] keeps in a bucket.
        #[arg(long)]
        no_recordings: bool,
        #[command(flatten)]
        state: StateArgs,
    },
    /// Restore a backup into a new, empty state directory (made when it isn't there): the same
    /// server, once salsa serve starts on it.
    ///
    /// It checks the audit log against the anchors first (at this salsa's schema version), and
    /// writes nothing when the backup isn't whole (cut short, or changed since it was taken). The
    /// store is put back as it was taken, migrating nothing: an older salsa can run on it.
    Restore {
        /// The backup; standard input when not given, or -.
        #[arg(value_name = "FILE")]
        from: Option<PathBuf>,
        /// The state directory to restore into [default: $SALSA_STATE_DIR, else salsa serve's
        /// default].
        #[arg(long, value_name = "DIR")]
        state_dir: Option<PathBuf>,
    },
}

/// `salsa store`.
pub fn store(args: StoreArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    finish("store", run(args, default))
}

fn run(args: StoreArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<String> {
    match args.command {
        StoreCommand::Copy {
            from,
            to,
            password_file,
            ca_file,
        } => {
            let state = crate::cli::state_dir(from.as_ref(), default)?;
            let absolute = |p: Option<PathBuf>| -> Result<Option<PathBuf>> {
                p.map(|p| Ok(std::path::absolute(&p)?)).transpose()
            };
            let url = to;
            let (password_file, ca_file) = (absolute(password_file)?, absolute(ca_file)?);
            let to = Location::postgres(&url, password_file.as_deref(), ca_file.as_deref())?;
            let file = match store::store_location(&state)? {
                Location::File(file) => file,
                at @ Location::Postgres(_) => {
                    let (on, given) = (at.label(), to.label());
                    let why = if on == given {
                        "the database --to names, so the copy was made already"
                    } else {
                        "there is nothing to copy"
                    };
                    bail!(
                        "{}'s store is on Postgres already ({on}): {why}",
                        state.display()
                    )
                }
            };
            let copied = store::copy::copy_to_postgres(&file, &to)?;
            let files: Vec<(&str, &Path)> =
                [("password_file", &password_file), ("ca_file", &ca_file)]
                    .into_iter()
                    .filter_map(|(key, file)| Some((key, file.as_deref()?)))
                    .collect();
            Ok(report(&copied, &state, &url, &files))
        }
        StoreCommand::Backup {
            out,
            no_recordings,
            state,
        } => {
            let state = state.resolve(default)?;
            let said = crate::backup::backup(&state, out.as_deref(), !no_recordings)?;
            // Standard output is the archive: what it holds goes to stderr.
            eprint!("salsa store: {said}");
            Ok(String::new())
        }
        StoreCommand::Restore { from, state_dir } => {
            let state = crate::cli::state_dir(state_dir.as_ref(), default)?;
            crate::backup::restore(&state, from.as_deref())
        }
    }
}

/// What a copy says it did, and what to do next.
fn report(copied: &Copied, state: &Path, url: &str, files: &[(&str, &Path)]) -> String {
    let mut out = format!(
        "copied {} to {}: {} tables, {} rows, schema version {}\n",
        copied.from,
        copied.to,
        copied.tables.len(),
        copied.rows(),
        copied.version
    );
    let width = copied
        .tables
        .iter()
        .map(|(t, _)| t.len())
        .max()
        .unwrap_or(0);
    let empty = copied.tables.iter().filter(|(_, n)| *n == 0).count();
    for (table, rows) in copied.tables.iter().filter(|(_, n)| *n > 0) {
        out.push_str(&format!("  {table:width$}  {rows}\n"));
    }
    if empty > 0 {
        let s = if empty == 1 { "" } else { "s" };
        out.push_str(&format!("  ({empty} table{s} empty)\n"));
    }
    match copied.audit_head.0 {
        0 => out.push_str("the audit log: empty\n"),
        n => out.push_str(&format!(
            "the audit log: {n} {}, the same chain (its head {})\n",
            if n == 1 { "entry" } else { "entries" },
            copied.audit_head.1
        )),
    }
    if let Some(instance) = &copied.instance {
        out.push_str(&format!("the instance: {instance}\n"));
    }
    out.push_str(&format!(
        "Next: give salsa serve's config a [store] with url = \"{url}\"{files}, and start it on \
         this state directory ({state}), whose keys, recordings and anchors stay where they are. \
         {from} is left as it was, and nothing copies Postgres back to SQLite: keep it until the \
         store on Postgres has served.\n",
        files = files
            .iter()
            .map(|(key, file)| format!(", {key} = \"{}\"", file.display()))
            .collect::<String>(),
        state = state.display(),
        from = copied.from,
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// store-copy: what a copy says: the tables with rows, how many were empty, the audit log's
    /// length and head, the instance, and the next step with the URL as given and no way back.
    #[test]
    fn a_copy_says_what_it_copied_and_what_comes_next() {
        let copied = Copied {
            from: "/var/lib/salsa/salsa.db".into(),
            to: "postgres://salsa@db.internal:5432/salsa".into(),
            version: 41,
            tables: vec![
                ("audit".into(), 12),
                ("targets".into(), 3),
                ("kills".into(), 0),
            ],
            audit_head: (12, "ab".repeat(32)),
            instance: Some("ik-0123456789abcdef".into()),
        };
        let url = "postgres://salsa@db.internal:5432/salsa?sslmode=verify-full";
        let pw = Path::new("/etc/salsa/store-password");
        let out = report(
            &copied,
            Path::new("/var/lib/salsa"),
            url,
            &[("password_file", pw)],
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines[..6],
            [
                "copied /var/lib/salsa/salsa.db to postgres://salsa@db.internal:5432/salsa: 3 \
                 tables, 15 rows, schema version 41",
                "  audit    12",
                "  targets  3",
                "  (1 table empty)",
                &format!(
                    "the audit log: 12 entries, the same chain (its head {})",
                    "ab".repeat(32)
                ),
                "the instance: ik-0123456789abcdef",
            ]
        );
        assert!(
            lines[6].contains(&format!(
                "a [store] with url = \"{url}\", password_file = \"{}\", and start",
                pw.display()
            )),
            "{out}"
        );
        assert!(
            lines[6].contains("nothing copies Postgres back to SQLite"),
            "{out}"
        );
        let empty = Copied {
            audit_head: (0, "00".repeat(32)),
            instance: None,
            ..copied
        };
        let out = report(&empty, Path::new("/s"), url, &[]);
        assert!(
            out.contains("the audit log: empty\n") && !out.contains("the instance"),
            "{out}"
        );
    }
}
