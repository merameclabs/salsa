//! A person's file transfers in their own terminal session:
//! `session_file_download` (`GET /api/v1/live-sessions/{id}/file?path=…`) and
//! `session_file_upload` (`POST`, the file as the body), over SFTP on the session's own SSH
//! connection, as its account (the adapter's `files`).
//!
//! - **The checks,** in order, each answering the first failure: the path (`path`, 1 to
//!   [`MAX_PATH`] bytes, no NUL); the session (404 unless it is one of the caller's own terminal
//!   sessions, open); the target, which the caller must still be allowed to use (404), and its
//!   `files` setting (403); an upload's `Content-Length` (required, at most `[files] max_bytes`:
//!   413); then at most [`MAX_TRANSFERS`] at once in a session (503 `busy`). The last three are
//!   audited as refused.
//! - **A refused or failed upload** is answered once its body has been read to its end
//!   ([`drain`]): a browser that is still sending when the connection closes loses the answer.
//! - **A download** answers the file's size as `Content-Length` once the target opened it, then
//!   streams it a piece at a time ([`salsa_ipc::FILE_PIECE`]); a file over `[files] max_bytes`
//!   is refused before a byte is sent (413). A dropped connection (the person's Cancel) cancels
//!   it on the target.
//! - **An upload** goes to a temporary file beside the path, renamed over it once whole: an
//!   upload that is cancelled, broken off or fails leaves nothing. A cancel waits until the
//!   target has removed it.
//! - **The server's shutdown** stops the transfers going (failed, `shutdown`), each cancelled on
//!   the target before the connections close.
//! - **Every transfer is audited** at its end as `file.transferred` by the caller, with the
//!   session as its subject: its direction, path, bytes, outcome and reason. The adapter puts a
//!   `file` mark in the session's recording.
//!
//! Every other way a session's files go, and files of any size in parts, is [`session`]'s.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use salsa_control::Principal;
use salsa_control::inventory::{Files, Target};
use salsa_ipc::{FILE_PIECE, FileAnswer, FileSource, FileStep, FileWay, IfExists, JobError};
use serde_json::json;
use tokio::sync::OwnedSemaphorePermit;

use self::session::{Kind, SessionFiles};
use crate::AppState;
use crate::api::{ApiError, Code};
use crate::app_api::{self, query_error, query_params};

pub(crate) mod api;
mod download;
pub(crate) mod lane;
pub(crate) mod link;
mod pull;
mod push;
pub(crate) mod session;
mod transfer;
mod zip;

/// The most of a refused upload's body that is read for its client to hear why.
const MAX_DRAIN: u64 = 1024 * 1024 * 1024;
/// The most files moving at once in one session.
pub(crate) const MAX_TRANSFERS: usize = 4;
/// The longest `path`, in bytes.
pub(crate) const MAX_PATH: usize = 4096;
/// How long a transfer's cancel waits for the target to stop it.
pub(crate) const CANCEL_WAIT: Duration = Duration::from_secs(5);
/// How long a refused upload's client may be silent before the rest of its body is given up on.
const DRAIN_IDLE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Upload,
    Download,
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
        }
    }

    fn op(self) -> &'static str {
        match self {
            Self::Upload => "session_file_upload",
            Self::Download => "session_file_download",
        }
    }
}

/// A transfer that passed the checks: where it goes, and its place among the session's.
struct Admitted {
    files: Arc<SessionFiles>,
    transfer: u64,
    _room: OwnedSemaphorePermit,
}

/// What a transfer's audit entry says of it.
struct Ending {
    path: String,
    bytes: u64,
    outcome: &'static str,
    reason: Option<String>,
    sha256: Option<String>,
}

/// The query's `path`.
fn path_of(uri: &Uri, direction: Direction) -> Result<String, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, direction.op(), &["path"], &mut errors);
    let path = params
        .into_iter()
        .find(|(n, _)| *n == "path")
        .map(|(_, v)| v);
    match &path {
        _ if !errors.is_empty() => {}
        None => errors.push(query_error("path", "is required")),
        Some(p) if p.is_empty() || p.len() > MAX_PATH => errors.push(query_error(
            "path",
            format!("must be 1 to {MAX_PATH} bytes"),
        )),
        Some(p) if p.contains('\0') => errors.push(query_error("path", "has a NUL")),
        Some(_) => {}
    }
    if errors.is_empty() {
        Ok(path.unwrap_or_default())
    } else {
        Err(ApiError::fields(errors))
    }
}

