//! The transfers' steps against OpenSSH's own `sftp-server`, over its stdin and stdout, as
//! `tests/sftp.rs` runs it.

use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use salsa_ipc::{FileKind, IfExists, ManyItem};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::*;

type Session = Sftp<Pipes<ChildStdout, ChildStdin>>;

/// A server started with `args`, its working directory `home`.
async fn start_with(home: &Path, args: &[&str]) -> (Child, Session) {
    let server = salsa_devkit::testenv::sftp_server().unwrap();
    let mut child = Command::new(server)
        .arg("-e")
        .args(args)
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let wire = Pipes {
        reader: child.stdout.take().unwrap(),
        writer: child.stdin.take().unwrap(),
    };
    (child, Sftp::init(wire).await.unwrap())
}

/// A folder of the test's own, by its path with no symlink in it, and a server in it.
async fn start() -> (tempfile::TempDir, PathBuf, Child, Session) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (child, s) = start_with(&root, &[]).await;
    (dir, root, child, s)
}

struct Ran {
    answers: Vec<Result<FileAnswer, JobError>>,
    outcome: Outcome,
    path: Option<String>,
    bytes: u64,
}

/// Runs a transfer whose first step is `first`. `next` is the edge: given each answer, the steps it
/// sends then; the transfer's steps end when it has no answer to wait for.
async fn drive(
    s: &mut Session,
    first: FileStep,
    mut next: impl FnMut(&Result<FileAnswer, JobError>) -> Vec<FileStep>,
) -> Ran {
    let (out, out_rx) = std::sync::mpsc::channel();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let held = Held::default();
    let mut t = Transfer::new(&out, &mut rx, &held, 7);
    let mut answers = Vec::new();
    let mut tx = Some(tx);
    let (mut id, mut waits) = (1, 1);
    let outcome = {
        let run = t.first(s, 1, first);
        tokio::pin!(run);
        loop {
            tokio::select! {
                biased;
                outcome = &mut run => break outcome,
                () = tokio::time::sleep(Duration::from_millis(1)) => {}
            }
            while let Ok(FromAdapter::File { answer, .. }) = out_rx.try_recv() {
                waits -= 1;
                for step in next(&answer) {
                    id += 1;
                    waits += 1;
                    tx.as_ref().unwrap().send((id, step)).unwrap();
                }
                answers.push(answer);
            }
            if waits == 0 {
                tx = None;
            }
        }
    };
    t.settle();
    let (path, bytes) = (t.path.clone(), t.bytes);
    for m in out_rx.try_iter() {
        match m {
            FromAdapter::File { answer, .. } => answers.push(answer),
            other => panic!("{other:?}"),
        }
    }
    assert!(s.settle().await, "the session is of use again");
    Ran {
        answers,
        outcome,
        path,
        bytes,
    }
}

/// Runs a transfer whose next steps are `then`, all sent once it is open.
async fn transfer(s: &mut Session, first: FileStep, then: Vec<FileStep>) -> Ran {
    let mut then = Some(then);
    drive(s, first, |_| then.take().unwrap_or_default()).await
}

fn get(path: &Path, offset: u64, max: Option<u64>) -> FileStep {
    FileStep::Get {
        from: FileSource::Path(path.to_str().unwrap().into()),
        offset,
        max,
    }
}

fn put(path: &Path, size: usize, if_exists: IfExists) -> FileStep {
    FileStep::Put {
        path: path.to_str().unwrap().into(),
        size: size as u64,
        if_exists,
        modified_at: None,
    }
}

/// An upload of `content`, a window of pieces at a time.
async fn upload(s: &mut Session, path: &Path, content: &[u8], if_exists: IfExists) -> Ran {
    let mut pieces: VecDeque<FileStep> = content
        .chunks(FILE_PIECE)
        .map(|p| FileStep::Write(p.to_vec()))
        .chain([FileStep::Finish])
        .collect();
    drive(s, put(path, content.len(), if_exists), |a| match a {
        Ok(FileAnswer::Opened { .. }) => pieces.drain(..pieces.len().min(FILE_WINDOW)).collect(),
        Ok(FileAnswer::Written { .. }) => pieces.pop_front().into_iter().collect(),
        _ => Vec::new(),
    })
    .await
}

