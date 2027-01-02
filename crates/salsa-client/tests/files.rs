//! The client's file server (`salsa-client files`, what a client run by root starts as the person
//! at the screen) with the two programs that matter: Salsa's own SFTP client, which an adapter
//! runs over the link, and OpenSSH's `sftp`.
#![cfg(unix)]

use std::path::Path;
use std::process::Stdio;

use salsa_adapter::sftp::{self, Attrs, Pipes, Sftp};
use sha2::{Digest as _, Sha256};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const CLIENT: &str = env!("CARGO_BIN_EXE_salsa-client");

type Peer = Sftp<Pipes<ChildStdout, ChildStdin>>;

/// A file server with its person's folder at `home`, which finds no `loginctl`: whether this
/// computer's own screen is locked is nothing to it.
async fn serve(home: &Path) -> (Child, Peer) {
    serve_with(home, Path::new(""), None).await
}

/// The same, with the programs in the folder `bin`, and told the `session` it is for.
async fn serve_with(home: &Path, bin: &Path, session: Option<&str>) -> (Child, Peer) {
    let mut child = Command::new(CLIENT)
        .arg("files")
        .args(session.map(|id| ["--screen", id]).into_iter().flatten())
        .env("HOME", home)
        .env("PATH", bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pipes = Pipes {
        reader: child.stdout.take().unwrap(),
        writer: child.stdin.take().unwrap(),
    };
    let peer = Sftp::init(pipes).await.unwrap();
    (child, peer)
}

/// The most memory `child` has used, in KiB.
fn peak_kib(child: &Child) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id().unwrap())).unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// A piece of a made-up file: its bytes depend on where it is.
fn piece(at: u64, len: usize) -> Vec<u8> {
    let first = at / 8;
    (first..).flat_map(u64::to_le_bytes).take(len).collect()
}

#[tokio::test]
async fn salsa_s_client_reads_writes_and_lists() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("Downloads")).unwrap();
    let (_child, mut s) = serve(home.path()).await;
    // OpenSSH's own limits, so pieces of the same size.
    assert_eq!(s.io_sizes(), (255 * 1024, 255 * 1024));
    for name in [sftp::POSIX_RENAME, sftp::FSYNC, "default-folder@salsa"] {
        assert!(s.has(name), "{name}");
    }
    let real = s.realpath(b".").await.unwrap();
    assert_eq!(
        real,
        home.path()
            .canonicalize()
            .unwrap()
            .as_os_str()
            .as_encoded_bytes()
    );

    // As the adapter writes a file: beside its place, then renamed over it.
    let name = "ünï \"名\" it's.txt";
    std::fs::write(home.path().join(name), "before").unwrap();
    let data = piece(0, 3_000_001);
    let flags = sftp::FXF_WRITE | sftp::FXF_CREAT | sftp::FXF_EXCL;
    let h = s.open(b".part", flags, &Attrs::mode(0o600)).await.unwrap();
    s.write_all(&h, 0, &data).await.unwrap();
    s.fsetstat(&h, &Attrs::mode(0o644)).await.unwrap();
    s.fsync(&h).await.unwrap();
    s.close(h).await.unwrap();
    s.posix_rename(b".part", name.as_bytes()).await.unwrap();
    assert!(std::fs::read(home.path().join(name)).unwrap() == data);

    let attrs = s.stat(name.as_bytes()).await.unwrap();
    assert!(attrs.is_regular());
    assert_eq!(attrs.size, Some(data.len() as u64));
    assert_eq!(attrs.permissions, Some(0o100_644));
    let h = s
        .open(name.as_bytes(), sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap();
    assert!(s.read_range(&h, 0, u64::MAX).await.unwrap() == data);
    assert!(s.read_range(&h, 2_999_990, 3_100_000).await.unwrap() == data[2_999_990..]);
    s.close(h).await.unwrap();

    let gone = s.stat(b"gone").await.unwrap_err();
    assert_eq!(gone.code(), Some(sftp::FX_NO_SUCH_FILE));
}

