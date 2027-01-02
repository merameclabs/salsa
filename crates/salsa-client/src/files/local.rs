//! What differs between systems: a path's form, a file's mode, and reading and writing at an
//! offset.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

use super::{Fail, Place, S_IFDIR, S_IFIFO, S_IFLNK, S_IFREG, paths};

pub use system::*;

/// Writes all of `data` at `offset`.
pub fn write_all_at(file: &File, mut data: &[u8], mut offset: u64) -> io::Result<()> {
    while !data.is_empty() {
        match write_at(file, data, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                data = &data[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Reads at `offset` until `buf` is full or the file ends: how many bytes.
pub fn read_full_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match read_at(file, &mut buf[got..], offset.saturating_add(got as u64)) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

#[cfg(unix)]
mod system {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{
        FileExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
    };

    pub fn place(path: &[u8], home: &Path) -> Result<Place, Fail> {
        // An absolute path replaces the whole; a NUL is refused by the system's own calls.
        Ok(Place::At(home.join(OsStr::from_bytes(path))))
    }
    pub fn wire(path: &Path) -> Option<Vec<u8>> {
        Some(path.as_os_str().as_bytes().to_vec())
    }
    pub fn name(name: &OsStr) -> Vec<u8> {
        name.as_bytes().to_vec()
    }
    pub fn shown(path: &Path) -> String {
        path.display().to_string()
    }
    pub fn creatable(_path: &Path) -> Result<(), paths::Bad> {
        Ok(())
    }
    pub fn drives() -> Vec<String> {
        Vec::new()
    }
    pub fn kept_from_view(_meta: &Metadata) -> bool {
        false
    }
    pub fn owner(meta: &Metadata) -> Option<(u32, u32)> {
        Some((meta.uid(), meta.gid()))
    }
    pub fn mode(meta: &Metadata) -> u32 {
        meta.mode()
    }
    pub fn new_mode(options: &mut OpenOptions, mode: u32) {
        options.mode(mode);
    }
    pub fn set_mode(file: &File, mode: u32) -> io::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(mode))
    }
    /// A file or folder opened to change its attributes, or its size too.
    pub fn to_change(path: &Path, size: bool) -> io::Result<File> {
        let there = std::fs::metadata(path)?;
        if !there.is_file() && !there.is_dir() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        OpenOptions::new().read(!size).write(size).open(path)
    }
    pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
    pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        file.read_at(buf, offset)
    }
    pub fn write_at(file: &File, data: &[u8], offset: u64) -> io::Result<usize> {
        file.write_at(data, offset)
    }

    // Windows alone makes its modes up.
    const _: (u32, u32, u32, u32) = (S_IFDIR, S_IFIFO, S_IFLNK, S_IFREG);
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::fs::{FileExt as _, MetadataExt as _, OpenOptionsExt as _};
    use std::time::Duration;

    const READ_ONLY: u32 = 0x1;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    /// `FILE_WRITE_ATTRIBUTES`.
    const WRITE_ATTRIBUTES: u32 = 0x100;
    /// `FILE_FLAG_BACKUP_SEMANTICS`, without which no folder is opened.
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;

    pub fn place(path: &[u8], home: &Path) -> Result<Place, Fail> {
        let path = std::str::from_utf8(path)
            .map_err(|_| paths::Bad("a path that isn't Unicode".into()))?;
        let home = paths::wire(&home.to_string_lossy()).unwrap_or_default();
        Ok(match paths::local(path, &home)? {
            Some(path) => Place::At(path.into()),
            None => Place::Top,
        })
    }
    pub fn wire(path: &Path) -> Option<Vec<u8>> {
        paths::wire(path.to_str()?).map(String::into_bytes)
    }
    pub fn name(name: &OsStr) -> Vec<u8> {
        name.to_string_lossy().into_owned().into_bytes()
    }
    pub fn shown(path: &Path) -> String {
        let path = path.to_string_lossy();
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
    pub fn creatable(path: &Path) -> Result<(), paths::Bad> {
        match path.file_name() {
            Some(name) => paths::creatable(&name.to_string_lossy()),
            None => Ok(()),
        }
    }
    pub fn drives() -> Vec<String> {
        let drives = winsafe::GetLogicalDrives();
        ('A'..='Z')
            .enumerate()
            .filter(|(i, _)| drives & (1 << i) != 0)
            .map(|(_, letter)| format!("{letter}:"))
            .collect()
    }
    /// What Explorer shows nobody: Windows' own (`pagefile.sys`, `$Recycle.Bin`, `desktop.ini`).
    pub fn kept_from_view(meta: &Metadata) -> bool {
        meta.file_attributes() & (HIDDEN | SYSTEM) == HIDDEN | SYSTEM
    }
    pub fn owner(_meta: &Metadata) -> Option<(u32, u32)> {
        None
    }
    pub fn mode(meta: &Metadata) -> u32 {
        let (kind, all) = if meta.is_symlink() {
            (S_IFLNK, 0o777)
        } else if meta.is_dir() {
            (S_IFDIR, 0o755)
        } else if meta.is_file() {
            (S_IFREG, 0o644)
        } else {
            (S_IFIFO, 0o644)
        };
        // A folder's read-only mark keeps nothing out of it.
        let read_only = !meta.is_dir() && meta.file_attributes() & READ_ONLY != 0;
        kind | if read_only { all & !0o222 } else { all }
    }
    pub fn new_mode(_options: &mut OpenOptions, _mode: u32) {}
    /// A file has its folder's permissions here, not a mode.
    pub fn set_mode(_file: &File, _mode: u32) -> io::Result<()> {
        Ok(())
    }
    /// A file or folder opened to change its attributes, or its size too.
    pub fn to_change(path: &Path, size: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        if size {
            options.write(true);
        } else {
            options.access_mode(WRITE_ATTRIBUTES);
        }
        options.custom_flags(BACKUP_SEMANTICS).open(path)
    }
    /// A virus scanner or an indexer opens a file as it is closed, for a moment, and a rename fails
    /// meanwhile: it waits that out, for a second at most.
    pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
        let mut waits = 0;
        loop {
            match std::fs::rename(from, to) {
                Err(e)
                    if e.raw_os_error() == Some(super::super::SHARING_VIOLATION) && waits < 10 =>
                {
                    waits += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                done => return done,
            }
        }
    }
    pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        file.seek_read(buf, offset)
    }
    pub fn write_at(file: &File, data: &[u8], offset: u64) -> io::Result<usize> {
        file.seek_write(data, offset)
    }
}