/// A download from `offset` to the end: what it ran as, and the bytes.
async fn download(s: &mut Session, path: &Path, offset: u64) -> (Ran, Vec<u8>) {
    let mut ended = false;
    let ran = drive(s, get(path, offset, None), |a| match a {
        Ok(FileAnswer::Opened { .. }) => vec![FileStep::Read; FILE_WINDOW],
        Ok(FileAnswer::Data(d)) if d.is_empty() && !ended => {
            ended = true;
            vec![FileStep::Finish]
        }
        Ok(FileAnswer::Data(d)) if !d.is_empty() => vec![FileStep::Read],
        _ => Vec::new(),
    })
    .await;
    let data = ran
        .answers
        .iter()
        .filter_map(|a| match a {
            Ok(FileAnswer::Data(d)) => Some(d.as_slice()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat();
    (ran, data)
}

fn done(ran: &Ran) -> (&str, u64, Option<[u8; 32]>) {
    match ran.answers.last() {
        Some(Ok(FileAnswer::Done { path, size, sha256 })) => (path, *size, *sha256),
        other => panic!("not done: {other:?}"),
    }
}

fn code(a: &Result<FileAnswer, JobError>) -> JobErrorCode {
    a.as_ref().expect_err("an error").code
}

fn leftovers(root: &Path) -> Vec<String> {
    std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".salsa-"))
        .collect()
}

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
}

fn sha(data: &[u8]) -> Option<[u8; 32]> {
    Some(Sha256::digest(data).into())
}

#[tokio::test]
async fn files_download_from_any_offset_within_a_window() {
    let (_dir, root, _child, mut s) = start().await;
    for (name, len) in [
        ("empty", 0),
        ("one", 1),
        ("piece and one", FILE_PIECE + 1),
        ("ünï \"名\" 'x'.bin", FILE_PIECE * 20 + 17),
    ] {
        let file = root.join(name);
        let content = bytes(len);
        std::fs::write(&file, &content).unwrap();
        let (ran, data) = download(&mut s, &file, 0).await;
        assert_eq!(ran.outcome, Outcome::Done, "{name}");
        assert!(data == content, "{name}");
        assert_eq!(ran.path.as_deref(), file.to_str());
        assert_eq!(ran.bytes, len as u64);
        assert!(
            matches!(&ran.answers[0], Ok(FileAnswer::Opened { size: Some(n), replaces: false, modified_at: Some(_), .. }) if *n == len as u64)
        );
        assert_eq!(
            done(&ran),
            (file.to_str().unwrap(), len as u64, sha(&content))
        );

        // From an offset, and from the end: the bytes after it, and no SHA-256 of half a file.
        for offset in [len / 2, len] {
            let (ran, data) = download(&mut s, &file, offset as u64).await;
            assert!(data == content[offset..], "{name} from {offset}");
            let whole = (offset == 0).then(|| sha(&content)).flatten();
            assert_eq!(done(&ran).2, whole);
        }
        let past = transfer(&mut s, get(&file, len as u64 + 1, None), vec![]).await;
        assert_eq!(code(&past.answers[0]), JobErrorCode::OutOfBounds);
    }

    // One byte over the limit is refused before a byte is read, and a step after the end says the
    // transfer has ended.
    let file = root.join("one");
    let over = transfer(&mut s, get(&file, 0, Some(0)), vec![FileStep::Read]).await;
    assert_eq!((over.outcome, over.path), (Outcome::Failed, None));
    assert_eq!(code(&over.answers[0]), JobErrorCode::OutOfBounds);

    // A folder, a missing file, a file of nobody's.
    std::fs::create_dir(root.join("sub")).unwrap();
    for (path, want) in [
        (root.join("sub"), JobErrorCode::PreconditionFailed),
        (root.join("nothing"), JobErrorCode::NotFound),
    ] {
        let ran = transfer(&mut s, get(&path, 0, None), vec![]).await;
        assert_eq!(ran.outcome, Outcome::Failed);
        assert_eq!(code(&ran.answers[0]), want);
    }
    let first = FileStep::Get {
        from: FileSource::Copied { offer: 1, file: 0 },
        offset: 0,
        max: None,
    };
    let ran = transfer(&mut s, first, vec![]).await;
    assert_eq!(code(&ran.answers[0]), JobErrorCode::NotFound);

    // Cancelled part-way: the cancel is answered, and a step after it says the transfer has ended.
    let big = root.join("ünï \"名\" 'x'.bin");
    let steps = vec![FileStep::Cancel, FileStep::Read];
    let ran = transfer(&mut s, get(&big, 0, None), steps).await;
    assert_eq!(ran.outcome, Outcome::Cancelled);
    assert!(matches!(ran.answers[1], Ok(FileAnswer::Cancelled)));
    assert_eq!(code(&ran.answers[2]), JobErrorCode::NotFound);

    // More steps unanswered than the window has.
    let steps = vec![FileStep::Write(vec![0]); FILE_WINDOW + 2];
    let first = put(&root.join("new"), steps.len(), IfExists::Fail);
    let ran = transfer(&mut s, first, steps).await;
    assert_eq!(ran.outcome, Outcome::Failed);
    assert!(leftovers(&root).is_empty());
}

