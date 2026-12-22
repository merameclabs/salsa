//! A person's file transfers in a terminal session: `ToAdapter::File`'s
//! steps, over SFTP on the session's own SSH connection, as its account.
//!
//! - **Each transfer** has a task and an SFTP channel of its own, opened at its first step
//!   (`Get` or `Put`) and closed at its end, so a transfer never waits on another's.
//! - **Downloads** `STAT` first (a regular file of at most the edge's `max`, F3: a FIFO would
//!   hang), resolve the path, and read a piece per `Read`. A file that grows past `max` while it
//!   is read fails.
//! - **Uploads** go to a temporary file beside the path, as `fs_write`'s do (`fs::temp_path`,
//!   mode 0600 while written), which `Finish` gives the replaced file's permission bits (0644 for
//!   a new one) and renames over the path: readers never see half a file. Every failure, and a
//!   `Cancel`, removes it.
//! - **The recording** gets a `file` event at each transfer's end: its direction, absolute path,
//!   bytes and outcome (`done`, `cancelled` or `failed`), never the content.

use std::collections::HashMap;
use std::sync::Arc;

use russh::client::{Handle, Msg};
use salsa_ipc::{FILE_PIECE, FileAnswer, FileStep, FromAdapter, JobError, JobErrorCode};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::exec::{ChannelWire, error};
use crate::fs::{sftp_error, split, temp_path};
use crate::recorder::Recorder;
use crate::sftp::{self, Attrs, Sftp};
use crate::{Client, FailCode};

/// A step as the edge sent it: its id, its transfer, the step.
pub(crate) type Step = (u64, u64, FileStep);

/// Where answers go.
type Out = std::sync::mpsc::Sender<FromAdapter>;

/// Runs the session's transfers until the steps end or `stop` says the session is over: then the
/// transfers going are cancelled (an upload's temporary file removed), and it returns once they
/// have ended. Without a connection that moves files (a watch session's; a Proxmox
/// console's) each transfer is refused, with `handle`'s words.
pub(crate) async fn serve(
    handle: Result<Arc<Handle<Client>>, &'static str>,
    mut steps: mpsc::UnboundedReceiver<Step>,
    out: Out,
    recorder: Option<Recorder>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut transfers: HashMap<u64, mpsc::UnboundedSender<(u64, FileStep)>> = HashMap::new();
    let mut tasks = Vec::new();
    loop {
        let next = tokio::select! {
            next = steps.recv() => next,
            _ = stop.wait_for(|&s| s) => None,
        };
        let Some((id, transfer, step)) = next else {
            break;
        };
        transfers.retain(|_, tx| !tx.is_closed());
        match step {
            FileStep::Get { .. } | FileStep::Put { .. } => {
                let handle = match &handle {
                    Ok(handle) => handle,
                    Err(message) => {
                        answer(&out, id, Err(precondition(*message)));
                        continue;
                    }
                };
                if transfers.contains_key(&transfer) {
                    answer(&out, id, Err(out_of_order("a second start")));
                    continue;
                }
                let (tx, rx) = mpsc::unbounded_channel();
                let _ = tx.send((id, step));
                transfers.insert(transfer, tx);
                tasks.retain(|t: &tokio::task::JoinHandle<()>| !t.is_finished());
                tasks.push(tokio::spawn(run(
                    handle.clone(),
                    rx,
                    out.clone(),
                    recorder.clone(),
                )));
            }
            // The transfer answers it once it has stopped; one that has ended, at once.
            FileStep::Cancel => {
                let sent = transfers
                    .remove(&transfer)
                    .is_some_and(|tx| tx.send((id, FileStep::Cancel)).is_ok());
                if !sent && id != 0 {
                    answer(&out, id, Ok(FileAnswer::Cancelled));
                }
            }
            step => match transfers.get(&transfer) {
                Some(tx) if tx.send((id, step)).is_ok() => {}
                _ => answer(&out, id, Err(ended())),
            },
        }
    }
    // Each transfer's steps end: it cancels itself.
    drop(transfers);
    for task in tasks {
        let _ = task.await;
    }
}

fn answer(out: &Out, id: u64, answer: Result<FileAnswer, JobError>) {
    let _ = out.send(FromAdapter::File { id, answer });
}

fn ended() -> JobError {
    error(
        JobErrorCode::NotFound,
        "the transfer has ended on the target",
    )
}

