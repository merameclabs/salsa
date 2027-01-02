//! Files between a person and a real RDP host by its clipboard, both ways: one session on
//! xrdp (`rdp_host`). The host's side is what a person there does: programs of the desktop that
//! copy files, and reads of what the host pastes.

mod rdp_host;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use rdp_host::{BOTH, Edge, Hash, Made, STEP, at_host, sha256_of};
use salsa_dev::xrdp::XrdpEnv;
use salsa_ipc::{FILE_PIECE, FileWay, FromAdapter, JobErrorCode, LeftWhy, ToAdapter};

/// Copies `files` on the desktop, as its file manager does.
fn copy_on_host(host: &XrdpEnv, files: &[PathBuf]) {
    use std::io::Write;
    let mut text = "copy".to_owned();
    for file in files {
        text.push_str("\nfile://");
        for byte in file.to_str().unwrap().bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => {
                    text.push(byte as char);
                }
                _ => text.push_str(&format!("%{byte:02X}")),
            }
        }
    }
    let mut xclip = host
        .command("xclip")
        .unwrap()
        .args([
            "-selection",
            "clipboard",
            "-t",
            "x-special/gnome-copied-files",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    xclip
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    // It goes on in the background, for as long as it has the clipboard.
    assert!(xclip.wait().unwrap().success());
}

/// What the desktop's clipboard has as `target`, once it has it.
async fn clipboard_on_host(host: &XrdpEnv, target: &str) -> String {
    let started = Instant::now();
    loop {
        let mut xclip = host.command("xclip").unwrap();
        xclip.args(["-selection", "clipboard", "-o", "-t", target]);
        // It waits for as long as the clipboard's owner doesn't answer.
        let out = tokio::process::Command::from(xclip)
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(STEP, out).await;
        let out = out
            .unwrap_or_else(|_| panic!("the desktop's clipboard never gave {target}"))
            .unwrap();
        if out.status.success() && !out.stdout.is_empty() {
            return String::from_utf8(out.stdout).unwrap();
        }
        assert!(
            started.elapsed() < STEP,
            "no {target} on the desktop's clipboard"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Reads `len` bytes at `offset` of a file the host has of the page's.
fn read_at(path: &Path, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let mut data = vec![0; len];
    std::fs::File::open(path)?.read_exact_at(&mut data, offset)?;
    Ok(data)
}

const NAMES: [&str; 3] = ["empty", "ünï 名 'q' #1%.txt", "big.bin"];
/// The largest file xrdp's clipboard moves: it keeps a size in 31 bits.
const MOST: u64 = (1 << 31) - 1;

/// An empty file, one a byte longer than a piece, and one of many pieces.
fn three() -> [Made; 3] {
    let sizes = [0, FILE_PIECE as u64 + 1, 20_000_003];
    [0, 1, 2].map(|i| Made {
        seed: i as u64 + 1,
        size: sizes[i],
    })
}

/// Files pasted on the host: they have the page's names, sizes and bytes, and again when they are
/// pasted again. A second offer takes the first one's place, and an offer that ends leaves no
/// files there.
#[tokio::test(flavor = "multi_thread")]
async fn the_pages_files_are_pasted_on_the_host() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let most = Made {
        seed: 9,
        size: MOST,
    };
    let mut edge = Edge::open(&host, BOTH, vec![three().to_vec(), vec![most]]).await;
    assert_eq!(edge.ready(FileWay::Clipboard).await, (true, true));
    let files: Vec<_> = NAMES.into_iter().zip(three().map(Some)).collect();
    edge.offer(1, &files).await;
    let list = clipboard_on_host(&host, "text/uri-list").await;
    let listed: Vec<&str> = list
        .lines()
        .filter_map(|line| line.rsplit_once("/.clipboard/"))
        .map(|(_, name)| name)
        .collect();
    assert_eq!(listed, NAMES);
    let pasted = host.mount().join(".clipboard");
    for _ in 0..2 {
        for (name, made) in NAMES.into_iter().zip(three()) {
            let path = pasted.join(name);
            let got = at_host(move || sha256_of(&path)).await.unwrap();
            assert_eq!(got, (made.sha256(), made.size), "{name}");
        }
    }

    // One of the most bytes xrdp moves, read at both its ends as a program there may.
    edge.offer(2, &[("most.bin", Some(most))]).await;
    let path = pasted.join("most.bin");
    let seen = path.clone();
    let size = at_host(move || {
        let started = Instant::now();
        loop {
            match std::fs::metadata(&seen) {
                Ok(m) => return m.len(),
                Err(e) => assert!(started.elapsed() < STEP, "{e}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })
    .await;
    assert_eq!(size, MOST);
    for offset in [MOST - 1_000_000, 0] {
        let path = path.clone();
        let got = at_host(move || read_at(&path, offset, 1_000_000)).await;
        assert!(
            got.unwrap() == most.read(offset, 1_000_000),
            "from {offset}"
        );
    }

    // The page ends it: a paste of it fails at once.
    edge.send(ToAdapter::FileOfferEnd { offer: 2 }).await;
    let failed = at_host(move || read_at(&path, 500_000_000, 1000)).await;
    assert!(failed.is_err());
}

/// Files copied on the host: the page is told of them, and each comes whole, or from where an
/// earlier download of it stopped. Another copy there ends the first.
#[tokio::test(flavor = "multi_thread")]
async fn the_hosts_files_are_downloaded() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    for (name, made) in NAMES.into_iter().zip(three()) {
        let data = made.read(0, made.size as usize);
        std::fs::write(host.home().join(name), data).unwrap();
    }
    let most = Made {
        seed: 9,
        size: MOST,
    };
    let tail = MOST - 1_000_000;
    {
        use std::os::unix::fs::FileExt;
        let file = std::fs::File::create(host.home().join("most.bin")).unwrap();
        file.write_all_at(&most.read(tail, 1_000_000), tail)
            .unwrap();
    }
    let mut edge = Edge::open(&host, BOTH, Vec::new()).await;
    assert_eq!(edge.ready(FileWay::Clipboard).await, (true, true));
    copy_on_host(&host, &NAMES.map(|name| host.home().join(name)));
    let (offer, files, left_out) = edge.copied().await;
    let told: Vec<_> = files.iter().map(|f| (&f.path[..], f.size)).collect();
    let made: Vec<_> = NAMES
        .into_iter()
        .zip(three().map(|m| Some(m.size)))
        .collect();
    assert_eq!((told, left_out), (made, 0));
    for (i, made) in three().into_iter().enumerate() {
        let got = edge.download(offer, i as u32, 0, None).await.unwrap();
        assert_eq!(got, (made.sha256(), made.size), "{}", NAMES[i]);
    }

    // Cancelled in the middle, and gone on with from there.
    let big = three()[2];
    let (_, had) = edge.download(offer, 2, 0, Some(5_000_000)).await.unwrap();
    assert!(had >= 5_000_000 && had < big.size, "{had}");
    let (rest, size) = edge.download(offer, 2, had, None).await.unwrap();
    let mut want = Hash::default();
    want.update(&big.read(had, (big.size - had) as usize));
    assert_eq!((rest, size), (want.hex(), big.size - had));

    // Another copy: the end of a file of the most bytes xrdp moves.
    copy_on_host(&host, &[host.home().join("most.bin")]);
    let (second, files, _) = edge.copied().await;
    assert_eq!(files[0].size, Some(MOST));
    let (end, size) = edge.download(second, 0, tail, None).await.unwrap();
    let mut want = Hash::default();
    want.update(&most.read(tail, 1_000_000));
    assert_eq!((end, size), (want.hex(), 1_000_000));
    let gone = edge.download(offer, 0, 0, None).await.unwrap_err();
    assert_eq!(gone.code, JobErrorCode::NotFound);
}

/// A folder dropped with files: xrdp pastes none, so the files go and the edge hears at once which
/// didn't. Once a program there copies something else, it hears that the offer is over.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_xrdp_cant_paste_is_said() {
    let host = XrdpEnv::start((1024, 768)).unwrap();
    let [_, a, b] = three();
    let mut edge = Edge::open(&host, BOTH, vec![vec![a, b, a]]).await;
    assert_eq!(edge.ready(FileWay::Clipboard).await, (true, true));
    let offered = [("a.bin", Some(a)), ("in/b.bin", Some(b)), ("in", None)];
    edge.offer(1, &offered).await;
    let left = |m| match m {
        FromAdapter::OfferLeft { offer, files, why } => Some((offer, files, why)),
        _ => None,
    };
    let said = edge.wait("OfferLeft", left).await;
    assert_eq!(said, (1, vec![1, 2], LeftWhy::Folders));
    let list = clipboard_on_host(&host, "text/uri-list").await;
    assert_eq!(list.lines().count(), 1, "{list}");
    let path = host.mount().join(".clipboard/a.bin");
    let got = at_host(move || sha256_of(&path)).await.unwrap();
    assert_eq!(got, (a.sha256(), a.size));

    std::fs::write(host.home().join("other"), "other").unwrap();
    copy_on_host(&host, &[host.home().join("other")]);
    let said = edge.wait("OfferLeft", left).await;
    assert_eq!(said, (1, vec![], LeftWhy::Replaced));
}
