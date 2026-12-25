//! Waiting for files to be written, without looking at them: inotify's `IN_MODIFY` on each,
//! read through the runtime. The kernel queues an event for every `write` to a watched file,
//! by this process or any other, from the moment the watch is added, so a wait that begins
//! after a write still ends for it.

use std::os::fd::OwnedFd;
use std::path::PathBuf;

use rustix::fs::inotify;
use tokio::io::unix::AsyncFd;

/// A watch on some files' writes.
pub struct Writes {
    fd: AsyncFd<OwnedFd>,
}

impl Writes {
    /// Watches every one of `paths` (each must exist) for writes, from now on. In a runtime.
    pub fn of(paths: &[PathBuf]) -> std::io::Result<Self> {
        let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
        for path in paths {
            inotify::add_watch(&fd, path, inotify::WatchFlags::MODIFY)?;
        }
        Ok(Self {
            fd: AsyncFd::new(fd)?,
        })
    }

    /// Waits until one of the files has been written since the last wait ended (or since the
    /// watch was made), and forgets every write so far. Cancel-safe: a write whose wait was
    /// dropped ends the next one. An error means the watch is lost, and tells nothing more.
    pub async fn written(&mut self) -> std::io::Result<()> {
        let mut events = [0u8; 1024];
        loop {
            let mut ready = self.fd.readable().await?;
            let mut any = false;
            loop {
                match rustix::io::read(self.fd.get_ref(), &mut events[..]) {
                    Ok(0) => break,
                    Ok(_) => any = true,
                    Err(rustix::io::Errno::AGAIN) => {
                        ready.clear_ready();
                        break;
                    }
                    Err(rustix::io::Errno::INTR) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if any {
                return Ok(());
            }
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
    async fn a_file_that_is_not_there_is_no_watch() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Writes::of(&[dir.path().join("none")]).is_err());
    }
}
