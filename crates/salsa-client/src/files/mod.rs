//! This computer's files, for the sessions of its desktop: an SFTP version 3 server
//! (draft-ietf-secsh-filexfer-02) in the process, over one of the link's streams each. Nothing
//! listens on a port, and no shell comes with it.
//!
//! - **What it speaks** is what Salsa's adapter uses, and OpenSSH's `sftp` program: reading,
//!   writing, listing, making, renaming and removing, with OpenSSH's `posix-rename`, `fsync` and
//!   `limits` extensions. Links aren't made, and owners aren't changed.
//! - **[`DEFAULT_FOLDER`]**, an extension of its own with no arguments, answers a `NAME`: the
//!   folder an upload goes to unless the person picks one, their Downloads.
//! - **One request at a time,** in order, as OpenSSH's server works: a peer may send many ahead,
//!   and they wait in the stream. So it holds one request and one answer, [`MAX_PACKET`] each.
//! - **Whose rights:** the signed-in person's, never the system's ([`person`]).
//! - **A file that was being written** when the stream ends, made new for it (`EXCL`), is removed:
//!   its writer is gone, and nobody else knows its name.
//! - **While the screen is locked** a stream that is open takes nothing new: no listing, no file to
//!   open, no change by a path. What is open goes on to its end, and a file this stream made may
//!   still get its name, or be removed ([`Server::unlocked`]).
//! - **Windows' paths** are [`paths`]'.

mod local;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub mod lock;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub mod paths;
pub mod person;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::remote::Pipe;

/// The extension that names the folder uploads go to.
pub const DEFAULT_FOLDER: &str = "default-folder@salsa";
const POSIX_RENAME: &str = "posix-rename@openssh.com";
const FSYNC: &str = "fsync@openssh.com";
const LIMITS: &str = "limits@openssh.com";

/// The longest request it takes, as OpenSSH's.
const MAX_PACKET: usize = 256 * 1024;
/// The most bytes of one read or write: a packet's, with room for the rest of it.
const MAX_IO: usize = MAX_PACKET - 1024;
/// The most files and folders open on one stream.
const MAX_HANDLES: usize = 64;
/// The most entries of one answer to `READDIR`.
const MAX_ENTRIES: usize = 128;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const FSTAT: u8 = 8;
const SETSTAT: u8 = 9;
const FSETSTAT: u8 = 10;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED: u8 = 200;
const EXTENDED_REPLY: u8 = 201;

const OK: u32 = 0;
const EOF: u32 = 1;
const NO_SUCH_FILE: u32 = 2;
const PERMISSION_DENIED: u32 = 3;
const FAILURE: u32 = 4;
const BAD_MESSAGE: u32 = 5;
const UNSUPPORTED: u32 = 8;

const FLAG_READ: u32 = 0x01;
const FLAG_WRITE: u32 = 0x02;
const FLAG_APPEND: u32 = 0x04;
const FLAG_CREAT: u32 = 0x08;
const FLAG_TRUNC: u32 = 0x10;
const FLAG_EXCL: u32 = 0x20;

const HAS_SIZE: u32 = 0x01;
const HAS_OWNER: u32 = 0x02;
const HAS_MODE: u32 = 0x04;
const HAS_TIMES: u32 = 0x08;
const HAS_EXTENDED: u32 = 0x8000_0000;

const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;
const S_IFIFO: u32 = 0o010_000;

/// The person's own folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    /// What a relative path is relative to.
    pub home: PathBuf,
    /// Where an upload goes unless another folder is picked.
    pub uploads: PathBuf,
}

/// A request that failed: its status and the words for the person.
#[derive(Debug)]
struct Fail(u32, String);

type Done<T> = Result<T, Fail>;

impl From<paths::Bad> for Fail {
    fn from(bad: paths::Bad) -> Self {
        Self(FAILURE, bad.0)
    }
}

/// Windows' codes for a file another program has open in a way that shuts others out.
const SHARING_VIOLATION: i32 = 32;
const LOCK_VIOLATION: i32 = 33;