/// What a transfer holds is bounded by its window, however long nobody takes its bytes, and the
/// window by its largest.
#[tokio::test]
async fn a_download_holds_no_more_than_its_window() {
    let (_dir, root, _child, mut s) = start().await;
    let file = root.join("sparse");
    std::fs::File::create(&file)
        .unwrap()
        .set_len(8 << 30)
        .unwrap();
    let h = s
        .open(
            file.as_os_str().as_bytes(),
            sftp::FXF_READ,
            &Attrs::default(),
        )
        .await
        .unwrap();
    let mut window = Window::default();
    let mut reading = Reading::new(h, 5 << 30, 8 << 30);
    let mut taken = 0;
    for round in 0..40 {
        loop {
            let asks = reading.asks(&mut s, &mut window, 0);
            if !asks.is_empty() {
                s.send(asks).await.unwrap();
            }
            assert!(reading.held() <= window.bytes(), "round {round}");
            assert!(window.bytes() <= sftp::WINDOW_MAX);
            if !reading.waits() {
                break;
            }
            let (id, reply) = s.reply().await.unwrap();
            assert!(reading.heard(id, reply, &mut window).unwrap());
        }
        // Everything asked for has come: a piece is there, whatever the window is now.
        let piece = reading.take(piece(&window)).expect("a piece");
        assert!(!piece.is_empty() && piece.iter().all(|&b| b == 0));
        taken += piece.len();
    }
    assert!(taken > 0);
    let (h, pending) = reading.stop();
    assert!(pending.is_empty());
    s.close(h).await.unwrap();
}

