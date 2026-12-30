//! Where a process's store is, and the files it is made of.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use salsa_control::store::Location;

/// The store for a process given `state_dir` and the config's `[store]`: that, else what the
/// state directory's `store-path` names, else its `salsa.db`.
pub fn store_location(state_dir: &Path, store: Option<&Location>) -> Result<Location> {
    match store {
        Some(store) => absolute(store),
        None => salsa_control::store::store_location(state_dir),
    }
}

/// `store` with a file's path made absolute.
pub fn absolute(store: &Location) -> Result<Location> {
    Ok(match store {
        Location::File(path) => Location::File(std::path::absolute(path).context("[store] path")?),
        Location::Postgres(_) => store.clone(),
    })
}

/// The store's SQLite file and its `-wal` and `-shm`.
pub fn store_files(store_file: &Path) -> [PathBuf; 3] {
    let with = |suffix: &str| {
        let mut name = store_file.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    [store_file.to_path_buf(), with("-wal"), with("-shm")]
}