/// The status for what the system answered about `path`.
fn failed(e: &io::Error, path: &Path) -> Fail {
    let name = local::shown(path);
    let busy =
        cfg!(windows) && matches!(e.raw_os_error(), Some(SHARING_VIOLATION | LOCK_VIOLATION));
    match e.kind() {
        _ if busy => Fail(FAILURE, format!("{name} is open in another program")),
        io::ErrorKind::NotFound => Fail(NO_SUCH_FILE, format!("{name} doesn't exist")),
        io::ErrorKind::PermissionDenied => {
            Fail(PERMISSION_DENIED, format!("{name}: no permission"))
        }
        io::ErrorKind::ReadOnlyFilesystem => {
            Fail(PERMISSION_DENIED, format!("{name} is on a read-only disk"))
        }
        io::ErrorKind::AlreadyExists => Fail(FAILURE, format!("{name} exists already")),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            Fail(FAILURE, "this computer's disk is full".into())
        }
        _ => Fail(FAILURE, format!("{name}: {e}")),
    }
}

/// A request's fields, read in order.
#[derive(Clone, Copy)]
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Done<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| Fail(BAD_MESSAGE, "a request cut short".into()))?;
        self.0 = rest;
        Ok(head)
    }
    fn u32(&mut self) -> Done<u32> {
        let mut b = [0; 4];
        b.copy_from_slice(self.take(4)?);
        Ok(u32::from_be_bytes(b))
    }
    fn u64(&mut self) -> Done<u64> {
        let mut b = [0; 8];
        b.copy_from_slice(self.take(8)?);
        Ok(u64::from_be_bytes(b))
    }
    fn string(&mut self) -> Done<&'a [u8]> {
        let n = self.u32()?;
        self.take(n as usize)
    }
    fn attrs(&mut self) -> Done<Attrs> {
        let flags = self.u32()?;
        let mut a = Attrs::default();
        if flags & HAS_SIZE != 0 {
            a.size = Some(self.u64()?);
        }
        if flags & HAS_OWNER != 0 {
            a.owner = Some((self.u32()?, self.u32()?));
        }
        if flags & HAS_MODE != 0 {
            a.mode = Some(self.u32()?);
        }
        if flags & HAS_TIMES != 0 {
            a.times = Some((self.u32()?, self.u32()?));
        }
        if flags & HAS_EXTENDED != 0 {
            for _ in 0..self.u32()? {
                self.string()?;
                self.string()?;
            }
        }
        Ok(a)
    }
}

/// An answer being written: its length goes in as it is sent.
struct Answer(Vec<u8>);

impl Answer {
    fn start(&mut self, kind: u8) {
        self.0.clear();
        self.0.extend_from_slice(&[0, 0, 0, 0, kind]);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn string(&mut self, s: &[u8]) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s);
    }
    fn attrs(&mut self, a: &Attrs) {
        let mut flags = 0;
        for (has, flag) in [
            (a.size.is_some(), HAS_SIZE),
            (a.owner.is_some(), HAS_OWNER),
            (a.mode.is_some(), HAS_MODE),
            (a.times.is_some(), HAS_TIMES),
        ] {
            if has {
                flags |= flag;
            }
        }
        self.u32(flags);
        if let Some(size) = a.size {
            self.u64(size);
        }
        if let Some((user, group)) = a.owner {
            self.u32(user);
            self.u32(group);
        }
        if let Some(mode) = a.mode {
            self.u32(mode);
        }
        if let Some((read, written)) = a.times {
            self.u32(read);
            self.u32(written);
        }
    }
    fn status(&mut self, id: u32, code: u32, words: &str) {
        self.start(STATUS);
        self.u32(id);
        self.u32(code);
        self.string(words.as_bytes());
        self.string(b"en");
    }
    fn send(&mut self, pipe: &mut dyn Pipe) -> io::Result<()> {
        let length = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&length.to_be_bytes());
        pipe.write_all(&self.0)
    }
}