fn out_of_order(what: &str) -> JobError {
    error(
        JobErrorCode::Internal,
        format!("{what} of a file transfer, out of order"),
    )
}

fn precondition(message: impl Into<String>) -> JobError {
    error(JobErrorCode::PreconditionFailed, message)
}

/// One transfer: its channel, its steps, and its end in the recording.
async fn run(
    handle: Arc<Handle<Client>>,
    mut steps: mpsc::UnboundedReceiver<(u64, FileStep)>,
    out: Out,
    recorder: Option<Recorder>,
) {
    let Some((id, first)) = steps.recv().await else {
        return;
    };
    let direction = match first {
        FileStep::Get { .. } => "download",
        _ => "upload",
    };
    let mut channel = match handle.channel_open_session().await {
        Ok(c) => c,
        Err(e) => {
            let message = format!("the target refused a channel for the transfer: {e}");
            answer(
                &out,
                id,
                Err(error(JobErrorCode::TargetUnavailable, message)),
            );
            return;
        }
    };
    let mut t = Transfer {
        out: &out,
        steps: &mut steps,
        path: None,
        bytes: 0,
        cancel: 0,
    };
    let outcome = match sftp_session(&mut channel).await {
        Ok(mut s) => t.first(&mut s, id, first).await,
        Err(e) => {
            answer(&out, id, Err(e));
            Outcome::Failed
        }
    };
    t.settle();
    let (path, bytes) = (t.path.clone(), t.bytes);
    // sftp-server exits at end-of-file, and then the target closes the channel.
    let _ = channel.eof().await;
    let _ = tokio::time::timeout(crate::SHUTDOWN_TIMEOUT, async {
        while channel.wait().await.is_some() {}
    })
    .await;
    tracing::info!(
        direction,
        outcome = outcome.as_str(),
        bytes,
        recorded = recorder.is_some() && path.is_some(),
        "file transfer ended"
    );
    if let (Some(r), Some(path)) = (&recorder, &path) {
        r.event(
            std::time::Instant::now(),
            serde_json::json!({
                "event": "file", "direction": direction, "path": path, "bytes": bytes,
                "outcome": outcome.as_str(),
            }),
        );
    }
}

