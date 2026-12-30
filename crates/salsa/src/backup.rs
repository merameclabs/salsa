//! `salsa store backup` and `salsa store restore`: one server's
//! state directory as one archive, taken while it runs, and put back into a new state directory as
//! the same server.
//!
//! - **The archive** is a plain tar: `salsa-backup.json` first (who took it and when, the store's
//!   schema version and its audit head), then `salsa.db`, then `node`, `keys/`, `tls/`, `acme/`,
//!   `anchors/` and the recordings (`spool/`) as the state directory holds them. `--no-recordings`
//!   leaves the spool out (a large one, or one `[storage]` keeps in a bucket). The flight records
//!   and `store-path` are left out: the restore puts the store at `salsa.db`. Last,
//!   `salsa-backup-end.json`: how many entries came before it, how many bytes they held, and the
//!   SHA-256 of them all ([`Tally`]). A backup cut short (a full disk, an interrupted `docker
//!   exec` or copy) lacks it, and one changed since it was taken doesn't match it.
//! - **Consistent while the server writes:** the anchors are read first, then the recordings are
//!   opened and their lengths taken, then the store is copied in one read transaction
//!   ([`store::snapshot`]). Every segment and audit head an anchor holds is then in the backup, so
//!   the anchors verify against it. A recording is written as far as it was when it was opened
//!   (adapters append to it), and one still being written ends as it would after a crash, which
//!   the server's start tidies. An anchor log's line still being written is left out, as the
//!   server's own start leaves it out. A file whose name starts with `.` is a write not yet
//!   renamed into place (the vault's, the spool's), and is left out too.
//! - **Secret:** whoever holds it can log in to every host that trusts the CA. It goes to stdout,
//!   which mustn't be a terminal, or to a new file of mode 0600; it isn't encrypted (`age` or
//!   `gpg` over the stream, for a copy kept elsewhere: the operator's guide says how).
//! - **Restore** writes into an empty state directory only. It reads the whole archive into a
//!   directory of its own inside, refuses an entry that isn't a file or a directory under one of
//!   the names above, an archive without its end or that doesn't match it, or a store newer than
//!   this build's, checks the audit log against the anchors (at this build's schema version), and
//!   only then moves it into place.
//! - **Any schema version:** both copy the store as it is and migrate nothing, so the newer image
//!   backs up an older server's state before an update, and restores the backup taken then for the
//!   older image to run again.

use std::collections::BTreeMap;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use salsa_control::store::{self, DB_FILE, Location, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};

/// The archive's first entry.
const MANIFEST: &str = "salsa-backup.json";
/// The archive's last entry: the [`End`] of what came before it.
const END: &str = "salsa-backup-end.json";
/// The format [`Manifest`] describes.
const FORMAT: u32 = 1;
/// The directories of the state directory a backup holds, whole, in the order they are read.
const DIRS: [&str; 5] = ["keys", "tls", "acme", "anchors", SPOOL];
/// The recordings.
const SPOOL: &str = "spool";
/// The node's name: the restored server is the same node.
const NODE_FILE: &str = "node";
/// The anchor log, which the server appends to.
const ANCHOR_LOG: &str = "anchors/anchors.jsonl";
/// The largest manifest a restore reads.
const MAX_MANIFEST: u64 = 64 * 1024;

/// `salsa-backup.json`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Manifest {
    format: u32,
    /// The salsa that took it, and its commit when its build named one.
    salsa: String,
    commit: Option<String>,
    /// When, RFC 3339.
    taken_at: String,
    /// The state directory it was taken from.
    from: String,
    /// The store's schema version.
    schema_version: i64,
    /// The audit log's last entry, and its hash.
    audit_seq: u64,
    audit_head: String,
    /// What the state directory held that the backup leaves out.
    left_out: Vec<String>,
}

/// `salsa-backup-end.json`: what the entries before it held, which a restore counts again.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct End {
    entries: u64,
    bytes: u64,
    sha256: String,
}

/// The [`End`] of the entries so far, counted as they are written or read: each one's path, kind
/// and size, then its bytes, go into the digest.
struct Tally {
    digest: ring::digest::Context,
    entries: u64,
    bytes: u64,
}

impl Tally {
    fn new() -> Self {
        Tally {
            digest: ring::digest::Context::new(&ring::digest::SHA256),
            entries: 0,
            bytes: 0,
        }
    }

    /// An entry starts: `read` then counts its bytes.
    fn entry(&mut self, path: &Path, dir: bool, size: u64) {
        self.entries += 1;
        self.digest.update(path.as_os_str().as_encoded_bytes());
        self.digest.update(&[0, u8::from(dir)]);
        self.digest.update(&size.to_be_bytes());
    }

    /// `inner`'s bytes, counted as they are read.
    fn read<R: Read>(&mut self, inner: R) -> Tallied<'_, R> {
        Tallied { tally: self, inner }
    }

    fn end(self) -> End {
        End {
            entries: self.entries,
            bytes: self.bytes,
            sha256: salsa_ipc::hex(self.digest.finish().as_ref()),
        }
    }
}

/// A [`Tally::read`].
struct Tallied<'a, R> {
    tally: &'a mut Tally,
    inner: R,
}

