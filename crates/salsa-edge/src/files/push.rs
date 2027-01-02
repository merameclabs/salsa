//! Uploads the page pushes, to a folder on the target. Each file is one `Put`, a temporary file
//! beside its path until it is whole, which the page fills in parts: each a request of its own,
//! written in order, several pieces on their way at once. A part that breaks off loses nothing the
//! target took.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::BodyDataStream;
use futures_util::StreamExt;
use salsa_ipc::{FILE_PIECE, FILE_WINDOW, FileAnswer, FileStep, IfExists, JobErrorCode};
use tokio::sync::watch;

use super::lane::Pending;
use super::session::SessionFiles;
use super::transfer::{Body, Stage, Transfer, Why, not_wanted, turn};
use super::{step_error, unexpected};
use crate::api::{ApiError, Code};

/// How long a part's client may send nothing.
pub(super) const BODY_IDLE: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(super) struct Push {
    if_exists: IfExists,
    /// Each file's parts, from its first.
    parts: Mutex<HashMap<u32, Arc<Parts>>>,
    /// The folders made, or found there.
    made: tokio::sync::Mutex<HashSet<String>>,
}

/// Whose turn it is among a file's parts.
#[derive(Debug)]
pub(super) struct Parts {
    /// Held by the part being written.
    pub(super) turn: Arc<tokio::sync::Mutex<()>>,
    /// The next byte wanted.
    pub(super) at: watch::Sender<u64>,
}

impl Parts {
    pub(super) fn new(at: u64) -> Self {
        Self {
            turn: Arc::default(),
            at: watch::Sender::new(at),
        }
    }
}

impl Push {
    pub(super) fn new(if_exists: IfExists) -> Self {
        Self {
            if_exists,
            parts: Mutex::default(),
            made: tokio::sync::Mutex::default(),
        }
    }

    fn parts(&self, index: u32, at: u64) -> Arc<Parts> {
        let mut parts = self.parts.lock().unwrap_or_else(|e| e.into_inner());
        parts
            .entry(index)
            .or_insert_with(|| Arc::new(Parts::new(at)))
            .clone()
    }
}

/// `name` in `folder`, which is the account's own without one.
pub(super) fn join(folder: Option<&str>, name: &str) -> String {
    match folder {
        None => name.to_owned(),
        Some(f) if f.ends_with('/') => format!("{f}{name}"),
        Some(f) => format!("{f}/{name}"),
    }
}

impl Transfer {
    fn push(&self) -> &Push {
        match &self.body {
            Body::Push(push) => push,
            _ => unreachable!("only a pushed upload's parts come here"),
        }
    }

    fn target_path(&self, name: &str) -> String {
        let folder = self.folder.lock().unwrap_or_else(|e| e.into_inner());
        join(folder.as_deref(), name)
    }

    /// Makes `path` and its parents on the target, once.
    async fn make_folder(&self, path: &str) -> Result<(), salsa_ipc::JobError> {
        let mut made = self.push().made.lock().await;
        if made.contains(path) {
            return Ok(());
        }
        let step = FileStep::MakeFolder { path: path.into() };
        self.lane.step(0, step).await?;
        made.insert(path.to_owned());
        Ok(())
    }

    /// Makes the upload's folders, each its own file in the list, one after another.
    pub(super) async fn make_folders(self: Arc<Self>, files: Arc<SessionFiles>) {
        let folders: Vec<(u32, String)> = (self.standing().files.iter().enumerate())
            .filter(|(_, f)| f.folder)
            .map(|(i, f)| (i as u32, f.name.clone()))
            .collect();
        for (i, name) in folders {
            if self.stop.is_cancelled() {
                return;
            }
            match self.make_folder(&self.target_path(&name)).await {
                Ok(()) => self.file_ended(&files, i, Stage::Done, (None, None)),
                Err(e) => self.file_ended(&files, i, Stage::Failed, (None, Some(Why::of(&e)))),
            }
        }
    }