/// The `sftp` subsystem on `channel`.
async fn sftp_session(
    channel: &mut russh::Channel<Msg>,
) -> Result<Sftp<ChannelWire<'_>>, JobError> {
    channel.request_subsystem(true, "sftp").await.map_err(|e| {
        error(
            JobErrorCode::TargetUnavailable,
            format!("requesting the sftp subsystem: {e}"),
        )
    })?;
    match crate::expect_success(channel, "the sftp subsystem").await {
        Ok(()) => {}
        Err((FailCode::Internal, _)) => {
            return Err(error(
                JobErrorCode::Internal,
                "the target has no SFTP subsystem",
            ));
        }
        Err((_, message)) => return Err(error(JobErrorCode::TargetUnavailable, message)),
    }
    Sftp::init(ChannelWire(channel))
        .await
        .map_err(|e| sftp_error(e, "the SFTP session"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Done,
    Cancelled,
    Failed,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

struct Transfer<'a> {
    out: &'a Out,
    steps: &'a mut mpsc::UnboundedReceiver<(u64, FileStep)>,
    /// The absolute path, once opened.
    path: Option<String>,
    /// The bytes moved so far.
    bytes: u64,
    /// The id of the `Cancel` that stopped it, if one did and wants an answer.
    cancel: u64,
}

impl Transfer<'_> {
    async fn first<W: sftp::Wire>(&mut self, s: &mut Sftp<W>, id: u64, step: FileStep) -> Outcome {
        match step {
            FileStep::Get { path, max } => self.get(s, id, &path, max).await,
            FileStep::Put { path, size } => self.put(s, id, &path, size).await,
            _ => {
                answer(self.out, id, Err(out_of_order("a first step")));
                Outcome::Failed
            }
        }
    }

    /// Once the file is closed and an upload's temporary file removed: answers the cancel that
    /// stopped it, and each step that came as it ended for another reason (a cancel too).
    fn settle(&mut self) {
        if self.cancel != 0 {
            answer(self.out, self.cancel, Ok(FileAnswer::Cancelled));
        }
        self.steps.close();
        while let Ok((id, step)) = self.steps.try_recv() {
            match step {
                _ if id == 0 => {}
                FileStep::Cancel => answer(self.out, id, Ok(FileAnswer::Cancelled)),
                _ => answer(self.out, id, Err(ended())),
            }
        }
    }

    /// The next step, or `Cancel` once the edge has gone.
    async fn next(&mut self) -> (u64, FileStep) {
        self.steps.recv().await.unwrap_or((0, FileStep::Cancel))
    }

    async fn get<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        id: u64,
        path: &str,
        max: u64,
    ) -> Outcome {
        let opened = async {
            let attrs = s
                .stat(path.as_bytes())
                .await
                .map_err(|e| sftp_error(e, path))?;
            if !attrs.is_regular() {
                return Err(precondition(format!("{path} isn't a regular file")));
            }
            let size = attrs.size.unwrap_or(0);
            if size > max {
                return Err(error(
                    JobErrorCode::OutOfBounds,
                    format!("{path} is {size} bytes, over the limit of {max}"),
                ));
            }
            let real = s
                .realpath(path.as_bytes())
                .await
                .map_err(|e| sftp_error(e, path))?;
            let h = s
                .open(&real, sftp::FXF_READ, &Attrs::default())
                .await
                .map_err(|e| sftp_error(e, path))?;
            Ok((String::from_utf8_lossy(&real).into_owned(), size, h))
        }
        .await;
        let (real, size, h) = match opened {
            Ok(o) => o,
            Err(e) => {
                answer(self.out, id, Err(e));
                return Outcome::Failed;
            }
        };
        self.path = Some(real.clone());
        answer(
            self.out,
            id,
            Ok(FileAnswer::Opened {
                path: real.clone(),
                size,
                replaces: false,
            }),
        );
        let mut hash = Sha256::new();
        let outcome = loop {
            match self.next().await {
                (id, FileStep::Read) => {
                    let to = self.bytes + FILE_PIECE as u64;
                    match s.read_range(&h, self.bytes, to).await {
                        Ok(data) if self.bytes + data.len() as u64 > max => {
                            let e = error(
                                JobErrorCode::OutOfBounds,
                                format!("{real} grew past the limit of {max} bytes as it was read"),
                            );
                            answer(self.out, id, Err(e));
                            break Outcome::Failed;
                        }
                        Ok(data) => {
                            hash.update(&data);
                            self.bytes += data.len() as u64;
                            answer(self.out, id, Ok(FileAnswer::Data(data)));
                        }
                        Err(e) => {
                            answer(self.out, id, Err(sftp_error(e, &real)));
                            break Outcome::Failed;
                        }
                    }
                }
                (id, FileStep::Finish) => {
                    let done = FileAnswer::Done {
                        size: self.bytes,
                        sha256: std::mem::take(&mut hash).finalize().into(),
                    };
                    answer(self.out, id, Ok(done));
                    break Outcome::Done;
                }
                (id, FileStep::Cancel) => {
                    self.cancel = id;
                    break Outcome::Cancelled;
                }
                (id, _) => {
                    answer(self.out, id, Err(out_of_order("a download's step")));
                    break Outcome::Failed;
                }
            }
        };
        let _ = s.close(h).await;
        outcome
    }

    async fn put<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        id: u64,
        path: &str,
        size: u64,
    ) -> Outcome {
        let opened = async {
            let (dir, name) = split(path.as_bytes());
            if name.is_empty() || name == b"." || name == b".." {
                return Err(precondition(format!("{path} names no file")));
            }
            let dir_text = String::from_utf8_lossy(dir).into_owned();
            let real_dir = match s.realpath(dir).await {
                Ok(d) => d,
                Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => {
                    return Err(error(
                        JobErrorCode::NotFound,
                        format!("the folder {dir_text} doesn't exist"),
                    ));
                }
                Err(e) => return Err(sftp_error(e, &dir_text)),
            };
            match s.stat(&real_dir).await {
                Ok(a) if a.file_type() == Some(sftp::S_IFDIR) => {}
                Ok(_) => return Err(precondition(format!("{dir_text} isn't a folder"))),
                Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => {
                    return Err(error(
                        JobErrorCode::NotFound,
                        format!("the folder {dir_text} doesn't exist"),
                    ));
                }
                Err(e) => return Err(sftp_error(e, &dir_text)),
            }
            let mut real = real_dir.clone();
            if !real.ends_with(b"/") {
                real.push(b'/');
            }
            real.extend_from_slice(name);
            // A file there now is replaced, keeping its permission bits; a symlink's file is.
            let (real, existing) = match s.stat(&real).await {
                Ok(a) if a.is_regular() => {
                    let resolved = s.realpath(&real).await.map_err(|e| sftp_error(e, path))?;
                    (resolved, Some(a))
                }
                Ok(_) => {
                    let shown = String::from_utf8_lossy(&real).into_owned();
                    return Err(precondition(format!(
                        "{shown} is there and isn't a regular file"
                    )));
                }
                Err(e) if e.code() == Some(sftp::FX_NO_SUCH_FILE) => (real, None),
                Err(e) => return Err(sftp_error(e, path)),
            };
            let shown = String::from_utf8_lossy(&real).into_owned();
            if existing.is_some() && !s.has(sftp::POSIX_RENAME) {
                return Err(error(
                    JobErrorCode::Internal,
                    format!(
                        "the target's SFTP server doesn't offer {}, which replacing a file needs",
                        sftp::POSIX_RENAME
                    ),
                ));
            }
            let (dir, name) = split(&real);
            let temp = temp_path(dir, name);
            let flags = sftp::FXF_WRITE | sftp::FXF_CREAT | sftp::FXF_EXCL;
            let h = s
                .open(&temp, flags, &Attrs::mode(0o600))
                .await
                .map_err(|e| match e.code() {
                    Some(sftp::FX_PERMISSION_DENIED) => error(
                        JobErrorCode::PermissionDenied,
                        format!("the target's account may not create files in {dir_text}"),
                    ),
                    _ => sftp_error(e, &shown),
                })?;
            Ok((real, shown, existing, temp, h))
        }
        .await;
        let (real, shown, existing, temp, h) = match opened {
            Ok(o) => o,
            Err(e) => {
                answer(self.out, id, Err(e));
                return Outcome::Failed;
            }
        };
        self.path = Some(shown.clone());
        answer(
            self.out,
            id,
            Ok(FileAnswer::Opened {
                path: shown.clone(),
                size: existing.as_ref().and_then(|a| a.size).unwrap_or(0),
                replaces: existing.is_some(),
            }),
        );
        let mut hash = Sha256::new();
        let mut written = 0u64;
        let outcome = loop {
            match self.next().await {
                (id, FileStep::Write(data)) => {
                    if written + data.len() as u64 > size {
                        let e = precondition(format!("more than the {size} bytes announced"));
                        answer(self.out, id, Err(e));
                        break Outcome::Failed;
                    }
                    if let Err(e) = s.write_all(&h, written, &data).await {
                        answer(self.out, id, Err(sftp_error(e, &shown)));
                        break Outcome::Failed;
                    }
                    hash.update(&data);
                    written += data.len() as u64;
                    self.bytes = written;
                    answer(self.out, id, Ok(FileAnswer::Written));
                }
                (id, FileStep::Finish) => {
                    if written != size {
                        let e = precondition(format!("{written} bytes of the {size} announced"));
                        answer(self.out, id, Err(e));
                        break Outcome::Failed;
                    }
                    let mode = existing
                        .as_ref()
                        .and_then(|a| a.permissions)
                        .map_or(0o644, |p| p & 0o7777);
                    let mut result = Ok(());
                    if s.has(sftp::FSYNC) {
                        result = s.fsync(&h).await;
                    }
                    if result.is_ok() {
                        result = s.fsetstat(&h, &Attrs::mode(mode)).await;
                    }
                    let closed = s.close(h.clone()).await;
                    let mut result = result.and(closed);
                    if result.is_ok() {
                        result = if s.has(sftp::POSIX_RENAME) {
                            s.posix_rename(&temp, &real).await
                        } else {
                            s.rename(&temp, &real).await
                        };
                    }
                    if let Err(e) = result {
                        let _ = s.remove(&temp).await;
                        answer(self.out, id, Err(sftp_error(e, &shown)));
                        return Outcome::Failed;
                    }
                    let done = FileAnswer::Done {
                        size: written,
                        sha256: std::mem::take(&mut hash).finalize().into(),
                    };
                    answer(self.out, id, Ok(done));
                    return Outcome::Done;
                }
                (id, FileStep::Cancel) => {
                    self.cancel = id;
                    break Outcome::Cancelled;
                }
                (id, _) => {
                    answer(self.out, id, Err(out_of_order("an upload's step")));
                    break Outcome::Failed;
                }
            }
        };
        let _ = s.close(h).await;
        let _ = s.remove(&temp).await;
        outcome
    }
}

