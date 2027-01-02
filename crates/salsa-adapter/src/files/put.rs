//! Uploads.
//!
//! - **The bytes** go to a temporary file beside the path (`fs::temp_path`, mode 0600 while it is
//!   written): readers never see half a file, and every failure, and a `Cancel`, removes it. It
//!   stays open for as long as the edge sends nothing, so a person whose browser lost its
//!   connection goes on at the offset the last `Written` said, and the SHA-256 is the file's.
//! - **`Finish`** syncs it, gives it the replaced file's permission bits (0644 for a new file), and
//!   renames it over the path. Where the server has no `posix-rename@openssh.com`, the file there
//!   is moved aside first, and back if that fails.
//! - **A name that is taken** is replaced, refused, or left alone for a free one (`NAME (1).EXT`),
//!   as the edge asks. The last two never replace a file, one made during the upload either.

use salsa_ipc::IfExists;

use super::*;
use crate::fs::{join, split, temp_path};
use crate::sftp::{Handle, Writing};

/// The most names tried for a file to be kept beside another.
const NAMES: u32 = 1000;

/// Where an upload goes.
struct Place {
    /// The folder, its symlinks resolved.
    dir: Vec<u8>,
    real: Vec<u8>,
    /// The file there now, to be replaced.
    existing: Option<Attrs>,
    temp: Vec<u8>,
}