    /// Opens file `index` on the target, if it isn't open; a place among the files going comes
    /// first. A file that can't be opened has failed.
    pub(super) async fn open(
        &self,
        files: &Arc<SessionFiles>,
        index: u32,
    ) -> Result<u64, ApiError> {
        let placed = self.standing().places.contains_key(&index);
        if !placed {
            let place = files.room().await?;
            self.standing().places.insert(index, place);
        }
        let (name, size, modified_at) = {
            let s = self.standing();
            if let Some(number) = s.open.get(&index) {
                return Ok(*number);
            }
            let f = &s.files[index as usize];
            (f.name.clone(), f.size.unwrap_or_default(), f.modified)
        };
        let if_exists = self.push().if_exists;
        let asked = self.target_path(&name);
        if let Some(held) = files.held(&asked, (size, modified_at, if_exists)).await {
            self.opened(files, index, (held.transfer, held.path), held.offset);
            return Ok(held.transfer);
        }
        let number = self.lane.number();
        // Before the step, so that an end meanwhile cancels it.
        self.standing().open.insert(index, number);
        let result = async {
            if let Some((folders, _)) = name.rsplit_once('/') {
                self.make_folder(&self.target_path(folders)).await?;
            }
            let put = FileStep::Put {
                path: asked,
                size,
                if_exists,
                modified_at,
            };
            self.lane.step(number, put).await
        };
        match result.await {
            Ok(FileAnswer::Opened { path, .. }) => {
                if self.stop.is_cancelled() {
                    self.lane.cancel(number).await;
                    return Err(not_wanted("the transfer has ended"));
                }
                self.opened(files, index, (number, path), 0);
                Ok(number)
            }
            Ok(other) => Err(self.fail(files, index, unexpected(&other)).await),
            Err(e) => {
                let why = Why::of(&e);
                self.file_ended(files, index, Stage::Failed, (None, Some(why)));
                Err(step_error(e))
            }
        }
    }