#[cfg(test)]
mod tests {
    //! The transfers' steps against OpenSSH's own `sftp-server`, over its stdin and stdout, as
    //! `tests/sftp.rs` runs it.

    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    use salsa_ipc::JobErrorCode;
    use tokio::process::{Child, ChildStdin, ChildStdout, Command};

    use super::*;
    use crate::sftp::Pipes;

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

    /// Runs a transfer whose first step is `first` and whose next steps are `then`, as the edge
    /// sends them: its answers, in order, and its outcome, path and bytes.
    async fn transfer(
        s: &mut Session,
        first: FileStep,
        then: Vec<FileStep>,
    ) -> (
        Vec<Result<FileAnswer, JobError>>,
        Outcome,
        Option<String>,
        u64,
    ) {
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let (tx, mut rx) = mpsc::unbounded_channel();
        for (i, step) in then.into_iter().enumerate() {
            tx.send((i as u64 + 2, step)).unwrap();
        }
        drop(tx);
        let mut t = Transfer {
            out: &out_tx,
            steps: &mut rx,
            path: None,
            bytes: 0,
            cancel: 0,
        };
        let outcome = t.first(s, 1, first).await;
        t.settle();
        let (path, bytes) = (t.path.clone(), t.bytes);
        drop(out_tx);
        let answers = out_rx
            .iter()
            .map(|m| match m {
                FromAdapter::File { answer, .. } => answer,
                other => panic!("{other:?}"),
            })
            .collect();
        (answers, outcome, path, bytes)
    }