/// Whether the target's setting `files` allows `direction`.
pub(crate) fn allows(files: Files, direction: Direction) -> bool {
    match direction {
        Direction::Upload => files.uploads(),
        Direction::Download => files.downloads(),
    }
}

/// Why `direction` by `way` isn't allowed on `target`, or `None` when it is. What goes over `via`,
/// the ssh target that moves the files of its folders, its own setting must allow too.
fn forbidden(
    target: &Target,
    via: Option<&Target>,
    way: FileWay,
    direction: Direction,
) -> Option<String> {
    if !allows(target.files, direction) {
        return Some(refused_by_setting(&target.name, target.files, direction));
    }
    let via = via.filter(|via| way == FileWay::Folder && !allows(via.files, direction))?;
    let why = refused_by_setting(&via.name, via.files, direction);
    Some(format!(
        "{why}, and the files of {} go over it",
        target.name
    ))
}

/// A refusal at the checks, audited: `reason` is the audit entry's, `bytes` what was asked for.
fn refuse(
    files: &SessionFiles,
    (direction, way): (Direction, Option<FileWay>),
    (path, bytes): (&str, u64),
    reason: &str,
    error: ApiError,
) -> ApiError {
    let end = Ending {
        path: path.to_owned(),
        bytes,
        outcome: "refused",
        reason: Some(reason.to_owned()),
        sha256: None,
    };
    files.audit((direction, way), end);
    error
}

/// Why the target's `files` setting refuses `direction`.
fn refused_by_setting(name: &str, files: Files, direction: Direction) -> String {
    match (files, direction) {
        (Files::Off, _) => format!("file transfers on {name} are off"),
        (_, Direction::Upload) => {
            format!("uploads to {name} are off: it allows downloads alone")
        }
        (_, Direction::Download) => {
            format!("downloads from {name} are off: it allows uploads alone")
        }
    }
}

/// The checks before a transfer, in the module's order; `size` is an upload's.
async fn admit(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    path: &str,
    direction: Direction,
    size: Option<Result<u64, (ApiError, u64)>>,
) -> Result<Admitted, ApiError> {
    let missing = || {
        ApiError::new(
            Code::NotFound,
            "no open terminal session of yours has that id",
        )
    };
    let session = app_api::percent_decode(raw).ok_or_else(missing)?;
    let hub = crate::hub::lookup_owned(&state.sessions, &session, principal)
        .filter(|h| !h.is_closed())
        .ok_or_else(missing)?;
    let files = (hub.files.clone())
        .filter(|f| f.whose.kind == Kind::Terminal)
        .ok_or_else(missing)?;
    let (who, name) = (principal.clone(), hub.info.target.clone());
    let target = state
        .db
        .run(move |s| s.usable_target(&who, &name))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(missing)?;
    if !allows(target.files, direction) {
        let message = refused_by_setting(&target.name, target.files, direction);
        let error = ApiError::new(Code::Forbidden, message);
        return Err(refuse(
            &files,
            (direction, None),
            (path, 0),
            "forbidden",
            error,
        ));
    }
    let bytes = match size {
        None => 0,
        Some(Ok(size)) => size,
        Some(Err((error, asked))) if error.code == Code::TooLarge => {
            return Err(refuse(
                &files,
                (direction, None),
                (path, asked),
                "too_large",
                error,
            ));
        }
        Some(Err((error, _))) => return Err(error),
    };
    let Some(room) = files.try_room() else {
        let error = ApiError::new(
            Code::Busy,
            format!(
                "{MAX_TRANSFERS} files are moving in this session already; wait for one to end"
            ),
        );
        return Err(refuse(
            &files,
            (direction, None),
            (path, bytes),
            "busy",
            error,
        ));
    };
    Ok(Admitted {
        transfer: files.own.number(),
        files,
        _room: room,
    })
}

/// The API error for the adapter's.
fn step_error(e: JobError) -> ApiError {
    let mut error = crate::agent::job_error(e.code, e.message);
    // An oversized file is a payload too large, as an upload's is.
    if error.code == Code::OutOfBounds {
        error.code = Code::TooLarge;
    }
    error
}

fn unexpected(answer: &FileAnswer) -> ApiError {
    ApiError::new(
        Code::Internal,
        format!("the adapter answered a transfer's step with {answer:?}"),
    )
}

