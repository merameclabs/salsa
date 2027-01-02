//! The file server against a peer's raw requests: what it refuses, and what it leaves behind.
//! `tests/files.rs` has it with Salsa's own SFTP client and OpenSSH's.

use super::*;

/// A peer: the requests it sends, and the answers it got.
#[derive(Default)]
struct Peer {
    requests: io::Cursor<Vec<u8>>,
    answers: Vec<u8>,
}

impl Pipe for Peer {
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        io::Read::read_exact(&mut self.requests, buf)
    }
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        self.answers.extend_from_slice(buf);
        Ok(())
    }
}

/// A request with its fields.
fn request(kind: u8, id: u32, fields: impl FnOnce(&mut Answer)) -> Vec<u8> {
    let mut out = Answer(Vec::new());
    out.start(kind);
    out.u32(id);
    fields(&mut out);
    let length = (out.0.len() - 4) as u32;
    out.0[..4].copy_from_slice(&length.to_be_bytes());
    out.0
}

fn path(kind: u8, id: u32, path: &str) -> Vec<u8> {
    request(kind, id, |r| r.string(path.as_bytes()))
}

fn open(id: u32, path: &str, flags: u32) -> Vec<u8> {
    request(OPEN, id, |r| {
        r.string(path.as_bytes());
        r.u32(flags);
        r.attrs(&Attrs::default());
    })
}

/// What a home gets of `requests` after `INIT`: each answer's kind, id and the rest; and why the
/// stream ended.
fn talk(home: &Path, requests: &[Vec<u8>]) -> (Vec<(u8, u32, Vec<u8>)>, io::Error) {
    talk_until_locked(home, requests, usize::MAX)
}

/// The same, with a screen that is locked from the look after the first `open` ones.
fn talk_until_locked(
    home: &Path,
    requests: &[Vec<u8>],
    mut open: usize,
) -> (Vec<(u8, u32, Vec<u8>)>, io::Error) {
    let mut all = request(INIT, 3, |_| ());
    all.extend(requests.concat());
    let mut peer = Peer {
        requests: io::Cursor::new(all),
        answers: Vec::new(),
    };
    let folders = Folders {
        home: home.to_owned(),
        uploads: home.to_owned(),
    };
    let ended = serve(&mut peer, &folders, &mut || {
        let locked = open == 0;
        open = open.saturating_sub(1);
        locked
    });
    let (mut at, mut answers) = (Fields(&peer.answers), Vec::new());
    while !at.0.is_empty() {
        let mut one = Fields(at.string().unwrap());
        let kind = one.take(1).unwrap()[0];
        answers.push((kind, one.u32().unwrap(), one.0.to_vec()));
    }
    let version = answers.remove(0);
    assert_eq!((version.0, version.1), (VERSION, 3));
    (answers, ended)
}

/// A status answer's code and words.
fn status(answer: &(u8, u32, Vec<u8>)) -> (u32, String) {
    assert_eq!(answer.0, STATUS, "{answer:?}");
    let mut fields = Fields(&answer.2);
    let code = fields.u32().unwrap();
    let words = String::from_utf8(fields.string().unwrap().to_vec()).unwrap();
    (code, words)
}

#[test]
fn a_peer_that_breaks_the_protocol_ends_its_stream() {
    let home = tempfile::tempdir().unwrap();
    for bad in [
        // A length no request has: none, and more than one may be.
        vec![0, 0, 0, 0, READ],
        vec![0xff, 0xff, 0xff, 0xff, READ],
        // A second INIT.
        request(INIT, 3, |_| ()),
    ] {
        let after = path(STAT, 9, ".");
        let (answers, ended) = talk(home.path(), &[bad, after]);
        assert_eq!(ended.kind(), io::ErrorKind::InvalidData);
        assert!(answers.is_empty());
    }
}

#[test]
fn a_request_it_can_t_read_or_doesn_t_do_is_refused_and_the_stream_goes_on() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("a"), "abc").unwrap();
    let (answers, _) = talk(
        home.path(),
        &[
            // A path whose length says more than there is.
            request(STAT, 1, |r| r.u32(u32::MAX)),
            request(OPEN, 2, |r| r.string(b"a")),
            // A link, and a kind nobody has.
            request(20, 3, |r| {
                r.string(b"/etc/passwd");
                r.string(b"link");
            }),
            request(99, 4, |_| ()),
            request(EXTENDED, 5, |r| r.string(b"copy-data")),
            // Handles that aren't open.
            request(READ, 6, |r| {
                r.string(&7u32.to_be_bytes());
                r.u64(0);
                r.u32(1);
            }),
            request(CLOSE, 7, |r| r.string(b"nonsense")),
            // Neither read nor written.
            open(8, "a", 0),
            open(9, ".", FLAG_READ),
            path(STAT, 10, "a"),
        ],
    );
    let codes: Vec<u32> = answers[..9].iter().map(|a| status(a).0).collect();
    assert_eq!(
        codes,
        [
            BAD_MESSAGE,
            BAD_MESSAGE,
            UNSUPPORTED,
            UNSUPPORTED,
            UNSUPPORTED,
            FAILURE,
            FAILURE,
            FAILURE,
            FAILURE
        ]
    );
    assert_eq!((answers[9].0, answers[9].1), (ATTRS, 10));
    assert!(std::fs::symlink_metadata(home.path().join("link")).is_err());
}

