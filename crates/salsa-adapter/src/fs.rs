//! Files over SFTP: `fs_read` and `fs_write`, on an [`Sftp`] session.
//!
//! - **Reads:** the path must be a regular file (`STAT` first: a directory opens fine, and a FIFO
//!   would hang, F3). A file of at most [`LARGE`] bytes is read whole, so its sha256 covers exactly
//!   the bytes the window is cut from; a larger one is read only in its window, with no sha256.
//! - **Windows** are text when they decode as UTF-8, or would if a character cut at their end were
//!   left out ([`window_encoding`]); base64 otherwise.
//! - **Writes** go to a temporary file in the same directory, created exclusively with mode 0600,
//!   written, flushed and given its final permission bits. A replace checks `if_match` against
//!   the bytes it read and that the file didn't change since, then renames over it with
//!   `posix-rename@openssh.com`; a create renames with plain `RENAME`, which never replaces
//!   anything. Every failure after the temporary file exists removes it.
//! - **Edits** match literally, on bytes ([`apply_edit`]).

use salsa_ipc::{
    FileContent, FileWritten, FsChange, FsEncoding, FsRead, FsWrite, IfMatch, JobError,
    JobErrorCode, hex,
};
use sha2::{Digest, Sha256};

use crate::exec::error;
use crate::sftp::{self, Attrs, Handle, Sftp, Wire};

/// A file over this size is large: never read whole, and never replaced.
pub const LARGE: u64 = 16 * 1024 * 1024;

fn precondition(message: impl Into<String>) -> JobError {
    error(JobErrorCode::PreconditionFailed, message)
}

/// The API error for an SFTP failure on `path`, which the message names.
pub fn sftp_error(e: sftp::Error, path: &str) -> JobError {
    match e {
        sftp::Error::Status {
            code: sftp::FX_NO_SUCH_FILE,
            ..
        } => error(JobErrorCode::NotFound, format!("{path} doesn't exist")),
        sftp::Error::Status {
            code: sftp::FX_PERMISSION_DENIED,
            ..
        } => error(
            JobErrorCode::PermissionDenied,
            format!("the target's account may not access {path}"),
        ),
        sftp::Error::Status { code, message } => error(
            JobErrorCode::Internal,
            format!("{path}: {}", failed(code, &message)),
        ),
        sftp::Error::Closed(m) => error(
            JobErrorCode::TargetUnavailable,
            format!("the SFTP channel to the target broke ({m})"),
        ),
        sftp::Error::Protocol(m) => error(
            JobErrorCode::Internal,
            format!("{path}: the target's SFTP server sent {m}"),
        ),
    }
}

/// [`sftp_error`] for the folder `path` a person opened: what shows the message shows the folder
/// too, so a failure comes without its path.
pub(crate) fn folder_error(e: sftp::Error, path: &str) -> JobError {
    match e {
        sftp::Error::Status { code, message }
            if !matches!(code, sftp::FX_NO_SUCH_FILE | sftp::FX_PERMISSION_DENIED) =>
        {
            error(JobErrorCode::Internal, failed(code, &message))
        }
        e => sftp_error(e, path),
    }
}

/// What a status with no meaning of its own says: the server's words alone where a plain failure
/// has some. The log keeps the status.
fn failed(code: u32, message: &str) -> String {
    tracing::info!(code, ?message, "the target's SFTP server failed");
    let stock = message
        .trim_end_matches('.')
        .eq_ignore_ascii_case("failure");
    match code {
        sftp::FX_FAILURE if message.is_empty() || stock => "the SFTP server failed".into(),
        sftp::FX_FAILURE => message.to_owned(),
        _ if message.is_empty() => format!("the SFTP server failed (status {code})"),
        _ => format!("the SFTP server failed (status {code}): {message}"),
    }
}

/// What a path that isn't a regular file is, for messages.
pub(crate) fn kind_of(attrs: &Attrs) -> &'static str {
    match attrs.file_type() {
        Some(sftp::S_IFDIR) => "a directory",
        Some(0o010_000) => "a FIFO",
        Some(0o140_000) => "a socket",
        Some(0o020_000) => "a character device",
        Some(0o060_000) => "a block device",
        Some(sftp::S_IFLNK) => "a symbolic link",
        _ => "not a regular file",
    }
}