/// A file's attributes, those that are known or asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Attrs {
    size: Option<u64>,
    owner: Option<(u32, u32)>,
    mode: Option<u32>,
    /// Read and written, in seconds since 1970.
    times: Option<(u32, u32)>,
}

impl Attrs {
    fn folder() -> Self {
        Self {
            mode: Some(S_IFDIR | 0o755),
            ..Self::default()
        }
    }

    fn of(meta: &Metadata) -> Self {
        let secs = |at: io::Result<SystemTime>| {
            at.ok()
                .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
        };
        Self {
            size: Some(meta.len()),
            owner: local::owner(meta),
            mode: Some(local::mode(meta)),
            times: Some((secs(meta.accessed()), secs(meta.modified()))),
        }
    }
}

/// Where a request's path is.
enum Place {
    /// Windows' top, whose folders are the drives.
    #[cfg_attr(not(windows), allow(dead_code))]
    Top,
    At(PathBuf),
}

impl Place {
    /// The path, for a request the top can't take.
    fn path(self) -> Done<PathBuf> {
        match self {
            Self::At(path) => Ok(path),
            Self::Top => Err(Fail(
                PERMISSION_DENIED,
                "only drives are there: open one first".into(),
            )),
        }
    }
}

enum Open {
    File {
        file: File,
        path: PathBuf,
        /// Made new by this stream: removed if the stream ends before it is closed.
        fresh: bool,
    },
    Folder(Box<dyn Iterator<Item = (Vec<u8>, Attrs)>>),
}

/// What a request came to, beside a status.
enum Said {
    Done,
    /// The answer is written.
    Written,
}

struct Server<'a> {
    folders: &'a Folders,
    open: HashMap<u32, Open>,
    next: u32,
    /// The files this stream made new that haven't been renamed or removed, the last
    /// [`MAX_HANDLES`] of them.
    made: Vec<PathBuf>,
    locked: &'a mut dyn FnMut() -> bool,
    out: Answer,
}

/// Serves `folders`' person over `pipe` until it ends, or the peer breaks the protocol. `locked`
/// says whether the screen is locked now.
pub fn serve(
    pipe: &mut dyn Pipe,
    folders: &Folders,
    locked: &mut dyn FnMut() -> bool,
) -> io::Error {
    let mut server = Server {
        folders,
        open: HashMap::new(),
        next: 0,
        made: Vec::new(),
        locked,
        out: Answer(Vec::new()),
    };
    let ended = server.run(pipe);
    for open in server.open.into_values() {
        if let Open::File {
            file,
            path,
            fresh: true,
        } = open
        {
            drop(file);
            if let Err(e) = std::fs::remove_file(&path) {
                eprintln!("salsa-client: removing {}: {e}", path.display());
            }
        }
    }
    ended
}

