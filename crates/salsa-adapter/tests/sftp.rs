//! The SFTP client (`salsa_adapter::sftp`) against OpenSSH's own `sftp-server -e`, the binary the
//! test sshd runs as its `sftp` subsystem, talking over its stdin and stdout.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::process::Stdio;

use salsa_adapter::fs::sftp_error;
use salsa_adapter::sftp::{self, Attrs, Pipes, Sftp};
use salsa_ipc::JobErrorCode;
use salsa_term::differential::Rng;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

type Session = Sftp<Pipes<ChildStdout, ChildStdin>>;

async fn start() -> (Child, Session) {
    let server = salsa_devkit::testenv::sftp_server().unwrap();
    let mut child = Command::new(server)
        .arg("-e")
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

/// Deterministic pseudo-random bytes.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    (0..len).map(|_| rng.next_u64() as u8).collect()
}

fn b(p: &std::path::Path) -> Vec<u8> {
    p.as_os_str().as_encoded_bytes().to_vec()
}

#[tokio::test]
async fn sftp_client_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let dir_path = std::fs::canonicalize(dir.path()).unwrap();
    let (_child, mut s) = start().await;
    for ext in [sftp::POSIX_RENAME, sftp::FSYNC, sftp::LIMITS] {
        assert!(s.has(ext), "the server offers {ext}");
    }
    let (read_max, write_max) = s.io_sizes();
    assert!(
        read_max > sftp::DEFAULT_IO && write_max > sftp::DEFAULT_IO,
        "the limits apply"
    );

    // Write 5 MiB, then read it back, both pipelined.
    let data = noise(5 * 1024 * 1024 + 17, 0x9e37_79b9_7f4a_7c15);
    let file = dir_path.join("big.bin");
    let h = s
        .open(
            &b(&file),
            sftp::FXF_WRITE | sftp::FXF_CREAT | sftp::FXF_EXCL,
            &Attrs::mode(0o600),
        )
        .await
        .unwrap();
    s.write_all(&h, 0, &data).await.unwrap();
    s.fsync(&h).await.unwrap();
    s.fsetstat(&h, &Attrs::mode(0o751)).await.unwrap();
    let fattrs = s.fstat(&h).await.unwrap();
    assert_eq!(fattrs.size, Some(data.len() as u64));
    s.close(h).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), data, "the file as written");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777,
        0o751,
        "FSETSTAT set the permission bits"
    );
    let h = s
        .open(&b(&file), sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap();
    let back = s.read_range(&h, 0, u64::MAX / 2).await.unwrap();
    assert_eq!(back.len(), data.len());
    assert!(back == data, "read back whole, up to end-of-file");
    let part = s.read_range(&h, 1_000_000, 1_300_001).await.unwrap();
    assert!(part == data[1_000_000..1_300_001], "a range");
    let tail = s
        .read_range(&h, data.len() as u64 - 5, data.len() as u64 + 100)
        .await
        .unwrap();
    assert_eq!(tail, &data[data.len() - 5..], "a range past the end");
    assert!(
        s.read_range(&h, data.len() as u64 + 10, data.len() as u64 + 20)
            .await
            .unwrap()
            .is_empty()
    );
    s.close(h).await.unwrap();

    // STAT and LSTAT: file types and sizes, through a symlink.
    let link = dir_path.join("link");
    std::os::unix::fs::symlink("big.bin", &link).unwrap();
    let st = s.stat(&b(&link)).await.unwrap();
    assert!(st.is_regular());
    assert_eq!(st.size, Some(data.len() as u64));
    assert_eq!(
        st.mtime(),
        Some(std::fs::metadata(&file).unwrap().mtime() as u32)
    );
    let lst = s.lstat(&b(&link)).await.unwrap();
    assert_eq!(lst.file_type(), Some(sftp::S_IFLNK));
    assert_eq!(lst.size, Some("big.bin".len() as u64));
    let d = s.stat(&b(&dir_path)).await.unwrap();
    assert_eq!(d.file_type(), Some(sftp::S_IFDIR));

    // REALPATH resolves a symlink, and returns a missing last component unchanged.
    assert_eq!(s.realpath(&b(&link)).await.unwrap(), b(&file));
    let missing = dir_path.join("not-there");
    assert_eq!(s.realpath(&b(&missing)).await.unwrap(), b(&missing));

    // RENAME refuses an existing target; posix-rename replaces it.
    let other = dir_path.join("other.txt");
    std::fs::write(&other, b"other").unwrap();
    let e = s.rename(&b(&other), &b(&file)).await.unwrap_err();
    assert_eq!(e.code(), Some(sftp::FX_FAILURE), "{e}");
    assert_eq!(std::fs::read(&other).unwrap(), b"other");
    s.posix_rename(&b(&other), &b(&file)).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"other");
    assert!(!other.exists());
    s.rename(&b(&file), &b(&other)).await.unwrap();
    assert!(
        other.exists() && !file.exists(),
        "RENAME onto nothing works"
    );

    // REMOVE.
    s.remove(&b(&other)).await.unwrap();
    assert!(!other.exists());

    // A missing file is not_found; a mode-000 file is permission_denied.
    let e = s.stat(&b(&missing)).await.unwrap_err();
    assert_eq!(sftp_error(e, "x").code, JobErrorCode::NotFound);
    let e = s
        .open(&b(&missing), sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap_err();
    assert_eq!(sftp_error(e, "x").code, JobErrorCode::NotFound);
    let locked = dir_path.join("locked");
    std::fs::write(&locked, b"x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let e = s
        .open(&b(&locked), sftp::FXF_READ, &Attrs::default())
        .await
        .unwrap_err();
    assert_eq!(sftp_error(e, "x").code, JobErrorCode::PermissionDenied);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).unwrap();
}
