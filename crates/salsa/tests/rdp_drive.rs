//! The drive an RDP session has, against a real host: xrdp's channel server mounts it with FUSE,
//! and programs of the desktop read, copy, rename and delete there (`rdp_host`).

mod rdp_host;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rdp_host::{BOTH, Edge, Made, STEP, at_host, sha256_of};
use salsa_dev::xrdp::XrdpEnv;
use salsa_ipc::{CopiedFile, FILE_PIECE, FileWay, FromAdapter, ToAdapter};

const ODD: &str = "ünï 名 it's.txt";

/// The channel server's log, on a failure.
struct Log(PathBuf);

impl Drop for Log {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        for f in std::fs::read_dir(&self.0).unwrap().flatten() {
            if f.file_name().to_string_lossy().contains("chansrv") {
                let log = std::fs::read(f.path()).unwrap_or_default();
                eprintln!("{}", String::from_utf8_lossy(&log));
            }
        }
    }
}

/// The drive, mounted on the desktop.
async fn mounted(host: &XrdpEnv, edge: &mut Edge) -> PathBuf {
    assert_eq!(edge.ready(FileWay::Drive).await, (true, true));
    let drive = host.mount().join("Salsa");
    let there = drive.clone();
    until("mounted", move || there.is_dir()).await;
    drive
}

/// The file at `path` on the drive that the host wrote, or writes, once the page is told of it.
async fn written(edge: &mut Edge, path: &str) -> (u64, CopiedFile) {
    edge.wait(path, |m| match m {
        FromAdapter::FilesCopied {
            offer,
            way: FileWay::Drive,
            mut files,
            ..
        } if files[0].path == path => Some((offer, files.remove(0))),
        _ => None,
    })
    .await
}

/// Runs `program` in the desktop's home: whether it did it, and what it said if not.
fn run(
    host: &XrdpEnv,
    program: &str,
    args: &[&Path],
) -> impl Future<Output = Result<(), String>> + use<> {
    let mut command = Command::new(program);
    command.args(args).current_dir(host.home());
    at_host(move || {
        let out = command.output().unwrap();
        match out.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
        }
    })
}

/// A file of `made` in the desktop's home.
fn at_home(host: &XrdpEnv, name: &str, made: Made) -> PathBuf {
    let path = host.home().join(name);
    let mut file = std::fs::File::create(&path).unwrap();
    let mut at = 0;
    while at < made.size {
        let piece = made.read(at, 1 << 20);
        at += piece.len() as u64;
        file.write_all(&piece).unwrap();
    }
    path
}