impl<R: Read> Read for Tallied<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.tally.digest.update(&buf[..n]);
        self.tally.bytes += n as u64;
        Ok(n)
    }
}

/// A file or directory of the backup, by its path in the state directory.
enum Item {
    Dir,
    File {
        mode: u32,
        bytes: Vec<u8>,
    },
    /// A recording, written from the fd opened when the backup listed it, as long as it was then.
    Recording {
        mode: u32,
        file: File,
        len: u64,
    },
}

/// `salsa store backup`: the archive of `state` to `out`, or to stdout. What it holds goes to
/// stderr.
pub fn backup(state: &Path, out: Option<&Path>, recordings: bool) -> Result<String> {
    write_backup(state, out, recordings, None)
}

/// The backup kept before the store moves ([`crate::opened`]): the archive of `state` without its
/// recordings, to the new file `out`. Nobody else has the store open as a lone server starts, so it
/// is held still and its file read straight into the archive ([`store::hold`]), with no copy beside
/// it; one that another node or command has open is copied first, as [`backup`] does. `say` hears
/// how far the archive is every [`SAY_EVERY`].
pub fn keep(state: &Path, out: &Path, say: &dyn Fn(String)) -> Result<()> {
    write_backup(state, Some(out), false, Some(say)).map(drop)
}

/// How often [`keep`] says how much of the store it has copied; a test's stores are small.
const SAY_EVERY: Duration = if cfg!(test) {
    Duration::from_millis(1)
} else {
    Duration::from_secs(5)
};

/// The store's bytes on their way into [`keep`]'s archive.
struct Said<'a, R> {
    inner: R,
    done: u64,
    size: u64,
    last: Instant,
    say: Option<&'a dyn Fn(String)>,
}

impl<R: Read> Read for Said<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if let Some(say) = self.say
            && self.last.elapsed() >= SAY_EVERY
        {
            self.last = Instant::now();
            say(format!(
                "the backup of the store: {} of {} MB copied",
                self.done / 1_000_000,
                self.size.div_ceil(1_000_000)
            ));
        }
        #[cfg(test)]
        if self.done * 2 >= self.size {
            crate::opened::reached("copying");
        }
        Ok(n)
    }
}

fn write_backup(
    state: &Path,
    out: Option<&Path>,
    recordings: bool,
    keep: Option<&dyn Fn(String)>,
) -> Result<String> {
    let file = match store::store_location(state)? {
        Location::File(file) => file,
        at @ Location::Postgres(_) => bail!(
            "{}'s store is on Postgres ({}): back it up with pg_dump, and the keys with it (the \
             operator's guide, \"The store on Postgres\")",
            state.display(),
            at.label()
        ),
    };
    let to = match out {
        None if std::io::stdout().is_terminal() => bail!(
            "the backup is an archive, not for the terminal: redirect it to a file \
             (salsa store backup > salsa-backup.tar), or give --out FILE"
        ),
        None => None,
        Some(path) => Some(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .with_context(|| format!("creating {}", path.display()))?,
        ),
    };
    let written = (|| {
        let items = read_items(state, recordings)?;
        // The store after everything else: each audit head the anchors read hold is in it.
        let still = match keep {
            Some(_) => store::hold(&file)?,
            None => None,
        };
        let copied = match &still {
            Some(_) => None,
            None => Some(Copied::of(&file, state, keep)?),
        };
        let (snapshot, db) = match (&still, &copied) {
            (Some(held), _) => (&held.snapshot, &held.file),
            (None, Some(copied)) => (&copied.snapshot, &copied.file),
            (None, None) => unreachable!("held or copied"),
        };
        let manifest = Manifest {
            format: FORMAT,
            salsa: crate::VERSION.to_owned(),
            commit: crate::COMMIT.map(str::to_owned),
            taken_at: store::rfc3339((store::now_ms() / 1000) as i64),
            from: state.display().to_string(),
            schema_version: snapshot.version,
            audit_seq: snapshot.audit_head.0,
            audit_head: salsa_ipc::hex(&snapshot.audit_head.1),
            left_out: left_out(state, &items)?,
        };
        let sink: Box<dyn Write + '_> = match &to {
            Some(file) => Box::new(std::io::BufWriter::with_capacity(1 << 20, file)),
            None => Box::new(std::io::stdout().lock()),
        };
        write_archive(sink, &manifest, db, &items, keep)?;
        Ok::<_, anyhow::Error>((manifest, items))
    })();
    let (manifest, items) = match written {
        Ok(written) => written,
        Err(e) => {
            if let Some(path) = out {
                let _ = std::fs::remove_file(path);
            }
            return Err(e);
        }
    };
    #[cfg(test)]
    crate::opened::reached("unsynced");
    if let Some(file) = &to {
        file.sync_all()?;
    }
    let shape = shape(items.iter().map(|(p, i)| (p, matches!(i, Item::Dir))));
    Ok(summary("backed up", state, &manifest, &shape))
}

/// A copy of a store that others may write to meanwhile, in a scratch directory of its own.
struct Copied {
    file: File,
    snapshot: store::Snapshot,
    // Held from before the copy until the backup ends, however it ends ([`remove_left`]). A file
    // system without locks has none, and there nothing is removed either.
    _held: File,
    _scratch: tempfile::TempDir,
}