#[tokio::test]
async fn files_upload_whole_or_not_at_all() {
    let (_dir, root, _child, mut s) = start().await;
    for (name, len) in [
        ("empty", 0),
        ("piece and one", FILE_PIECE + 1),
        ("ünï \"名\" 'x'.bin", FILE_PIECE * 20 + 5),
    ] {
        // A new file: 0644, renamed into place at Finish.
        let (path, content) = (root.join(name), bytes(len));
        let ran = upload(&mut s, &path, &content, IfExists::Replace).await;
        assert_eq!(ran.outcome, Outcome::Done, "{:?}", ran.answers);
        assert_eq!(ran.path.as_deref(), path.to_str());
        assert_eq!(ran.bytes, len as u64);
        assert!(matches!(
            &ran.answers[0],
            Ok(FileAnswer::Opened {
                replaces: false,
                ..
            })
        ));
        assert_eq!(
            done(&ran),
            (path.to_str().unwrap(), len as u64, sha(&content))
        );
        assert!(std::fs::read(&path).unwrap() == content);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
        assert!(leftovers(&root).is_empty());
    }
    // Each `Written` says what the target has.
    let (path, len) = (root.join("empty"), FILE_PIECE * 2 + 3);
    let ran = upload(&mut s, &path, &bytes(len), IfExists::Replace).await;
    let offsets: Vec<u64> = ran
        .answers
        .iter()
        .filter_map(|a| match a {
            Ok(FileAnswer::Written { offset }) => Some(*offset),
            _ => None,
        })
        .collect();
    assert_eq!(offsets, [FILE_PIECE, FILE_PIECE * 2, len].map(|n| n as u64));

    // Replacing a file keeps its permission bits; through a symlink, the file it points to.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    symlink("empty", root.join("link")).unwrap();
    let ran = upload(&mut s, &root.join("link"), b"abc", IfExists::Replace).await;
    assert!(
        matches!(&ran.answers[0], Ok(FileAnswer::Opened { replaces: true, size: Some(n), .. }) if *n == len as u64)
    );
    assert_eq!(ran.path.as_deref(), path.to_str());
    assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // Cancelled, more than announced, fewer than announced: the file is as it was, and no
    // temporary file is left.
    for (steps, want) in [
        (
            vec![FileStep::Write(b"xy".to_vec()), FileStep::Cancel],
            Outcome::Cancelled,
        ),
        (vec![FileStep::Write(b"wxyz".to_vec())], Outcome::Failed),
        (
            vec![FileStep::Write(b"x".to_vec()), FileStep::Finish],
            Outcome::Failed,
        ),
        (vec![FileStep::Read], Outcome::Failed),
        // The edge went away: its steps end.
        (vec![FileStep::Write(b"x".to_vec())], Outcome::Cancelled),
    ] {
        let ran = transfer(&mut s, put(&path, 3, IfExists::Replace), steps).await;
        assert_eq!(ran.outcome, want, "{:?}", ran.answers);
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert!(leftovers(&root).is_empty(), "{:?}", leftovers(&root));
    }

    // A missing folder, a folder in the file's place, no file name.
    std::fs::create_dir(root.join("sub")).unwrap();
    for (path, want) in [
        (root.join("none/x"), JobErrorCode::NotFound),
        (root.join("sub"), JobErrorCode::PreconditionFailed),
        (root.join("x/"), JobErrorCode::PreconditionFailed),
        (root.join(".."), JobErrorCode::PreconditionFailed),
    ] {
        let ran = transfer(&mut s, put(&path, 1, IfExists::Replace), vec![]).await;
        assert_eq!(ran.outcome, Outcome::Failed);
        assert_eq!(code(&ran.answers[0]), want, "{:?}", ran.answers);
    }
}

