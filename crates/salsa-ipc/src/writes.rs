//! Waiting for files to be written, without looking at them: inotify's `IN_MODIFY` on each.
//! The kernel queues an event for every `write` to a watched file, by this process or any
//! other, from the moment the watch is added, so a wait that begins after a write still ends
//! for it.
//!
//! A thread of the watch's own sleeps in `read` on the inotify descriptor, and so runs only
//! when a file is written. It ends when the watch is dropped and the next event comes (a file
//! written, or removed, which ends its watch), or with the process.

use std::path::PathBuf;

use rustix::fs::inotify;
use tokio::sync::mpsc;

/// A watch on some files' writes.
pub struct Writes {
    written: mpsc::Receiver<()>,
}

impl Writes {
    /// Watches every one of `paths` (each must exist) for writes, from now on.
    pub fn of(paths: &[PathBuf]) -> std::io::Result<Self> {
        Self::watch(paths, inotify::WatchFlags::MODIFY)
    }

    /// Watches the directory `dir` for a file made in it or moved into it, from now on.
    pub fn made_in(dir: &std::path::Path) -> std::io::Result<Self> {
        Self::watch(
            &[dir.to_path_buf()],
            inotify::WatchFlags::CREATE | inotify::WatchFlags::MOVED_TO,
        )
    }

    fn watch(paths: &[PathBuf], what: inotify::WatchFlags) -> std::io::Result<Self> {
        let fd = inotify::init(inotify::CreateFlags::CLOEXEC)?;
        for path in paths {
            inotify::add_watch(&fd, path, what)?;
        }
        // One place: writes that nobody has waited for yet are one write.
        let (tell, written) = mpsc::channel(1);
        std::thread::Builder::new()
            .name("store-writes".into())
            .spawn(move || {
                let mut events = [0u8; 1024];
                loop {
                    match rustix::io::read(&fd, &mut events[..]) {
                        Ok(0) => return,
                        Ok(_) => {
                            if let Err(mpsc::error::TrySendError::Closed(())) = tell.try_send(()) {
                                return;
                            }
                        }
                        Err(rustix::io::Errno::INTR) => {}
                        // The watch is lost: the waiter hears it as the channel's end.
                        Err(_) => return,
                    }
                }
            })?;
        Ok(Self { written })
    }

    /// Waits until one of the files has been written since the last wait ended (or since the
    /// watch was made). Cancel-safe: a write whose wait was dropped ends the next one. An error
    /// means the watch is lost, and tells nothing more.
    pub async fn written(&mut self) -> std::io::Result<()> {
        match self.written.recv().await {
            Some(()) => Ok(()),
            None => Err(std::io::Error::other(
                "the watch on the files' writes is lost",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    #[tokio::test]
    async fn a_write_by_another_handle_ends_the_wait_and_a_still_file_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&a, b"").unwrap();
        std::fs::write(&b, b"").unwrap();
        let mut writes = Writes::of(&[a.clone(), b.clone()]).unwrap();
        // Nothing written: the wait goes on.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), writes.written())
                .await
                .is_err()
        );
        // A write through a handle of its own, as another process's is.
        let mut other = std::fs::OpenOptions::new().append(true).open(&b).unwrap();
        other.write_all(b"x").unwrap();
        tokio::time::timeout(Duration::from_secs(2), writes.written())
            .await
            .unwrap()
            .unwrap();
        // It was forgotten with that wait.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), writes.written())
                .await
                .is_err()
        );
        // A write while nobody waits ends the next wait; so does one in the file's middle.
        other.write_all(b"y").unwrap();
        tokio::time::timeout(Duration::from_secs(2), writes.written())
            .await
            .unwrap()
            .unwrap();
        use std::os::unix::fs::FileExt;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&a)
            .unwrap()
            .write_at(b"z", 0)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), writes.written())
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_file_made_in_a_watched_directory_ends_the_wait() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("before"), b"").unwrap();
        let mut made = Writes::made_in(dir.path()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), made.written())
                .await
                .is_err()
        );
        // A write to a file already there is not a file made.
        std::fs::write(dir.path().join("before"), b"x").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), made.written())
                .await
                .is_err()
        );
        std::fs::write(dir.path().join("dump"), b"").unwrap();
        tokio::time::timeout(Duration::from_secs(2), made.written())
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_file_that_is_not_there_is_no_watch() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Writes::of(&[dir.path().join("none")]).is_err());
    }
}
