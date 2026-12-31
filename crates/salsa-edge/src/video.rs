//! A desktop recording's video: the contract's `recording_video`, `GET
//! /api/v1/recordings/{id}/video`, an MP4 that auditors play by default (`design/security.md`
//! §8), and that any player seeks by range requests.
//!
//! - **Access** is `recording_records`' ([`crate::recording::access`]), and only a desktop
//!   recording has a video (400 otherwise). A playback grant reaches it not.
//! - **Made once,** the first time it is asked for, under a lock per recording: the recording is
//!   verified whole and against its anchors ([`crate::records::pass1`]; 409 `recording_invalid`
//!   when it fails). Then its records are read again, verified as they are read
//!   ([`crate::records::pass2`]):
//! - **From its audit track** (`[recording] audit_track`, `docs/design/display-and-media.md`
//!   §7.5) when it has a whole one: the video that `salsa frame` encoded while the session ran is
//!   muxed as it is read ([`from_audit_track`]), at once. A recording without one is found out
//!   within seconds of its first picture, and one whose track isn't whole where it breaks; then
//!   the video is replayed, as below.
//! - **By a replay** otherwise: its records go to a fresh `salsa replay` that the supervisor
//!   starts: a batch
//!   `salsa frame` in its sandbox, which decodes the display stream again and encodes the video.
//!   The edge parses nothing of what it decodes: it muxes what the replay sends
//!   ([`salsa_rec::mp4::from_replay`]) into `<state>/video/.ID.mp4.tmp`, and renames it to
//!   `ID.mp4` once the replay has exited 0. A replay that fails is the server's failure, not the
//!   recording's: 500 `internal`, with how it ended, and it leaves nothing, so the next request
//!   tries again. A recording that changes while it is read again is 409 `recording_invalid`.
//! - **A live recording's** video is made of what is recorded so far. One playback's ranges must
//!   come from one file, or the player joins two different videos and fails part-way,
//!   so a request that names its `playback` keeps the video made at that playback's
//!   first request, for the requests that name it again ([`Kept`]): until none has for
//!   [`PLAYBACK_GAP`], and at most [`KEPT_MAX`] of them, the least recently asked for going first.
//!   A request that names none is made again, and the file removed once it is sent. A recording
//!   that has ended has one video, and `playback` changes nothing; a playback that began while it
//!   was live goes on with its own.
//! - **Served** with ranges (206; a range past its end is 400), as `video/mp4`.
//! - **Every playback is audited:** a request from the first byte (no range, or one from byte 0)
//!   appends `recording.played` with the format `mp4`, and so does any range when the same
//!   principal was served none of this video for [`PLAYBACK_GAP`] ([`playback`]); the ranges a
//!   player asks for as it seeks, within one playback, don't.

use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::body::{Body, Bytes};
use axum::http::header::{CACHE_CONTROL, IF_RANGE, RANGE};
use axum::http::{HeaderMap, HeaderValue, Request};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use tokio::sync::mpsc;
use tower::ServiceExt as _;

use crate::AppState;
use crate::api::{ApiError, Code, FieldError};
use crate::recording::{Access, is_live, open_key};
use crate::records::{Failed, Plan, QUEUE_SEGMENTS, pass1, pass2, unreadable};

/// The videos' directory, under the state directory.
pub(crate) const VIDEO_DIR: &str = "video";

/// The videos' path.
pub fn video_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(VIDEO_DIR)
}

/// Makes `<state>/video/` (0700) when it is missing.
pub(crate) fn prepare(state_dir: &Path) -> Result<PathBuf> {
    crate::recording::prepare_private(video_dir(state_dir))
}

