//! Whose files: the person's who is signed in at this computer, with their rights and no more.
//!
//! - **A client run by a person** serves that person's files itself.
//! - **The Windows service,** which is LocalSystem, starts this program again as the person at the
//!   console for each stream, when its client asks ([`crate::winservice::files`]).
//! - **A client run by root on Linux** does too, with `runuser`, as the person whose session is on
//!   the computer's screen (`loginctl`, `seat0`).
//! - **Nobody signed in, or a locked screen:** refused, in words. Opening a file mustn't take less
//!   than the screen does. A stream that is open as the screen locks finishes what it was doing,
//!   and begins nothing new ([`super::serve`]). Windows' signs of a lock are [`super::lock`]'s;
//!   Linux's is what the desktop tells systemd (`LockedHint`), which a bare locker may not.
//! - **What counts on Linux** once a stream is open: for a file server that root's client started,
//!   the session it was started for, which must answer as active, that person's and unlocked; signed
//!   out, switched away from or silent, it is as locked. For a client run by a person: their
//!   desktop's session, if they have one. With none (a server, a container, no systemd) there is no
//!   screen to be locked, and files go on; a `loginctl` that doesn't answer counts as locked.

use std::io;
#[cfg(not(windows))]
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream};
use tokio::runtime::Handle;

use super::Folders;
use crate::remote::Pipe;

pub const NOBODY: &str = "nobody is signed in at this computer, and files are moved as the person \
                          who is: sign in on its screen first";
pub const LOCKED: &str = "this computer's screen is locked: unlock it first, then move files";

/// How much waits between a file server and its stream, each way.
pub const WAITING: usize = 256 * 1024;

/// A file server's stream, as the link relays it.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// A file server for the signed-in person; an `Err` is what the person who asked should read.
pub async fn open() -> Result<Box<dyn Stream>, String> {
    #[cfg(windows)]
    {
        if crate::winservice::helper().is_some() {
            let opened = tokio::task::spawn_blocking(crate::winservice::files).await;
            return Ok(Box::new(opened.map_err(|e| e.to_string())??));
        }
        if crate::windows::locked(None) {
            return Err(LOCKED.to_owned());
        }
    }
    #[cfg(windows)]
    let locked = || crate::windows::locked(None);
    #[cfg(not(windows))]
    let locked = {
        use std::os::unix::fs::MetadataExt as _;
        // The process's own folder is its account's.
        let me = std::fs::metadata("/proc/self").map(|m| m.uid());
        if me.as_ref().is_ok_and(|uid| *uid == 0) {
            return Ok(Box::new(seat::serve().await?));
        }
        if let Ok(uid) = me
            && seat::locked(uid).await
        {
            return Err(LOCKED.to_owned());
        }
        let runtime = Handle::current();
        move || {
            me.as_ref()
                .is_ok_and(|uid| runtime.block_on(seat::locked(*uid)))
        }
    };
    let folders = own_folders()?;
    let (near, far) = tokio::io::duplex(WAITING);
    let mut pipe = Inline(Handle::current(), far);
    std::thread::Builder::new()
        .name("salsa-files".into())
        .spawn(move || super::serve(&mut pipe, &folders, &mut each_second(locked)))
        .map_err(|e| format!("starting this computer's file server: {e}"))?;
    Ok(Box::new(near))
}

/// `locked`, asked again once its last "no" is a second old: a folder of small files asks with each.
pub fn each_second(mut locked: impl FnMut() -> bool) -> impl FnMut() -> bool {
    let mut open: Option<Instant> = None;
    move || {
        if open.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return false;
        }
        // From before it is asked: an answer may take a while.
        let now = Instant::now();
        let locked = locked();
        open = (!locked).then_some(now);
        locked
    }
}

/// The file server's end of a stream in the process, on a thread of its own.
struct Inline(Handle, DuplexStream);

impl Pipe for Inline {
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.0.block_on(self.1.read_exact(buf)).map(drop)
    }
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.0.block_on(self.1.write_all(buf))
    }
}

/// This process's account's folders.
pub fn own_folders() -> Result<Folders, String> {
    #[cfg(windows)]
    use crate::windows::downloads;
    #[cfg(not(windows))]
    use xdg_downloads as downloads;
    let home = std::env::home_dir()
        .filter(|home| home.is_absolute() && home.is_dir())
        .ok_or("the signed-in person has no folder of their own on this computer")?;
    let uploads = Some(downloads(&home))
        .filter(|downloads| downloads.is_dir())
        .unwrap_or_else(|| home.clone());
    Ok(Folders { home, uploads })
}

