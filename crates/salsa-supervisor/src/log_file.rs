//! `salsa serve --log-max-mb`: a log file that never grows without end, where nobody looks after it
//! (the quick start's, `docs/guides/operator.md`, "Keeping it running").
//!
//! Every process of the tree writes to the standard error it inherited, so the file can't be
//! renamed under them. It is copied to `FILE.1`, in place of the one there, then emptied; the
//! writers append (checked at the start), and go on at its new end. A line written between the
//! copy's last read, which found nothing more, and the emptying is lost: microseconds.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};

const LOOK_EVERY: Duration = Duration::from_secs(5);

/// Standard error's file, and how many megabytes it may hold.
#[derive(Debug, Clone)]
pub struct Limit {
    path: PathBuf,
    max_mb: u64,
}

/// Standard error's file, to be kept to `max_mb` megabytes once [`Limit::start`]ed. An error when
/// standard error isn't a file opened to append.
pub fn limit(max_mb: u64) -> Result<Limit> {
    let flags = nix::fcntl::fcntl(std::io::stderr(), nix::fcntl::FcntlArg::F_GETFL)?;
    let path = std::fs::read_link("/proc/self/fd/2").context("finding standard error's file")?;
    let is_file = std::fs::metadata(&path).is_ok_and(|m| m.is_file());
    ensure!(
        is_file && flags & nix::libc::O_APPEND != 0,
        "--log-max-mb needs standard error to be a file opened to append (2>>FILE)"
    );
    Ok(Limit { path, max_mb })
}

impl Limit {
    /// Looks at the file from now on, and moves what it holds to `FILE.1` whenever it is over its
    /// size: in a thread of its own, so only once the supervisor's sandbox is on.
    pub(crate) fn start(self) -> Result<()> {
        let Self { path, max_mb } = self;
        std::thread::Builder::new()
            .name("log-file".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(LOOK_EVERY);
                    match turn(&path, max_mb * 1_000_000) {
                        Ok(false) => {}
                        Ok(true) => tracing::info!(
                            before = %older(&path).display(),
                            "the log reached its {max_mb} MB, and goes on here"
                        ),
                        Err(e) => {
                            tracing::warn!(error = %format!("{e:#}"), "limiting the log's size");
                        }
                    }
                }
            })
            .context("starting the log's thread")?;
        Ok(())
    }
}

fn older(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    name.into()
}

/// Moves what `path` holds to `path.1` if it is over `max` bytes: whether it did.
fn turn(path: &Path, max: u64) -> Result<bool> {
    let mut log = File::options().read(true).write(true).open(path)?;
    let meta = log.metadata()?;
    if meta.len() <= max {
        return Ok(false);
    }
    let (older, new) = (older(path), path.with_extension("new"));
    // One left by a stop half way.
    let _ = std::fs::remove_file(&new);
    let mut copy = File::options()
        .write(true)
        .create_new(true)
        .mode(meta.mode() & 0o777)
        .open(&new)
        .with_context(|| format!("creating {}", new.display()))?;
    // Only its end, should it have grown far past its limit before anyone looked.
    log.seek(SeekFrom::Start(meta.len().saturating_sub(max * 2)))?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let n = log.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        copy.write_all(&buffer[..n])?;
    }
    // Renamed first: a stop between the two leaves lines in both files, and loses none.
    std::fs::rename(&new, &older).with_context(|| format!("renaming {}", new.display()))?;
    log.set_len(0)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over its limit, a log's lines go to FILE.1 with its mode, in place of those there, and its
    /// writers go on in the emptied file; at its limit, nothing happens.
    #[test]
    fn a_log_over_its_limit_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("salsa.log");
        let mut writer = File::options()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        writer.write_all(b"one\n").unwrap();
        assert!(!turn(&path, 4).unwrap());
        writer.write_all(b"two\n").unwrap();
        assert!(turn(&path, 4).unwrap());
        writer.write_all(b"three\n").unwrap();
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        assert_eq!(read(&older(&path)), "one\ntwo\n");
        assert_eq!(read(&path), "three\n");
        assert!(turn(&path, 4).unwrap());
        assert_eq!(read(&older(&path)), "three\n");
        assert_eq!(older(&path).metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// A copy that can't be put in place leaves the log as it was.
    #[test]
    fn a_log_whose_copy_isnt_kept_isnt_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("salsa.log");
        std::fs::write(&path, "one\n").unwrap();
        std::fs::create_dir(older(&path)).unwrap();
        assert!(turn(&path, 1).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
    }
}
