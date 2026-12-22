//! The spool's recordings: each one's file, and the ids of those it holds. What a recording is
//! (its header, its segments) is read from its file by its reader; this only finds the files.

use std::path::{Path, PathBuf};

use crate::valid_id;

/// The recording `id`'s file in the spool: `ID.rec`.
pub fn recording_path(spool: &Path, id: &str) -> PathBuf {
    spool.join(format!("{id}.rec"))
}

/// The ids of the recordings in the spool, in no order: its files `ID.rec` with a valid id. Other
/// names (one that starts with `.` too) are skipped, and no file is opened.
pub fn ids(spool: &Path) -> std::io::Result<Vec<String>> {
    let mut ids = Vec::new();
    for dirent in std::fs::read_dir(spool)? {
        let name = dirent?.file_name();
        if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".rec"))
            && valid_id(id)
        {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}