    fn opened(&self, files: &SessionFiles, i: u32, (number, path): (u64, String), at: u64) {
        let name = self.change(files, |s| {
            s.open.insert(i, number);
            s.touched = tokio::time::Instant::now();
            s.bytes += at;
            let f = &mut s.files[i as usize];
            f.stage = Stage::Going;
            f.offset = at;
            f.until = f.size.unwrap_or_default();
            f.path = Some(path.clone());
            f.name.clone()
        });
        self.push().parts(i, at).at.send_replace(at);
        // Where the folder asked for is.
        if let Some(folder) = path.strip_suffix(&name) {
            let folder = match folder.trim_end_matches('/') {
                "" => "/",
                f => f,
            };
            *self.folder.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder.into());
        }
    }

    /// Fails file `index` and stops it on the target.
    async fn fail(&self, files: &Arc<SessionFiles>, index: u32, e: ApiError) -> ApiError {
        let open = self.standing().open.get(&index).copied();
        let why = match e.code {
            Code::TargetUnavailable => Why::unavailable(),
            _ => Why::new("failed", e.message.clone()),
        };
        self.file_ended(files, index, Stage::Failed, (None, Some(why)));
        if let Some(number) = open {
            self.lane.cancel(number).await;
        }
        e
    }

    /// Takes a part, once those before it are in. It goes on to its end when its request is dropped:
    /// what came of it is written.
    pub(super) async fn part_pushed(
        self: &Arc<Self>,
        files: &Arc<SessionFiles>,
        (index, offset, len): (u32, u64, u64),
        body: &mut BodyDataStream,
    ) -> Result<(), ApiError> {
        let at = self.standing().files[index as usize].offset;
        let parts = self.push().parts(index, at);
        turn(&parts.at, &self.stop, offset, self.part_bytes).await?;
        let _turn = parts.turn.clone().lock_owned().await;
        if *parts.at.borrow() != offset {
            return Err(not_wanted("that part came twice"));
        }
        if self.standing().files[index as usize].stage.ended() {
            return Err(not_wanted("the file has ended"));
        }
        let number = self.open(files, index).await?;
        // Opened just now, an earlier edge's upload may be further on.
        if *parts.at.borrow() != offset {
            return Err(not_wanted("the target has more of the file already"));
        }
        let mut window: VecDeque<Pending> = VecDeque::with_capacity(FILE_WINDOW);
        let broken = self
            .write(files, (index, number, len), &parts, body, &mut window)
            .await;
        // Whatever was sent is written, or the file has failed.
        while let Some(pending) = window.pop_front() {
            self.written(files, index, &parts, pending).await?;
        }
        broken?;
        let size = self.standing().files[index as usize].size;
        if Some(offset + len) == size {
            // To its end, also when the server's shutdown drops the part.
            let (t, files) = (self.clone(), files.clone());
            let finish = tokio::spawn(async move { t.finish(&files, index, number).await });
            finish.await.map_err(|e| {
                ApiError::new(Code::Internal, format!("a finish's task ended: {e}"))
            })??;
        }
        Ok(())
    }

    async fn write(
        &self,
        files: &Arc<SessionFiles>,
        (index, number, len): (u32, u64, u64),
        parts: &Parts,
        body: &mut BodyDataStream,
        window: &mut VecDeque<Pending>,
    ) -> Result<(), ApiError> {
        let (mut piece, mut got) = (Vec::with_capacity(FILE_PIECE), 0u64);
        loop {
            let chunk = tokio::select! {
                chunk = tokio::time::timeout(BODY_IDLE, body.next()) => match chunk {
                    Ok(Some(Ok(chunk))) => Some(chunk),
                    _ => None,
                },
                () = self.stop.cancelled() => return Err(not_wanted("the transfer has ended")),
            };
            let end = chunk.is_none();
            let mut rest = &chunk.unwrap_or_default()[..];
            got += rest.len() as u64;
            if got > len {
                return Err(ApiError::invalid(
                    "the part is longer than its Content-Length",
                ));
            }
            while !rest.is_empty() || (end && !piece.is_empty()) {
                let (now, later) = rest.split_at(rest.len().min(FILE_PIECE - piece.len()));
                piece.extend_from_slice(now);
                rest = later;
                if piece.len() < FILE_PIECE && !end {
                    break;
                }
                let data = std::mem::replace(&mut piece, Vec::with_capacity(FILE_PIECE));
                if window.len() == FILE_WINDOW
                    && let Some(first) = window.pop_front()
                {
                    self.written(files, index, parts, first).await?;
                }
                window.push_back(self.lane.start(number, FileStep::Write(data)).await);
            }
            if end {
                break;
            }
        }
        if got < len {
            return Err(ApiError::invalid("the part was broken off"));
        }
        Ok(())
    }

    /// Waits for a piece's answer: the target has every byte below its offset.
    async fn written(
        &self,
        files: &Arc<SessionFiles>,
        index: u32,
        parts: &Parts,
        pending: Pending,
    ) -> Result<(), ApiError> {
        match pending.answer().await {
            Ok(FileAnswer::Written { offset }) => {
                self.change(files, |s| {
                    s.touch();
                    let f = &mut s.files[index as usize];
                    s.bytes += offset.saturating_sub(f.offset);
                    f.offset = offset;
                });
                parts.at.send_replace(offset);
                Ok(())
            }
            Ok(other) => Err(self.fail(files, index, unexpected(&other)).await),
            // Its end, which cancelled it, says more than this answer.
            Err(_) if self.stop.is_cancelled() => Err(not_wanted("the transfer has ended")),
            Err(e) => {
                let why = Why::of(&e);
                let open = self.standing().open.get(&index).copied();
                self.file_ended(files, index, Stage::Failed, (None, Some(why)));
                if let Some(number) = open {
                    self.lane.cancel(number).await;
                }
                Err(step_error(e))
            }
        }
    }

    async fn finish(
        &self,
        files: &Arc<SessionFiles>,
        index: u32,
        number: u64,
    ) -> Result<(), ApiError> {
        {
            let mut s = self.standing();
            if s.files[index as usize].stage.ended() {
                return Err(not_wanted("the file has ended"));
            }
            s.finishing.insert(index);
        }
        match self.lane.step(number, FileStep::Finish).await {
            Ok(FileAnswer::Done { path, sha256, .. }) => {
                self.standing().files[index as usize].path = Some(path);
                let sha256 = sha256.map(|s| salsa_ipc::hex(&s));
                self.file_ended(files, index, Stage::Done, (sha256, None));
                Ok(())
            }
            Ok(other) => Err(self.fail(files, index, unexpected(&other)).await),
            Err(e) => {
                // `Exists`: the name was taken meanwhile.
                let why = if e.code == JobErrorCode::PreconditionFailed {
                    Why::new("changed", e.message.clone())
                } else {
                    Why::of(&e)
                };
                self.file_ended(files, index, Stage::Failed, (None, Some(why)));
                Err(step_error(e))
            }
        }
    }
}