impl Server<'_> {
    fn run(&mut self, pipe: &mut dyn Pipe) -> io::Error {
        let wrong = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
        let mut request = Vec::new();
        let mut first = true;
        loop {
            let mut head = [0; 5];
            if let Err(e) = pipe.read_exact(&mut head) {
                return e;
            }
            let [a, b, c, d, kind] = head;
            let length = u32::from_be_bytes([a, b, c, d]) as usize;
            // Every request has a number (INIT its version) after its kind.
            if !(5..=MAX_PACKET).contains(&length) {
                return wrong("a request of a length no request has");
            }
            if first != (kind == INIT) {
                return wrong("a request out of order");
            }
            request.resize(length - 1, 0);
            if let Err(e) = pipe.read_exact(&mut request) {
                return e;
            }
            let (id, rest) = request.split_at(4);
            let id = u32::from_be_bytes([id[0], id[1], id[2], id[3]]);
            if first {
                first = false;
                self.out.start(VERSION);
                self.out.u32(3);
                for (name, version) in [
                    (POSIX_RENAME, "1"),
                    (FSYNC, "1"),
                    (LIMITS, "1"),
                    (DEFAULT_FOLDER, "1"),
                ] {
                    self.out.string(name.as_bytes());
                    self.out.string(version.as_bytes());
                }
            } else {
                match self.answer(kind, id, &mut Fields(rest)) {
                    Ok(Said::Written) => {}
                    Ok(Said::Done) => self.out.status(id, OK, ""),
                    Err(Fail(code, words)) => self.out.status(id, code, &words),
                }
            }
            if let Err(e) = self.out.send(pipe) {
                return e;
            }
        }
    }

    fn place(&self, path: &[u8]) -> Done<Place> {
        local::place(path, &self.folders.home)
    }

    /// Refuses a request that begins something while the screen is locked. Those that end an
    /// upload under way pass: for a file this stream made, its rename within its folder, its removal,
    /// and the look at whether a name there is taken.
    fn unlocked(&mut self, kind: u8, mut f: Fields<'_>) -> Done<()> {
        let mut extension: &[u8] = b"";
        match kind {
            CLOSE | READ | WRITE | FSTAT | FSETSTAT | READDIR => return Ok(()),
            EXTENDED => extension = f.string()?,
            _ => {}
        }
        if [FSYNC.as_bytes(), LIMITS.as_bytes()].contains(&extension) || !(self.locked)() {
            return Ok(());
        }
        let mut path = || self.place(f.string()?)?.path();
        let beside =
            |made: &Path, path: &Path| path.file_name().is_some() && path.parent() == made.parent();
        let ends = match kind {
            LSTAT => {
                let path = path()?;
                self.made.iter().any(|made| beside(made, &path))
            }
            REMOVE => self.made.contains(&path()?),
            _ if kind == RENAME || extension == POSIX_RENAME.as_bytes() => {
                let (from, to) = (path()?, path()?);
                self.made.contains(&from) && beside(&from, &to)
            }
            _ => false,
        };
        if ends {
            return Ok(());
        }
        // Not PERMISSION_DENIED, in whose place the adapter puts words of its own.
        Err(Fail(FAILURE, person::LOCKED.to_owned()))
    }

    /// The file at `path` isn't one this stream still has to finish.
    fn finished(&mut self, path: &Path) {
        self.made.retain(|made| made != path);
    }

    fn answer(&mut self, kind: u8, id: u32, f: &mut Fields<'_>) -> Done<Said> {
        self.unlocked(kind, *f)?;
        match kind {
            OPEN => {
                let (path, flags, attrs) = (f.string()?, f.u32()?, f.attrs()?);
                let open = self.open_file(path, flags, &attrs)?;
                if let Open::File {
                    path, fresh: true, ..
                } = &open
                {
                    if self.made.len() >= MAX_HANDLES {
                        self.made.remove(0);
                    }
                    self.made.push(path.clone());
                }
                self.keep(id, open)
            }
            CLOSE => {
                let handle = handle(f)?;
                self.open.remove(&handle).ok_or_else(no_handle)?;
                Ok(Said::Done)
            }
            READ => self.read(id, f),
            WRITE => {
                let (handle, offset, data) = (handle(f)?, f.u64()?, f.string()?);
                let (file, path) = self.file(handle)?;
                local::write_all_at(file, data, offset).map_err(|e| failed(&e, path))?;
                Ok(Said::Done)
            }
            STAT | LSTAT => {
                let attrs = match self.place(f.string()?)? {
                    Place::Top => Attrs::folder(),
                    Place::At(path) => stat(&path, kind == STAT)?,
                };
                self.attrs(id, &attrs)
            }
            FSTAT => {
                let handle = handle(f)?;
                let attrs = match self.open.get(&handle) {
                    Some(Open::File { file, path, .. }) => {
                        Attrs::of(&file.metadata().map_err(|e| failed(&e, path))?)
                    }
                    Some(Open::Folder(_)) => Attrs::folder(),
                    None => return Err(no_handle()),
                };
                self.attrs(id, &attrs)
            }
            SETSTAT => {
                let path = self.place(f.string()?)?.path()?;
                let attrs = f.attrs()?;
                let file =
                    local::to_change(&path, attrs.size.is_some()).map_err(|e| failed(&e, &path))?;
                set(&file, &path, &attrs)
            }
            FSETSTAT => {
                let (handle, attrs) = (handle(f)?, f.attrs()?);
                let (file, path) = self.file(handle)?;
                set(file, path, &attrs)
            }
            OPENDIR => {
                let folder = self.list(f.string()?)?;
                self.keep(id, folder)
            }
            READDIR => self.entries(id, handle(f)?),
            REMOVE | RMDIR => {
                let path = self.place(f.string()?)?.path()?;
                if kind == REMOVE {
                    std::fs::remove_file(&path)
                } else {
                    std::fs::remove_dir(&path)
                }
                .map_err(|e| failed(&e, &path))?;
                self.finished(&path);
                Ok(Said::Done)
            }
            MKDIR => {
                let path = self.place(f.string()?)?.path()?;
                local::creatable(&path)?;
                std::fs::create_dir(&path).map_err(|e| failed(&e, &path))?;
                Ok(Said::Done)
            }
            REALPATH => {
                let real = match self.place(f.string()?)? {
                    Place::Top => b"/".to_vec(),
                    Place::At(path) => real(&path)?,
                };
                self.name(id, &real)
            }
            RENAME => {
                let (from, to) = self.two(f)?;
                rename_new(&from, &to)?;
                self.finished(&from);
                Ok(Said::Done)
            }
            EXTENDED => self.extended(id, f),
            _ => Err(Fail(
                UNSUPPORTED,
                "the Salsa client doesn't do that with files".into(),
            )),
        }
    }

    fn extended(&mut self, id: u32, f: &mut Fields<'_>) -> Done<Said> {
        let name = f.string()?;
        if name == POSIX_RENAME.as_bytes() {
            let (from, to) = self.two(f)?;
            local::replace(&from, &to).map_err(|e| {
                // A rename that is denied is most often over a file marked so.
                match std::fs::metadata(&to) {
                    Ok(there)
                        if e.kind() == io::ErrorKind::PermissionDenied
                            && there.permissions().readonly() =>
                    {
                        let name = local::shown(&to);
                        Fail(PERMISSION_DENIED, format!("{name} is read-only"))
                    }
                    _ => failed(&e, &to),
                }
            })?;
            self.finished(&from);
            Ok(Said::Done)
        } else if name == FSYNC.as_bytes() {
            let (file, path) = self.file(handle(f)?)?;
            file.sync_data().map_err(|e| failed(&e, path))?;
            Ok(Said::Done)
        } else if name == LIMITS.as_bytes() {
            self.out.start(EXTENDED_REPLY);
            self.out.u32(id);
            for limit in [MAX_PACKET, MAX_IO, MAX_IO, MAX_HANDLES] {
                self.out.u64(limit as u64);
            }
            Ok(Said::Written)
        } else if name == DEFAULT_FOLDER.as_bytes() {
            let uploads = real(&self.folders.uploads)?;
            self.name(id, &uploads)
        } else {
            Err(Fail(UNSUPPORTED, "no such extension".into()))
        }
    }

    /// The two paths of a rename, the second one that may be made.
    fn two(&self, f: &mut Fields<'_>) -> Done<(PathBuf, PathBuf)> {
        let (from, to) = (f.string()?, f.string()?);
        let (from, to) = (self.place(from)?.path()?, self.place(to)?.path()?);
        local::creatable(&to)?;
        Ok((from, to))
    }

    fn file(&self, handle: u32) -> Done<(&File, &Path)> {
        match self.open.get(&handle) {
            Some(Open::File { file, path, .. }) => Ok((file, path)),
            Some(Open::Folder(_)) => Err(Fail(FAILURE, "that is a folder".into())),
            None => Err(no_handle()),
        }
    }

    /// Keeps what was opened, and answers its handle.
    fn keep(&mut self, id: u32, open: Open) -> Done<Said> {
        // One more was let in by `room`.
        let handle = self.next;
        self.next = self.next.wrapping_add(1);
        self.open.insert(handle, open);
        self.out.start(HANDLE);
        self.out.u32(id);
        self.out.string(&handle.to_be_bytes());
        Ok(Said::Written)
    }

    fn room(&self) -> Done<()> {
        if self.open.len() < MAX_HANDLES {
            return Ok(());
        }
        Err(Fail(FAILURE, "too many files are open at once".into()))
    }

    fn open_file(&self, path: &[u8], flags: u32, attrs: &Attrs) -> Done<Open> {
        self.room()?;
        let path = self.place(path)?.path()?;
        let has = |flag: u32| flags & flag != 0;
        // A pipe or a device would hang the stream, or do worse: files alone are opened.
        match std::fs::metadata(&path) {
            Ok(there) if there.is_dir() => {
                let name = local::shown(&path);
                return Err(Fail(FAILURE, format!("{name} is a folder")));
            }
            Ok(there) if !there.is_file() => return Err(not_a_file(&path)),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && has(FLAG_CREAT) => {
                local::creatable(&path)?;
            }
            Err(e) => return Err(failed(&e, &path)),
        }
        let mut options = std::fs::OpenOptions::new();
        options
            .read(has(FLAG_READ))
            .write(has(FLAG_WRITE))
            .append(has(FLAG_APPEND))
            .create(has(FLAG_CREAT))
            .truncate(has(FLAG_TRUNC));
        let fresh = has(FLAG_CREAT) && has(FLAG_EXCL);
        if fresh {
            options.create_new(true);
        }
        local::new_mode(&mut options, attrs.mode.unwrap_or(0o666) & 0o777);
        let file = options.open(&path).map_err(|e| failed(&e, &path))?;
        Ok(Open::File { file, path, fresh })
    }

    fn read(&mut self, id: u32, f: &mut Fields<'_>) -> Done<Said> {
        let (handle, offset, wanted) = (handle(f)?, f.u64()?, f.u32()?);
        let wanted = (wanted as usize).min(MAX_IO);
        let Some(Open::File { file, path, .. }) = self.open.get(&handle) else {
            return Err(no_handle());
        };
        self.out.start(DATA);
        self.out.u32(id);
        self.out.u32(0);
        let head = self.out.0.len();
        self.out.0.resize(head + wanted, 0);
        let got = local::read_full_at(file, &mut self.out.0[head..], offset)
            .map_err(|e| failed(&e, path))?;
        if got == 0 && wanted > 0 {
            return Err(Fail(EOF, String::new()));
        }
        self.out.0.truncate(head + got);
        self.out.0[head - 4..head].copy_from_slice(&(got as u32).to_be_bytes());
        Ok(Said::Written)
    }

    fn list(&self, path: &[u8]) -> Done<Open> {
        self.room()?;
        let entries: Box<dyn Iterator<Item = (Vec<u8>, Attrs)>> = match self.place(path)? {
            Place::Top => Box::new(
                local::drives()
                    .into_iter()
                    .map(|drive| (drive.into_bytes(), Attrs::folder())),
            ),
            Place::At(path) => Box::new(
                std::fs::read_dir(&path)
                    .map_err(|e| failed(&e, &path))?
                    .filter_map(|entry| {
                        // One that went meanwhile, or can't be looked at, isn't listed.
                        let entry = entry.ok()?;
                        let meta = entry.metadata().ok()?;
                        (!local::kept_from_view(&meta))
                            .then(|| (local::name(&entry.file_name()), Attrs::of(&meta)))
                    }),
            ),
        };
        Ok(Open::Folder(entries))
    }

    fn entries(&mut self, id: u32, handle: u32) -> Done<Said> {
        let Some(Open::Folder(entries)) = self.open.get_mut(&handle) else {
            return Err(no_handle());
        };
        self.out.start(NAME);
        self.out.u32(id);
        self.out.u32(0);
        let mut count = 0u32;
        // An entry is at most two names of 255 characters and its attributes: they fit.
        for (name, attrs) in entries.by_ref().take(MAX_ENTRIES) {
            self.out.string(&name);
            self.out.string(&name);
            self.out.attrs(&attrs);
            count += 1;
        }
        if count == 0 {
            return Err(Fail(EOF, String::new()));
        }
        self.out.0[9..13].copy_from_slice(&count.to_be_bytes());
        Ok(Said::Written)
    }

    fn attrs(&mut self, id: u32, attrs: &Attrs) -> Done<Said> {
        self.out.start(ATTRS);
        self.out.u32(id);
        self.out.attrs(attrs);
        Ok(Said::Written)
    }

    /// One name, with no attributes.
    fn name(&mut self, id: u32, name: &[u8]) -> Done<Said> {
        self.out.start(NAME);
        self.out.u32(id);
        self.out.u32(1);
        self.out.string(name);
        self.out.string(name);
        self.out.attrs(&Attrs::default());
        Ok(Said::Written)
    }
}