#[test]
fn a_stream_opens_a_bounded_number_of_files_and_reads_a_bounded_piece() {
    let home = tempfile::tempdir().unwrap();
    let file = std::fs::File::create(home.path().join("big")).unwrap();
    file.set_len(1 << 40).unwrap();
    let mut requests: Vec<Vec<u8>> = (0..=MAX_HANDLES as u32)
        .map(|id| open(id, "big", FLAG_READ))
        .collect();
    requests.push(path(OPENDIR, 100, "."));
    // Every byte asked for at once, far into the file.
    requests.push(request(READ, 101, |r| {
        r.string(&0u32.to_be_bytes());
        r.u64((1 << 40) - (1 << 30));
        r.u32(u32::MAX);
    }));
    // Past any file's end.
    requests.push(request(READ, 102, |r| {
        r.string(&0u32.to_be_bytes());
        r.u64(1 << 50);
        r.u32(16);
    }));
    let (answers, _) = talk(home.path(), &requests);
    assert!(answers[..MAX_HANDLES].iter().all(|a| a.0 == HANDLE));
    for refused in &answers[MAX_HANDLES..MAX_HANDLES + 2] {
        assert_eq!(status(refused).0, FAILURE);
    }
    let read = &answers[MAX_HANDLES + 2];
    assert_eq!((read.0, read.2.len()), (DATA, 4 + MAX_IO));
    assert_eq!(status(&answers[MAX_HANDLES + 3]).0, EOF);
}

/// An upload whose stream ends in the middle leaves nothing; what was there before stays.
#[test]
fn a_file_left_half_written_is_removed() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("old"), "old").unwrap();
    let write = |id: u32, handle: u32| {
        request(WRITE, id, |r| {
            r.string(&handle.to_be_bytes());
            r.u64(0);
            r.string(b"new");
        })
    };
    let new = FLAG_WRITE | FLAG_CREAT | FLAG_EXCL;
    let (answers, _) = talk(
        home.path(),
        &[
            open(1, ".half", new),
            write(2, 0),
            open(3, "whole", new),
            write(4, 1),
            request(CLOSE, 5, |r| r.string(&1u32.to_be_bytes())),
            open(6, "old", FLAG_WRITE),
            write(7, 2),
            open(8, "old", new),
        ],
    );
    assert_eq!(status(&answers[1]).0, OK);
    let (code, words) = status(&answers[7]);
    assert_eq!(code, FAILURE);
    assert!(words.ends_with("old exists already"), "{words}");
    let mut left: Vec<_> = std::fs::read_dir(home.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["old", "whole"]);
}

/// A named pipe would hold the stream for ever.
#[cfg(unix)]
#[test]
fn only_files_are_opened() {
    let home = tempfile::tempdir().unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(home.path().join("fifo"))
        .status()
        .unwrap();
    assert!(made.success());
    let (answers, _) = talk(
        home.path(),
        &[
            open(1, "fifo", FLAG_READ),
            open(2, "/dev/zero", FLAG_READ),
            request(SETSTAT, 3, |r| {
                r.string(b"fifo");
                r.attrs(&Attrs {
                    size: Some(0),
                    ..Attrs::default()
                });
            }),
        ],
    );
    assert!(
        answers.iter().all(|a| status(a).0 == FAILURE),
        "{answers:?}"
    );
}

#[test]
fn a_rename_never_replaces_unless_it_is_asked_to() {
    let home = tempfile::tempdir().unwrap();
    let at = |name: &str| home.path().join(name);
    std::fs::write(at("a"), "a").unwrap();
    std::fs::write(at("b"), "b").unwrap();
    std::fs::create_dir(at("d")).unwrap();
    std::fs::create_dir(at("e")).unwrap();
    let two = |kind: u8, id: u32, from: &str, to: &str| {
        request(kind, id, |r| {
            if kind == EXTENDED {
                r.string(POSIX_RENAME.as_bytes());
            }
            r.string(from.as_bytes());
            r.string(to.as_bytes());
        })
    };
    let (answers, _) = talk(
        home.path(),
        &[
            two(RENAME, 1, "a", "b"),
            two(RENAME, 2, "d", "e"),
            two(RENAME, 3, "gone", "c"),
            two(RENAME, 4, "a", "c"),
            two(RENAME, 5, "d", "f"),
            two(EXTENDED, 6, "c", "b"),
        ],
    );
    let codes: Vec<u32> = answers.iter().map(|a| status(a).0).collect();
    assert_eq!(codes, [FAILURE, FAILURE, NO_SUCH_FILE, OK, OK, OK]);
    assert_eq!(std::fs::read(at("b")).unwrap(), b"a");
    assert!(!at("a").exists() && !at("c").exists() && at("f").is_dir());
}