impl Copied {
    /// `say` hears how large the copy is every [`SAY_EVERY`]: SQLite writes it as it goes.
    fn of(store: &Path, state: &Path, say: Option<&dyn Fn(String)>) -> Result<Self> {
        let scratch = tempfile::Builder::new()
            .prefix(SCRATCH_PREFIX)
            .tempdir_in(state)
            .with_context(|| format!("making a scratch directory in {}", state.display()))?;
        let held = File::open(scratch.path())?;
        let _ = held.try_lock();
        let copy = scratch.path().join(DB_FILE);
        let snapshot = match say {
            None => store::snapshot(store, &copy)?,
            Some(say) => std::thread::scope(|threads| {
                let (done, copied) = std::sync::mpsc::channel();
                let to = &copy;
                threads.spawn(move || done.send(store::snapshot(store, to)));
                let mb = |path: &Path| std::fs::metadata(path).map_or(0, |m| m.len() / 1_000_000);
                let size = mb(store);
                loop {
                    match copied.recv_timeout(SAY_EVERY) {
                        Ok(snapshot) => return snapshot,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => say(format!(
                            "the backup of the store: about {} of {size} MB copied, the first of \
                             two times, as another node or command has the store open",
                            mb(&copy).min(size)
                        )),
                        // It panicked, which the scope passes on.
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            bail!("copying the store stopped")
                        }
                    }
                }
            })?,
        };
        Ok(Self {
            file: File::open(&copy).with_context(|| format!("reading {}", copy.display()))?,
            snapshot,
            _held: held,
            _scratch: scratch,
        })
    }
}

/// The start of the name of a backup's scratch directory in the state directory, which holds a copy
/// of the whole store while the backup is taken.
const SCRATCH_PREFIX: &str = ".backup-copy-";

/// Removes the copies of the store that killed backups left in `state`: nothing else would, and
/// each is as large as the store and as secret. For `salsa serve`'s start, once it holds the state
/// directory's lock, so that locks work there. A copy whose lock is held is a backup still being
/// taken (`salsa store backup`), and a directory with no copy may be one that begins: both stay.
/// What was removed.
pub fn remove_left(state: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(state) else {
        return Vec::new();
    };
    let left = entries.flatten().filter(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(SCRATCH_PREFIX)
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && entry.path().join(DB_FILE).is_file()
            && File::open(entry.path()).is_ok_and(|dir| dir.try_lock().is_ok())
    });
    left.map(|entry| entry.path())
        .filter(|path| std::fs::remove_dir_all(path).is_ok())
        .collect()
}

/// What to say of the copies of the store in `state` that backups of a salsa from before
/// [`SCRATCH_PREFIX`] left: `.backup-` and six characters, with no lock. One may be a backup still
/// being taken by that salsa, so none is removed.
pub fn older_left(state: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(state) else {
        return Vec::new();
    };
    let left = entries.flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(".backup-") || name.starts_with(SCRATCH_PREFIX) {
            return None;
        }
        let copy = std::fs::symlink_metadata(entry.path().join(DB_FILE)).ok()?;
        Some(format!(
            "{} ({} MB) holds a copy of the store, as secret as the store: an earlier salsa's \
             `salsa store backup` was cut short and left it, or is still running. Remove it when \
             no backup runs",
            entry.path().display(),
            copy.len().div_ceil(1_000_000)
        ))
    });
    left.collect()
}

/// The files and directories of `state` a backup holds besides the store, read now (the
/// recordings opened).
fn read_items(state: &Path, recordings: bool) -> Result<BTreeMap<PathBuf, Item>> {
    let mut items = BTreeMap::new();
    let node = state.join(NODE_FILE);
    if node.is_file() {
        items.insert(PathBuf::from(NODE_FILE), file_item(&node, false)?);
    }
    for dir in DIRS.into_iter().filter(|d| recordings || *d != SPOOL) {
        walk(state, Path::new(dir), &mut items)?;
    }
    if let Some(Item::File { bytes, .. }) = items.get_mut(Path::new(ANCHOR_LOG)) {
        // A line still being appended: the server's own start leaves it out too.
        let whole = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        bytes.truncate(whole);
    }
    Ok(items)
}