/// An upload whose browser went away goes on, however long after, at the offset its last `Written`
/// said, and its SHA-256 is the whole file's.
#[tokio::test]
async fn an_upload_waits_for_its_browser_and_goes_on() {
    let (_dir, root, _child, mut s) = start().await;
    let (path, content) = (root.join("paused"), bytes(FILE_PIECE * 2 + 9));
    let (out, out_rx) = std::sync::mpsc::channel();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let held = Held::default();
    let mut t = Transfer::new(&out, &mut rx, &held, 7);
    let first = put(&path, content.len(), IfExists::Fail);
    let edge = async {
        let answer = async || loop {
            if let Ok(FromAdapter::File { answer, .. }) = out_rx.try_recv() {
                break answer.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        answer().await;
        tx.send((2, FileStep::Write(content[..FILE_PIECE].to_vec())))
            .unwrap();
        let FileAnswer::Written { offset } = answer().await else {
            panic!("not written");
        };
        // An edge that takes the session over learns where it is.
        let put = lock(&held).get(&7).cloned().unwrap();
        assert_eq!(
            (put.offset, put.size),
            (FILE_PIECE as u64, content.len() as u64)
        );
        assert_eq!((&put.path, &put.asked), (&put.asked, &put.path));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!path.exists(), "no half a file under its name");
        for piece in content[offset as usize..].chunks(FILE_PIECE) {
            tx.send((3, FileStep::Write(piece.to_vec()))).unwrap();
        }
        tx.send((4, FileStep::Finish)).unwrap();
        loop {
            if let FileAnswer::Done { sha256, .. } = answer().await {
                assert_eq!(sha256, sha(&content));
                break;
            }
        }
    };
    let (outcome, ()) = tokio::join!(t.first(&mut s, 1, first), edge);
    assert_eq!(outcome, Outcome::Done);
    assert!(std::fs::read(&path).unwrap() == content);
}

#[tokio::test]
async fn a_taken_name_is_replaced_refused_or_left_alone() {
    let (_dir, root, _child, mut s) = start().await;
    let path = root.join("report.tar.gz");
    std::fs::write(&path, b"old").unwrap();
    std::fs::write(root.join("report (1).tar.gz"), b"older").unwrap();
    symlink("nowhere", root.join("broken")).unwrap();

    let ran = upload(&mut s, &path, b"new", IfExists::Fail).await;
    assert_eq!(code(&ran.answers[0]), JobErrorCode::Exists);
    let ran = upload(&mut s, &root.join("broken"), b"new", IfExists::Fail).await;
    assert_eq!(code(&ran.answers[0]), JobErrorCode::Exists);

    let ran = upload(&mut s, &path, b"new", IfExists::KeepBoth).await;
    let kept = root.join("report (2).tar.gz");
    assert_eq!(done(&ran).0, kept.to_str().unwrap());
    assert_eq!(std::fs::read(&kept).unwrap(), b"new");
    assert_eq!(std::fs::read(&path).unwrap(), b"old");

    // A name taken while the upload is on its way is never replaced.
    for (if_exists, want) in [
        (IfExists::KeepBoth, Some("late (1)")),
        (IfExists::Fail, None),
    ] {
        let late = root.join("late");
        let _ = std::fs::remove_file(&late);
        let _ = std::fs::remove_file(root.join("late (1)"));
        let ran = drive(&mut s, put(&late, 3, if_exists), |a| match a {
            Ok(FileAnswer::Opened { path, .. }) => {
                assert_eq!(path, late.to_str().unwrap());
                vec![FileStep::Write(b"new".to_vec())]
            }
            Ok(FileAnswer::Written { .. }) => {
                std::fs::write(&late, b"theirs").unwrap();
                vec![FileStep::Finish]
            }
            _ => Vec::new(),
        })
        .await;
        assert_eq!(std::fs::read(&late).unwrap(), b"theirs");
        match want {
            Some(name) => assert_eq!(done(&ran).0, root.join(name).to_str().unwrap()),
            None => assert_eq!(code(ran.answers.last().unwrap()), JobErrorCode::Exists),
        }
        assert!(leftovers(&root).is_empty());
    }

    for (name, want) in [
        ("a.txt", "a (1).txt"),
        ("a", "a (1)"),
        (".bashrc", ".bashrc (1)"),
        (".tar.gz", ".tar (1).gz"),
        ("a.b.c", "a.b (1).c"),
        ("ünï 名.txt", "ünï 名 (1).txt"),
    ] {
        assert_eq!(super::put::numbered(name, 1), want);
    }
}

/// A server with neither `posix-rename@openssh.com` nor `fsync@openssh.com` nor
/// `limits@openssh.com` still takes, replaces and gives files.
#[tokio::test]
async fn an_old_server_without_extensions_moves_files_too() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (_child, mut s) = start_with(&root, &["-P", "posix-rename,fsync,limits"]).await;
    for ext in [sftp::POSIX_RENAME, sftp::FSYNC, sftp::LIMITS] {
        assert!(!s.has(ext), "{ext}");
    }
    let (path, content) = (root.join("f"), bytes(FILE_PIECE * 3 + 1));
    std::fs::write(&path, b"old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let ran = upload(&mut s, &path, &content, IfExists::Replace).await;
    assert_eq!(done(&ran).2, sha(&content));
    assert!(std::fs::read(&path).unwrap() == content);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert!(leftovers(&root).is_empty(), "{:?}", leftovers(&root));
    assert!(download(&mut s, &path, 0).await.1 == content);
}

#[tokio::test]
async fn folders_are_listed_a_page_at_a_time_and_made() {
    let (_dir, root, _child, mut s) = start().await;
    for i in 0..250 {
        std::fs::write(root.join(format!("f{i:03}")), vec![0; i]).unwrap();
    }
    std::fs::create_dir(root.join("zoo")).unwrap();
    symlink("zoo", root.join("a link")).unwrap();
    symlink("nowhere", root.join("broken")).unwrap();
    std::fs::write(root.join(std::ffi::OsStr::from_bytes(b"bad\xff")), b"x").unwrap();
    std::fs::write(root.join(".f.salsa-0123456789ab"), b"on its way").unwrap();
    let listed = Mutex::default();
    let list = |path: &str, after: Option<String>| FileStep::List {
        path: path.into(),
        after,
        limit: 100,
    };
    let (mut entries, mut after) = (Vec::new(), None);
    loop {
        // An empty path is the account's home: the server's folder.
        let step = list(
            if after.is_none() {
                ""
            } else {
                root.to_str().unwrap()
            },
            after,
        );
        let kept = folder::next_page(&listed, &step);
        assert_eq!(kept.is_some(), !entries.is_empty(), "later pages are kept");
        let page = match kept {
            Some(page) => page,
            None => folder::look(&mut s, &listed, step).await.unwrap(),
        };
        let FileAnswer::Listing {
            path,
            entries: page,
            next,
            cut,
        } = page
        else {
            panic!("not a listing");
        };
        assert_eq!((path.as_str(), cut), (root.to_str().unwrap(), false));
        entries.extend(page);
        after = next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(entries.len(), 254);
    assert_eq!(
        entries[..2]
            .iter()
            .map(|e| (e.name.as_str(), e.kind))
            .collect::<Vec<_>>(),
        [("a link", FileKind::Folder), ("zoo", FileKind::Folder)]
    );
    let of = |name: &str| entries.iter().find(|e| e.name == name).unwrap();
    assert_eq!(
        (of("f249").size, of("f249").kind),
        (Some(249), FileKind::File)
    );
    assert_eq!(of("broken").kind, FileKind::Other);
    assert!(!of("bad\u{FFFD}").usable && of("broken").usable);

    let mut look = async |step| folder::look(&mut s, &listed, step).await;
    let path = |p: &str| root.join(p).to_str().unwrap().to_owned();
    // Parents are made too, and one that is there is fine; a file in the way isn't.
    for name in ["new/ünï 名/deep", "new/ünï 名/deep", "zoo/"] {
        let made = look(FileStep::MakeFolder { path: path(name) }).await;
        let want = path(name.trim_end_matches('/'));
        assert_eq!(made, Ok(FileAnswer::Made { path: want }));
        assert!(root.join(name).is_dir());
    }
    for (name, want) in [
        ("f001/x", JobErrorCode::PreconditionFailed),
        ("f001", JobErrorCode::PreconditionFailed),
    ] {
        let made = look(FileStep::MakeFolder { path: path(name) }).await;
        assert_eq!(code(&made), want, "{made:?}");
    }
    let stat = look(FileStep::Stat { path: path("f007") }).await.unwrap();
    assert!(
        matches!(&stat, FileAnswer::Stat { entry, .. } if entry.size == Some(7) && entry.name == "f007")
    );
    for (name, want) in [
        ("nothing", JobErrorCode::NotFound),
        ("f001", JobErrorCode::PreconditionFailed),
    ] {
        let listing = look(list(&path(name), None)).await;
        assert_eq!(code(&listing), want, "{listing:?}");
    }
}

/// Downloads `paths`: each item with its bytes, `skip` leaving those of an item unread.
async fn many(
    s: &mut Session,
    paths: &[&Path],
    skip: impl Fn(&ManyItem) -> bool,
) -> Vec<(ManyItem, Vec<u8>)> {
    let paths = paths
        .iter()
        .map(|p| p.to_str().unwrap().to_owned())
        .collect();
    let ran = drive(s, FileStep::GetMany { paths }, |a| match a {
        Ok(FileAnswer::Opened { .. }) => vec![FileStep::Next],
        Ok(FileAnswer::Item(Some(item))) if skip(item) => vec![FileStep::Next],
        Ok(FileAnswer::Item(Some(_))) => vec![FileStep::Read],
        Ok(FileAnswer::Data(d)) if d.is_empty() => vec![FileStep::Next],
        Ok(FileAnswer::Data(_)) => vec![FileStep::Read],
        Ok(FileAnswer::Item(None)) => vec![FileStep::Finish],
        _ => Vec::new(),
    })
    .await;
    assert_eq!(ran.outcome, Outcome::Done, "{:?}", ran.answers.last());
    let mut items: Vec<(ManyItem, Vec<u8>)> = Vec::new();
    for a in ran.answers {
        match a.unwrap() {
            FileAnswer::Item(Some(item)) => items.push((item, Vec::new())),
            FileAnswer::Data(d) => items.last_mut().unwrap().1.extend(d),
            _ => {}
        }
    }
    items
}

#[tokio::test]
async fn a_folder_comes_down_with_all_it_holds_and_ends() {
    let (_dir, root, _child, mut s) = start().await;
    let top = root.join("top");
    std::fs::create_dir_all(top.join("sub/empty")).unwrap();
    let mut want: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for i in 0..60 {
        want.insert(format!("top/sub/{i:02}"), bytes(i * 100));
    }
    want.insert("top/big".into(), bytes(FILE_PIECE * 9 + 1));
    want.insert("top/ünï 名.txt".into(), b"odd".to_vec());
    for (name, content) in &want {
        std::fs::write(root.join(name), content).unwrap();
    }
    let bad = std::ffi::OsStr::from_bytes(b"bad\xff");
    std::fs::write(top.join(bad), b"bad").unwrap();
    want.insert("top/bad\u{FFFD}".into(), b"bad".to_vec());
    // A link to a folder elsewhere is followed; one to a folder the walk is in isn't, nor one to
    // what holds it all.
    std::fs::create_dir(root.join("other")).unwrap();
    std::fs::write(root.join("other/o"), b"o").unwrap();
    symlink("../other", top.join("elsewhere")).unwrap();
    want.insert("top/elsewhere/o".into(), b"o".to_vec());
    for (to, at) in [("..", "sub/up"), ("/", "root"), (".", "self")] {
        symlink(to, top.join(at)).unwrap();
    }
    // What can't be read is said, and doesn't end it.
    std::fs::write(top.join("locked"), b"x").unwrap();
    std::fs::set_permissions(top.join("locked"), std::fs::Permissions::from_mode(0o0)).unwrap();
    symlink("nowhere", top.join("broken")).unwrap();
    nix::unistd::mkfifo(&top.join("fifo"), nix::sys::stat::Mode::S_IRWXU).unwrap();

    let single = root.join("other/o");
    let items = many(&mut s, &[&top, &single], |_| false).await;
    let got: BTreeMap<String, Vec<u8>> = items
        .iter()
        .filter(|(i, _)| !i.folder && i.skipped.is_none() && i.name != "o")
        .map(|(i, d)| {
            assert_eq!(i.size, Some(d.len() as u64), "{}", i.name);
            (i.name.clone(), d.clone())
        })
        .collect();
    assert!(got == want, "{:?}", got.keys().collect::<Vec<_>>());
    assert_eq!(items.last().unwrap().0.name, "o");
    let folders: Vec<&str> = items
        .iter()
        .filter(|(i, _)| i.folder && i.skipped.is_none())
        .map(|(i, _)| i.name.as_str())
        .collect();
    assert_eq!(
        folders,
        ["top", "top/elsewhere", "top/sub", "top/sub/empty"]
    );
    let skipped: Vec<&str> = items
        .iter()
        .filter(|(i, _)| i.skipped.is_some())
        .map(|(i, _)| i.name.as_str())
        .collect();
    assert_eq!(
        skipped,
        [
            "top/broken",
            "top/fifo",
            "top/locked",
            "top/root",
            "top/self",
            "top/sub/up"
        ]
    );

    // The edge may leave an item's bytes: the next one comes, and the session is of use after it.
    let items = many(&mut s, &[&top], |i| i.name.ends_with("big")).await;
    assert!(
        items
            .iter()
            .any(|(i, d)| i.name == "top/big" && d.is_empty())
    );
    assert!(
        items
            .iter()
            .any(|(i, d)| i.name == "top/sub/59" && d.len() == 5900)
    );
    // And stop in the middle.
    let paths = vec![top.to_str().unwrap().to_owned()];
    let steps = vec![FileStep::Next, FileStep::Cancel];
    let ran = transfer(&mut s, FileStep::GetMany { paths }, steps).await;
    assert_eq!(ran.outcome, Outcome::Cancelled);
    let paths = vec![root.join("gone").to_str().unwrap().to_owned()];
    let steps = vec![FileStep::Next, FileStep::Next, FileStep::Finish];
    let ran = transfer(&mut s, FileStep::GetMany { paths }, steps).await;
    assert!(
        matches!(&ran.answers[1], Ok(FileAnswer::Item(Some(i))) if i.skipped.as_deref() == Some("it is gone")),
        "{:?}",
        ran.answers
    );
}