/// How many of a window's bytes `w` to keep, and their encoding. `reaches_end`: the
/// window ends at the file's end.
pub fn window_encoding(w: &[u8], reaches_end: bool) -> (usize, FsEncoding) {
    match std::str::from_utf8(w) {
        Ok(_) => (w.len(), FsEncoding::Utf8),
        Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 && !reaches_end => {
            (e.valid_up_to(), FsEncoding::Utf8)
        }
        Err(_) => (w.len(), FsEncoding::Base64),
    }
}

/// Applies an edit to `file`: the new bytes and the number of replacements.
/// Occurrences are counted without overlap, left to right, and `new` is inserted literally.
pub fn apply_edit(
    file: &[u8],
    old: &[u8],
    new: &[u8],
    replace_all: bool,
) -> Result<(Vec<u8>, u64), JobError> {
    if old.is_empty() {
        // The edge refuses this first.
        return Err(precondition("old_string must not be empty"));
    }
    let found: Vec<usize> = memchr::memmem::find_iter(file, old).collect();
    // memmem reports non-overlapping matches, left to right; check, since the count is the rule.
    debug_assert!(found.windows(2).all(|w| w[1] >= w[0] + old.len()));
    match found.len() {
        0 => return Err(precondition("old_string was not found in the file")),
        n if n > 1 && !replace_all => {
            return Err(precondition(format!(
                "old_string matches {n} times; add context so that it matches exactly once, or set replace_all"
            )));
        }
        _ => {}
    }
    let mut out =
        Vec::with_capacity(file.len() - found.len() * old.len() + found.len() * new.len());
    let mut at = 0;
    for &i in &found {
        out.extend_from_slice(&file[at..i]);
        out.extend_from_slice(new);
        at = i + old.len();
    }
    out.extend_from_slice(&file[at..]);
    Ok((out, found.len() as u64))
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// `STAT`s `path` and checks that it is a regular file.
async fn regular<W: Wire>(s: &mut Sftp<W>, path: &str) -> Result<Attrs, JobError> {
    let attrs = s
        .stat(path.as_bytes())
        .await
        .map_err(|e| sftp_error(e, path))?;
    if !attrs.is_regular() {
        return Err(precondition(format!(
            "{path} is {}, not a regular file",
            kind_of(&attrs)
        )));
    }
    Ok(attrs)
}

/// Reads up to [`LARGE`] + 1 bytes from an open file, and closes it. With `fstat`, also returns
/// the file's attributes as they were after the read.
async fn read_whole<W: Wire>(
    s: &mut Sftp<W>,
    h: Handle,
    path: &str,
    fstat: bool,
) -> Result<(Vec<u8>, Attrs), JobError> {
    let data = s.read_range(&h, 0, LARGE + 1).await;
    let attrs = match &data {
        Ok(_) if fstat => s.fstat(&h).await,
        _ => Ok(Attrs::default()),
    };
    let closed = s.close(h).await;
    let data = data.map_err(|e| sftp_error(e, path))?;
    let attrs = attrs.map_err(|e| sftp_error(e, path))?;
    closed.map_err(|e| sftp_error(e, path))?;
    if data.len() as u64 > LARGE {
        return Err(precondition(format!(
            "{path} grew past 16 MiB while it was read"
        )));
    }
    Ok((data, attrs))
}

/// `fs_read`.
pub async fn read<W: Wire>(s: &mut Sftp<W>, r: &FsRead) -> Result<FileContent, JobError> {
    let path = r.path.as_str();
    let attrs = regular(s, path).await?;
    let stat_size = attrs.size.unwrap_or(0);
    let out_of_bounds = |size: u64| {
        error(
            JobErrorCode::OutOfBounds,
            format!(
                "offset {} is past the end of {path}, which is {size} bytes",
                r.offset
            ),
        )
    };
    let h = s
        .open(path.as_bytes(), sftp::FXF_READ, &Attrs::default())
        .await
        .map_err(|e| sftp_error(e, path))?;
    let limit = u64::from(r.limit);
    if stat_size > LARGE {
        if r.offset > stat_size {
            let _ = s.close(h).await;
            return Err(out_of_bounds(stat_size));
        }
        let to = r.offset.saturating_add(limit).min(stat_size);
        let window = s.read_range(&h, r.offset, to).await;
        let closed = s.close(h).await;
        let window = window.map_err(|e| sftp_error(e, path))?;
        closed.map_err(|e| sftp_error(e, path))?;
        let reaches_end =
            r.offset + (window.len() as u64) >= stat_size || (window.len() as u64) < to - r.offset;
        let (keep, encoding) = window_encoding(&window, reaches_end);
        let mut data = window;
        data.truncate(keep);
        return Ok(FileContent {
            size: stat_size,
            sha256: None,
            offset: r.offset,
            next_offset: r.offset + keep as u64,
            encoding,
            data,
        });
    }
    let (data, _) = read_whole(s, h, path, false).await?;
    let size = data.len() as u64;
    let (next_offset, encoding) =
        window(&data, r.offset, limit).ok_or_else(|| out_of_bounds(size))?;
    Ok(FileContent {
        size,
        sha256: Some(sha256(&data)),
        offset: r.offset,
        next_offset,
        encoding,
        data: data[r.offset as usize..next_offset as usize].to_vec(),
    })
}

/// The window of a whole file's bytes at `offset`, at most `limit` long, cut by the window rule:
/// its end (`next_offset`) and encoding. `None` when `offset` is past the end.
pub fn window(file: &[u8], offset: u64, limit: u64) -> Option<(u64, FsEncoding)> {
    let size = file.len() as u64;
    if offset > size {
        return None;
    }
    let to = offset.saturating_add(limit).min(size);
    let (keep, encoding) = window_encoding(&file[offset as usize..to as usize], to == size);
    Some((offset + keep as u64, encoding))
}

/// The directory part of an absolute path, and its last component.
pub(crate) fn split(path: &[u8]) -> (&[u8], &[u8]) {
    let trimmed = match path.iter().rposition(|&b| b != b'/') {
        Some(i) => &path[..=i],
        None => return (b"/", b""),
    };
    match trimmed.iter().rposition(|&b| b == b'/') {
        Some(0) => (b"/", &trimmed[1..]),
        Some(i) => (&trimmed[..i], &trimmed[i + 1..]),
        None => (b".", trimmed),
    }
}

/// The path of `name` in `dir`.
pub(crate) fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = dir.to_vec();
    if !p.ends_with(b"/") {
        p.push(b'/');
    }
    p.extend_from_slice(name);
    p
}