/// Files of more than 4 GiB, both ways, in pieces that are never all in memory: the server's
/// stays what it was. The file there is sparse but for its ends' pieces.
#[tokio::test]
async fn a_file_of_several_gigabytes_takes_no_more_memory_than_a_small_one() {
    const SIZE: u64 = 5 << 30;
    const STEP: u64 = 4 << 20;
    let home = tempfile::tempdir().unwrap();
    let (child, mut s) = serve(home.path()).await;
    let flags = sftp::FXF_WRITE | sftp::FXF_CREAT | sftp::FXF_EXCL;
    let h = s.open(b"big", flags, &Attrs::mode(0o600)).await.unwrap();
    // Around the offsets that 32 bits can't hold, and at the end.
    let places = [0, (2 << 30) - STEP / 2, (4 << 30) - STEP / 2, SIZE - STEP];
    let mut want = Sha256::new();
    for at in places {
        let data = piece(at, STEP as usize);
        want.update(&data);
        s.write_all(&h, at, &data).await.unwrap();
    }
    s.close(h).await.unwrap();
    assert_eq!(s.stat(b"big").await.unwrap().size, Some(SIZE));

    // Read whole, a piece at a time.
    let h = s
        .open(b"big", sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap();
    let (mut at, mut got) = (0, Sha256::new());
    while at < SIZE {
        let data = s.read_range(&h, at, at + STEP).await.unwrap();
        assert_eq!(data.len() as u64, STEP);
        for place in places {
            let (from, to) = (place.max(at), (place + STEP).min(at + STEP));
            if from < to {
                got.update(&data[(from - at) as usize..(to - at) as usize]);
            }
        }
        at += STEP;
    }
    assert_eq!(got.finalize(), want.finalize());
    let peak = peak_kib(&child);
    assert!(peak < 32 * 1024, "the file server used {peak} KiB");
}

/// OpenSSH's program, with the file server on the other end of its pipe: every command a person
/// would type, and a transfer taken up where it broke.
#[tokio::test]
async fn openssh_s_sftp_works_with_it() {
    let home = tempfile::tempdir().unwrap();
    let here = tempfile::tempdir().unwrap();
    let data = piece(0, 9_000_000);
    std::fs::write(here.path().join("up 名.bin"), &data).unwrap();
    std::fs::write(here.path().join("empty"), "").unwrap();
    // Half of it is there from before.
    std::fs::write(home.path().join("half.bin"), &data[..4_000_000]).unwrap();
    std::fs::write(here.path().join("half.bin"), &data).unwrap();
    std::fs::write(here.path().join("down.part"), &data[..1_234_567]).unwrap();
    let batch = "mkdir sub\n\
                 put \"up 名.bin\" sub/\n\
                 put empty\n\
                 reput half.bin\n\
                 reget half.bin down.part\n\
                 rename empty \"still empty\"\n\
                 get -p \"sub/up 名.bin\" back.bin\n\
                 get -r sub copy\n\
                 chmod 600 half.bin\n\
                 ls -la\n\
                 rm half.bin\n\
                 mkdir gone\n\
                 rmdir gone\n";
    std::fs::write(here.path().join("batch"), batch).unwrap();
    let out = Command::new("sftp")
        .args(["-b", "batch", "-D", &format!("{CLIENT} files")])
        .current_dir(here.path())
        .env("HOME", home.path())
        .output()
        .await
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("still empty"), "{said}");
    for (dir, name) in [
        (home.path(), "sub/up 名.bin"),
        (here.path(), "back.bin"),
        (here.path(), "copy/up 名.bin"),
        (here.path(), "down.part"),
    ] {
        assert!(std::fs::read(dir.join(name)).unwrap() == data, "{name}");
    }
    assert_eq!(
        std::fs::metadata(home.path().join("still empty"))
            .unwrap()
            .len(),
        0
    );
    assert!(!home.path().join("half.bin").exists());
    assert!(!home.path().join("gone").exists());
}

/// A made-up `loginctl`, in a folder of its own: a shell script whose answers can change.
struct Loginctl(tempfile::TempDir);

impl Loginctl {
    fn new(script: &str) -> Self {
        let made = Self(tempfile::tempdir().unwrap());
        made.says(script);
        made
    }

