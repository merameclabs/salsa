//! Downloads: a file as it is, with `Range`, or several and folders as one ZIP stream
//! ([`super::zip`]). The browser's own download reads them, so each request is a read of its own on
//! the target, as fast as its reader takes it: a task reads a window of pieces ahead, and hands
//! them on one at a time.
//!
//! A transfer is `done` once its last byte went to a reader that had those before it too, whatever
//! requests they came in. It may be read again while it is listed.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body as HttpBody;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    IF_RANGE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_ipc::{
    CopiedFile, FILE_PIECE, FILE_WINDOW, FileAnswer, FileSource, FileStep, FileWay, JobError,
    JobErrorCode, ManyItem,
};
use tokio::sync::mpsc;

use super::lane::{Lane, Pending};
use super::session::SessionFiles;
use super::transfer::{Body, Stage, State, Transfer, Why};
use super::zip::{Names, Zip};
use super::{Direction, Ending, disposition, step_error, unexpected};
use crate::api::{ApiError, Code};

/// The name of the entry that says what an archive lacks.
const LEFT_OUT: &str = "Files left out.txt";
/// The most lines it has.
const MAX_LEFT_OUT: usize = 1000;

#[derive(Debug)]
pub(super) enum Download {
    /// One file, as it is.
    One(FileSource),
    /// Paths on the target, each folder with all it holds.
    Many { paths: Vec<String> },
    /// A copy of several files.
    Copied {
        offer: u64,
        files: Arc<Vec<CopiedFile>>,
    },
}

/// How long a reader may take nothing before it is cut off: a `Range` goes on from there.
const STALLED: Duration = Duration::from_secs(600);

type Pieces = mpsc::Sender<Result<Vec<u8>, std::io::Error>>;

/// The reader went, or a read failed: a download ends here.
enum Broken {
    Left,
    Failed(Why),
}

impl From<JobError> for Broken {
    fn from(e: JobError) -> Self {
        Self::Failed(Why::of(&e))
    }
}

/// One read on the target: a window of `Read`s ahead of who takes them. Dropped before its end, it
/// is cancelled there.
struct Reader {
    lane: Arc<Lane>,
    number: u64,
    window: VecDeque<Pending>,
    /// How many bytes the `Read`s yet to be asked for would bring; `None` when that isn't known.
    left: Option<u64>,
    open: bool,
}

impl Reader {
    fn new(lane: &Arc<Lane>) -> Self {
        Self {
            lane: lane.clone(),
            number: lane.number(),
            window: VecDeque::with_capacity(FILE_WINDOW),
            left: None,
            open: true,
        }
    }

    async fn step(&self, step: FileStep) -> Result<FileAnswer, JobError> {
        self.lane.step(self.number, step).await
    }

    /// The next piece; empty at the end.
    async fn read(&mut self) -> Result<Vec<u8>, JobError> {
        // One is always asked for: short pieces bring less than was counted on.
        while self.window.len() < FILE_WINDOW
            && (self.window.is_empty() || self.left.is_none_or(|l| l > 0))
        {
            self.left = self.left.map(|l| l.saturating_sub(FILE_PIECE as u64));
            let read = self.lane.start(self.number, FileStep::Read).await;
            self.window.push_back(read);
        }
        let first = self.window.pop_front().expect("one was asked for");
        match first.answer().await? {
            FileAnswer::Data(data) => Ok(data),
            other => Err(JobError {
                code: JobErrorCode::Internal,
                message: unexpected(&other).message,
            }),
        }
    }

    /// Takes the answers of the reads past an item's end.
    async fn drain(&mut self) {
        while let Some(pending) = self.window.pop_front() {
            let _ = pending.answer().await;
        }
    }

    async fn finish(&mut self) -> Result<Option<[u8; 32]>, JobError> {
        self.drain().await;
        self.open = false;
        match self.step(FileStep::Finish).await? {
            FileAnswer::Done { sha256, .. } => Ok(sha256),
            _ => Ok(None),
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        if self.open {
            let (lane, number) = (self.lane.clone(), self.number);
            tokio::spawn(async move { lane.cancel(number).await });
        }
    }
}

/// A request's range of a file of `size` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wanted {
    Whole,
    /// From, and the end (exclusive).
    Part(u64, u64),
    /// Past the file's end.
    Outside,
}