/// Removes what a server stopped while it made or sent a video left in `<state>/video/`: every
/// `.*.tmp`, and every live recording's video (`ID.live-*.mp4`).
pub(crate) fn sweep(state_dir: &Path) -> Result<()> {
    let dir = video_dir(state_dir);
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with('.') && name.ends_with(".tmp")) || name.contains(".live-") {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// The lock each recording's video is made under.
static MAKING: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

/// Names a live recording's videos apart.
static LIVE: AtomicU64 = AtomicU64::new(0);

/// A player's ranges this long after the last one are a playback of their own.
pub(crate) const PLAYBACK_GAP: Duration = Duration::from_secs(10 * 60);

/// When each (principal, recording) was last served a range.
static SERVED: LazyLock<Mutex<HashMap<(String, String), Instant>>> = LazyLock::new(Mutex::default);

/// Whether `name` is a playback's name: 1 to 64 ASCII letters, digits, `-` and `_`.
pub(crate) fn playback_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The most live recordings' videos kept for their playbacks at once.
pub(crate) const KEPT_MAX: usize = 16;

/// A playback of a live recording's video: (principal, recording, the playback's name).
pub(crate) type PlaybackKey = (String, String, String);

/// The live recordings' videos kept for their playbacks: each one's file, and when it was last
/// asked for. See the module's docs.
#[derive(Default)]
pub(crate) struct Kept(HashMap<PlaybackKey, (PathBuf, Instant)>);

impl Kept {
    /// The file kept for `key`, now asked for again at `now`. What it lets go of (gone for
    /// [`PLAYBACK_GAP`]) goes in `gone`, for the caller to remove.
    pub(crate) fn get(
        &mut self,
        key: &PlaybackKey,
        now: Instant,
        gone: &mut Vec<PathBuf>,
    ) -> Option<PathBuf> {
        self.expire(now, gone);
        let (path, at) = self.0.get_mut(key)?;
        *at = now;
        Some(path.clone())
    }

    /// Keeps `path` for `key` from `now`. What it lets go of (gone for [`PLAYBACK_GAP`], or the
    /// least recently asked for past [`KEPT_MAX`]) goes in `gone`, for the caller to remove.
    pub(crate) fn keep(
        &mut self,
        key: PlaybackKey,
        path: PathBuf,
        now: Instant,
        gone: &mut Vec<PathBuf>,
    ) {
        self.expire(now, gone);
        if let Some((old, _)) = self.0.insert(key, (path, now)) {
            gone.push(old);
        }
        while self.0.len() > KEPT_MAX {
            let Some(oldest) = self
                .0
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((path, _)) = self.0.remove(&oldest) {
                gone.push(path);
            }
        }
    }

    fn expire(&mut self, now: Instant, gone: &mut Vec<PathBuf>) {
        self.0.retain(|_, (path, at)| {
            let keep = now.saturating_duration_since(*at) < PLAYBACK_GAP;
            if !keep {
                gone.push(path.clone());
            }
            keep
        });
    }
}

/// This server's [`Kept`].
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

/// [`Kept::get`] on this server's, removing what it lets go of.
fn kept(key: &PlaybackKey) -> Option<PathBuf> {
    let mut gone = Vec::new();
    let path = KEPT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key, Instant::now(), &mut gone);
    for path in gone {
        let _ = std::fs::remove_file(path);
    }
    path
}

/// [`Kept::keep`] on this server's, removing what it lets go of.
fn keep(key: PlaybackKey, path: PathBuf) {
    let mut gone = Vec::new();
    KEPT.lock()
        .unwrap_or_else(|e| e.into_inner())
        .keep(key, path, Instant::now(), &mut gone);
    for path in gone {
        let _ = std::fs::remove_file(path);
    }
}

/// Whether a request for `recording`'s video by `principal` at `now` is a playback, which is
/// audited: one from the first byte (`first`), or any range when the last one this principal was
/// served of it is [`PLAYBACK_GAP`] old, or none was. So a range that skips the first byte is
/// audited too, and a player's seeks within one playback aren't.
pub(crate) fn playback(principal: &str, recording: &str, first: bool, now: Instant) -> bool {
    let mut served = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    served.retain(|_, at| now.saturating_duration_since(*at) < PLAYBACK_GAP);
    let last = served.insert((principal.to_owned(), recording.to_owned()), now);
    first || last.is_none()
}

