//! A real RDP host and a session on it, for the checks that move files: xrdp with a desktop
//! behind it (`salsa_dev::xrdp`), and the session's `salsa adapter`, with the test as its edge and
//! its dialer.

#![allow(dead_code, reason = "each test binary uses a different subset")]

use std::io::Read;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use command_fds::{CommandFdExt, FdMapping};
use salsa_dev::xrdp::XrdpEnv;
use salsa_ipc::dial::{DialReply, DialRequest};
use salsa_ipc::{
    Channel, ClipboardPolicy, CopiedFile, FILE_PIECE, FILE_WINDOW, FileAnswer, FileBytes,
    FileSource, FileStep, FileWay, FilesPolicy, FromAdapter, GfxProfile, IpcSocket, JobError,
    NamedSecret, OfferedFile, RdpAuth, RdpCredentials, RdpLogin, RdpLogon, RdpTarget, Secret,
    ToAdapter,
};
use tokio::sync::mpsc;

/// How long any one step may take.
pub const STEP: Duration = Duration::from_secs(30);

/// The content of a made-up file: the bytes at any offset, different in each file and nowhere
/// repeated, so that a range from the wrong place or the wrong file changes the hash.
#[derive(Debug, Clone, Copy)]
pub struct Made {
    pub seed: u64,
    pub size: u64,
}

impl Made {
    pub fn read(self, offset: u64, len: usize) -> Vec<u8> {
        let end = (offset + len as u64).min(self.size);
        let mut out = Vec::with_capacity(len + 16);
        let first = offset / 8;
        for word in first..end.div_ceil(8) {
            // splitmix64 of the word's place.
            let mut z = (self.seed << 40)
                .wrapping_add(word)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            out.extend_from_slice(&(z ^ (z >> 31)).to_le_bytes());
        }
        let skip = (offset - first * 8) as usize;
        out.drain(..skip.min(out.len()));
        out.truncate(end.saturating_sub(offset) as usize);
        out
    }

    pub fn sha256(self) -> String {
        let mut hash = Hash::default();
        let mut at = 0;
        while at < self.size {
            let piece = self.read(at, 1 << 20);
            at += piece.len() as u64;
            hash.update(&piece);
        }
        hash.hex()
    }
}

pub struct Hash(ring::digest::Context);

impl Default for Hash {
    fn default() -> Self {
        Self(ring::digest::Context::new(&ring::digest::SHA256))
    }
}

impl Hash {
    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn hex(self) -> String {
        let digest = self.0.finish();
        digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// The SHA-256 and the size of the file at `path`.
pub fn sha256_of(path: &Path) -> std::io::Result<(String, u64)> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Hash::default();
    let mut buf = vec![0; 1 << 20];
    let mut size = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok((hash.hex(), size));
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
}

/// The session's edge, as far as files go: it answers the host's reads of what it offered as they
/// come, and keeps every other message about files for the test.
pub struct Edge {
    ipc: Arc<IpcSocket>,
    said: mpsc::UnboundedReceiver<FromAdapter>,
    child: std::process::Child,
    next: u64,
}

impl Drop for Edge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Closes the fds this process was started with beyond stdio, as `salsa serve` does first: a CI
/// runner leaves some open without close-on-exec, and the adapter refuses to run with any it wasn't
/// given. What the test opened itself is close-on-exec, and stays.
fn close_inherited_fds() {
    const CLOEXEC: u32 = 0o2_000_000;
    for fd in salsa_ipc::inherit::unexpected_fds(&[]).unwrap() {
        // (One that another thread has closed since has no entry.)
        let Ok(info) = std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}")) else {
            continue;
        };
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).unwrap();
        if u32::from_str_radix(flags.trim(), 8).unwrap() & CLOEXEC == 0 {
            nix::unistd::close(fd).unwrap();
        }
    }
}