    fn data(a: &Result<FileAnswer, JobError>) -> Vec<u8> {
        match a {
            Ok(FileAnswer::Data(d)) => d.clone(),
            other => panic!("not data: {other:?}"),
        }
    }

    fn code(a: &Result<FileAnswer, JobError>) -> JobErrorCode {
        a.as_ref().expect_err("an error").code
    }

    #[tokio::test]
    async fn files_download_in_pieces_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let file = root.join("report.bin");
        let content: Vec<u8> = (0..FILE_PIECE * 2 + 17).map(|i| (i * 7) as u8).collect();
        std::fs::write(&file, &content).unwrap();
        let (_child, mut s) = start().await;
        let path = file.to_str().unwrap().to_owned();

        let get = FileStep::Get {
            path: path.clone(),
            max: content.len() as u64,
        };
        let steps = vec![FileStep::Read; 4]
            .into_iter()
            .chain([FileStep::Finish])
            .collect();
        let (answers, outcome, at, bytes) = transfer(&mut s, get, steps).await;
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(at.as_deref(), Some(path.as_str()));
        assert_eq!(bytes, content.len() as u64);
        assert!(
            matches!(&answers[0], Ok(FileAnswer::Opened { size, replaces: false, .. }) if *size == content.len() as u64)
        );
        let pieces: Vec<Vec<u8>> = answers[1..5].iter().map(data).collect();
        assert_eq!(
            pieces.iter().map(Vec::len).collect::<Vec<_>>(),
            [FILE_PIECE, FILE_PIECE, 17, 0]
        );
        assert_eq!(pieces.concat(), content);
        let want: [u8; 32] = Sha256::digest(&content).into();
        assert!(
            matches!(&answers[5], Ok(FileAnswer::Done { size, sha256 }) if *size == bytes && *sha256 == want)
        );

        // One byte over the limit is refused before a byte is read.
        let over = FileStep::Get {
            path: path.clone(),
            max: content.len() as u64 - 1,
        };
        let (answers, outcome, at, _) = transfer(&mut s, over, vec![FileStep::Read]).await;
        assert_eq!((outcome, at), (Outcome::Failed, None));
        assert_eq!(answers.len(), 2);
        assert_eq!(code(&answers[0]), JobErrorCode::OutOfBounds);
        // A step after the end says the transfer has ended.
        assert_eq!(code(&answers[1]), JobErrorCode::NotFound);

        // A folder, a missing file; and a relative path is the account's home's (here the
        // server's working directory).
        for (path, want) in [
            (
                root.to_str().unwrap().to_owned(),
                JobErrorCode::PreconditionFailed,
            ),
            (
                format!("{}/nothing", root.display()),
                JobErrorCode::NotFound,
            ),
        ] {
            let get = FileStep::Get { path, max: 1 << 30 };
            let (answers, outcome, _, _) = transfer(&mut s, get, vec![]).await;
            assert_eq!(outcome, Outcome::Failed);
            assert_eq!(code(&answers[0]), want);
        }