/// The one range `value` asks for; several, or what isn't a range of bytes, is the whole.
pub(super) fn range(value: &str, size: u64) -> Wanted {
    let Some((from, to)) = value.strip_prefix("bytes=").and_then(|v| v.split_once('-')) else {
        return Wanted::Whole;
    };
    let number = |v: &str| {
        (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .then(|| v.parse::<u64>().unwrap_or(u64::MAX))
    };
    match (from.trim(), to.trim()) {
        ("", last) => match number(last) {
            Some(0) => Wanted::Outside,
            Some(_) if size == 0 => Wanted::Whole,
            Some(n) => Wanted::Part(size.saturating_sub(n), size),
            None => Wanted::Whole,
        },
        (from, to) => match (number(from), number(to)) {
            (Some(from), _) if from >= size => Wanted::Outside,
            (Some(from), None) if to.is_empty() => Wanted::Part(from, size),
            (Some(from), Some(to)) if to >= from => {
                Wanted::Part(from, size.min(to.saturating_add(1)))
            }
            _ => Wanted::Whole,
        },
    }
}

/// A file's tag: its size and when it changed, when both are known.
fn etag(size: Option<u64>, modified: Option<i64>) -> Option<String> {
    Some(format!("\"{:x}-{:x}\"", size?, modified?))
}

fn outside(size: u64) -> Response {
    let mut response = crate::app_api::problem(ApiError::new(
        Code::OutOfBounds,
        format!("the range starts past the file's end, {size}"),
    ));
    *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
    if let Ok(v) = HeaderValue::from_str(&format!("bytes */{size}")) {
        response.headers_mut().insert(CONTENT_RANGE, v);
    }
    response
}

/// A body a task writes, a piece at a time.
pub(super) fn body_of(pieces: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>) -> HttpBody {
    HttpBody::from_stream(futures_util::stream::unfold(pieces, |mut rx| async move {
        rx.recv().await.map(|piece| (piece, rx))
    }))
}

impl Transfer {
    /// `session_transfer_data`.
    pub(super) async fn data(
        self: &Arc<Self>,
        files: &Arc<SessionFiles>,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let Body::Download(download) = &self.body else {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                "the transfer is an upload",
            ));
        };
        if matches!(self.standing().state, State::Failed | State::Cancelled) {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                "the transfer has ended: start it again",
            ));
        }
        let place = files.room().await?;
        match download {
            Download::One(from) => self.one(files, from, headers, place).await,
            Download::Many { .. } | Download::Copied { .. } => {
                let (tx, rx) = mpsc::channel(1);
                let (t, files) = (self.clone(), files.clone());
                tokio::spawn(async move {
                    let _place = place;
                    t.archive(&files, tx).await;
                });
                let mut answer = self.attachment(None);
                answer.insert(CONTENT_TYPE, HeaderValue::from_static("application/zip"));
                Ok((StatusCode::OK, answer, body_of(rx)).into_response())
            }
        }
    }

    fn attachment(&self, tag: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        if let Ok(v) = HeaderValue::from_str(&disposition(&self.name)) {
            headers.insert(CONTENT_DISPOSITION, v);
        }
        if let Some(Ok(v)) = tag.map(HeaderValue::from_str) {
            headers.insert(ETAG, v);
            headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        }
        headers
    }

    async fn one(
        self: &Arc<Self>,
        files: &Arc<SessionFiles>,
        from: &FileSource,
        headers: &HeaderMap,
        place: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<Response, ApiError> {
        let (size, modified) = {
            let s = self.standing();
            (s.files[0].size, s.files[0].modified)
        };
        // What the drive writes goes by once.
        let ranges = self.way != FileWay::Drive;
        let text = |name| {
            headers
                .get(name)
                .and_then(|v: &HeaderValue| v.to_str().ok())
        };
        let asked = text(RANGE).filter(|_| ranges);
        let held = text(IF_RANGE);
        let mut wanted = match (asked, size) {
            (Some(r), Some(size))
                if held.is_none() || held == etag(Some(size), modified).as_deref() =>
            {
                range(r, size)
            }
            _ => Wanted::Whole,
        };
        let (reader, size, modified) = loop {
            let offset = match wanted {
                Wanted::Whole => 0,
                Wanted::Part(from, _) => from,
                Wanted::Outside => return Ok(outside(size.unwrap_or_default())),
            };
            let reader = Reader::new(&self.lane);
            let get = FileStep::Get {
                from: from.clone(),
                offset,
                max: files.setup.limits.max_bytes,
            };
            match reader.step(get).await {
                Ok(FileAnswer::Opened {
                    size: now,
                    modified_at,
                    path,
                    ..
                }) => {
                    let changed = now != size || modified_at != modified;
                    self.change(files, |s| {
                        s.files[0].size = now;
                        s.files[0].modified = modified_at;
                        s.size = now;
                        if matches!(from, FileSource::Path(_)) {
                            s.files[0].path = Some(path);
                        }
                    });
                    // Another file than the one the range was worked out on.
                    if changed && wanted != Wanted::Whole {
                        wanted = match (held, asked, now) {
                            (None, Some(r), Some(size)) => range(r, size),
                            _ => Wanted::Whole,
                        };
                        if !matches!(wanted, Wanted::Part(at, _) if at == offset) {
                            continue;
                        }
                    }
                    break (reader, now, modified_at);
                }
                Ok(other) => return Err(unexpected(&other)),
                Err(e) => {
                    let mut reader = reader;
                    reader.open = false;
                    // A file that is gone fails the transfer; a busy target doesn't.
                    if e.code != JobErrorCode::TargetUnavailable || self.lane.is_closed() {
                        self.file_ended(files, 0, Stage::Failed, (None, Some(Why::of(&e))));
                    }
                    return Err(step_error(e));
                }
            }
        };
        let (from, end) = match wanted {
            Wanted::Part(from, end) => (from, Some(end)),
            _ => (0, size),
        };
        let tag = etag(size, modified).filter(|_| ranges);
        let mut answer = self.attachment(tag.as_deref());
        if let Some(end) = end {
            answer.insert(CONTENT_LENGTH, HeaderValue::from(end - from));
        }
        let mut status = StatusCode::OK;
        if let (Wanted::Part(from, end), Some(size)) = (wanted, size) {
            status = StatusCode::PARTIAL_CONTENT;
            if let Ok(v) = HeaderValue::from_str(&format!("bytes {from}-{}/{size}", end - 1)) {
                answer.insert(CONTENT_RANGE, v);
            }
        }
        let (tx, rx) = mpsc::channel(1);
        let (t, files) = (self.clone(), files.clone());
        tokio::spawn(async move {
            let _place = place;
            t.send_one(&files, reader, (from, end, size), tx).await;
        });
        Ok((status, answer, body_of(rx)).into_response())
    }

    /// Sends one request's bytes, `from` to `end` of `size`, each unknown while the host still
    /// writes the file.
    async fn send_one(
        self: &Arc<Self>,
        files: &Arc<SessionFiles>,
        mut reader: Reader,
        (from, end, size): (u64, Option<u64>, Option<u64>),
        tx: Pieces,
    ) {
        reader.left = end.map(|e| e - from);
        let mut at = from;
        let out: Result<(), Broken> = async {
            while end.is_none_or(|end| at < end) {
                let mut data = tokio::select! {
                    data = reader.read() => data?,
                    () = self.cut.cancelled() => return Err(Broken::Left),
                    () = tx.closed() => return Err(Broken::Left),
                };
                if data.is_empty() {
                    if end.is_none() {
                        break;
                    }
                    return Err(Broken::Failed(Why::new(
                        "changed",
                        "the file shrank as it was read",
                    )));
                }
                if let Some(end) = end {
                    data.truncate(usize::try_from(end - at).unwrap_or(usize::MAX));
                }
                at += data.len() as u64;
                let last = Some(at) == end;
                // The body isn't read past its length: what ends the file comes before its last
                // piece goes.
                if last {
                    self.sent(files, from, at);
                    self.whole(files, &mut reader, (from, at, size)).await?;
                }
                let n = at;
                self.hand_on(&tx, Ok(data)).await?;
                if !last {
                    self.sent(files, from, n);
                }
            }
            if end.is_none() || end == Some(from) {
                self.whole(files, &mut reader, (from, at, size.or(Some(at))))
                    .await?;
            }
            Ok(())
        }
        .await;
        let why = match out {
            Ok(()) => return,
            Err(Broken::Left) if self.way == FileWay::Drive => {
                Why::new("source_gone", "the download was broken off")
            }
            // The page's download, or another, goes on from there.
            Err(Broken::Left) => return,
            Err(Broken::Failed(why)) => why,
        };
        let broken = Err(std::io::Error::other(why.detail.clone()));
        self.file_ended(files, 0, Stage::Failed, (None, Some(why)));
        let _ = tokio::time::timeout(STALLED, tx.send(broken)).await;
    }

    /// Hands the reader its next piece, once it takes it.
    async fn hand_on(
        &self,
        tx: &Pieces,
        piece: Result<Vec<u8>, std::io::Error>,
    ) -> Result<(), Broken> {
        tokio::select! {
            sent = tokio::time::timeout(STALLED, tx.send(piece)) => match sent {
                Ok(Ok(())) => Ok(()),
                _ => Err(Broken::Left),
            },
            () = self.cut.cancelled() => Err(Broken::Left),
        }
    }

    /// Counts a file's bytes that went, `from` to `at`, if those before them had.
    fn sent(&self, files: &SessionFiles, from: u64, at: u64) {
        self.change(files, |s| {
            s.touch();
            let f = &mut s.files[0];
            if f.stage == Stage::Waiting {
                f.stage = Stage::Going;
            }
            if f.offset >= from {
                f.offset = f.offset.max(at);
            }
            s.bytes = f.offset;
        });
    }

    /// Ends the read at `at`; at the file's end, the transfer with it.
    async fn whole(
        &self,
        files: &SessionFiles,
        reader: &mut Reader,
        (from, at, size): (u64, u64, Option<u64>),
    ) -> Result<(), Broken> {
        if Some(at) != size {
            return Ok(());
        }
        let sha256 = reader.finish().await?.filter(|_| from == 0);
        self.sent(files, from, at);
        // A look at the file's end alone.
        if self.standing().files[0].offset < at {
            return Ok(());
        }
        let sha256 = sha256.map(|s| salsa_ipc::hex(&s));
        self.file_ended(files, 0, Stage::Done, (sha256, None));
        Ok(())
    }

    /// Writes the archive of a download of several files.
    async fn archive(self: &Arc<Self>, files: &Arc<SessionFiles>, tx: Pieces) {
        self.change(files, |s| {
            if !s.state.ended() {
                (s.bytes, s.count) = (0, 0);
            }
        });
        let mut out = Archive {
            transfer: self,
            files,
            tx: &tx,
            zip: Zip::default(),
            names: Names::default(),
            left_out: Vec::new(),
            more_left_out: 0,
            going: None,
        };
        let result = match &self.body {
            Body::Download(Download::Many { paths }) => out.many(paths).await,
            Body::Download(Download::Copied { offer, files }) => out.copied(*offer, files).await,
            _ => Ok(()),
        };
        if let Some((path, bytes)) = out.going.take() {
            out.audited(path, bytes, Stage::Cancelled, None);
        }
        let result = match result {
            Ok(()) => out.finish().await,
            Err(e) => Err(e),
        };
        match result {
            Ok(()) => {
                self.change(files, |s| {
                    if !s.state.ended() {
                        s.state = State::Done;
                        s.size = Some(s.bytes);
                    }
                });
                self.stop.cancel();
                files.taken(self);
            }
            // It may be read again, from its start.
            Err(Broken::Left) => {}
            Err(Broken::Failed(why)) => {
                let broken = Err(std::io::Error::other(why.detail.clone()));
                self.end(files, State::Failed, &why);
                let _ = tokio::time::timeout(STALLED, tx.send(broken)).await;
            }
        }
    }
}