/// Waits until `done` is so.
async fn until(what: &str, done: impl Fn() -> bool + Clone + Send + 'static) {
    let started = Instant::now();
    while !at_host(done.clone()).await {
        assert!(started.elapsed() < STEP, "never {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Files of no byte, one, one over a piece and many, with odd names and in a folder: every one is
/// the same on the other side.
#[tokio::test(flavor = "multi_thread")]
async fn rdp_drive_files_cross_both_ways() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let _log = Log(host.dir.path().to_owned());
    let sizes = [0, 1, FILE_PIECE as u64 + 1, 30_000_000];
    let made: Vec<Made> = (1..)
        .zip(sizes)
        .map(|(seed, size)| Made { seed, size })
        .collect();
    let names = ["empty", "one", ODD, "trip/big.bin"];
    let mut edge = Edge::open(&host, BOTH, vec![made.clone()]).await;
    let drive = mounted(&host, &mut edge).await;

    // To the host.
    let offered = names.into_iter().zip(made.iter().copied().map(Some));
    edge.offer(1, &offered.collect::<Vec<_>>()).await;
    for (name, made) in names.iter().zip(&made) {
        let path = drive.join(name);
        until("offered", {
            let path = path.clone();
            move || path.exists()
        })
        .await;
        let got = at_host(move || sha256_of(&path).unwrap()).await;
        assert_eq!(got, (made.sha256(), made.size), "{name}");
    }

    // And back, with the desktop's cp.
    for (name, made) in names.iter().zip(&made) {
        let name = format!("back {}", name.replace('/', " "));
        let from = at_home(&host, &name, *made);
        let to = drive.join(&name);
        let (cp, got) = tokio::join!(run(&host, "cp", &[&from, &to]), async {
            let (offer, _) = written(&mut edge, &name).await;
            edge.download(offer, 0, 0, None).await.unwrap()
        });
        assert_eq!(cp, Ok(()));
        assert_eq!(got, (made.sha256(), made.size), "{name}");
    }
}

/// What programs do with files they save: rename, read back, replace and delete; a folder; and
/// what the person offered stays as it is.
#[tokio::test(flavor = "multi_thread")]
async fn rdp_drive_takes_what_programs_do_with_files() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let _log = Log(host.dir.path().to_owned());
    let (theirs, mine) = (
        Made {
            seed: 1,
            size: 5000,
        },
        Made {
            seed: 2,
            size: 70_000,
        },
    );
    let other = Made {
        seed: 3,
        size: 300_000,
    };
    let mut edge = Edge::open(&host, BOTH, vec![vec![theirs]]).await;
    let drive = mounted(&host, &mut edge).await;
    let (a, b) = (at_home(&host, "a", mine), at_home(&host, "b", other));

    // Saved beside itself, then renamed: the person hears of the file alone, by its last name.
    let (tmp, doc) = (drive.join("report.tmp"), drive.join("report.txt"));
    assert_eq!(run(&host, "cp", &[&a, &tmp]).await, Ok(()));
    assert_eq!(run(&host, "mv", &[&tmp, &doc]).await, Ok(()));
    let (offer, file) = edge
        .wait("a file", |m| match m {
            FromAdapter::FilesCopied {
                offer, mut files, ..
            } => Some((offer, files.remove(0))),
            _ => None,
        })
        .await;
    assert_eq!((&*file.path, file.size), ("report.txt", Some(mine.size)));
    // It is there for the host too.
    assert_eq!(run(&host, "cmp", &[&a, &doc]).await, Ok(()));
    // Under another name it is the same file.
    let moved = drive.join("Report 2.txt");
    assert_eq!(run(&host, "mv", &[&doc, &moved]).await, Ok(()));
    assert_eq!(written(&mut edge, "Report 2.txt").await.0, offer);
    let got = edge.download(offer, 0, 0, None).await.unwrap();
    assert_eq!(got, (mine.sha256(), mine.size));
    // Written again, it is a new file to download.
    assert_eq!(run(&host, "cp", &[&b, &moved]).await, Ok(()));
    let (again, _) = written(&mut edge, "Report 2.txt").await;
    let got = edge.download(again, 0, 0, None).await.unwrap();
    assert_eq!(got, (other.sha256(), other.size));
    // And deleted, it is gone.
    assert_eq!(run(&host, "rm", &[&moved]).await, Ok(()));
    edge.wait("FilesGone", |m| match m {
        FromAdapter::FilesGone { offer } if offer == again => Some(()),
        _ => None,
    })
    .await;

    // A folder, file by file.
    let folder = host.home().join("trip");
    std::fs::create_dir_all(folder.join("day 1")).unwrap();
    std::fs::rename(&a, folder.join("day 1/a.bin")).unwrap();
    assert_eq!(
        run(&host, "cp", &[Path::new("-r"), &folder, &drive]).await,
        Ok(())
    );
    let (offer, _) = written(&mut edge, "trip/day 1/a.bin").await;
    let got = edge.download(offer, 0, 0, None).await.unwrap();
    assert_eq!(got, (mine.sha256(), mine.size));

    // What the person offered is there to read alone, and gone with its offer.
    edge.offer(1, &[("mine.bin", Some(theirs))]).await;
    let offered = drive.join("mine.bin");
    let there = offered.clone();
    until("offered", move || there.exists()).await;
    assert!(run(&host, "cp", &[&b, &offered]).await.is_err());
    assert!(
        run(&host, "rm", &[Path::new("-f"), &offered])
            .await
            .is_err()
    );
    let path = offered.clone();
    let got = at_host(move || sha256_of(&path).unwrap()).await;
    assert_eq!(got, (theirs.sha256(), theirs.size));
    edge.send(ToAdapter::FileOfferEnd { offer: 1 }).await;
    until("withdrawn", move || sha256_of(&offered).is_err()).await;
}

/// A download that breaks off goes on where it was, while the host's program waits; one the
/// person doesn't want fails there; and so does the read of a file that is no longer offered.
#[tokio::test(flavor = "multi_thread")]
async fn rdp_drive_transfers_break_off_and_go_on() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let _log = Log(host.dir.path().to_owned());
    let made = Made {
        seed: 4,
        size: 40_000_001,
    };
    let mut edge = Edge::open(&host, BOTH, vec![vec![made]]).await;
    let drive = mounted(&host, &mut edge).await;
    let from = at_home(&host, "long", made);

    let to = drive.join("long.bin");
    let (cp, ()) = tokio::join!(run(&host, "cp", &[&from, &to]), async {
        let (offer, _) = written(&mut edge, "long.bin").await;
        let first = edge.part(offer, 0, Some(20)).await;
        assert_eq!(first.len(), 20 * FILE_PIECE);
        assert_eq!(first, made.read(0, first.len()));
        let rest = edge.part(offer, first.len() as u64, None).await;
        assert_eq!(first.len() + rest.len(), made.size as usize);
        assert!(
            rest == made.read(first.len() as u64, rest.len()),
            "the rest differs"
        );
    });
    assert_eq!(cp, Ok(()));

    let to = drive.join("unwanted.bin");
    let (cp, ()) = tokio::join!(run(&host, "cp", &[&from, &to]), async {
        let (offer, _) = written(&mut edge, "unwanted.bin").await;
        edge.part(offer, 0, Some(1)).await;
        edge.send(ToAdapter::CopiedEnd { offer }).await;
    });
    assert!(cp.is_err());

    edge.offer(1, &[("long", Some(made))]).await;
    let path = drive.join("long");
    let there = path.clone();
    until("offered", move || there.exists()).await;
    let mut file = at_host(move || std::fs::File::open(path).unwrap()).await;
    let (mut file, head) = at_host(move || {
        let mut head = vec![0; 1000];
        file.read_exact(&mut head).unwrap();
        (file, head)
    })
    .await;
    assert_eq!(head, made.read(0, 1000));
    edge.send(ToAdapter::FileOfferEnd { offer: 1 }).await;
    let rest = at_host(move || file.read_to_end(&mut Vec::new())).await;
    assert!(rest.is_err(), "{rest:?}");
}