/// `recording_video` for the recording `access` reached. See the module's docs.
pub(crate) async fn serve(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: Access,
    playback: Option<&str>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    if !access.is(salsa_rec::DESKTOP_KIND) {
        return Err(ApiError::fields(vec![FieldError {
            place: "path",
            name: "id".into(),
            detail: "only a desktop recording has a video".into(),
        }]));
    }
    let key = playback.map(|p| (principal.id().to_owned(), id.to_owned(), p.to_owned()));
    // A playback's ranges from the video kept for it, at once, while another is being made.
    let (path, remove) = match key.as_ref().and_then(kept) {
        Some(path) => (path, false),
        None => made(state, id, &access, key).await?,
    };
    let first = headers.get(RANGE).is_none_or(|range| {
        range.to_str().is_ok_and(|r| {
            r.trim()
                .strip_prefix("bytes=")
                .is_some_and(|r| r.starts_with("0-"))
        })
    });
    if self::playback(principal.id(), id, first, Instant::now()) {
        tracing::info!(recording = %id, principal = %principal.id(), format = "mp4", "recording played");
        state.audit.played(id, principal.id(), "mp4");
    }
    let mut request = Request::builder().uri("/");
    for name in [RANGE, IF_RANGE] {
        if let Some(value) = headers.get(&name) {
            request = request.header(name, value);
        }
    }
    let request = request
        .body(Body::empty())
        .map_err(|e| ApiError::new(Code::Internal, e.to_string()))?;
    let served = tower_http::services::ServeFile::new(&path)
        .oneshot(request)
        .await;
    if remove {
        // Sent from the open file; the name goes now.
        let _ = std::fs::remove_file(&path);
    }
    let served = served.map_err(|e| ApiError::new(Code::Internal, e.to_string()))?;
    if served.status() == axum::http::StatusCode::NOT_FOUND {
        return Err(ApiError::new(
            Code::Internal,
            "the video went before it was sent",
        ));
    }
    if served.status() == axum::http::StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(ApiError::new(
            Code::InvalidRequest,
            "the range starts past the video's end",
        ));
    }
    let mut response = served.map(Body::new);
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    Ok(response.into_response())
}

/// The video of the recording `access` reached, made unless it has been, and whether it is to be
/// removed once sent: a live recording's that no playback keeps.
async fn made(
    state: &AppState,
    id: &str,
    access: &Access,
    key: Option<PlaybackKey>,
) -> Result<(PathBuf, bool), ApiError> {
    let dir = video_dir(&state.config.state_dir);
    let lock = {
        let mut making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        making.entry(id.to_owned()).or_default().clone()
    };
    // Made under the lock, in a task of its own: a request that goes away (a player that gives up
    // waiting) doesn't stop it half-way, and the next one finds it made, or waits for it.
    let making = lock.lock_owned().await;
    // Another request of the same playback may have made it meanwhile.
    if let Some(path) = key.as_ref().and_then(kept) {
        return Ok((path, false));
    }
    let live = is_live(state, id);
    let path = if live {
        let n = LIVE.fetch_add(1, Ordering::Relaxed);
        dir.join(format!("{id}.live-{}-{n}.mp4", std::process::id()))
    } else {
        dir.join(format!("{id}.mp4"))
    };
    let exists = !live && {
        let path = path.clone();
        tokio::task::spawn_blocking(move || path.exists())
            .await
            .unwrap_or(false)
    };
    if !exists {
        let (state, id, dir, path) = (state.clone(), id.to_owned(), dir.clone(), path.clone());
        let access = access.clone();
        tokio::spawn(async move {
            let _making = making;
            make(&state, &id, &access, &dir, &path).await
        })
        .await
        .map_err(|e| ApiError::new(Code::Internal, e.to_string()))??;
    }
    match key {
        Some(key) if live => {
            keep(key, path.clone());
            Ok((path, false))
        }
        _ => Ok((path, live)),
    }
}