/// `session_file_download`.
pub(crate) async fn download(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let direction = Direction::Download;
    let path = path_of(uri, direction)?;
    let a = admit(state, principal, raw, &path, direction, None).await?;
    let mut g = Going::new(state, a, direction, path);
    let get = FileStep::Get {
        from: FileSource::Path(g.path.clone()),
        offset: 0,
        max: state.config.targets.files.max_bytes,
    };
    let size = match g.step(get).await {
        Ok(FileAnswer::Opened {
            path,
            size: Some(size),
            ..
        }) => {
            g.path = path;
            size
        }
        Ok(other) => return Err(g.fail(unexpected(&other), "failed", true).await),
        Err(e) => return Err(g.fail(e, "failed", false).await),
    };
    let name = g.path.rsplit('/').next().unwrap_or("file").to_owned();
    let stream = futures_util::stream::unfold(Some((g, size)), |state| async move {
        let (mut g, size) = state?;
        match g.next_piece(size).await {
            Ok(Some(data)) => Some((Ok(data), Some((g, size)))),
            Ok(None) => None,
            Err(e) => Some((Err(std::io::Error::other(e.message)), None)),
        }
    });
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(CONTENT_LENGTH, HeaderValue::from(size));
    if let Ok(v) = HeaderValue::from_str(&disposition(&name)) {
        headers.insert(CONTENT_DISPOSITION, v);
    }
    Ok((StatusCode::OK, headers, Body::from_stream(stream)).into_response())
}

/// `attachment`, with the file's name as RFC 6266 has it: an ASCII fallback and its UTF-8.
fn disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

/// A transfer on its way, from its first step: its end is audited once, and one dropped before
/// it (the person's Cancel, a broken connection, at any step) is cancelled on the target.
struct Going {
    state: AppState,
    a: Admitted,
    direction: Direction,
    /// As asked, then absolute once the target opened it.
    path: String,
    /// The bytes moved so far.
    bytes: u64,
    ended: bool,
}

impl Going {
    fn new(state: &AppState, a: Admitted, direction: Direction, path: String) -> Self {
        Self {
            state: state.clone(),
            a,
            direction,
            path,
            bytes: 0,
            ended: false,
        }
    }

    /// A step's answer, or the error that ends the transfer.
    async fn step(&self, step: FileStep) -> Result<FileAnswer, ApiError> {
        let own = &self.a.files.own;
        match own.step(self.a.transfer, step).await {
            Err(_) if self.state.shutdown.is_cancelled() => Err(shutting_down()),
            Err(_) if own.is_closed() => Err(ApiError::new(
                Code::NotFound,
                "the session ended during the transfer",
            )),
            Err(e) => Err(step_error(e)),
            Ok(answer) => Ok(answer),
        }
    }

    /// Ends the transfer as `outcome` (`failed`, with `e`'s code as the reason, or `cancelled`)
    /// and answers `e`; with `cancel`, stops it on the target first, where it may still be open.
    /// The cancel waits, at most [`CANCEL_WAIT`], until the target has stopped it.
    async fn fail(&mut self, e: ApiError, outcome: &'static str, cancel: bool) -> ApiError {
        let reason = match outcome {
            "failed" if self.state.shutdown.is_cancelled() => Some("shutdown".to_owned()),
            "failed" => Some(e.code.as_str().to_owned()),
            _ => None,
        };
        self.end(outcome, reason, None);
        if cancel {
            self.a.files.own.cancel(self.a.transfer).await;
        }
        e
    }

    /// A download's next piece; `None` once the file is whole and audited. The last piece
    /// finishes the transfer before it is answered: a body of its `Content-Length` isn't read past
    /// its last byte, so nothing would ask for the end after it.
    async fn next_piece(&mut self, size: u64) -> Result<Option<Vec<u8>>, ApiError> {
        if self.ended {
            return Ok(None);
        }
        let result = async {
            if self.state.shutdown.is_cancelled() {
                return Err(shutting_down());
            }
            let data = if self.bytes < size {
                match self.step(FileStep::Read).await? {
                    FileAnswer::Data(data) if data.is_empty() => {
                        return Err(ApiError::new(
                            Code::PreconditionFailed,
                            format!("{} shrank as it was read", self.path),
                        ));
                    }
                    FileAnswer::Data(data) => data,
                    other => return Err(unexpected(&other)),
                }
            } else {
                Vec::new()
            };
            self.bytes += data.len() as u64;
            if self.bytes > size {
                return Err(ApiError::new(
                    Code::PreconditionFailed,
                    format!("{} grew as it was read", self.path),
                ));
            }
            if self.bytes < size {
                return Ok((data, None));
            }
            match self.step(FileStep::Finish).await? {
                FileAnswer::Done { sha256, .. } => Ok((data, Some(sha256))),
                other => Err(unexpected(&other)),
            }
        }
        .await;
        match result {
            Ok((data, None)) => Ok(Some(data)),
            Ok((data, Some(sha256))) => {
                self.end("done", None, sha256.map(|s| salsa_ipc::hex(&s)));
                Ok((!data.is_empty()).then_some(data))
            }
            Err(e) => Err(self.fail(e, "failed", true).await),
        }
    }