        // Cancelled part-way: the cancel is answered once the file is closed, and a step after
        // it says the transfer has ended.
        let get = FileStep::Get { path, max: 1 << 30 };
        let (answers, outcome, _, bytes) = transfer(
            &mut s,
            get,
            vec![FileStep::Read, FileStep::Cancel, FileStep::Read],
        )
        .await;
        assert_eq!((outcome, bytes), (Outcome::Cancelled, FILE_PIECE as u64));
        assert_eq!(answers.len(), 4);
        assert!(matches!(answers[2], Ok(FileAnswer::Cancelled)));
        assert_eq!(code(&answers[3]), JobErrorCode::NotFound);
    }

    #[tokio::test]
    async fn files_upload_whole_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (_child, mut s) = start().await;
        let leftovers = || {
            std::fs::read_dir(&root)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| n.contains(".salsa-"))
                .collect::<Vec<_>>()
        };
        let content: Vec<u8> = (0..FILE_PIECE + 5).map(|i| (i * 3) as u8).collect();
        let pieces = |c: &[u8]| -> Vec<FileStep> {
            c.chunks(FILE_PIECE)
                .map(|p| FileStep::Write(p.to_vec()))
                .collect()
        };

        // A new file: 0644, renamed into place at Finish.
        let path = root.join("new.bin");
        let put = FileStep::Put {
            path: path.to_str().unwrap().into(),
            size: content.len() as u64,
        };
        let mut steps = pieces(&content);
        steps.push(FileStep::Finish);
        let (answers, outcome, at, bytes) = transfer(&mut s, put, steps).await;
        assert_eq!(outcome, Outcome::Done, "{answers:?}");
        assert_eq!(at.as_deref(), path.to_str());
        assert_eq!(bytes, content.len() as u64);
        assert!(matches!(
            &answers[0],
            Ok(FileAnswer::Opened {
                replaces: false,
                ..
            })
        ));
        assert!(
            matches!(answers.last(), Some(Ok(FileAnswer::Done { size, .. })) if *size == bytes)
        );
        assert_eq!(std::fs::read(&path).unwrap(), content);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert!(leftovers().is_empty());

        // Replacing a file keeps its permission bits.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let put = FileStep::Put {
            path: path.to_str().unwrap().into(),
            size: 3,
        };
        let steps = vec![FileStep::Write(b"abc".to_vec()), FileStep::Finish];
        let (answers, outcome, _, _) = transfer(&mut s, put, steps).await;
        assert_eq!(outcome, Outcome::Done);
        assert!(
            matches!(&answers[0], Ok(FileAnswer::Opened { replaces: true, size, .. }) if *size == content.len() as u64)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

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
            // The edge went away: its steps end.
            (vec![FileStep::Write(b"x".to_vec())], Outcome::Cancelled),
        ] {
            let put = FileStep::Put {
                path: path.to_str().unwrap().into(),
                size: 3,
            };
            let cancels = steps.contains(&FileStep::Cancel);
            let (answers, outcome, _, _) = transfer(&mut s, put, steps).await;
            assert_eq!(outcome, want, "{answers:?}");
            // A cancel is answered once the temporary file is gone.
            if cancels {
                assert!(
                    matches!(answers.last(), Some(Ok(FileAnswer::Cancelled))),
                    "{answers:?}"
                );
            }
            assert_eq!(std::fs::read(&path).unwrap(), b"abc");
            assert!(leftovers().is_empty(), "{:?}", leftovers());
        }

        // A missing folder, a folder in the file's place, no file name.
        std::fs::create_dir(root.join("sub")).unwrap();
        for (path, want) in [
            (format!("{}/none/x", root.display()), JobErrorCode::NotFound),
            (
                format!("{}/sub", root.display()),
                JobErrorCode::PreconditionFailed,
            ),
            (
                format!("{}/", root.display()),
                JobErrorCode::PreconditionFailed,
            ),
        ] {
            let put = FileStep::Put { path, size: 1 };
            let (answers, outcome, _, _) = transfer(&mut s, put, vec![]).await;
            assert_eq!(outcome, Outcome::Failed);
            assert_eq!(code(&answers[0]), want, "{answers:?}");
        }
    }
}