/// A new connection to the host in the middle of a session has the drive again, with what is
/// offered and what was written whole; a file half written is over, there and in the page.
#[tokio::test(flavor = "multi_thread")]
async fn rdp_drive_outlives_its_connection() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let _log = Log(host.dir.path().to_owned());
    let (small, long) = (
        Made {
            seed: 1,
            size: 70_000,
        },
        Made {
            seed: 2,
            size: 40_000_000,
        },
    );
    let mut edge = Edge::open(&host, BOTH, vec![vec![small]]).await;
    let drive = mounted(&host, &mut edge).await;
    edge.offer(1, &[("offered", Some(small))]).await;
    let (a, b) = (at_home(&host, "a", small), at_home(&host, "b", long));
    assert_eq!(run(&host, "cp", &[&a, &drive.join("whole")]).await, Ok(()));
    let (whole, _) = written(&mut edge, "whole").await;
    let (cp, half) = tokio::join!(run(&host, "cp", &[&b, &drive.join("half")]), async {
        let (half, _) = written(&mut edge, "half").await;
        edge.send(ToAdapter::NewEpoch).await;
        edge.wait("FilesGone", |m| match m {
            FromAdapter::FilesGone { offer } => Some(offer),
            _ => None,
        })
        .await;
        half
    });
    assert!(cp.is_err());
    assert_ne!(half, whole);
    let got = edge.download(whole, 0, 0, None).await.unwrap();
    assert_eq!(got, (small.sha256(), small.size));
    let path = drive.join("offered");
    until("there again", move || {
        sha256_of(&path).is_ok_and(|got| got == (small.sha256(), small.size))
    })
    .await;
}