impl Edge {
    /// A session on `host`, whose page offers `offered`: each offer's files, by their place. Each
    /// `NewEpoch` is a new connection to the host.
    pub async fn open(host: &XrdpEnv, files: FilesPolicy, offered: Vec<Vec<Made>>) -> Self {
        let (ipc, theirs) = IpcSocket::pair().unwrap();
        let (dialer, their_dial) = IpcSocket::pair().unwrap();
        close_inherited_fds();
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_salsa"));
        command
            .args(["adapter", "--session", "s-files"])
            .args(["--parent", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .fd_mappings(vec![
                FdMapping {
                    parent_fd: theirs,
                    child_fd: 3,
                },
                FdMapping {
                    parent_fd: their_dial,
                    child_fd: 4,
                },
            ])
            .unwrap();
        let child = command.spawn().unwrap();
        drop(command);
        let port = host.port;
        tokio::spawn(async move {
            dialer.hello(Channel::Dial).await.unwrap();
            while let Ok(Some(request)) = dialer.recv::<DialRequest>().await {
                assert_eq!(request, DialRequest::Dial);
                let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                stream.set_nodelay(true).unwrap();
                let peer = stream.peer_addr().unwrap();
                dialer
                    .send_fds(&DialReply::Dialed { peer }, &[stream.as_fd()])
                    .await
                    .unwrap();
            }
        });
        ipc.hello(Channel::Adapter).await.unwrap();
        let mut pin = [0; 32];
        for (i, byte) in pin.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&host.cert_sha256[i * 2..i * 2 + 2], 16).unwrap();
        }
        let open = ToAdapter::OpenRdp {
            target: RdpTarget {
                host: "127.0.0.1".into(),
                port,
                user: "alice".into(),
                domain: String::new(),
                cert_sha256: pin,
            },
            viewer_id: "v-1".into(),
            credentials: RdpCredentials::Vault(NamedSecret {
                name: "rdp-password".into(),
                value: Secret::new(b"unused".to_vec()),
            }),
            login: RdpLogin {
                auth: RdpAuth::Tls,
                logon: RdpLogon::Delegate,
            },
            width: 1024,
            height: 768,
            recording: None,
            clipboard: ClipboardPolicy::default(),
            agent: false,
            profile: GfxProfile::Text,
            keyboard: None,
            scale: None,
            session_hosts: Vec::new(),
            audio: false,
            audio_aac: false,
            lean: false,
            reconnect: true,
            files,
        };
        ipc.send(&open).await.unwrap();
        let ipc = Arc::new(ipc);
        let (tell, said) = mpsc::unbounded_channel();
        tokio::spawn(answer(ipc.clone(), offered, tell));
        Self {
            ipc,
            said,
            child,
            next: 1,
        }
    }

    pub async fn send(&self, message: ToAdapter) {
        self.ipc.send(&message).await.unwrap();
    }

    /// The next message about files that `want` takes; the others before it are dropped.
    pub async fn wait<T>(
        &mut self,
        what: &str,
        mut want: impl FnMut(FromAdapter) -> Option<T>,
    ) -> T {
        let found = async {
            loop {
                let message = self.said.recv().await.expect("the adapter ended");
                if let Some(found) = want(message) {
                    return found;
                }
            }
        };
        tokio::time::timeout(STEP, found)
            .await
            .unwrap_or_else(|_| panic!("no {what} within {STEP:?}"))
    }

    pub async fn ready(&mut self, by: FileWay) -> (bool, bool) {
        self.wait("FilesReady", |m| match m {
            FromAdapter::FilesReady {
                way,
                upload,
                download,
                why: None,
                ..
            } if way == by => Some((upload, download)),
            _ => None,
        })
        .await
    }

    pub async fn copied(&mut self) -> (u64, Vec<CopiedFile>, u32) {
        self.wait("FilesCopied", |m| match m {
            FromAdapter::FilesCopied {
                offer,
                files,
                left_out,
                ..
            } => Some((offer, files, left_out)),
            _ => None,
        })
        .await
    }