/// Makes the video of the recording `access` reached at `path`. See the module's docs.
async fn make(
    state: &AppState,
    id: &str,
    access: &Access,
    dir: &Path,
    path: &Path,
) -> Result<(), ApiError> {
    let Access {
        path: rec, header, ..
    } = access;
    let file = {
        let rec = rec.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(rec)).await
    };
    let mut file = match file {
        Ok(Ok(file)) => file,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Err(access.missing()),
        Ok(Err(e)) => return Err(unreadable(rec, &e.to_string())),
        Err(e) => return Err(ApiError::new(Code::Internal, e.to_string())),
    };
    let Some(header) = header else {
        return Err(unreadable(rec, "its header can't be read"));
    };
    let key = open_key(state, id, header).await?;
    let invalid = |reason: String| {
        tracing::warn!(recording = %id, %reason, "recording invalid");
        ApiError::new(Code::RecordingInvalid, reason)
    };

    // Verified whole, and against its anchors, before the replay starts.
    let (rid, key1, anchors, rec1) = (
        id.to_owned(),
        key.clone(),
        state.anchors.clone(),
        rec.clone(),
    );
    let pass = tokio::task::spawn_blocking(move || {
        let never = AtomicBool::new(false);
        let read = pass1(&rec1, &mut file, &rid, Some(&key1), &never).and_then(|(v, _)| {
            anchors
                .check(&rid, &v.verified().segment_hashes)
                .map_err(|m| Failed::Read(salsa_rec::ReadError::Invalid(m)))?;
            Ok(v)
        });
        (read, file)
    })
    .await;
    let (verified, file) = match pass {
        Ok((Ok(v), file)) => (v, file),
        Ok((Err(Failed::Read(salsa_rec::ReadError::Invalid(reason))), _)) => {
            return Err(invalid(reason));
        }
        Ok((Err(Failed::Read(e)), _)) => return Err(unreadable(rec, &e.to_string())),
        Ok((Err(Failed::Cancelled), _)) => {
            return Err(ApiError::new(Code::Internal, "cancelled"));
        }
        Err(e) => return Err(ApiError::new(Code::Internal, e.to_string())),
    };

    // The audit track first: no replay when it is whole.
    let end_us = verified.verified().t_last_us;
    let Some(key) = salsa_rec::DataKey::from_bytes(key.expose()) else {
        return Err(unreadable(rec, "a malformed data key"));
    };
    let key = Arc::new(key);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.tmp"));
    let samples = dir.join(format!(".{name}.samples.tmp"));
    let tried = {
        let (rid, key, tmp, samples) = (id.to_owned(), key.clone(), tmp.clone(), samples.clone());
        let indexed = verified.clone();
        tokio::task::spawn_blocking(move || {
            audit_video(file, &rid, &key, indexed, &tmp, &samples, end_us)
        })
        .await
        .map_err(|e| ApiError::new(Code::Internal, e.to_string()))?
    };
    let mut file = match tried {
        (_, Ok(made)) => {
            std::fs::rename(&tmp, path)
                .map_err(|e| ApiError::new(Code::Internal, e.to_string()))?;
            tracing::info!(
                recording = %id,
                bytes = made.bytes,
                duration_ms = made.duration_ms,
                pictures = made.video_samples,
                "recording video made from its audit track"
            );
            return Ok(());
        }
        (_, Err(Tried::Changed(why))) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(invalid(format!(
                "the recording changed while it was read: {why}"
            )));
        }
        (file, Err(Tried::NotWhole(why))) => {
            let _ = std::fs::remove_file(&tmp);
            tracing::info!(recording = %id, %why, "its video is replayed: no whole audit track");
            file.map_err(|e| unreadable(rec, &e.to_string()))?
        }
    };

    let replay = state
        .supervisor
        .spawn_replay(id)
        .await
        .map_err(|e| ApiError::new(Code::Internal, format!("starting salsa replay: {e}")))?;
    let socket = std::os::unix::net::UnixStream::from(replay.ipc);
    let internal = |e: std::io::Error| ApiError::new(Code::Internal, e.to_string());
    let mut writer = socket.try_clone().map_err(internal)?;

    // The records, verified again as they are read, to the replay.
    let plan = Plan {
        indexed: verified,
        start: None,
    };
    let (tx, mut rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(QUEUE_SEGMENTS);
    let rid = id.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        if let Err(e) = file.seek(SeekFrom::Start(0)) {
            let _ = tx.blocking_send(Err(e));
            return;
        }
        let reader = BufReader::with_capacity(256 * 1024, file);
        pass2(reader, &rid, &key, &plan, &tx);
    });
    let feed = tokio::task::spawn_blocking(move || {
        let mut changed = None;
        while let Some(piece) = rx.blocking_recv() {
            match piece {
                Ok(bytes) => {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    changed = Some(e.to_string());
                    break;
                }
            }
        }
        // The replay sees the end: after the end marker, or early when the recording changed.
        let _ = writer.shutdown(std::net::Shutdown::Write);
        changed
    });

    // What the replay sends, muxed into the video.
    let muxed = {
        let tmp = tmp.clone();
        tokio::task::spawn_blocking(move || -> Result<salsa_rec::mp4::Made, String> {
            let out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| e.to_string())?;
            // The samples' scratch: unlinked once open, so nothing of it outlives the replay.
            let scratch = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&samples)
                .map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&samples);
            let mut out = BufWriter::with_capacity(256 * 1024, out);
            let mut input = BufReader::with_capacity(256 * 1024, socket);
            let made = salsa_rec::mp4::from_replay(&mut input, scratch, &mut out, end_us)?;
            let out = out.into_inner().map_err(|e| e.to_string())?;
            out.sync_all().map_err(|e| e.to_string())?;
            Ok(made)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
    };
    let _ = read.await;
    let changed = feed.await.unwrap_or(None);
    let exit = replay.exited.await.ok();
    let ok = exit.as_ref().is_some_and(|e| e.code == Some(0));
    if changed.is_some() || !ok || muxed.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    if let Some(why) = changed {
        return Err(invalid(format!(
            "the recording changed while it was read: {why}"
        )));
    }
    match muxed {
        Ok(made) if ok => {
            std::fs::rename(&tmp, path).map_err(internal)?;
            tracing::info!(
                recording = %id,
                bytes = made.bytes,
                duration_ms = made.duration_ms,
                pictures = made.video_samples,
                "recording video made"
            );
            Ok(())
        }
        Err(e) if ok => Err(unmade(id, &e)),
        _ => Err(unmade(id, &ended(exit.as_ref()))),
    }
}