fn no_handle() -> Fail {
    Fail(FAILURE, "no such open file".into())
}

fn not_a_file(path: &Path) -> Fail {
    Fail(FAILURE, format!("{} isn't a file", local::shown(path)))
}

fn handle(f: &mut Fields<'_>) -> Done<u32> {
    let given = f.string()?;
    <[u8; 4]>::try_from(given)
        .map(u32::from_be_bytes)
        .map_err(|_| no_handle())
}

/// The attributes of what is at `path`, or of what its link names (`follow`). A name that can't be
/// made is told from one that is only not there: an upload to it is refused before its first byte.
fn stat(path: &Path, follow: bool) -> Done<Attrs> {
    let meta = if follow {
        std::fs::metadata(path)
    } else {
        std::fs::symlink_metadata(path)
    };
    match meta {
        Ok(meta) => Ok(Attrs::of(&meta)),
        Err(e) => {
            if e.kind() == io::ErrorKind::NotFound {
                local::creatable(path)?;
            }
            Err(failed(&e, path))
        }
    }
}

/// The path as SFTP carries it, its links followed; its last name may be of nothing yet.
fn real(path: &Path) -> Done<Vec<u8>> {
    let found = match std::fs::canonicalize(path) {
        Ok(found) => found,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(failed(&e, path));
            };
            std::fs::canonicalize(parent)
                .map_err(|e| failed(&e, parent))?
                .join(name)
        }
        Err(e) => return Err(failed(&e, path)),
    };
    // A drive that is a network share's is that share once followed: it stays the drive.
    local::wire(&found)
        .or_else(|| local::wire(path))
        .ok_or_else(|| failed(&io::ErrorKind::NotFound.into(), path))
}