    pub async fn step(&mut self, transfer: u64, step: FileStep) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(ToAdapter::File { id, transfer, step }).await;
        id
    }

    pub async fn answer(&mut self, id: u64) -> Result<FileAnswer, JobError> {
        self.wait("answer", |m| match m {
            FromAdapter::File { id: of, answer } if of == id => Some(answer),
            _ => None,
        })
        .await
    }

    /// Downloads a copied file from `offset` as the edge does, with [`FILE_WINDOW`] pieces on
    /// their way: its hash and how many bytes came. With `most`, it is cancelled after them.
    pub async fn download(
        &mut self,
        offer: u64,
        file: u32,
        offset: u64,
        most: Option<u64>,
    ) -> Result<(String, u64), JobError> {
        let transfer = self.next;
        let from = FileSource::Copied { offer, file };
        let opened = self
            .step(
                transfer,
                FileStep::Get {
                    from,
                    offset,
                    max: None,
                },
            )
            .await;
        self.answer(opened).await?;
        let mut pieces = std::collections::VecDeque::new();
        let (mut hash, mut size) = (Hash::default(), 0);
        loop {
            while pieces.len() < FILE_WINDOW {
                pieces.push_back(self.step(transfer, FileStep::Read).await);
            }
            let FileAnswer::Data(data) = self.answer(pieces.pop_front().unwrap()).await? else {
                panic!("a Read answered with something else");
            };
            hash.update(&data);
            size += data.len() as u64;
            if data.is_empty() {
                let done = self.step(transfer, FileStep::Finish).await;
                self.answer(done).await?;
                return Ok((hash.hex(), size));
            }
            if most.is_some_and(|most| size >= most) {
                let cancel = self.step(transfer, FileStep::Cancel).await;
                assert_eq!(self.answer(cancel).await, Ok(FileAnswer::Cancelled));
                return Ok((hash.hex(), size));
            }
        }
    }

    /// A file's bytes from `offset`, one piece at a time: to its end, or `pieces` of them, and
    /// then it is cancelled.
    pub async fn part(&mut self, offer: u64, offset: u64, pieces: Option<usize>) -> Vec<u8> {
        let transfer = self.next;
        let from = FileSource::Copied { offer, file: 0 };
        let max = None;
        let opened = self
            .step(transfer, FileStep::Get { from, offset, max })
            .await;
        self.answer(opened).await.unwrap();
        let mut all = Vec::new();
        for _ in 0..pieces.unwrap_or(usize::MAX) {
            let read = self.step(transfer, FileStep::Read).await;
            let Ok(FileAnswer::Data(data)) = self.answer(read).await else {
                panic!("a Read answered with something else");
            };
            if data.is_empty() {
                break;
            }
            all.extend_from_slice(&data);
        }
        let cancel = self.step(transfer, FileStep::Cancel).await;
        assert_eq!(self.answer(cancel).await, Ok(FileAnswer::Cancelled));
        all
    }

    /// Offers `files` to the host, on its clipboard and its drive.
    pub async fn offer(&self, offer: u64, files: &[(&str, Option<Made>)]) {
        let files = files
            .iter()
            .map(|(path, made)| OfferedFile {
                path: (*path).to_owned(),
                folder: made.is_none(),
                size: made.map_or(0, |m| m.size),
                modified_at: Some(1_700_000_000),
            })
            .collect();
        self.send(ToAdapter::FileOffer {
            offer,
            clipboard: true,
            files,
        })
        .await;
    }
}

/// Reads what the adapter says, and answers each `FileWanted` from the offers.
async fn answer(
    ipc: Arc<IpcSocket>,
    offered: Vec<Vec<Made>>,
    tell: mpsc::UnboundedSender<FromAdapter>,
) {
    while let Ok(Some(message)) = ipc.recv::<FromAdapter>().await {
        match message {
            FromAdapter::FileWanted {
                id,
                offer,
                file,
                offset,
                len,
            } => {
                assert!(len as usize <= FILE_PIECE, "{len}");
                let made = offered[offer as usize - 1][file as usize];
                let data = made.read(offset, len as usize);
                assert_eq!(data.len(), len as usize, "past the end of {made:?}");
                let answer = Ok(FileBytes(data));
                if ipc
                    .send(&ToAdapter::FileBytes { id, answer })
                    .await
                    .is_err()
                {
                    return;
                }
            }
            FromAdapter::FilesReady { .. }
            | FromAdapter::FilesCopied { .. }
            | FromAdapter::FilesGone { .. }
            | FromAdapter::FileNotice { .. }
            | FromAdapter::OfferLeft { .. }
            | FromAdapter::File { .. }
            | FromAdapter::Failed { .. } => {
                let _ = tell.send(message);
            }
            _ => {}
        }
    }
}

pub const BOTH: FilesPolicy = FilesPolicy {
    upload: true,
    download: true,
};

/// Runs what waits for the host's file system off the test's own threads, which answer it.
pub async fn at_host<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let done = tokio::task::spawn_blocking(f);
    let done = tokio::time::timeout(STEP, done).await;
    done.expect("the host's file system answers").unwrap()
}