    fn end(&mut self, outcome: &'static str, reason: Option<String>, sha256: Option<String>) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        let end = Ending {
            path: self.path.clone(),
            bytes: self.bytes,
            outcome,
            reason,
            sha256,
        };
        self.a.files.audit((self.direction, None), end);
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.end("cancelled", None, None);
        let (own, transfer) = (self.a.files.own.clone(), self.a.transfer);
        tokio::spawn(async move { own.cancel(transfer).await });
    }
}

/// `session_file_upload`: the body is the file. An upload refused or failed before its body's
/// end is answered once the rest of the body has been read ([`drain`]).
pub(crate) async fn upload(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let mut body = body.into_data_stream();
    let answer = upload_from(state, principal, raw, uri, headers, &mut body).await;
    if answer.is_err() {
        drain(state, headers, &mut body).await;
    }
    answer
}

/// Reads what is left of a refused or failed upload's body, and drops it, so that the answer
/// reaches the browser: over HTTP/1.1 a server that answers and closes a connection with a body
/// still coming resets it, and the browser then loses the answer (and sends the request again).
/// Not for a body over [`MAX_DRAIN`], nor at shutdown, nor from a client silent for [`DRAIN_IDLE`].
async fn drain(state: &AppState, headers: &HeaderMap, body: &mut axum::body::BodyDataStream) {
    if upload_size(headers, Some(MAX_DRAIN)).is_err() {
        return;
    }
    let mut read = 0u64;
    loop {
        let next = tokio::select! {
            next = tokio::time::timeout(DRAIN_IDLE, body.next()) => next,
            () = state.shutdown.cancelled() => return,
        };
        match next {
            Ok(Some(Ok(chunk))) => {
                read += chunk.len() as u64;
                if read > MAX_DRAIN {
                    return;
                }
            }
            Ok(Some(Err(_)) | None) | Err(_) => return,
        }
    }
}

async fn upload_from(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &mut axum::body::BodyDataStream,
) -> Result<Response, ApiError> {
    let direction = Direction::Upload;
    let path = path_of(uri, direction)?;
    let size = upload_size(headers, state.config.targets.files.max_bytes);
    let a = admit(state, principal, raw, &path, direction, Some(size.clone())).await?;
    let size = size.map_err(|(e, _)| e)?;
    let mut g = Going::new(state, a, direction, path);
    let put = FileStep::Put {
        path: g.path.clone(),
        size,
        if_exists: IfExists::Replace,
        modified_at: None,
    };
    let replaces = match g.step(put).await {
        Ok(FileAnswer::Opened { path, replaces, .. }) => {
            g.path = path;
            replaces
        }
        Ok(other) => return Err(g.fail(unexpected(&other), "failed", true).await),
        Err(e) => return Err(g.fail(e, "failed", false).await),
    };
    let mut piece: Vec<u8> = Vec::with_capacity(FILE_PIECE);
    let mut cancelled = false;
    // A dropped request (a connection broken off) ends this future: `g` cancels it then, and
    // audits that.
    let sent_all: Result<(), ApiError> = async {
        loop {
            let next = tokio::select! {
                next = body.next() => next,
                () = state.shutdown.cancelled() => return Err(shutting_down()),
            };
            let chunk = match next {
                Some(Ok(chunk)) => Some(chunk),
                Some(Err(_)) => {
                    cancelled = true;
                    return Err(ApiError::new(
                        Code::InvalidRequest,
                        "the upload was broken off",
                    ));
                }
                None => None,
            };
            if let Some(chunk) = &chunk {
                if g.bytes + (piece.len() + chunk.len()) as u64 > size {
                    return Err(ApiError::new(
                        Code::InvalidRequest,
                        format!("the body is longer than its Content-Length, {size}"),
                    ));
                }
                piece.extend_from_slice(chunk);
            }
            while piece.len() >= FILE_PIECE || (chunk.is_none() && !piece.is_empty()) {
                let rest = piece.split_off(piece.len().min(FILE_PIECE));
                let data = std::mem::replace(&mut piece, rest);
                let n = data.len() as u64;
                match g.step(FileStep::Write(data)).await? {
                    FileAnswer::Written { .. } => g.bytes += n,
                    other => return Err(unexpected(&other)),
                }
            }
            if chunk.is_none() {
                break;
            }
        }
        if g.bytes != size {
            cancelled = true;
            return Err(ApiError::new(
                Code::InvalidRequest,
                format!(
                    "the body is {} bytes, not its Content-Length, {size}",
                    g.bytes
                ),
            ));
        }
        Ok(())
    }
    .await;
    if let Err(e) = sent_all {
        let outcome = if cancelled { "cancelled" } else { "failed" };
        return Err(g.fail(e, outcome, true).await);
    }
    match g.step(FileStep::Finish).await {
        Ok(FileAnswer::Done { size, sha256, .. }) => {
            let sha256 = sha256.map(|s| salsa_ipc::hex(&s));
            g.bytes = size;
            g.end("done", None, sha256.clone());
            let answer =
                json!({"path": g.path, "size": size, "sha256": sha256, "replaced": replaces});
            Ok(axum::Json(answer).into_response())
        }
        Ok(other) => Err(g.fail(unexpected(&other), "failed", true).await),
        Err(e) => Err(g.fail(e, "failed", false).await),
    }
}