/// The downloads folder of a Linux desktop: what `user-dirs.dirs` says, in the person's language,
/// else `Downloads`.
#[cfg(not(windows))]
fn xdg_downloads(home: &Path) -> PathBuf {
    let said = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    said.lines()
        .filter_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))
        .map(|value| value.trim_matches('"'))
        .map(|value| match value.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => home.join(value),
        })
        .next_back()
        .unwrap_or_else(|| home.join("Downloads"))
}

/// `salsa-client files` on Linux: a file server on its standard input and output, which a client run
/// by root starts as the person at the screen, whose `session` it says.
#[cfg(not(windows))]
pub fn on_stdio(session: Option<String>) -> std::process::ExitCode {
    use std::os::fd::AsFd as _;
    /// The two as files: std's own gather what is written into lines.
    struct Stdio(std::fs::File, std::fs::File);
    impl Pipe for Stdio {
        fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
            io::Read::read_exact(&mut self.0, buf)
        }
        fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
            io::Write::write_all(&mut self.1, buf)
        }
    }
    let pipe = || -> io::Result<Stdio> {
        let input = io::stdin().as_fd().try_clone_to_owned()?;
        let output = io::stdout().as_fd().try_clone_to_owned()?;
        Ok(Stdio(input.into(), output.into()))
    };
    let ready = || -> Result<_, String> {
        use std::os::unix::fs::MetadataExt as _;
        let asks = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let me = std::fs::metadata("/proc/self").map_err(|e| e.to_string())?;
        let asks = asks.map_err(|e| e.to_string())?;
        let locked = move || match &session {
            Some(id) => asks.block_on(seat::left_or_locked(id, me.uid())),
            None => asks.block_on(seat::locked(me.uid())),
        };
        Ok((own_folders()?, pipe().map_err(|e| e.to_string())?, locked))
    };
    match ready() {
        Ok((folders, mut pipe, locked)) => {
            super::serve(&mut pipe, &folders, &mut each_second(locked));
            std::process::ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("salsa-client: {why}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// The person at a Linux computer's screen, as systemd's `loginctl` knows them.
#[cfg(not(windows))]
mod seat {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::io::Join;
    use tokio::process::{Child, ChildStdin, ChildStdout, Command};

    use super::*;

    enum Asked {
        Said(String),
        /// It isn't there, or ran and failed: it knows nothing of what it was asked.
        Nothing,
        /// It didn't answer in time, or not so that it can be read.
        Silent,
    }

    impl Asked {
        fn said(self) -> Option<String> {
            match self {
                Self::Said(said) => Some(said),
                Self::Nothing | Self::Silent => None,
            }
        }
    }

    async fn ask(program: &str, args: &[&str]) -> Asked {
        let run = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(Duration::from_secs(5), run).await {
            Ok(Ok(out)) if out.status.success() => {
                String::from_utf8(out.stdout).map_or(Asked::Silent, Asked::Said)
            }
            Ok(Ok(_)) => Asked::Nothing,
            Ok(Err(e)) if e.kind() == io::ErrorKind::NotFound => Asked::Nothing,
            Ok(Err(_)) | Err(_) => Asked::Silent,
        }
    }

    /// A session, as `loginctl show-session` tells it.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub struct Session {
        pub name: String,
        /// A person's, rather than a sign-in screen's.
        pub person: bool,
        pub uid: Option<u32>,
        /// The one its seat shows now.
        pub active: bool,
        /// Unless it says it isn't.
        pub locked: bool,
    }

    impl Session {
        pub fn of(said: &str) -> Self {
            let value = |key: &str| {
                said.lines()
                    .filter_map(|line| line.split_once('='))
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.trim())
            };
            Self {
                name: value("Name").unwrap_or_default().to_owned(),
                person: value("Class") == Some("user"),
                uid: value("User").and_then(|uid| uid.parse().ok()),
                active: value("Active") == Some("yes"),
                locked: value("LockedHint") != Some("no"),
            }
        }
    }

    async fn session(id: &str) -> Option<Session> {
        let id = Some(id.trim()).filter(|id| !id.is_empty())?;
        let show = [
            "show-session",
            id,
            "-p",
            "Name",
            "-p",
            "Class",
            "-p",
            "LockedHint",
            "-p",
            "User",
            "-p",
            "Active",
        ];
        Some(Session::of(&ask("loginctl", &show).await.said()?))
    }

    /// Whether the session `id` isn't any more what a file server was started for: `uid`'s, on
    /// the screen and unlocked. What can't be told counts as that.
    pub async fn left_or_locked(id: &str, uid: u32) -> bool {
        let here = |s: Session| s.person && s.uid == Some(uid) && s.active && !s.locked;
        !session(id).await.is_some_and(here)
    }

    /// Whether the account `uid`'s desktop is locked; no for one that systemd knows no desktop of.
    pub async fn locked(uid: u32) -> bool {
        let show = ["show-user", &uid.to_string(), "-p", "Display", "--value"];
        match ask("loginctl", &show).await {
            // A session that is there and can't be looked at counts as locked.
            Asked::Said(id) if !id.trim().is_empty() => session(&id).await.is_none_or(|s| s.locked),
            // No desktop, no systemd: no screen that could be locked.
            Asked::Said(_) | Asked::Nothing => false,
            Asked::Silent => true,
        }
    }

    /// A file server run as the person at the screen; it ends with its stream.
    pub struct Theirs {
        io: Join<ChildStdout, ChildStdin>,
        _child: Child,
    }

    /// Starts one.
    pub async fn serve() -> Result<Theirs, String> {
        let show = ["show-seat", "seat0", "-p", "ActiveSession", "--value"];
        let at = ask("loginctl", &show).await.said().unwrap_or_default();
        let person = session(&at)
            .await
            .filter(|s| s.person && !s.name.is_empty())
            .ok_or(NOBODY)?;
        if person.locked {
            return Err(LOCKED.to_owned());
        }
        let name = &person.name;
        let entry = ask("getent", &["passwd", name])
            .await
            .said()
            .unwrap_or_default();
        let home = entry
            .trim_end()
            .split(':')
            .nth(5)
            .filter(|home| home.starts_with('/'))
            .ok_or_else(|| format!("{name} has no folder on this computer"))?;
        let started = std::env::current_exe().and_then(|me| {
            Command::new("runuser")
                .args(["-u", name, "--"])
                .arg(me)
                .args(["files", "--screen", at.trim()])
                .env("HOME", home)
                .current_dir("/")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
        });
        let mut child =
            started.map_err(|e| format!("starting the file server as {name} (runuser): {e}"))?;
        match (child.stdout.take(), child.stdin.take()) {
            (Some(from), Some(to)) => Ok(Theirs {
                io: tokio::io::join(from, to),
                _child: child,
            }),
            _ => Err("the file server has no pipes".into()),
        }
    }

    impl AsyncRead for Theirs {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::pin::Pin::new(&mut self.io).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Theirs {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            std::pin::Pin::new(&mut self.io).poll_write(cx, buf)
        }
        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::pin::Pin::new(&mut self.io).poll_flush(cx)
        }
        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::pin::Pin::new(&mut self.io).poll_shutdown(cx)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_sign_in_screen_is_nobody() {
            let said = "Name=alice\nClass=user\nLockedHint=no\nUser=1000\nActive=yes\n";
            let alice = Session {
                name: "alice".into(),
                person: true,
                uid: Some(1000),
                active: true,
                locked: false,
            };
            assert_eq!(Session::of(said), alice);
            assert!(Session::of("LockedHint=yes\nName=alice\nClass=user").locked);
            assert!(!Session::of("Name=gdm\nClass=greeter\nLockedHint=no").person);
            // What isn't said is neither a person's nor unlocked.
            let silent = Session {
                locked: true,
                ..Session::default()
            };
            assert_eq!(Session::of(""), silent);
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn the_downloads_folder_is_the_desktop_s_own() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        assert_eq!(xdg_downloads(home), home.join("Downloads"));
        std::fs::create_dir(home.join(".config")).unwrap();
        let said = "# made by xdg-user-dirs\nXDG_DESKTOP_DIR=\"$HOME/Bureau\"\n\
                    XDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n";
        std::fs::write(home.join(".config/user-dirs.dirs"), said).unwrap();
        assert_eq!(xdg_downloads(home), home.join("Téléchargements"));
        std::fs::write(
            home.join(".config/user-dirs.dirs"),
            "XDG_DOWNLOAD_DIR=\"/srv/in\"\n",
        )
        .unwrap();
        assert_eq!(xdg_downloads(home), PathBuf::from("/srv/in"));
    }
}