/// What a temporary file's name has before its 12 hex digits.
const TEMP_MARK: &str = ".salsa-";

/// The temporary file for `name` in `dir`: `.<name>.salsa-<12 lowercase hex>`, a long name cut
/// (between two characters) so that the whole fits in a file name's 255 bytes.
pub(crate) fn temp_path(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = join(dir, b".");
    let mut keep = name.len().min(200);
    while keep < name.len() && keep > 0 && name[keep] & 0xC0 == 0x80 {
        keep -= 1;
    }
    p.extend_from_slice(&name[..keep]);
    p.extend_from_slice(salsa_ipc::random_id::<6>(TEMP_MARK).as_bytes());
    p
}

/// Whether `name` is one [`temp_path`] makes: an upload on its way.
pub(crate) fn is_temp(name: &[u8]) -> bool {
    let Some((head, id)) = name.split_last_chunk::<12>() else {
        return false;
    };
    name.starts_with(b".")
        && head.ends_with(TEMP_MARK.as_bytes())
        && id.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Creates `temp` exclusively (mode 0600), writes `data`, flushes it when the server can, and
/// gives it the permission bits `mode`. On failure the file is removed.
async fn write_temp<W: Wire>(
    s: &mut Sftp<W>,
    temp: &[u8],
    data: &[u8],
    mode: u32,
    path: &str,
) -> Result<(), JobError> {
    let flags = sftp::FXF_WRITE | sftp::FXF_CREAT | sftp::FXF_EXCL;
    let h = s
        .open(temp, flags, &Attrs::mode(0o600))
        .await
        .map_err(|e| match e.code() {
            // The directory doesn't let the account create the temporary file.
            Some(sftp::FX_PERMISSION_DENIED) => error(
                JobErrorCode::PermissionDenied,
                format!(
                    "the target's account may not create files in {}'s directory, and a write needs a temporary file there",
                    path
                ),
            ),
            _ => sftp_error(e, path),
        })?;
    let mut result = s.write_all(&h, 0, data).await;
    if result.is_ok() && s.has(sftp::FSYNC) {
        result = s.fsync(&h).await;
    }
    if result.is_ok() {
        result = s.fsetstat(&h, &Attrs::mode(mode)).await;
    }
    let closed = s.close(h).await;
    let result = result.and(closed);
    if let Err(e) = result {
        let _ = s.remove(temp).await;
        return Err(sftp_error(e, path));
    }
    Ok(())
}

/// `fs_write`.
pub async fn write<W: Wire>(s: &mut Sftp<W>, w: &FsWrite) -> Result<FileWritten, JobError> {
    match w.if_match {
        IfMatch::Absent => create(s, w).await,
        IfMatch::Sha256(want) => replace(s, w, want).await,
    }
}

async fn create<W: Wire>(s: &mut Sftp<W>, w: &FsWrite) -> Result<FileWritten, JobError> {
    let path = w.path.as_str();
    let FsChange::Content(data) = &w.change else {
        // The edge refuses this first.
        return Err(precondition("an edit needs the file's sha256 in if_match"));
    };
    let exists = || precondition(format!("{path} already exists (if_match is \"absent\")"));
    match s.lstat(path.as_bytes()).await {
        Ok(_) => return Err(exists()),
        Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => {}
        Err(e) => return Err(sftp_error(e, path)),
    }
    check_size(data.len(), path)?;
    let (dir, name) = split(path.as_bytes());
    let dir_text = String::from_utf8_lossy(dir).into_owned();
    match s.stat(dir).await {
        Ok(a) if a.file_type() == Some(sftp::S_IFDIR) => {}
        Ok(_) => return Err(precondition(format!("{dir_text} isn't a directory"))),
        Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => {
            return Err(error(
                JobErrorCode::NotFound,
                format!("the directory {dir_text} doesn't exist"),
            ));
        }
        Err(e) => return Err(sftp_error(e, &dir_text)),
    }
    let temp = temp_path(dir, name);
    write_temp(s, &temp, data, 0o644, path).await?;
    if let Err(e) = s.rename(&temp, path.as_bytes()).await {
        let _ = s.remove(&temp).await;
        return Err(match s.lstat(path.as_bytes()).await {
            Ok(_) => exists(),
            Err(_) => sftp_error(e, path),
        });
    }
    Ok(FileWritten {
        size: data.len() as u64,
        sha256: sha256(data),
        created: true,
        replacements: None,
    })
}

fn check_size(len: usize, path: &str) -> Result<(), JobError> {
    if len as u64 > LARGE {
        return Err(precondition(format!(
            "the new content of {path} would be {len} bytes; files over 16 MiB can't be written"
        )));
    }
    Ok(())
}

async fn replace<W: Wire>(
    s: &mut Sftp<W>,
    w: &FsWrite,
    want: [u8; 32],
) -> Result<FileWritten, JobError> {
    let path = w.path.as_str();
    if !s.has(sftp::POSIX_RENAME) {
        return Err(error(
            JobErrorCode::Internal,
            format!(
                "the target's SFTP server doesn't offer {}, which replacing a file needs",
                sftp::POSIX_RENAME
            ),
        ));
    }
    let attrs = regular(s, path).await?;
    if attrs.size.unwrap_or(0) > LARGE {
        return Err(precondition(format!(
            "{path} is over 16 MiB, so it can't be replaced"
        )));
    }
    let real = s
        .realpath(path.as_bytes())
        .await
        .map_err(|e| sftp_error(e, path))?;
    let h = s
        .open(&real, sftp::FXF_READ, &Attrs::default())
        .await
        .map_err(|e| sftp_error(e, path))?;
    let (old, seen) = read_whole(s, h, path, true).await?;
    let current = sha256(&old);
    if current != want {
        return Err(precondition(format!(
            "{path} has changed: its sha256 is {}, not if_match's {}. Read it again",
            hex(&current),
            hex(&want)
        )));
    }
    let (new, replacements) = match &w.change {
        FsChange::Content(c) => (std::borrow::Cow::Borrowed(c.as_slice()), None),
        FsChange::Edit {
            old: o,
            new: n,
            replace_all,
        } => {
            let (bytes, count) = apply_edit(&old, o.as_bytes(), n.as_bytes(), *replace_all)?;
            (std::borrow::Cow::Owned(bytes), Some(count))
        }
    };
    drop(old);
    check_size(new.len(), path)?;
    let mode = seen.permissions.or(attrs.permissions).unwrap_or(0o644) & 0o7777;
    let (dir, name) = split(&real);
    let temp = temp_path(dir, name);
    write_temp(s, &temp, &new, mode, path).await?;
    // The file must be as it was read: same size, same modification time.
    let now = s.stat(&real).await;
    let unchanged = now
        .as_ref()
        .is_ok_and(|a| a.size == seen.size && a.mtime() == seen.mtime());
    if !unchanged {
        let _ = s.remove(&temp).await;
        return Err(match now {
            Err(e) => sftp_error(e, path),
            Ok(_) => precondition(format!("{path}: the file changed during the write")),
        });
    }
    if let Err(e) = s.posix_rename(&temp, &real).await {
        let _ = s.remove(&temp).await;
        return Err(sftp_error(e, path));
    }
    Ok(FileWritten {
        size: new.len() as u64,
        sha256: sha256(&new),
        created: false,
        replacements,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTF8: FsEncoding = FsEncoding::Utf8;
    const B64: FsEncoding = FsEncoding::Base64;

    #[test]
    fn a_failure_s_own_words_are_shown_alone() {
        let locked = "this computer's screen is locked: unlock it first, then move files";
        let plain = "the SFTP server failed";
        for (code, said, want) in [
            (sftp::FX_FAILURE, locked, locked),
            (sftp::FX_FAILURE, "", plain),
            (sftp::FX_FAILURE, "Failure", plain),
            (sftp::FX_FAILURE, "failure.", plain),
            (8, "", "the SFTP server failed (status 8)"),
            (8, "No", "the SFTP server failed (status 8): No"),
        ] {
            let e = || sftp::Error::Status {
                code,
                message: said.into(),
            };
            // A transfer's text stands alone; an open folder's is beside the folder.
            assert_eq!(sftp_error(e(), "/a/b").message, format!("/a/b: {want}"));
            assert_eq!(folder_error(e(), "/a/b").message, want);
            assert_eq!(folder_error(e(), "/a/b").code, JobErrorCode::Internal);
        }
        let gone = sftp::Error::Status {
            code: sftp::FX_NO_SUCH_FILE,
            message: String::new(),
        };
        assert_eq!(folder_error(gone, "/a/b").code, JobErrorCode::NotFound);
    }

    #[test]
    fn fs_text_window() {
        // The table of windows: `hello\nwörld\n`, 13 bytes, ö is c3 b6 at offsets 7 and 8.
        let f = "hello\nwörld\n".as_bytes();
        assert_eq!(f.len(), 13);
        let all = 256 * 1024;
        for (offset, limit, want) in [
            (0, all, Some((13, UTF8))),
            (6, 2, Some((7, UTF8))),
            (6, 3, Some((9, UTF8))),
            (7, 1, Some((8, B64))),
            (8, 2, Some((10, B64))),
            (13, all, Some((13, UTF8))),
            (14, all, None),
            // Empty windows.
            (0, 0, Some((0, UTF8))),
            (7, 0, Some((7, UTF8))),
        ] {
            assert_eq!(
                window(f, offset, limit),
                want,
                "offset {offset}, limit {limit}"
            );
        }
        // A 4-byte character (f0 9f 98 80 at offsets 1 to 4), cut at each position.
        let f = "a😀b".as_bytes();
        assert_eq!(f.len(), 6);
        for limit in 2..=4 {
            assert_eq!(
                window(f, 0, limit),
                Some((1, UTF8)),
                "cut after {limit} bytes"
            );
        }
        assert_eq!(window(f, 0, 5), Some((5, UTF8)));
        assert_eq!(window(f, 0, 1), Some((1, UTF8)));
        for offset in 2..=4 {
            // Starting inside the character: nothing valid comes first.
            assert_eq!(window(f, offset, 10), Some((6, B64)), "from {offset}");
            assert_eq!(
                window(f, offset, 1),
                Some((offset + 1, B64)),
                "from {offset}"
            );
        }
        // A cut character with nothing valid before it is base64: one byte, as in the table.
        assert_eq!(window(f, 1, 2), Some((3, B64)));
        // A file that ends in a truncated character: the window reaches the end, so base64.
        let f = b"ab\xc3";
        assert_eq!(window(f, 0, 100), Some((3, B64)));
        assert_eq!(window(f, 0, 3), Some((3, B64)));
        // …but a window that stops before the end only leaves out the cut character.
        let f = b"ab\xc3\xb6";
        assert_eq!(window(f, 0, 3), Some((2, UTF8)));
        assert_eq!(window(f, 0, 4), Some((4, UTF8)));
        // Binary is base64, whole.
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(window(&bytes, 0, 1000), Some((256, B64)));
    }

    #[test]
    fn fs_edit_semantics() {
        let edit = |file: &[u8], old: &str, new: &str, all: bool| {
            apply_edit(file, old.as_bytes(), new.as_bytes(), all).map_err(|e| (e.code, e.message))
        };
        let ok = |bytes: &[u8], n: u64| Ok((bytes.to_vec(), n));
        // A unique match; replace_all with one match is the same.
        for all in [false, true] {
            assert_eq!(
                edit(b"port = 8080\n", "8080", "9090", all),
                ok(b"port = 9090\n", 1)
            );
        }
        // Not found.
        let not_found = Err((
            JobErrorCode::PreconditionFailed,
            "old_string was not found in the file".to_owned(),
        ));
        assert_eq!(edit(b"abc", "x", "y", false), not_found);
        assert_eq!(edit(b"abc", "x", "y", true), not_found);
        assert_eq!(edit(b"", "x", "y", false), not_found);
        // n matches without replace_all: the count in the message; the file is not changed.
        let (code, message) = edit(b"a-a-a", "a", "b", false).unwrap_err();
        assert_eq!(code, JobErrorCode::PreconditionFailed);
        assert_eq!(
            message,
            "old_string matches 3 times; add context so that it matches exactly once, or set replace_all"
        );
        // replace_all, with the count.
        assert_eq!(edit(b"a-a-a", "a", "bb", true), ok(b"bb-bb-bb", 3));
        // Overlaps are counted without overlap, left to right.
        assert_eq!(edit(b"aaa", "aa", "X", false), ok(b"Xa", 1));
        assert!(
            edit(b"aaaa", "aa", "X", false)
                .unwrap_err()
                .1
                .contains("matches 2 times")
        );
        assert_eq!(edit(b"aaaa", "aa", "X", true), ok(b"XX", 2));
        assert_eq!(edit(b"aaaaa", "aa", "X", true), ok(b"XXa", 2));
        // new_string is literal: $&, $1 and \1 mean nothing.
        for new in ["$&", "$1", "\\1", "$$", "\\0&"] {
            let want = format!("<{new}>");
            assert_eq!(
                edit(b"<x>", "x", new, false),
                ok(want.as_bytes(), 1),
                "{new}"
            );
        }
        // Deletion.
        assert_eq!(
            edit(b"keep drop keep", " drop", "", false),
            ok(b"keep keep", 1)
        );
        // Multi-line, and CRLF matched literally: an LF old_string doesn't match a CRLF file's
        // line ends.
        assert_eq!(edit(b"a\nb\nc\n", "a\nb\n", "x\n", false), ok(b"x\nc\n", 1));
        assert_eq!(edit(b"a\r\nb\r\n", "a\nb", "x", false), not_found);
        assert_eq!(edit(b"a\r\nb\r\n", "a\r\nb", "x", false), ok(b"x\r\n", 1));
        // No normalization: quotes and Unicode forms are bytes.
        assert_eq!(
            edit("say \u{201c}hi\u{201d}".as_bytes(), "\"hi\"", "x", false),
            not_found
        );
        assert_eq!(edit("e\u{301}".as_bytes(), "\u{e9}", "x", false), not_found);
        // Invalid UTF-8 around the match is kept as it is.
        assert_eq!(
            edit(b"\xff\xfeport = 1\x80\n", "port = 1", "port = 2", false),
            ok(b"\xff\xfeport = 2\x80\n", 1)
        );
        // An empty old_string is refused (the edge refuses it first).
        assert!(edit(b"abc", "", "x", false).is_err());
    }

    #[test]
    fn paths_split() {
        assert_eq!(split(b"/tmp/x"), (&b"/tmp"[..], &b"x"[..]));
        assert_eq!(split(b"/x"), (&b"/"[..], &b"x"[..]));
        assert_eq!(split(b"/a/b/"), (&b"/a"[..], &b"b"[..]));
        let t = temp_path(b"/tmp", b"x.conf");
        let t = String::from_utf8(t).unwrap();
        assert!(t.starts_with("/tmp/.x.conf.salsa-"), "{t}");
        assert_eq!(t.len(), "/tmp/.x.conf.salsa-".len() + 12);
        assert!(is_temp(&t.as_bytes()["/tmp/".len()..]));
        for name in ["x.conf", ".x.conf.salsa-12", ".x.conf.salsa-0123456789ag"] {
            assert!(!is_temp(name.as_bytes()), "{name}");
        }
        // A name as long as a file system takes still has a temporary one, cut between characters.
        let long = "ü".repeat(127);
        let t = temp_path(b"/tmp", long.as_bytes());
        assert!(t.len() - "/tmp/".len() <= 255);
        assert!(std::str::from_utf8(&t).is_ok());
    }
}