/// `rel` under `state`, and everything in it, into `items`: directories and regular files whose
/// names don't start with `.`. Nothing when it isn't there. One of the state directory's own
/// directories may be a symlink (a spool moved to a disk of its own), and is followed, as the
/// server follows it; a symlink inside one is refused, never left out unsaid (a key that was one
/// would be missing from the restored server).
fn walk(state: &Path, rel: &Path, items: &mut BTreeMap<PathBuf, Item>) -> Result<()> {
    let path = state.join(rel);
    let top = rel.components().count() == 1;
    let meta = match if top {
        std::fs::metadata(&path)
    } else {
        std::fs::symlink_metadata(&path)
    } {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    if meta.file_type().is_symlink() {
        bail!(
            "{} is a symbolic link: a backup holds files and directories only, so put the file it \
             points to in its place",
            path.display()
        );
    }
    if meta.is_file() {
        let recording = rel.starts_with(SPOOL);
        items.insert(rel.to_owned(), file_item(&path, recording)?);
    } else if meta.is_dir() {
        items.insert(rel.to_owned(), Item::Dir);
        let mut names: Vec<_> = std::fs::read_dir(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<std::io::Result<_>>()?;
        names.sort();
        for name in names {
            if !name.as_encoded_bytes().starts_with(b".") {
                walk(state, &rel.join(name), items)?;
            }
        }
    }
    Ok(())
}

/// The file at `path`: read now, or for a recording opened now.
fn file_item(path: &Path, recording: bool) -> Result<Item> {
    let read = || -> std::io::Result<Item> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let mode = meta.permissions().mode() & 0o777;
        if recording {
            return Ok(Item::Recording {
                mode,
                file,
                len: meta.len(),
            });
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Item::File { mode, bytes })
    };
    read().with_context(|| format!("reading {}", path.display()))
}

/// What `state` holds that the backup of `items` leaves out, by name.
fn left_out(state: &Path, items: &BTreeMap<PathBuf, Item>) -> Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(state)
        .with_context(|| format!("reading {}", state.display()))?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<_>>()?;
    names.retain(|n| {
        !n.starts_with('.') && n != DB_FILE && !items.contains_key(Path::new(n.as_str()))
    });
    // The store's own files beside it.
    names.retain(|n| !n.starts_with(&format!("{DB_FILE}-")));
    names.sort();
    Ok(names)
}

fn write_archive(
    sink: impl Write,
    manifest: &Manifest,
    store: &File,
    items: &BTreeMap<PathBuf, Item>,
    say: Option<&dyn Fn(String)>,
) -> Result<()> {
    let mtime = store::now_ms() / 1000;
    let header = |size: u64, mode: u32, kind: tar::EntryType| {
        let mut h = tar::Header::new_ustar();
        h.set_size(size);
        h.set_mode(mode);
        h.set_mtime(mtime);
        h.set_entry_type(kind);
        h
    };
    let mut tar = tar::Builder::new(sink);
    let mut tally = Tally::new();
    // An entry, counted into the tally as it is written.
    let mut append = |path: &Path, kind, mode, size, data: &mut dyn Read| {
        tally.entry(path, kind == tar::EntryType::Directory, size);
        tar.append_data(&mut header(size, mode, kind), path, tally.read(data))
    };
    let file = tar::EntryType::Regular;
    let json = serde_json::to_vec_pretty(manifest)?;
    append(
        Path::new(MANIFEST),
        file,
        0o600,
        json.len() as u64,
        &mut &json[..],
    )?;
    let size = store.metadata()?.len();
    append(
        Path::new(DB_FILE),
        file,
        0o600,
        size,
        &mut Said {
            // No more than the header says, and large reads: the store may be gigabytes.
            inner: std::io::BufReader::with_capacity(1 << 20, store.take(size)),
            done: 0,
            size,
            last: Instant::now(),
            say,
        },
    )?;
    for (path, item) in items {
        match item {
            Item::Dir => append(
                path,
                tar::EntryType::Directory,
                0o700,
                0,
                &mut std::io::empty(),
            )?,
            Item::File { mode, bytes } => {
                append(path, file, *mode, bytes.len() as u64, &mut &bytes[..])?
            }
            Item::Recording {
                mode,
                file: rec,
                len,
            } => append(
                path,
                file,
                *mode,
                *len,
                &mut ExactLen {
                    file: rec,
                    left: *len,
                    path,
                },
            )?,
        }
    }
    let end = serde_json::to_vec_pretty(&tally.end())?;
    tar.append_data(
        &mut header(end.len() as u64, 0o600, tar::EntryType::Regular),
        END,
        &end[..],
    )?;
    tar.into_inner()?.flush()?;
    Ok(())
}

/// A recording's first `left` bytes, the length the archive's header gave: an error naming it
/// when the file ends before (only a file cut short since it was opened would).
struct ExactLen<'a> {
    file: &'a File,
    left: u64,
    path: &'a Path,
}

impl Read for ExactLen<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if want == 0 {
            return Ok(0);
        }
        match self.file.read(&mut buf[..want])? {
            0 => Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!(
                    "{} was cut short while it was backed up",
                    self.path.display()
                ),
            )),
            n => {
                self.left -= n as u64;
                Ok(n)
            }
        }
    }
}

/// What a backup holds besides the store: its directories, and how many files, how many of them
/// recordings.
struct Shape {
    dirs: Vec<&'static str>,
    files: usize,
    recordings: usize,
}

/// The [`Shape`] of the paths in `entries`, each with whether it is a directory.
fn shape<'a>(entries: impl Iterator<Item = (&'a PathBuf, bool)>) -> Shape {
    let (mut dirs, mut files, mut recordings) = (Vec::new(), 0, 0);
    for (path, dir) in entries {
        match DIRS.into_iter().find(|d| path == Path::new(d)) {
            Some(top) => dirs.push(top),
            None if dir => {}
            None => {
                files += 1;
                recordings += usize::from(
                    path.starts_with(SPOOL) && path.extension().is_some_and(|e| e == "rec"),
                );
            }
        }
    }
    dirs.sort_by_key(|d| DIRS.iter().position(|x| x == d));
    Shape {
        dirs,
        files,
        recordings,
    }
}