    fn says(&self, script: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        // Renamed into place: a program that is being written can't be run.
        let new = self.0.path().join("new");
        std::fs::write(&new, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(new, self.0.path().join("loginctl")).unwrap();
    }
}

/// A session's answer, of the account the tests run as, with `change` for what it says otherwise.
fn session(change: (&str, &str)) -> String {
    use std::os::unix::fs::MetadataExt as _;
    let me = std::fs::metadata("/proc/self").unwrap().uid().to_string();
    [
        ("Name", "alice"),
        ("Class", "user"),
        ("LockedHint", "no"),
        ("User", &me),
        ("Active", "yes"),
    ]
    .map(|(key, value)| {
        let value = if key == change.0 { change.1 } else { value };
        format!("echo {key}={value}\n")
    })
    .concat()
}

/// Neither answers nor ends by itself.
const SILENT: &str = "kill -STOP $$";

/// Whether the stream `s` begins something new; either way the file open as `h` is still read.
async fn begins(s: &mut Peer, h: &sftp::Handle) -> bool {
    // A "no" to "is it locked" is good for a second.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let opened = s.open(b"a", sftp::FXF_READ, &Attrs::default()).await;
    let listed = s.open_folder(b".").await;
    assert_eq!(s.read_range(h, 0, 3).await.unwrap(), b"abc");
    for refused in [opened.as_ref().err(), listed.as_ref().err()]
        .into_iter()
        .flatten()
    {
        let why = refused.to_string();
        assert!(why.contains("screen is locked"), "{why}");
    }
    assert_eq!(opened.is_ok(), listed.is_ok());
    let open = opened.is_ok();
    for handle in [opened, listed].into_iter().flatten() {
        s.close(handle).await.unwrap();
    }
    open
}

/// A file server that root's client started, for the session it is told: open to new work only
/// while that session answers as the person's, on the screen and unlocked.
#[tokio::test]
async fn a_server_for_a_session_begins_nothing_once_that_has_gone() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("a"), "abc").unwrap();
    let here = session(("", ""));
    // No other session is asked of: one that is unlocked elsewhere says nothing of this one.
    let only = |answer: &str| {
        format!("[ \"$1 $2\" = 'show-session 7' ] || {{ echo 8; exit 0; }}\n{answer}")
    };
    let loginctl = Loginctl::new(&only(&here));
    let (_child, mut s) = serve_with(home.path(), loginctl.0.path(), Some("7")).await;
    let h = s
        .open(b"a", sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap();
    assert!(begins(&mut s, &h).await);
    for (what, answer) in [
        ("locked", session(("LockedHint", "yes"))),
        ("signed out", "exit 1".into()),
        (
            "another person's turn at the seat",
            session(("Active", "no")),
        ),
        ("another person's session", session(("User", "4000000000"))),
        ("a sign-in screen's", session(("Class", "greeter"))),
        ("nothing said", String::new()),
        ("no answer in time", SILENT.into()),
    ] {
        loginctl.says(&only(&answer));
        assert!(!begins(&mut s, &h).await, "{what}");
    }
    std::fs::remove_file(loginctl.0.path().join("loginctl")).unwrap();
    assert!(!begins(&mut s, &h).await, "no loginctl");
    loginctl.says(&only(&here));
    assert!(begins(&mut s, &h).await);
}

/// A client a person runs: their desktop's lock counts, and where there is no desktop (a server, a
/// container) there is none.
#[tokio::test]
async fn a_person_s_own_server_goes_by_their_desktop_if_there_is_one() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("a"), "abc").unwrap();
    let desktop =
        |answer: &str| format!("[ \"$1\" != show-user ] || {{ echo 7; exit 0; }}\n{answer}");
    let loginctl = Loginctl::new("exit 1");
    let (_child, mut s) = serve_with(home.path(), loginctl.0.path(), None).await;
    let h = s
        .open(b"a", sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap();
    for (what, script, open) in [
        ("an account systemd doesn't know", "exit 1".to_owned(), true),
        ("no desktop", "echo".into(), true),
        ("a desktop", desktop(&session(("", ""))), true),
        (
            "a locked one",
            desktop(&session(("LockedHint", "yes"))),
            false,
        ),
        ("one that can't be looked at", desktop("exit 1"), false),
        ("no answer in time", SILENT.into(), false),
    ] {
        loginctl.says(script.as_str());
        assert_eq!(begins(&mut s, &h).await, open, "{what}");
    }
    std::fs::remove_file(loginctl.0.path().join("loginctl")).unwrap();
    assert!(begins(&mut s, &h).await, "no loginctl");
}
