//! One transfer: what it is, where it stands, and how it ends. Every change goes through
//! [`Transfer::change`], which tells the page of a new state at once and of its bytes at most
//! every [`TOLD_EVERY`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::store::rfc3339;
use salsa_ipc::{FileWay, JobError, JobErrorCode};
use salsa_proto::files::FilesMessage;
use serde_json::{Value, json};
use tokio::sync::{Notify, OwnedSemaphorePermit, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::lane::Lane;
use super::session::{ROOM_WAIT, SessionFiles};
use super::{Direction, Ending};
use crate::api::{ApiError, Code};

const TOLD_EVERY: Duration = Duration::from_millis(500);
/// How long after a download is done the key in its address still reads it.
const KEY_AFTER: Duration = Duration::from_secs(60);
/// How many parts ahead of the one wanted a part may wait.
const PARTS_AHEAD: u64 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Waiting,
    Going,
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl State {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Going => "going",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn ended(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// Where one file stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Waiting,
    Going,
    Done,
    Failed,
    Cancelled,
}

impl Stage {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Going => "going",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn ended(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// Why a transfer or a file failed: the API's `TransferError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Why {
    pub(super) code: &'static str,
    pub(super) detail: String,
}

impl Why {
    pub(super) fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    pub(super) fn ended() -> Self {
        Self::new("ended", "the session ended")
    }

    pub(super) fn shutdown() -> Self {
        Self::new("shutdown", "the server shut down")
    }

    pub(super) fn unavailable() -> Self {
        Self::new(
            "target_unavailable",
            "the connection that moves the files broke",
        )
    }

    /// A paused transfer's page didn't come back.
    pub(super) fn left() -> Self {
        Self::new("source_gone", "nothing went on with it for an hour")
    }

    pub(super) fn of(e: &JobError) -> Self {
        let code = match e.code {
            JobErrorCode::NotFound => "not_found",
            JobErrorCode::Exists => "exists",
            JobErrorCode::PermissionDenied => "permission_denied",
            JobErrorCode::OutOfBounds => "too_large",
            JobErrorCode::TargetUnavailable => "target_unavailable",
            JobErrorCode::Unsupported => "unsupported",
            JobErrorCode::PreconditionFailed
            | JobErrorCode::Internal
            | JobErrorCode::RecordingBehind => "failed",
        };
        Self::new(code, e.message.clone())
    }

    fn json(why: Option<&Self>) -> Value {
        why.map_or(Value::Null, |w| json!({"code": w.code, "detail": w.detail}))
    }
}

/// A file of a transfer.
#[derive(Debug, Clone)]
pub(super) struct FileState {
    pub(super) name: String,
    pub(super) folder: bool,
    pub(super) size: Option<u64>,
    /// Unix seconds.
    pub(super) modified: Option<i64>,
    /// Where it is on the target, once that is known.
    pub(super) path: Option<String>,
    pub(super) stage: Stage,
    /// The next byte wanted; a download's, the bytes that have gone.
    pub(super) offset: u64,
    /// How far parts may go now.
    pub(super) until: u64,
    pub(super) sha256: Option<String>,
    pub(super) error: Option<Why>,
}

impl FileState {
    pub(super) fn new(
        name: String,
        folder: bool,
        size: Option<u64>,
        modified: Option<i64>,
    ) -> Self {
        Self {
            name,
            folder,
            size,
            modified,
            path: None,
            stage: Stage::Waiting,
            offset: 0,
            until: 0,
            sha256: None,
            error: None,
        }
    }

    fn json(&self, index: usize) -> Value {
        json!({
            "index": index, "name": self.name, "path": self.path, "state": self.stage.as_str(),
            "size": self.size, "offset": self.offset, "until": self.until, "sha256": self.sha256,
            "error": Why::json(self.error.as_ref()),
        })
    }
}

/// Where a transfer stands.
#[derive(Debug)]
pub(super) struct Standing {
    pub(super) state: State,
    /// When something last moved.
    pub(super) touched: Instant,
    pub(super) bytes: u64,
    pub(super) size: Option<u64>,
    /// The files, or for a folder's download how many have gone.
    pub(super) count: u64,
    pub(super) files: Vec<FileState>,
    pub(super) error: Option<Why>,
    /// The uploads open on the target, by file: their numbers in the lane.
    pub(super) open: HashMap<u32, u64>,
    /// The files the target is giving their names: too late to cancel, so each ends as it answers.
    pub(super) finishing: HashSet<u32>,
    /// The open files' places among the session's.
    pub(super) places: HashMap<u32, OwnedSemaphorePermit>,
    /// When it was first done.
    done: Option<Instant>,
    told: Option<Instant>,
}

impl Standing {
    pub(super) fn new(files: Vec<FileState>) -> Self {
        let size = salsa_proto::files::size_of_all(files.iter().map(|f| f.size));
        Self {
            state: State::Waiting,
            touched: Instant::now(),
            bytes: 0,
            size,
            count: files.len() as u64,
            files,
            error: None,
            open: HashMap::new(),
            finishing: HashSet::new(),
            places: HashMap::new(),
            done: None,
            told: None,
        }
    }

    /// Something moved.
    pub(super) fn touch(&mut self) {
        self.touched = Instant::now();
        if !self.state.ended() {
            self.state = State::Going;
        }
    }
}

/// What kind of transfer it is.
#[derive(Debug)]
pub(super) enum Body {
    Push(super::push::Push),
    Pull(super::pull::Pull),
    Download(super::download::Download),
}

#[derive(Debug)]
pub(crate) struct Transfer {
    pub(super) id: String,
    pub(super) direction: Direction,
    pub(super) way: FileWay,
    pub(super) name: String,
    /// An upload's folder in the `folder` way: as asked, then absolute.
    pub(super) folder: Mutex<Option<String>>,
    started: i64,
    pub(super) part_bytes: u64,
    pub(super) lane: Arc<Lane>,
    pub(super) body: Body,
    /// A download's address, and the SHA-256 of the key it carries for a file grant's caller.
    pub(super) url: Option<String>,
    pub(super) key: Option<[u8; 32]>,
    /// Cancelled as it ends.
    pub(super) stop: CancellationToken,
    /// Cancelled when its bytes may be read no more, which outlasts its end: what is done may be
    /// read again.
    pub(super) cut: CancellationToken,
    /// Told as a file's finish is answered.
    finished: Notify,
    standing: Mutex<Standing>,
}

/// What a new transfer is, before it has an id.
pub(super) struct Made {
    pub(super) direction: Direction,
    pub(super) way: FileWay,
    pub(super) name: String,
    pub(super) folder: Option<String>,
    pub(super) part_bytes: u64,
    pub(super) lane: Arc<Lane>,
    pub(super) body: Body,
    pub(super) files: Vec<FileState>,
}

impl Transfer {
    pub(super) fn new(
        made: Made,
        link: impl FnOnce(&str) -> Option<(String, Option<[u8; 32]>)>,
    ) -> Arc<Self> {
        let id = salsa_ipc::random_id::<12>("t-");
        let (url, key) = link(&id).unzip();
        let mut standing = Standing::new(made.files);
        if standing.files.is_empty() {
            // An archive's are known as they go.
            standing.size = None;
        }
        Arc::new(Self {
            id,
            direction: made.direction,
            way: made.way,
            name: made.name,
            folder: Mutex::new(made.folder),
            started: salsa_control::store::now(),
            part_bytes: made.part_bytes,
            lane: made.lane,
            body: made.body,
            url,
            key: key.flatten(),
            stop: CancellationToken::new(),
            cut: CancellationToken::new(),
            finished: Notify::new(),
            standing: Mutex::new(standing),
        })
    }

    /// Whether the key in a download's address reads it no more: a minute after it is done, in
    /// which a browser that lost the last of it goes on.
    pub(super) fn key_over(&self) -> bool {
        let s = self.standing();
        s.state.ended()
            && (s.state != State::Done || s.done.is_none_or(|at| at.elapsed() >= KEY_AFTER))
    }

    /// The copy a download reads, by its number there.
    pub(super) fn copied(&self) -> Option<u64> {
        use super::download::Download;
        match &self.body {
            Body::Download(
                Download::One(salsa_ipc::FileSource::Copied { offer, .. })
                | Download::Copied { offer, .. },
            ) => Some(*offer),
            _ => None,
        }
    }

    pub(super) fn standing(&self) -> std::sync::MutexGuard<'_, Standing> {
        self.standing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes where it stands, and tells the page what that changed.
    pub(super) fn change<T>(&self, files: &SessionFiles, f: impl FnOnce(&mut Standing) -> T) -> T {
        let mut s = self.standing();
        let (state, bytes) = (s.state, s.bytes);
        let out = f(&mut s);
        if s.state == State::Done && s.done.is_none() {
            s.done = Some(Instant::now());
        }
        let due = s.told.is_none_or(|t| t.elapsed() >= TOLD_EVERY);
        if s.state != state || (s.bytes != bytes && due) {
            s.told = Some(Instant::now());
            files.push(FilesMessage::Transfer {
                transfer: self.id.clone(),
                state: s.state.as_str().into(),
                bytes: s.bytes,
                size: s.size,
                code: s.error.as_ref().map(|e| e.code.into()),
            });
        }
        out
    }

    /// Nothing moved for a while: others may have its places.
    pub(super) fn pause(&self, files: &SessionFiles) {
        self.change(files, |s| {
            s.state = State::Paused;
            // `KEPT` counts from here.
            s.touched = Instant::now();
            s.places.clear();
        });
    }

    /// A file's end, audited once. The transfer ends with its last one, as `settle` says.
    pub(super) fn file_ended(
        &self,
        files: &SessionFiles,
        index: u32,
        stage: Stage,
        (sha256, why): (Option<String>, Option<Why>),
    ) {
        let ended = self.change(files, |s| {
            let f = s.files.get_mut(index as usize)?;
            if f.stage.ended() {
                return None;
            }
            f.stage = stage;
            f.sha256.clone_from(&sha256);
            f.error.clone_from(&why);
            f.until = f.offset;
            let ended = f.clone();
            s.open.remove(&index);
            s.places.remove(&index);
            s.finishing.remove(&index);
            s.touch();
            self.settle(s);
            Some(ended)
        });
        if let Some(f) = ended {
            if !f.folder {
                self.file_audited(files, index, &f);
            }
            if stage == Stage::Done {
                files.taken(self);
            }
        }
        self.finished.notify_waiters();
    }

    /// Fails files of an offer that the remote hasn't read: `which`, or (`None`) every one left,
    /// with those half read if `half`. The name of the first.
    pub(super) fn fail_unread(
        &self,
        files: &SessionFiles,
        which: Option<&[u32]>,
        half: bool,
        why: &Why,
    ) -> Option<String> {
        let (first, broken) = self.change(files, |s| {
            let (mut first, mut broken) = (None, Vec::new());
            if s.state.ended() {
                return (first, broken);
            }
            for (i, f) in (0u32..).zip(s.files.iter_mut()) {
                let unread = match f.stage {
                    Stage::Waiting => true,
                    Stage::Going => half,
                    // A folder, and a file of no bytes, are done from the start: nothing is read.
                    Stage::Done => which.is_some() && (f.folder || f.size == Some(0)),
                    Stage::Failed | Stage::Cancelled => false,
                };
                if !unread || which.is_some_and(|w| !w.contains(&i)) {
                    continue;
                }
                let going = f.stage == Stage::Going;
                (f.stage, f.until, f.error) = (Stage::Failed, f.offset, Some(why.clone()));
                first.get_or_insert_with(|| f.name.clone());
                if going {
                    broken.push((i, f.clone()));
                }
            }
            // Nothing in it had bytes to read, so nobody knows whether it was pasted.
            let unknown = which.is_none() && first.is_none() && s.state == State::Waiting;
            if unknown {
                s.state = State::Cancelled;
            }
            self.settle(s);
            if s.state.ended() {
                s.touched = Instant::now();
            }
            (first, broken)
        });
        for (i, f) in &broken {
            self.file_audited(files, *i, f);
        }
        first
    }

    /// Waits until no file of it is being finished.
    pub(super) async fn finishes(&self) {
        loop {
            let told = self.finished.notified();
            if self.standing().finishing.is_empty() {
                return;
            }
            told.await;
        }
    }

    fn file_audited(&self, files: &SessionFiles, index: u32, f: &FileState) {
        let path = f.path.clone().unwrap_or_else(|| f.name.clone());
        let bytes = match &self.body {
            Body::Pull(pull) => pull.read_of(index),
            _ => f.offset,
        };
        files.mark(self, &path, bytes, f.stage);
        files.audit(
            (self.direction, Some(self.way)),
            Ending {
                path,
                bytes,
                outcome: f.stage.as_str(),
                reason: f.error.as_ref().map(|e| e.code.to_owned()),
                sha256: f.sha256.clone(),
            },
        );
    }

    /// Ends the transfer once each of its files has: `failed` when one did, else `done`, or
    /// `cancelled` when all were.
    fn settle(&self, s: &mut Standing) {
        if s.state.ended() || !s.files.iter().all(|f| f.stage.ended()) {
            return;
        }
        let failed = s.files.iter().find(|f| f.stage == Stage::Failed);
        s.error = failed.and_then(|f| f.error.clone());
        s.state = if failed.is_some() {
            State::Failed
        } else if s.files.iter().any(|f| f.stage == Stage::Done) {
            State::Done
        } else {
            State::Cancelled
        };
        if s.state != State::Done {
            self.cut.cancel();
        }
        // An offer may be read again until it is withdrawn.
        if !matches!(self.body, Body::Pull(_)) {
            self.stop.cancel();
        }
    }

    /// Ends it as `state` with what hasn't ended of it, each file audited; answers the numbers of
    /// its uploads that are open on the target, for a cancel. A file that is being finished ends as
    /// the target answers, and the transfer with it when that was all that was left.
    pub(super) fn end(&self, files: &SessionFiles, state: State, why: &Why) -> Vec<u64> {
        let stage = match state {
            State::Failed => Stage::Failed,
            _ => Stage::Cancelled,
        };
        let (open, ended) = self.change(files, |s| {
            let error = (stage == Stage::Failed).then(|| why.clone());
            let (mut ended, mut left) = (Vec::new(), s.finishing.is_empty());
            for (i, f) in s.files.iter_mut().enumerate() {
                if f.stage.ended() || s.finishing.contains(&(i as u32)) {
                    continue;
                }
                left = true;
                let moved = f.stage == Stage::Going;
                f.stage = stage;
                f.error.clone_from(&error);
                // What never moved isn't audited: of an offer, the remote read nothing.
                if moved && !f.folder {
                    ended.push((i as u32, f.clone()));
                }
            }
            s.places.clear();
            if !s.state.ended() && left {
                s.state = state;
                s.error = error;
                s.touched = Instant::now();
            }
            let finishing = &s.finishing;
            let open = s.open.extract_if(|i, _| !finishing.contains(i));
            (open.map(|(_, n)| n).collect(), ended)
        });
        self.stop.cancel();
        self.cut.cancel();
        for (i, f) in &ended {
            self.file_audited(files, *i, f);
        }
        open
    }

    /// Ends the files whose finish the target never answers; their numbers, for a cancel.
    pub(super) fn give_up(&self, files: &SessionFiles) -> Vec<u64> {
        let silent: Vec<(u32, Option<u64>)> = {
            let s = self.standing();
            (s.finishing.iter())
                .map(|i| (*i, s.open.get(i).copied()))
                .collect()
        };
        let why = "the target hasn't said whether the file is in place";
        for (index, _) in &silent {
            let why = Some(Why::new("failed", why));
            self.file_ended(files, *index, Stage::Failed, (None, why));
        }
        silent
            .into_iter()
            .filter_map(|(_, number)| number)
            .collect()
    }

    /// The API's `Transfer`, with its files if `whole`.
    pub(super) fn json(&self, whole: bool) -> Value {
        let s = self.standing();
        let files: Vec<Value> = if whole {
            s.files.iter().enumerate().map(|(i, f)| f.json(i)).collect()
        } else {
            Vec::new()
        };
        json!({
            "id": self.id,
            "direction": self.direction.as_str(),
            "way": self.way.as_str(),
            "name": self.name,
            "path": *self.folder.lock().unwrap_or_else(|e| e.into_inner()),
            "state": s.state.as_str(),
            "count": s.count,
            "size": s.size,
            "bytes": s.bytes,
            "part_bytes": self.part_bytes,
            "started_at": rfc3339(self.started),
            "files": files,
            "url": self.url,
            "error": Why::json(s.error.as_ref()),
        })
    }

    /// The API's `PartTaken`.
    pub(super) fn part_taken(&self, index: u32) -> Value {
        let s = self.standing();
        let f = &s.files[index as usize];
        json!({"offset": f.offset, "until": f.until, "state": f.stage.as_str()})
    }

    /// Checks a part against its file.
    pub(super) fn part_fits(&self, index: u32, offset: u64, len: u64) -> Result<(), ApiError> {
        let s = self.standing();
        let file = (s.files.get(index as usize)).ok_or_else(|| {
            ApiError::new(Code::NotFound, "the transfer has no file of that index")
        })?;
        let size = file.size.unwrap_or_default();
        if file.folder {
            return Err(ApiError::invalid("that is a folder, which has no bytes"));
        }
        if len > self.part_bytes {
            return Err(ApiError::new(
                Code::TooLarge,
                format!("a part is at most {} bytes", self.part_bytes),
            ));
        }
        if offset.checked_add(len).is_none_or(|end| end > size) || (len == 0 && size > 0) {
            return Err(ApiError::invalid(format!(
                "a part of {len} bytes at {offset} doesn't fit in a file of {size}"
            )));
        }
        if file.stage.ended() && !matches!(self.body, Body::Pull(_)) {
            return Err(not_wanted("the file has ended"));
        }
        Ok(())
    }
}

/// A part that isn't the one wanted: the page reads the transfer, and goes on from there.
pub(super) fn not_wanted(why: &str) -> ApiError {
    ApiError::new(
        Code::PreconditionFailed,
        format!("{why}: read the transfer for where it stands"),
    )
}

/// Waits until `at` is `offset`, where a part that far ahead may wait for those before it.
pub(super) async fn turn(
    at: &watch::Sender<u64>,
    stop: &CancellationToken,
    offset: u64,
    part_bytes: u64,
) -> Result<(), ApiError> {
    let mut at = at.subscribe();
    let wait = async {
        loop {
            let now = *at.borrow_and_update();
            if offset == now {
                return Ok(());
            }
            if offset < now || offset - now > PARTS_AHEAD * part_bytes {
                return Err(not_wanted("that isn't the part wanted"));
            }
            if at.changed().await.is_err() {
                return Err(not_wanted("the transfer has ended"));
            }
        }
    };
    tokio::select! {
        out = wait => out,
        () = stop.cancelled() => Err(not_wanted("the transfer has ended")),
        () = tokio::time::sleep(ROOM_WAIT) => Err(not_wanted("the parts before it didn't come")),
    }
}