/// Why the audit track made no video.
enum Tried {
    /// The recording changed while it was read again: 409.
    Changed(String),
    /// It has no whole audit track: the video is replayed.
    NotWhole(String),
}

/// The recording's records, verified again as they are read, as a byte stream (the stored
/// records, then the end marker): the pieces [`pass2`] sends. A piece that is an error (the
/// recording changed) is kept, and ends the stream.
struct Pieces {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
    piece: Bytes,
    changed: Option<String>,
}

impl std::io::Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.piece.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(piece)) => self.piece = piece,
                Some(Err(e)) => {
                    self.changed = Some(e.to_string());
                    return Err(e);
                }
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.piece.len());
        buf[..n].copy_from_slice(&self.piece[..n]);
        let _ = self.piece.split_to(n);
        Ok(n)
    }
}

/// Muxes the recording's audit track into `tmp` (0600), its samples kept meanwhile in
/// `samples` (unlinked once open), reading `file` again from its start against `hashes`. Gives
/// the file back for the replay, when the track isn't whole. Blocking.
fn audit_video(
    mut file: std::fs::File,
    id: &str,
    key: &salsa_rec::DataKey,
    indexed: Arc<crate::records::Indexed>,
    tmp: &Path,
    samples: &Path,
    end_us: u64,
) -> (
    std::io::Result<std::fs::File>,
    Result<salsa_rec::mp4::Made, Tried>,
) {
    let open = |path: &Path| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
    };
    let (out, scratch) = match (open(tmp), open(samples)) {
        (Ok(out), Ok(scratch)) => (out, scratch),
        (Err(e), _) | (_, Err(e)) => {
            let _ = std::fs::remove_file(samples);
            return (Ok(file), Err(Tried::NotWhole(e.to_string())));
        }
    };
    let _ = std::fs::remove_file(samples);
    let (tx, rx) = mpsc::channel(QUEUE_SEGMENTS);
    let mut pieces = Pieces {
        rx,
        piece: Bytes::new(),
        changed: None,
    };
    let plan = Plan {
        indexed,
        start: None,
    };
    let (made, read, changed) = std::thread::scope(|scope| {
        let (from, plan) = (&mut file, &plan);
        let reader = scope.spawn(move || -> std::io::Result<()> {
            from.seek(SeekFrom::Start(0))?;
            pass2(
                BufReader::with_capacity(256 * 1024, from),
                id,
                key,
                plan,
                &tx,
            );
            Ok(())
        });
        let mut out = BufWriter::with_capacity(256 * 1024, out);
        let made = from_audit_track(&mut pieces, scratch, &mut out, end_us).and_then(|made| {
            let out = out.into_inner().map_err(|e| e.to_string())?;
            out.sync_all().map_err(|e| e.to_string())?;
            Ok(made)
        });
        let changed = pieces.changed.take();
        // A track found not whole stops the read: pass2 finds the channel closed.
        drop(pieces);
        let read = reader
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("the read panicked")));
        (made, read, changed)
    });
    let made = match (made, changed) {
        (_, Some(why)) => Err(Tried::Changed(why)),
        (Ok(made), None) => Ok(made),
        (Err(why), None) => Err(Tried::NotWhole(why)),
    };
    (read.map(|()| file), made)
}