/// What a backup or a restore says it did.
fn summary(did: &str, state: &Path, manifest: &Manifest, shape: &Shape) -> String {
    let dirs: Vec<String> = shape
        .dirs
        .iter()
        .map(|d| match *d {
            SPOOL => match shape.recordings {
                1 => format!("{d}/ (1 recording)"),
                n => format!("{d}/ ({n} recordings)"),
            },
            d => format!("{d}/"),
        })
        .collect();
    let audit = match manifest.audit_seq {
        0 => "an empty audit log".to_owned(),
        n => format!("audit entries 1–{n}"),
    };
    let mut out = format!(
        "{did} {}: the store (schema version {}, {audit}), {}; {} files",
        state.display(),
        manifest.schema_version,
        dirs.join(", "),
        shape.files,
    );
    if !manifest.left_out.is_empty() {
        out.push_str(&format!("; left out: {}", manifest.left_out.join(", ")));
    }
    out.push('\n');
    out
}

/// `salsa store restore`: the backup read from `from` (stdin with none, or `-`) into `state`,
/// which must be empty or not there.
pub fn restore(state: &Path, from: Option<&Path>) -> Result<String> {
    match std::fs::read_dir(state) {
        Ok(mut entries) => {
            if let Some(first) = entries.next() {
                bail!(
                    "{} isn't empty (it holds {}): restore into a new, empty state directory (a \
                     new volume)",
                    state.display(),
                    first?.file_name().to_string_lossy()
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state)
            .with_context(|| format!("making {}", state.display()))?,
        Err(e) => return Err(e).with_context(|| format!("reading {}", state.display())),
    }
    let source: Box<dyn Read> = match from {
        None => Box::new(std::io::stdin().lock()),
        Some(p) if p == Path::new("-") => Box::new(std::io::stdin().lock()),
        Some(p) => Box::new(File::open(p).with_context(|| format!("opening {}", p.display()))?),
    };
    let staging = tempfile::Builder::new()
        .prefix(".restore-")
        .tempdir_in(state)
        .with_context(|| format!("making a scratch directory in {}", state.display()))?;
    let (manifest, items) = unpack(source, staging.path())?;
    let db = staging.path().join(DB_FILE);
    if !db.is_file() {
        bail!("the backup holds no {DB_FILE}");
    }
    let version = store::file_version(&db)?;
    if version != manifest.schema_version {
        bail!(
            "the backup's {DB_FILE} is at schema version {version}, and its {MANIFEST} says {}",
            manifest.schema_version
        );
    }
    if version > SCHEMA_VERSION {
        bail!(
            "the backup's store is at schema version {version}, from salsa {}; this salsa knows \
             {SCHEMA_VERSION}: restore it with that salsa or a newer one",
            manifest.salsa
        );
    }
    let checked = if version == SCHEMA_VERSION {
        match crate::anchors::audit_verified(staging.path())? {
            Ok((last, anchored)) => {
                let anchored = match anchored {
                    Some((seq, anchor)) => {
                        format!("anchored through entry {seq} (anchor {anchor})")
                    }
                    None => "not anchored yet".to_owned(),
                };
                match last {
                    0 => format!("an empty audit log: ok; {anchored}\n"),
                    last => format!("audit entries 1–{last}: ok; {anchored}\n"),
                }
            }
            Err(e) => bail!("the backup's audit log doesn't verify: {e}"),
        }
    } else {
        format!(
            "the store is at schema version {version}, and this salsa's is {SCHEMA_VERSION}: \
             salsa audit verify of the salsa that runs it checks its audit log\n"
        )
    };
    let mut tops: Vec<PathBuf> = items
        .keys()
        .filter_map(|p| p.components().next())
        .map(|c| PathBuf::from(c.as_os_str()))
        .collect();
    tops.push(PathBuf::from(DB_FILE));
    tops.sort();
    tops.dedup();
    for top in &tops {
        std::fs::rename(staging.path().join(top), state.join(top))
            .with_context(|| format!("moving {} into {}", top.display(), state.display()))?;
    }
    let _ = std::fs::set_permissions(state, std::fs::Permissions::from_mode(0o700));
    Ok(format!(
        "{}{checked}from the backup salsa {} took of {} at {}. Start salsa serve on it.\n",
        summary(
            "restored",
            state,
            &manifest,
            &shape(items.iter().map(|(p, dir)| (p, *dir)))
        ),
        manifest.salsa,
        manifest.from,
        manifest.taken_at,
    ))
}

/// Reads the archive from `source` into `dir`: its manifest, and the paths it held besides the
/// store, each with whether it is a directory.
fn unpack(source: impl Read, dir: &Path) -> Result<(Manifest, BTreeMap<PathBuf, bool>)> {
    let not_a_backup = || anyhow::anyhow!("this isn't a backup that salsa store backup wrote");
    let cut_short = |at: String| {
        anyhow::anyhow!(
            "the backup is cut short {at}: it was cut while it was written or copied (a full \
             disk, an interrupted docker exec or copy), and nothing was restored; restore a whole \
             copy"
        )
    };
    let mut archive = tar::Archive::new(source);
    let mut entries = archive.entries().context("reading the backup")?;
    let mut tally = Tally::new();
    let manifest: Manifest = {
        // Not even a tar: it says so, with what the reader found.
        let mut first = entries
            .next()
            .ok_or_else(not_a_backup)?
            .map_err(|e| anyhow::Error::new(e).context(not_a_backup()))?;
        if first.path()?.as_ref() != Path::new(MANIFEST) || first.size() > MAX_MANIFEST {
            return Err(not_a_backup());
        }
        tally.entry(Path::new(MANIFEST), false, first.size());
        let mut json = Vec::new();
        tally.read(&mut first).read_to_end(&mut json)?;
        serde_json::from_slice(&json).map_err(|_| not_a_backup())?
    };
    if manifest.format != FORMAT {
        bail!(
            "the backup is of format {}, from salsa {}; this salsa reads format {FORMAT}",
            manifest.format,
            manifest.salsa
        );
    }
    let mut items = BTreeMap::new();
    let mut last = PathBuf::from(MANIFEST);
    loop {
        let Some(entry) = entries.next() else {
            return Err(cut_short(format!(
                "after {}, without its {END}",
                last.display()
            )));
        };
        let mut entry = entry.with_context(|| {
            format!(
                "the backup is cut short or damaged after {}",
                last.display()
            )
        })?;
        let path = entry.path()?.into_owned();
        let shown = path.display().to_string();
        if path == Path::new(END) {
            let mut json = Vec::new();
            (&mut entry).take(MAX_MANIFEST).read_to_end(&mut json)?;
            if json.len() as u64 != entry.size() {
                return Err(cut_short(format!("in its {END}")));
            }
            let end: End = serde_json::from_slice(&json)
                .with_context(|| format!("reading the backup's {END}"))?;
            let read = tally.end();
            if end != read {
                bail!(
                    "the backup doesn't hold what its {END} says ({} entries, {} bytes, sha256 \
                     {}; read {} entries, {} bytes, sha256 {}): it was changed or damaged since \
                     it was taken; nothing was restored",
                    end.entries,
                    end.bytes,
                    end.sha256,
                    read.entries,
                    read.bytes,
                    read.sha256
                );
            }
            // Whatever a copy left after it (padding, or a cut in the archive's closing blocks) is
            // nothing a restore needs; another entry is something the backup never wrote.
            if let Some(Ok(more)) = entries.next() {
                bail!(
                    "the backup holds {} after its {END}, which salsa store backup never writes",
                    more.path()?.display()
                );
            }
            return Ok((manifest, items));
        }
        let allowed = path.components().all(|c| matches!(c, Component::Normal(_)))
            && match path.components().next() {
                Some(Component::Normal(top)) => {
                    let top = top.to_string_lossy();
                    (top == DB_FILE || top == NODE_FILE) && path.components().count() == 1
                        || DIRS.contains(&top.as_ref())
                }
                _ => false,
            };
        if !allowed {
            bail!("the backup holds {shown}, which isn't part of a state directory's backup");
        }
        let to = dir.join(&path);
        if let Some(parent) = to.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        let kind = entry.header().entry_type();
        tally.entry(&path, kind == tar::EntryType::Directory, entry.size());
        match kind {
            tar::EntryType::Directory => {
                match DirBuilder::new().mode(0o700).create(&to) {
                    Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                        return Err(e).with_context(|| format!("making {shown}"));
                    }
                    _ => {}
                }
                items.insert(path.clone(), true);
            }
            tar::EntryType::Regular => {
                // Never executable, nor writable by others.
                let mode = entry.header().mode()? & 0o644;
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&to)
                    .with_context(|| format!("writing {shown}"))?;
                let size = entry.size();
                let copied = std::io::copy(&mut tally.read(&mut entry), &mut file)
                    .with_context(|| format!("writing {shown}"))?;
                if copied != size {
                    return Err(cut_short(format!("in {shown}")));
                }
                file.sync_all()?;
                if path != Path::new(DB_FILE) {
                    items.insert(path.clone(), false);
                }
            }
            other => bail!("the backup holds {shown}, a {other:?}: only files and directories"),
        }
        last = path;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tar: &mut tar::Builder<Vec<u8>>, path: &str, data: &[u8], kind: tar::EntryType) {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o600);
        h.set_entry_type(kind);
        // `append_data` refuses `..`, as a hostile archive wouldn't: write the name raw.
        h.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
        h.set_cksum();
        tar.append(&h, data).unwrap();
    }

    fn manifest_of() -> Manifest {
        Manifest {
            format: FORMAT,
            salsa: "0.1.0".into(),
            commit: None,
            taken_at: "2026-12-13T00:00:00Z".into(),
            from: "/var/lib/salsa".into(),
            schema_version: SCHEMA_VERSION,
            audit_seq: 0,
            audit_head: "00".repeat(32),
            left_out: vec![],
        }
    }

    fn manifest() -> Vec<u8> {
        serde_json::to_vec(&manifest_of()).unwrap()
    }

    /// A restore refuses what isn't a backup, and an archive whose entries would land outside
    /// the state directory or aren't plain files, before it moves anything into place.
    #[test]
    fn a_restore_refuses_what_a_backup_never_holds() {
        type Entry<'a> = (&'a str, &'a [u8], tar::EntryType);
        let cases: [(&[Entry], &str); 5] = [
            (
                &[("etc/passwd", b"x", tar::EntryType::Regular)],
                "isn't a backup that salsa store backup wrote",
            ),
            (
                &[
                    (MANIFEST, &manifest(), tar::EntryType::Regular),
                    ("keys/../../escape", b"x", tar::EntryType::Regular),
                ],
                "the backup holds keys/../../escape, which isn't part",
            ),
            (
                &[
                    (MANIFEST, &manifest(), tar::EntryType::Regular),
                    ("flight/s-1.jsonl", b"x", tar::EntryType::Regular),
                ],
                "the backup holds flight/s-1.jsonl, which isn't part",
            ),
            (
                &[
                    (MANIFEST, &manifest(), tar::EntryType::Regular),
                    ("keys/ca", b"", tar::EntryType::Symlink),
                ],
                "a Symlink: only files and directories",
            ),
            (
                &[(MANIFEST, &manifest(), tar::EntryType::Regular)],
                "the backup holds no salsa.db",
            ),
        ];
        for (entries, want) in cases {
            // Whole, with its end: refused for what it holds, never for being cut short.
            let mut tar = tar::Builder::new(Vec::new());
            let mut tally = Tally::new();
            for (path, data, kind) in entries {
                entry(&mut tar, path, data, *kind);
                let dir = *kind == tar::EntryType::Directory;
                tally.entry(Path::new(path), dir, data.len() as u64);
                std::io::copy(&mut tally.read(*data), &mut std::io::sink()).unwrap();
            }
            let end = serde_json::to_vec(&tally.end()).unwrap();
            entry(&mut tar, END, &end, tar::EntryType::Regular);
            let bytes = tar.into_inner().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("b.tar");
            std::fs::write(&archive, bytes).unwrap();
            let state = dir.path().join("state");
            let err = format!("{:#}", restore(&state, Some(&archive)).unwrap_err());
            assert!(err.contains(want), "{want}: {err}");
            // Nothing was moved into place, and nothing was written beside it.
            assert_eq!(std::fs::read_dir(&state).unwrap().count(), 0, "{want}");
            assert!(!dir.path().join("escape").exists());
        }
        // Not a tar at all.
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("hostname");
        std::fs::write(&archive, b"salsa-lab-s1-docker\n").unwrap();
        let err = format!(
            "{:#}",
            restore(&dir.path().join("state"), Some(&archive)).unwrap_err()
        );
        assert!(
            err.starts_with("this isn't a backup that salsa store backup wrote: "),
            "{err}"
        );
    }

    /// A killed backup leaves its copy of the store: a start removes it, and leaves that of a backup
    /// still running, one that begins, and everything else.
    #[test]
    fn a_start_removes_the_copy_a_killed_backup_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        drop(store::Store::open(&state).unwrap());
        let made = |name: &str, copy: bool| {
            let path = state.join(name);
            std::fs::create_dir(&path).unwrap();
            if copy {
                std::fs::write(path.join(DB_FILE), "a copy").unwrap();
            }
            path
        };
        let killed = made(".backup-copy-killed", true);
        let running = made(".backup-copy-running", true);
        let begins = made(".backup-copy-begins", false);
        let other = made(".backup-mine", true);
        let held = File::open(&running).unwrap();
        held.try_lock().unwrap();
        assert_eq!(remove_left(&state), [killed]);
        assert!(running.is_dir() && begins.is_dir() && other.is_dir());
        assert!(state.join(DB_FILE).is_file());
        // A backup's own is held while it is taken, and gone after it.
        backup(&state, Some(&dir.path().join("a.tar")), true).unwrap();
        drop(held);
        assert_eq!(remove_left(&state), [running]);
    }

    /// What a killed backup of a salsa from before the lock left: a start can't tell it from one
    /// still being taken, so it says what it is and leaves it.
    #[test]
    fn a_start_says_what_an_older_backup_left() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join(".backup-qPceTH");
        std::fs::create_dir(&old).unwrap();
        assert!(older_left(dir.path()).is_empty());
        std::fs::write(old.join(DB_FILE), vec![0; 1_500_000]).unwrap();
        let ours = dir.path().join(".backup-copy-qPceTH");
        std::fs::create_dir(&ours).unwrap();
        std::fs::write(ours.join(DB_FILE), "a copy").unwrap();
        assert_eq!(
            older_left(dir.path()),
            [format!(
                "{} (2 MB) holds a copy of the store, as secret as the store: an earlier salsa's \
                 `salsa store backup` was cut short and left it, or is still running. Remove it \
                 when no backup runs",
                old.display()
            )]
        );
        assert!(old.join(DB_FILE).is_file());
    }

    /// A state directory's own directory that is a symlink is followed, and a symlink inside one
    /// is refused: a backup never leaves a key out without saying so.
    #[test]
    fn a_backup_follows_a_moved_directory_and_refuses_a_link_inside_one() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (state, elsewhere) = (dir.path().join("state"), dir.path().join("disk"));
        std::fs::create_dir_all(state.join("keys")).unwrap();
        std::fs::write(state.join("keys/ssh-user-ca"), b"ca").unwrap();
        std::fs::create_dir_all(elsewhere.join("spool")).unwrap();
        std::fs::write(elsewhere.join("spool/s-1.rec"), b"rec").unwrap();
        symlink(elsewhere.join("spool"), state.join(SPOOL)).unwrap();
        let items = read_items(&state, true).unwrap();
        assert!(matches!(items.get(Path::new(SPOOL)), Some(Item::Dir)));
        assert!(matches!(
            items.get(Path::new("spool/s-1.rec")),
            Some(Item::Recording { len: 3, .. })
        ));
        assert!(left_out(&state, &items).unwrap().is_empty());

        std::fs::write(elsewhere.join("instance.key"), b"key").unwrap();
        symlink(
            elsewhere.join("instance.key"),
            state.join("keys/instance.key"),
        )
        .unwrap();
        let err = format!("{:#}", read_items(&state, true).err().unwrap());
        assert!(
            err.contains("keys/instance.key is a symbolic link: a backup holds files"),
            "{err}"
        );
    }

    /// A backup cut short anywhere, at an entry's boundary too (a full disk, an interrupted
    /// `docker exec` or copy), is refused, as is one changed since it was taken or with more after
    /// its end: only the whole archive unpacks.
    #[test]
    fn a_restore_refuses_a_backup_that_isnt_whole() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        for (path, bytes) in [
            ("node", &b"n-1"[..]),
            ("keys/ssh-user-ca", &[7; 411][..]),
            ("keys/vault/master.key", &[8; 32][..]),
            ("anchors/anchors.jsonl", b"{}\n"),
            ("spool/s-1.rec", &[9; 2000][..]),
        ] {
            std::fs::create_dir_all(state.join(path).parent().unwrap()).unwrap();
            std::fs::write(state.join(path), bytes).unwrap();
        }
        let store = dir.path().join("store");
        std::fs::write(&store, [1; 3000]).unwrap();
        let items = read_items(&state, true).unwrap();
        let mut whole = Vec::new();
        write_archive(
            &mut whole,
            &manifest_of(),
            &File::open(&store).unwrap(),
            &items,
            None,
        )
        .unwrap();
        let unpack_into = |bytes: &[u8]| {
            let to = tempfile::tempdir_in(dir.path()).unwrap();
            unpack(bytes, to.path()).map(|(_, items)| items)
        };
        let got = unpack_into(&whole).unwrap();
        assert!(
            got.contains_key(Path::new("keys/vault/master.key")),
            "{got:?}"
        );

        // Where an entry's header, and its bytes, start.
        let at = |name: &str| {
            let mut archive = tar::Archive::new(&whole[..]);
            let found = archive
                .entries()
                .unwrap()
                .map(Result::unwrap)
                .find(|e| e.path().unwrap() == Path::new(name))
                .unwrap();
            let at = (found.raw_header_position(), found.raw_file_position());
            (at.0 as usize, (at.1 + found.size()) as usize)
        };
        // Whole once the end entry's last byte is in: what follows is padding and closing blocks.
        let (_, whole_at) = at(END);
        for cut in (0..whole.len()).step_by(32) {
            let unpacked = unpack_into(&whole[..cut]);
            assert_eq!(
                unpacked.is_ok(),
                cut >= whole_at,
                "cut at {cut} of {}",
                whole.len()
            );
            if let Err(e) = unpacked {
                // Past the manifest, it says it was cut.
                let err = format!("{e:#}");
                assert!(
                    err.starts_with("the backup is cut short ") || err.contains("isn't a backup"),
                    "cut at {cut}: {err}"
                );
            }
        }
        // Cut just before the CA's key, as a backup once found restored as ok was.
        let (ca, _) = at("keys/ssh-user-ca");
        let err = format!("{:#}", unpack_into(&whole[..ca]).unwrap_err());
        assert!(
            err.starts_with(
                "the backup is cut short after keys, without its salsa-backup-end.json: it was \
                 cut while"
            ),
            "{err}"
        );

        // A byte of the store changed.
        let mut changed = whole.clone();
        let db = changed
            .windows(3000)
            .position(|w| w.iter().all(|&b| b == 1))
            .unwrap();
        changed[db + 1500] = 2;
        let err = format!("{:#}", unpack_into(&changed).unwrap_err());
        assert!(
            err.contains("the backup doesn't hold what its salsa-backup-end.json says"),
            "{err}"
        );

        // An entry after the end.
        let mut more = tar::Builder::new(whole[..whole.len() - 1024].to_vec());
        entry(&mut more, "keys/late", b"x", tar::EntryType::Regular);
        let err = format!(
            "{:#}",
            unpack_into(&more.into_inner().unwrap()).unwrap_err()
        );
        assert!(
            err.contains("the backup holds keys/late after its salsa-backup-end.json"),
            "{err}"
        );
    }

    /// A restore writes into an empty state directory only.
    #[test]
    fn a_restore_refuses_a_state_directory_that_holds_anything() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DB_FILE), b"").unwrap();
        let err = format!(
            "{:#}",
            restore(dir.path(), Some(Path::new("/nonexistent"))).unwrap_err()
        );
        assert!(
            err.contains("isn't empty (it holds salsa.db): restore into a new, empty"),
            "{err}"
        );
    }
}
