//! The keys process's 32-byte key files: one line of 43
//! base64url characters (no padding) and a newline, mode 0600, in `keys/`. The recording key
//! ([`crate::recording`]), the anchor key ([`crate::anchor`]), the instance key
//! ([`crate::instance`]) and the node key ([`crate::node`]) share this form.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use zeroize::Zeroizing;

use crate::store::{KEYS_DIR, read_private, write_new};

/// Opens the key file `path` in `<state_dir>/keys/`, making it from 32 random bytes when it is
/// missing (the keys process, at start, after the CA's store has made `keys/`). `what` names the
/// key in errors (`a recording key`). Returns the key, and whether it made it.
pub(crate) fn open_or_create(
    state_dir: &Path,
    path: &Path,
    what: &str,
) -> Result<(Zeroizing<[u8; 32]>, bool), String> {
    let created = match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut key = Zeroizing::new([0u8; 32]);
            getrandom::fill(key.as_mut()).map_err(|e| format!("getrandom: {e}"))?;
            let mut line = Zeroizing::new(URL_SAFE_NO_PAD.encode(key.as_ref()).into_bytes());
            line.push(b'\n');
            let dir = state_dir.join(KEYS_DIR);
            // A link never replaces a key that is there: one another process made first wins.
            write_new(&dir, path, &line, 0o600, |tmp, path| {
                std::fs::hard_link(tmp, path)
            })?
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    Ok((load(path, what)?, created))
}

/// Opens the key file `path`, which must exist: `missing` says who makes it.
pub(crate) fn open(path: &Path, what: &str, missing: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => load(path, what),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("{} is missing: {missing}", path.display()))
        }
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn load(path: &Path, what: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let not_a_key = || {
        format!(
            "{}: not {what} (one line of 43 base64url characters)",
            path.display()
        )
    };
    let text = read_private(path, 1024)?;
    let line = text.strip_suffix(b"\n").ok_or_else(not_a_key)?;
    if line.len() != 43 {
        return Err(not_a_key());
    }
    let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(line).map_err(|_| not_a_key())?);
    let key: [u8; 32] = bytes.as_slice().try_into().map_err(|_| not_a_key())?;
    Ok(Zeroizing::new(key))
}
