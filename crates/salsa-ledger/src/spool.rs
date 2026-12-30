//! `<state>/spool/`, where this node's recordings are written, and the private directories made as
//! it is.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The spool's directory, under the state directory.
pub const SPOOL_DIR: &str = "spool";

/// The spool's path.
pub fn spool_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(SPOOL_DIR)
}

/// Makes `<state>/spool/` (0700) when it is missing; refuses one that others may read, write or
/// enter.
pub fn prepare_spool(state_dir: &Path) -> Result<PathBuf> {
    prepare_private(spool_dir(state_dir))
}

/// Makes the directory `dir` (0700) when it is missing; refuses one that others may read, write
/// or enter.
pub fn prepare_private(dir: PathBuf) -> Result<PathBuf> {
    let shown = dir.display();
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if !meta.is_dir() {
                bail!("{shown} isn't a directory");
            }
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                bail!(
                    "{shown} is readable or writable by others (mode {mode:03o}); run chmod 700 {shown}"
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| anyhow::anyhow!("creating {shown}: {e}"))?;
            // The mode, whatever the umask.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Err(e) => bail!("{shown}: {e}"),
    }
    Ok(dir)
}

/// Removes every `.ID.rec.tmp` in the spool: a header that was never renamed into place, whose
/// recording never started, left by a server killed in `write_header` (salsa-session).
/// Nothing else is touched. Logs `spool: removed N temporary files` when it removed any; returns
/// how many.
pub fn sweep_spool(spool: &Path) -> Result<usize> {
    let mut removed = 0;
    for entry in std::fs::read_dir(spool).with_context(|| format!("reading {}", spool.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !(name.starts_with('.') && name.ends_with(".rec.tmp")) || !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        removed += 1;
    }
    if removed > 0 {
        tracing::info!(count = removed, "spool: removed {removed} temporary files");
    }
    Ok(removed)
}