fn set(file: &File, path: &Path, attrs: &Attrs) -> Done<Said> {
    let fail = |e: io::Error| failed(&e, path);
    if attrs.owner.is_some() {
        return Err(Fail(UNSUPPORTED, "a file's owner isn't changed".into()));
    }
    if let Some(size) = attrs.size {
        file.set_len(size).map_err(fail)?;
    }
    if let Some(mode) = attrs.mode {
        local::set_mode(file, mode & 0o777).map_err(fail)?;
    }
    if let Some((read, written)) = attrs.times {
        let at = |secs: u32| SystemTime::UNIX_EPOCH + Duration::from_secs(secs.into());
        let times = std::fs::FileTimes::new()
            .set_accessed(at(read))
            .set_modified(at(written));
        file.set_times(times).map_err(fail)?;
    }
    Ok(Said::Done)
}

/// Renames `from` to `to`, which mustn't be there. A second link and the first one's end say so
/// without a moment between the look and the rename; where a file system has no links (and for a
/// folder), it looks first.
fn rename_new(from: &Path, to: &Path) -> Done<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => return std::fs::remove_file(from).map_err(|e| failed(&e, from)),
        Err(e) if matches!(e.kind(), io::ErrorKind::AlreadyExists) => return Err(failed(&e, to)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(failed(&e, from)),
        Err(_) => {}
    }
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(failed(&io::ErrorKind::AlreadyExists.into(), to));
    }
    std::fs::rename(from, to).map_err(|e| failed(&e, to))
}