/// An archive as it is written.
struct Archive<'a> {
    transfer: &'a Arc<Transfer>,
    files: &'a Arc<SessionFiles>,
    tx: &'a Pieces,
    zip: Zip,
    names: Names,
    left_out: Vec<String>,
    more_left_out: u64,
    /// The file being read, and how much of it went.
    going: Option<(String, u64)>,
}

impl Archive<'_> {
    fn audited(&self, path: String, bytes: u64, stage: Stage, why: Option<Why>) {
        self.files.mark(self.transfer, &path, bytes, stage);
        self.files.audit(
            (Direction::Download, Some(self.transfer.way)),
            Ending {
                path,
                bytes,
                outcome: stage.as_str(),
                reason: why.map(|w| w.code.to_owned()),
                sha256: None,
            },
        );
    }

    async fn send(&self, data: Vec<u8>) -> Result<(), Broken> {
        if data.is_empty() {
            return Ok(());
        }
        self.transfer.hand_on(self.tx, Ok(data)).await
    }

    fn leave_out(&mut self, name: &str, why: &str) {
        if self.left_out.len() < MAX_LEFT_OUT {
            let line = format!("{name}: {why}");
            self.left_out
                .push(line.chars().filter(|c| !c.is_control()).collect());
        } else {
            self.more_left_out += 1;
        }
    }

    async fn many(&mut self, paths: &[String]) -> Result<(), Broken> {
        let mut reader = Reader::new(&self.transfer.lane);
        let step = FileStep::GetMany {
            paths: paths.to_vec(),
        };
        reader.step(step).await?;
        loop {
            reader.drain().await;
            let item = match reader.step(FileStep::Next).await? {
                FileAnswer::Item(Some(item)) => item,
                FileAnswer::Item(None) => break,
                other => {
                    return Err(Broken::Failed(Why::new(
                        "failed",
                        unexpected(&other).message,
                    )));
                }
            };
            self.item(&mut reader, item).await?;
        }
        reader.finish().await?;
        Ok(())
    }

    async fn copied(&mut self, offer: u64, files: &[CopiedFile]) -> Result<(), Broken> {
        for (i, f) in files.iter().enumerate() {
            let mut item = ManyItem {
                name: f.path.clone(),
                folder: f.folder,
                size: f.size,
                modified_at: f.modified_at,
                skipped: None,
            };
            let mut reader = Reader::new(&self.transfer.lane);
            if f.folder {
                reader.open = false;
            } else {
                let get = FileStep::Get {
                    from: FileSource::Copied {
                        offer,
                        file: i as u32,
                    },
                    offset: 0,
                    max: None,
                };
                match reader.step(get).await {
                    Ok(FileAnswer::Opened {
                        size, modified_at, ..
                    }) => {
                        item.size = size;
                        item.modified_at = modified_at.or(item.modified_at);
                    }
                    Ok(other) => item.skipped = Some(unexpected(&other).message),
                    Err(e) => {
                        reader.open = false;
                        self.still_there(&e)?;
                        item.skipped = Some(e.message);
                    }
                }
            }
            let read = !f.folder && item.skipped.is_none();
            self.item(&mut reader, item).await?;
            if read {
                let _ = reader.finish().await;
            }
        }
        Ok(())
    }

    /// Fails the archive when nothing more can be read; else only the file failed.
    fn still_there(&self, e: &JobError) -> Result<(), Broken> {
        if self.transfer.lane.is_closed() || e.code == JobErrorCode::TargetUnavailable {
            return Err(Broken::Failed(Why::of(e)));
        }
        Ok(())
    }

    /// One file or folder, its bytes read from `reader`.
    async fn item(&mut self, reader: &mut Reader, item: ManyItem) -> Result<(), Broken> {
        let max = self.files.setup.limits.max_bytes;
        let skipped = match item.skipped {
            Some(why) => Some(why),
            None if max.is_some_and(|m| item.size.is_some_and(|s| s > m)) => {
                Some("it is larger than this server moves".into())
            }
            None if !self.zip.has_room() => Some("the archive is full".into()),
            None => None,
        };
        if let Some(why) = skipped {
            self.leave_out(&item.name, &why);
            return Ok(());
        }
        let name = self.names.take(&item.name, item.folder);
        let head = (self.zip).start(name.clone(), item.folder, item.size, item.modified_at);
        self.send(head).await?;
        let (mut at, mut failed) = (0u64, None);
        if !item.folder {
            self.going = Some((item.name.clone(), 0));
            reader.left = item.size;
            while item.size.is_none_or(|size| at < size) {
                let mut data = tokio::select! {
                    data = reader.read() => match data {
                        Ok(data) => data,
                        Err(e) => {
                            self.still_there(&e)?;
                            failed = Some(Why::of(&e));
                            break;
                        }
                    },
                    () = self.transfer.cut.cancelled() => return Err(Broken::Left),
                    () = self.tx.closed() => return Err(Broken::Left),
                };
                if data.is_empty() {
                    if item.size.is_some() {
                        failed = Some(Why::new("changed", "it shrank as it was read"));
                    }
                    break;
                }
                // What grew meanwhile goes as it was.
                if let Some(size) = item.size {
                    data.truncate(usize::try_from(size - at).unwrap_or(usize::MAX));
                }
                at += data.len() as u64;
                self.zip.data(&data);
                let n = data.len() as u64;
                self.send(data).await?;
                self.going = Some((item.name.clone(), at));
                self.transfer.change(self.files, |s| {
                    s.touch();
                    s.bytes += n;
                });
            }
        }
        let tail = self.zip.end();
        self.send(tail).await?;
        if !item.folder {
            self.transfer.change(self.files, |s| s.count += 1);
            if let Some(why) = &failed {
                self.leave_out(&name, &format!("only its first {at} bytes: {}", why.detail));
            }
            let stage = if failed.is_some() {
                Stage::Failed
            } else {
                Stage::Done
            };
            self.going = None;
            self.audited(item.name, at, stage, failed);
        }
        Ok(())
    }

    /// The list of what was left out, and the archive's end.
    async fn finish(mut self) -> Result<(), Broken> {
        if !self.left_out.is_empty() {
            let mut text = std::mem::take(&mut self.left_out).join("\r\n");
            text.push_str("\r\n");
            if self.more_left_out > 0 {
                text.push_str(&format!("and {} more\r\n", self.more_left_out));
            }
            let text = text.into_bytes();
            let name = self.names.take(LEFT_OUT, false);
            let now = salsa_control::store::now();
            let head = (self.zip).start(name, false, Some(text.len() as u64), Some(now));
            self.send(head).await?;
            self.zip.data(&text);
            self.send(text).await?;
            let tail = self.zip.end();
            self.send(tail).await?;
        }
        let end = std::mem::take(&mut self.zip).finish();
        self.send(end).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_ranges_are_one_range_of_bytes() {
        for (value, size, want) in [
            ("bytes=0-", 10, Wanted::Part(0, 10)),
            ("bytes=3-", 10, Wanted::Part(3, 10)),
            ("bytes=3-5", 10, Wanted::Part(3, 6)),
            ("bytes=3-99", 10, Wanted::Part(3, 10)),
            ("bytes=3-18446744073709551615", 10, Wanted::Part(3, 10)),
            ("bytes=-4", 10, Wanted::Part(6, 10)),
            ("bytes=-40", 10, Wanted::Part(0, 10)),
            ("bytes=-0", 10, Wanted::Outside),
            ("bytes=10-", 10, Wanted::Outside),
            ("bytes=99999999999999999999-", 10, Wanted::Outside),
            ("bytes=0-", 0, Wanted::Outside),
            ("bytes=5-3", 10, Wanted::Whole),
            ("bytes=0-1,4-5", 10, Wanted::Whole),
            ("bytes=+1-2", 10, Wanted::Whole),
            ("lines=1-2", 10, Wanted::Whole),
            ("bytes=-", 10, Wanted::Whole),
        ] {
            assert_eq!(range(value, size), want, "{value} of {size}");
        }
    }
}