/// What was open as the screen locked goes on to its end; nothing else begins.
#[test]
fn a_locked_screen_lets_an_upload_end_and_nothing_begin() {
    let home = tempfile::tempdir().unwrap();
    let at = |name: &str| home.path().join(name);
    std::fs::write(at("a"), "abc").unwrap();
    std::fs::create_dir(at("sub")).unwrap();
    std::fs::write(at("sub/x"), "x").unwrap();
    let by = |kind: u8, id: u32, handle: u32, rest: &[u8]| {
        request(kind, id, |r| {
            r.string(&handle.to_be_bytes());
            r.0.extend_from_slice(rest);
        })
    };
    let two = |kind: u8, id: u32, from: &str, to: &str| {
        request(kind, id, |r| {
            if kind == EXTENDED {
                r.string(POSIX_RENAME.as_bytes());
            }
            r.string(from.as_bytes());
            r.string(to.as_bytes());
        })
    };
    let new = FLAG_WRITE | FLAG_CREAT | FLAG_EXCL;
    let read = [0u64.to_be_bytes().as_slice(), &3u32.to_be_bytes()].concat();
    let write = [0u64.to_be_bytes().as_slice(), &3u32.to_be_bytes(), b"new"].concat();
    let fsync = request(EXTENDED, 12, |r| {
        r.string(FSYNC.as_bytes());
        r.string(&2u32.to_be_bytes());
    });
    let requests = [
        open(0, "a", FLAG_READ),
        path(OPENDIR, 1, "."),
        open(2, ".part", new),
        open(3, ".gone", new),
        // Locked from here. These go on:
        by(READ, 10, 0, &read),
        by(WRITE, 11, 2, &write),
        fsync,
        by(READDIR, 13, 1, &[]),
        by(CLOSE, 14, 2, &[]),
        path(LSTAT, 15, "b"),
        // Names elsewhere aren't the upload's to look at, nor to take.
        path(LSTAT, 40, "sub/x"),
        path(LSTAT, 41, "sub/.."),
        path(STAT, 42, "a"),
        two(EXTENDED, 43, ".part", "sub/x"),
        two(EXTENDED, 16, ".part", "b"),
        by(CLOSE, 17, 3, &[]),
        path(REMOVE, 18, ".gone"),
        // These don't, the ones on the files that are finished among them:
        open(20, "a", FLAG_READ),
        open(21, "c", new),
        path(OPENDIR, 22, "."),
        path(LSTAT, 23, "a"),
        path(REALPATH, 24, "."),
        path(REMOVE, 25, "a"),
        path(MKDIR, 26, "d"),
        path(RMDIR, 27, "d"),
        two(RENAME, 28, "a", "c"),
        two(EXTENDED, 29, "b", "a"),
        request(EXTENDED, 30, |r| r.string(DEFAULT_FOLDER.as_bytes())),
        request(SETSTAT, 31, |r| {
            r.string(b"a");
            r.attrs(&Attrs {
                size: Some(0),
                ..Attrs::default()
            });
        }),
    ];
    let (answers, _) = talk_until_locked(home.path(), &requests, 4);
    assert_eq!(answers.len(), requests.len());
    let refused =
        |a: &(u8, u32, Vec<u8>)| a.0 == STATUS && status(a) == (FAILURE, person::LOCKED.to_owned());
    for answer in &answers {
        assert_eq!(refused(answer), answer.1 >= 20, "{answer:?}");
    }
    assert_eq!((answers[4].0, &answers[4].2[4..]), (DATA, &b"abc"[..]));
    assert_eq!(answers[7].0, NAME);
    for done in [5, 6, 8, 14, 15, 16] {
        assert_eq!(status(&answers[done]).0, OK, "{:?}", answers[done]);
    }
    let mut left: Vec<_> = std::fs::read_dir(home.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["a", "b", "sub"]);
    assert_eq!(std::fs::read(at("sub/x")).unwrap(), b"x");
    assert_eq!(std::fs::read(at("a")).unwrap(), b"abc");
    assert_eq!(std::fs::read(at("b")).unwrap(), b"new");
}