/// A transfer stopped by the server's shutdown: audited as failed, with the reason `shutdown`.
fn shutting_down() -> ApiError {
    ApiError::new(
        Code::TargetUnavailable,
        "the server is shutting down: the transfer stopped",
    )
}

fn too_large(size: u64, max: u64) -> ApiError {
    ApiError::new(
        Code::TooLarge,
        format!("the file is {size} bytes; this server moves files of at most {max}"),
    )
}

/// An upload's size: its `Content-Length`, required, at most `max` if there is one; refused with
/// the size it says (0 when it says none).
fn upload_size(headers: &HeaderMap, max: Option<u64>) -> Result<u64, (ApiError, u64)> {
    let Some(value) = headers.get(CONTENT_LENGTH) else {
        let error = ApiError::new(Code::InvalidRequest, "an upload needs its Content-Length");
        return Err((error, 0));
    };
    let Some(size) = value.to_str().ok().and_then(|v| v.parse::<u64>().ok()) else {
        let error = ApiError::new(Code::InvalidRequest, "Content-Length isn't a number");
        return Err((error, 0));
    };
    if let Some(max) = max.filter(|m| size > *m) {
        return Err((too_large(size, max), size));
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_setting_allows_its_directions() {
        for (files, up, down) in [
            (Files::Both, true, true),
            (Files::Upload, true, false),
            (Files::Download, false, true),
            (Files::Off, false, false),
        ] {
            assert_eq!(allows(files, Direction::Upload), up, "{files:?}");
            assert_eq!(allows(files, Direction::Download), down, "{files:?}");
            assert_eq!(Files::from_mode(files.mode()), Some(files));
        }
        assert_eq!(Files::from_mode("Off"), None);
        assert_eq!(Files::default(), Files::Both);
    }

    #[test]
    fn files_upload_size_is_its_content_length_at_most_the_servers_limit() {
        let with = |v: &str, max| {
            let mut h = HeaderMap::new();
            h.insert(CONTENT_LENGTH, HeaderValue::from_str(v).unwrap());
            upload_size(&h, max)
        };
        assert_eq!(with("0", None).unwrap(), 0);
        assert_eq!(with("1099511627776", None).unwrap(), 1 << 40);
        assert_eq!(with("1024", Some(1024)).unwrap(), 1024);
        let (over, asked) = with("1025", Some(1024)).unwrap_err();
        assert_eq!((over.code, asked), (Code::TooLarge, 1025));
        assert_eq!(with("-1", None).unwrap_err().0.code, Code::InvalidRequest);
        assert_eq!(
            upload_size(&HeaderMap::new(), None).unwrap_err().0.code,
            Code::InvalidRequest
        );
    }

    #[test]
    fn files_download_names_the_file_for_the_browser() {
        assert_eq!(
            disposition("a b\"ü.txt"),
            "attachment; filename=\"a_b__.txt\"; filename*=UTF-8''a%20b%22%C3%BC.txt"
        );
    }
}