/// The video of a recording's audit track (`salsa_rec::mp4::AuditTrack`), from its records as
/// stored (`t_us`, `kind`, `len`, the payload), up to the end marker (13 zero bytes), into
/// `mp4`: an error says why it has no whole one, and nothing in `mp4` is then of use. `end_us`
/// is the recording's last record's time. `salsa recording export --format mp4` makes its video
/// so too.
pub fn from_audit_track<S: std::io::Read + Write + Seek>(
    input: &mut impl std::io::Read,
    scratch: S,
    mp4: &mut impl Write,
    end_us: u64,
) -> Result<salsa_rec::mp4::Made, String> {
    let mut track = salsa_rec::mp4::AuditTrack::new(scratch);
    let mut payload = Vec::new();
    loop {
        let mut head = [0u8; salsa_rec::RECORD_HEAD];
        input
            .read_exact(&mut head)
            .map_err(|e| format!("reading the recording: {e}"))?;
        if head == [0; salsa_rec::RECORD_HEAD] {
            return track.finish(end_us, mp4);
        }
        let t_us = u64::from_be_bytes(head[..8].try_into().expect("8 bytes"));
        let len = u32::from_be_bytes(head[9..].try_into().expect("4 bytes")) as usize;
        if len > salsa_rec::MAX_RECORD as usize {
            return Err(format!("a record of {len} bytes"));
        }
        payload.resize(len, 0);
        input
            .read_exact(&mut payload)
            .map_err(|e| format!("reading the recording: {e}"))?;
        audit_push(&mut track, t_us, head[8], &payload)?;
    }
}