fn shown(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn exists(path: &[u8]) -> JobError {
    error(
        JobErrorCode::Exists,
        format!("{} is there already", shown(path)),
    )
}

/// `name` with ` (n)` before its extension: `report (1).pdf`, `backup (1).tar.gz`.
pub(super) fn numbered(name: &str, n: u32) -> String {
    let dot = name.rfind('.').filter(|&i| i > 0).map(|i| {
        let stem = &name[..i];
        stem.strip_suffix(".tar")
            .filter(|s| !s.is_empty())
            .map_or(i, str::len)
    });
    let (stem, ext) = name.split_at(dot.unwrap_or(name.len()));
    format!("{stem} ({n}){ext}")
}

/// Whether anything has the name `path`, a broken symlink too.
async fn taken<W: sftp::Wire>(s: &mut Sftp<W>, path: &[u8]) -> Result<bool, JobError> {
    match s.lstat(path).await {
        Ok(_) => Ok(true),
        Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => Ok(false),
        Err(e) => Err(sftp_error(e, &shown(path))),
    }
}

/// The first free name of `name`'s in `dir`, itself or a numbered one.
async fn free<W: sftp::Wire>(s: &mut Sftp<W>, dir: &[u8], name: &str) -> Result<Vec<u8>, JobError> {
    let first = join(dir, name.as_bytes());
    if !taken(s, &first).await? {
        return Ok(first);
    }
    for n in 1..NAMES {
        let path = join(dir, numbered(name, n).as_bytes());
        if !taken(s, &path).await? {
            return Ok(path);
        }
    }
    Err(exists(&first))
}

/// Finds the upload's place and makes its temporary file.
async fn place<W: sftp::Wire>(
    s: &mut Sftp<W>,
    path: &str,
    if_exists: IfExists,
) -> Result<(Place, Handle), JobError> {
    let (dir, name) = split(path.as_bytes());
    if matches!(name, b"" | b"." | b"..") || path.ends_with('/') {
        return Err(precondition(format!("{path} names no file")));
    }
    let name = std::str::from_utf8(name).expect("a part of a str between slashes");
    let dir_text = shown(dir);
    let no_folder = || {
        error(
            JobErrorCode::NotFound,
            format!("the folder {dir_text} doesn't exist"),
        )
    };
    let missing = |e: &sftp::Error| e.code() == Some(sftp::FX_NO_SUCH_FILE);
    let dir = match s.realpath(dir).await {
        Ok(d) => d,
        Err(e) if missing(&e) => return Err(no_folder()),
        Err(e) => return Err(sftp_error(e, &dir_text)),
    };
    match s.stat(&dir).await {
        Ok(a) if a.is_folder() => {}
        Ok(_) => return Err(precondition(format!("{dir_text} isn't a folder"))),
        Err(e) if missing(&e) => return Err(no_folder()),
        Err(e) => return Err(sftp_error(e, &dir_text)),
    }
    let asked = join(&dir, name.as_bytes());
    let (dir, real, existing) = match if_exists {
        IfExists::Fail if taken(s, &asked).await? => return Err(exists(&asked)),
        IfExists::Fail => (dir, asked, None),
        IfExists::KeepBoth => {
            let real = free(s, &dir, name).await?;
            (dir, real, None)
        }
        // A file there now is replaced, keeping its permission bits; a symlink's file is.
        IfExists::Replace => match s.stat(&asked).await {
            Ok(a) if a.is_regular() => {
                let real = s
                    .realpath(&asked)
                    .await
                    .map_err(|e| sftp_error(e, &shown(&asked)))?;
                (split(&real).0.to_vec(), real, Some(a))
            }
            Ok(a) => {
                return Err(precondition(format!(
                    "{} is {}, not a file to replace",
                    shown(&asked),
                    kind_of(&a)
                )));
            }
            Err(e) if missing(&e) => (dir, asked, None),
            Err(e) => return Err(sftp_error(e, &shown(&asked))),
        },
    };
    let temp = temp_path(&dir, split(&real).1);
    let flags = sftp::FXF_WRITE | sftp::FXF_CREAT | sftp::FXF_EXCL;
    let h = s
        .open(&temp, flags, &Attrs::mode(0o600))
        .await
        .map_err(|e| match e.code() {
            Some(sftp::FX_PERMISSION_DENIED) => error(
                JobErrorCode::PermissionDenied,
                format!(
                    "the target's account may not create files in {}",
                    shown(&dir)
                ),
            ),
            _ => sftp_error(e, &shown(&real)),
        })?;
    let place = Place {
        dir,
        real,
        existing,
        temp,
    };
    Ok((place, h))
}

/// The written temporary file gets its permission bits and its name: the path it has in the end.
async fn finish<W: sftp::Wire>(
    s: &mut Sftp<W>,
    h: Handle,
    place: &Place,
    name: &str,
    if_exists: IfExists,
) -> Result<Vec<u8>, JobError> {
    let at = |e| sftp_error(e, &shown(&place.real));
    let mode = place
        .existing
        .and_then(|a| a.permissions)
        .map_or(0o644, |p| p & 0o7777);
    let mut result = Ok(());
    if s.has(sftp::FSYNC) {
        result = s.fsync(&h).await;
    }
    if result.is_ok()
        && let Err(e) = s.fsetstat(&h, &Attrs::mode(mode)).await
    {
        // Some servers keep no permission bits: the file is there all the same.
        tracing::info!("the target didn't take the uploaded file's permission bits: {e}");
    }
    result.and(s.close(h).await).map_err(at)?;
    if if_exists == IfExists::Replace {
        replace(s, place).await.map_err(at)?;
        return Ok(place.real.clone());
    }
    // A plain RENAME replaces nothing on OpenSSH; elsewhere it may, so the name is looked at first.
    let mut real = place.real.clone();
    for _ in 0..NAMES {
        if !taken(s, &real).await? {
            match s.rename(&place.temp, &real).await {
                Ok(()) => return Ok(real),
                Err(e) if !taken(s, &real).await? => return Err(at(e)),
                Err(_) => {}
            }
        }
        if if_exists == IfExists::Fail {
            return Err(exists(&real));
        }
        real = free(s, &place.dir, name).await?;
    }
    Err(exists(&real))
}

/// Renames the temporary file over the path.
async fn replace<W: sftp::Wire>(s: &mut Sftp<W>, place: &Place) -> sftp::Result<()> {
    if s.has(sftp::POSIX_RENAME) {
        return s.posix_rename(&place.temp, &place.real).await;
    }
    let Err(refused) = s.rename(&place.temp, &place.real).await else {
        return Ok(());
    };
    // RENAME doesn't replace: the file there steps aside.
    if s.lstat(&place.real).await.is_err() {
        return Err(refused);
    }
    let aside = temp_path(&place.dir, split(&place.real).1);
    s.rename(&place.real, &aside).await?;
    if let Err(e) = s.rename(&place.temp, &place.real).await {
        let _ = s.rename(&aside, &place.real).await;
        return Err(e);
    }
    s.remove(&aside).await
}

impl Transfer<'_> {
    pub(super) async fn put<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        id: u64,
        held: HeldPut,
    ) -> Outcome {
        let (path, size, if_exists) = (&held.asked.clone()[..], held.size, held.if_exists);
        let (place, h) = match place(s, path, if_exists).await {
            Ok(p) => p,
            Err(e) => return self.refuse(id, e),
        };
        let real = shown(&place.real);
        self.path = Some(real.clone());
        lock(self.held).insert(
            self.number,
            HeldPut {
                path: real.clone(),
                ..held
            },
        );
        answer(
            self.out,
            id,
            Ok(FileAnswer::Opened {
                path: real.clone(),
                size: place.existing.and_then(|a| a.size),
                modified_at: place.existing.and_then(|a| a.mtime()).map(i64::from),
                replaces: place.existing.is_some(),
            }),
        );
        let mut window = Window::default();
        let mut writing = Writing::new(h.clone(), 0);
        let mut hash = Sha256::new();
        // The bytes that came, and, of each `Write` not yet answered, where it ends.
        let mut came = 0u64;
        let mut ends: VecDeque<u64> = VecDeque::new();
        let outcome = loop {
            let sends = writing.sends(s, &mut window);
            if !sends.is_empty()
                && let Err(e) = s.send(sends).await
            {
                break self.fail(sftp_error(e, &real)).await;
            }
            match self.queue.front() {
                Some((id, FileStep::Write(_))) => {
                    if let Some(end) = ends.front().copied().filter(|&end| end <= self.bytes) {
                        answer(self.out, *id, Ok(FileAnswer::Written { offset: end }));
                        self.queue.pop_front();
                        ends.pop_front();
                        continue;
                    }
                }
                Some((id, FileStep::Finish)) => {
                    let id = *id;
                    self.queue.pop_front();
                    if came != size {
                        let e = precondition(format!("{came} bytes of the {size} announced"));
                        break self.refuse(id, e);
                    }
                    let name = split(path.as_bytes()).1;
                    let name = std::str::from_utf8(name).unwrap_or_default();
                    match finish(s, h.clone(), &place, name, if_exists).await {
                        Ok(at) => {
                            let at = shown(&at);
                            self.path = Some(at.clone());
                            let done = FileAnswer::Done {
                                path: at,
                                size,
                                sha256: Some(std::mem::take(&mut hash).finalize().into()),
                            };
                            answer(self.out, id, Ok(done));
                            return Outcome::Done;
                        }
                        Err(e) => break self.refuse(id, e),
                    }
                }
                Some((id, _)) => {
                    let id = *id;
                    self.queue.pop_front();
                    break self.refuse(id, out_of_order("an upload's step"));
                }
                None => {}
            }
            match self.event(s, writing.waits()).await {
                Event::Step(id, FileStep::Write(data)) => {
                    if came + data.len() as u64 > size {
                        let e = precondition(format!("more than the {size} bytes announced"));
                        break self.refuse(id, e);
                    }
                    hash.update(&data);
                    came += data.len() as u64;
                    // The queue holds its place, and the window its bytes.
                    if let Some(outcome) = self.queued(id, FileStep::Write(Vec::new())) {
                        break outcome;
                    }
                    ends.push_back(came);
                    writing.push(data);
                }
                Event::Step(id, step) => {
                    if let Some(outcome) = self.queued(id, step) {
                        break outcome;
                    }
                }
                Event::Reply(id, reply) => match writing.heard(id, reply, &mut window) {
                    Ok(_) => {
                        self.bytes = writing.written();
                        if let Some(held) = lock(self.held).get_mut(&self.number) {
                            held.offset = self.bytes;
                        }
                    }
                    Err(e) => break self.fail(write_error(e, &real)).await,
                },
                Event::Broken(e) => break self.fail(sftp_error(e, &real)).await,
            }
        };
        s.forget(writing.pending());
        let _ = s.close(h).await;
        let _ = s.remove(&place.temp).await;
        outcome
    }
}

/// A write that failed: SFTP has no status of its own for a full disk.
fn write_error(e: sftp::Error, path: &str) -> JobError {
    match e {
        sftp::Error::Status {
            code: sftp::FX_FAILURE,
            message,
        } => error(
            JobErrorCode::Internal,
            format!(
                "the target couldn't write {path} (it said: {message}). Its disk may be full, or \
                 the account's quota used up"
            ),
        ),
        e => sftp_error(e, path),
    }
}