/// One of a recording's records, in stored order, to its audit track's muxer: a display
/// `FrameEnd` (its SWP type, the payload's first byte), an `audio` record's Opus frame, or any
/// other. An error says why the track isn't whole.
pub fn audit_push<S: std::io::Read + Write + Seek>(
    track: &mut salsa_rec::mp4::AuditTrack<S>,
    t_us: u64,
    kind: u8,
    payload: &[u8],
) -> Result<(), String> {
    use salsa_proto::audio::AudioMessage;
    use salsa_proto::display::msg_type;
    use salsa_rec::kind as k;
    match kind {
        k::DISPLAY if payload.first().map(|&b| u64::from(b)) == Some(msg_type::FRAME_END) => {
            track.frame_end(t_us)
        }
        k::AUDIO => match AudioMessage::decode(payload) {
            Ok(AudioMessage::OpusFrame(f)) => track.audio(t_us, &f.opus),
            _ => track.record(t_us, kind, payload),
        },
        _ => track.record(t_us, kind, payload),
    }
}

/// How `salsa replay` ended, when it didn't end well, for a person.
fn ended(exit: Option<&crate::supervisor::Exit>) -> String {
    match exit {
        Some(crate::supervisor::Exit {
            code: Some(code), ..
        }) => format!("salsa replay ended with code {code}"),
        Some(crate::supervisor::Exit {
            signal: Some(signal),
            ..
        }) => format!("salsa replay was ended by signal {signal}"),
        _ => "salsa replay's end wasn't reported".into(),
    }
}

/// The recording verified, but its video couldn't be made: the server's failure, not the
/// recording's (500 `internal`, retryable: the next request tries again), with `reason` for a
/// person.
fn unmade(id: &str, reason: &str) -> ApiError {
    tracing::warn!(recording = %id, %reason, "its video couldn't be made");
    ApiError {
        again: true,
        ..ApiError::new(
            Code::Internal,
            format!("its video couldn't be made: {reason}; the server's log says more"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: usize) -> PlaybackKey {
        ("p".into(), "s-1".into(), format!("play-{n}"))
    }

    /// A kept video lasts while its playback asks for it within [`PLAYBACK_GAP`], and at most
    /// [`KEPT_MAX`] are kept, the least recently asked for going first; what goes is named for
    /// removal, and a playback kept again lets its old file go.
    #[test]
    fn kept_videos_last_while_asked_for_and_are_bounded() {
        let mut kept = Kept::default();
        let mut gone = Vec::new();
        let t0 = Instant::now();
        let file = |n: usize| PathBuf::from(format!("v-{n}"));
        kept.keep(key(0), file(0), t0, &mut gone);
        // Asked for again just within the gap, twice: kept.
        let mut at = t0;
        for _ in 0..2 {
            at += PLAYBACK_GAP - Duration::from_secs(1);
            assert_eq!(kept.get(&key(0), at, &mut gone), Some(file(0)));
        }
        assert!(gone.is_empty());
        // Not asked for within the gap: gone.
        assert_eq!(kept.get(&key(0), at + PLAYBACK_GAP, &mut gone), None);
        assert_eq!(gone, [file(0)]);
        gone.clear();

        // KEPT_MAX + 1 playbacks: the least recently asked for goes, though it was kept first
        // or most recently asked for before others.
        for n in 0..KEPT_MAX {
            kept.keep(
                key(n),
                file(n),
                t0 + Duration::from_secs(n as u64),
                &mut gone,
            );
        }
        let late = t0 + Duration::from_secs(100);
        assert_eq!(kept.get(&key(0), late, &mut gone), Some(file(0)));
        kept.keep(key(KEPT_MAX), file(KEPT_MAX), late, &mut gone);
        assert_eq!(gone, [file(1)]);
        assert_eq!(kept.get(&key(1), late, &mut gone), None);
        assert_eq!(kept.get(&key(0), late, &mut gone), Some(file(0)));
        gone.clear();
        // The same playback kept again: its old file goes.
        kept.keep(key(0), file(99), late, &mut gone);
        assert_eq!(gone, [file(0)]);
        assert!(playback_name("a-Z_9") && !playback_name("") && !playback_name("a.b"));
        assert!(playback_name(&"x".repeat(64)) && !playback_name(&"x".repeat(65)));
    }
}
