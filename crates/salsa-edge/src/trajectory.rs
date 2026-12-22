//! A recording's trajectory and its images at the edge:
//! the contract's `recording_trajectory` (`GET /api/v1/recordings/{id}/trajectory`), the lines
//! `salsa recording export --format trajectory` writes, and `recording_image`
//! (`GET /api/v1/recordings/{id}/image?sha256=HEX`), one image they name. A desktop recording's
//! page lists them beside its video: what the agent asked for, saw and was allowed.
//!
//! - **Access** is the records' ([`crate::recording::access`]), and so is verification: pass 1
//!   ([`crate::records::open`]) verifies the recording whole and against its anchors, or has it
//!   from an earlier request (409 `recording_invalid` for one that fails).
//! - **Read:** only the segments that hold a record the trajectory reads (the index's
//!   `agent_segs`: an agent's calls, their data and replies, events and images), each read at its
//!   place and checked against the hash pass 1 verified ([`crate::records::segment_at`]); the
//!   records go to [`salsa_rec::TrajectoryBuilder`], as the CLI's export does over the whole file.
//!   A desktop's display records, nearly all of it, aren't decrypted.
//! - **Kept:** what was built is kept for the next request while pass 1's result is the same
//!   (the file hasn't changed), for [`KEPT_GAP`], at most [`KEPT_MAX`] recordings and
//!   [`KEPT_BYTES`] each; so the page's images don't read the recording again. A live
//!   recording's grows, and is built again.
//! - **Audited:** each trajectory sent appends `recording.played` with the format `trajectory`;
//!   an image does too, unless the same person was sent this recording's trajectory or an image of
//!   it in the last [`crate::video::PLAYBACK_GAP`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::recording::{Access, is_live};
use crate::records::{Indexed, Opened, open, segment_at};

/// The trajectory's media type: JSON Lines.
pub(crate) const CONTENT: &str = "application/jsonl";
/// A built trajectory is kept while it is asked for at least this often.
pub(crate) const KEPT_GAP: Duration = Duration::from_secs(10 * 60);
/// The most recordings whose trajectory is kept, the least recently asked for going first.
pub(crate) const KEPT_MAX: usize = 8;
/// The largest trajectory kept, its lines and images: a larger one is built at each request.
pub(crate) const KEPT_BYTES: usize = 64 * 1024 * 1024;

/// A built trajectory, and the pass 1 it was built from.
type Built = (Arc<Indexed>, Arc<salsa_rec::Trajectory>, Instant);

/// The kept trajectories, by the recording's path.
static KEPT: LazyLock<Mutex<HashMap<PathBuf, Built>>> = LazyLock::new(Mutex::default);

/// When each (principal, recording) was last sent its trajectory or an image of it.
static SENT: LazyLock<Mutex<HashMap<(String, String), Instant>>> = LazyLock::new(Mutex::default);

/// How many times this server built a trajectory: a test reads it to see that an image didn't.
pub(crate) static BUILDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The trajectory kept for `path`, when it was built from `indexed`.
fn kept(path: &Path, indexed: &Arc<Indexed>, now: Instant) -> Option<Arc<salsa_rec::Trajectory>> {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|_, (_, _, at)| now.saturating_duration_since(*at) < KEPT_GAP);
    let (from, built, at) = kept.get_mut(path)?;
    if !Arc::ptr_eq(from, indexed) {
        return None;
    }
    *at = now;
    Some(built.clone())
}

/// Keeps `built` for `path`, unless it is over [`KEPT_BYTES`].
fn keep(path: &Path, indexed: Arc<Indexed>, built: Arc<salsa_rec::Trajectory>, now: Instant) {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if built.bytes() > KEPT_BYTES {
        kept.remove(path);
        return;
    }
    kept.insert(path.to_owned(), (indexed, built, now));
    while kept.len() > KEPT_MAX {
        let Some(oldest) = kept
            .iter()
            .min_by_key(|(_, (_, _, at))| *at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        kept.remove(&oldest);
    }
}

/// Whether sending `recording`'s trajectory (`whole`) or an image of it to `principal` at `now` is
/// audited: the trajectory always; an image when this principal was sent neither for
/// [`crate::video::PLAYBACK_GAP`].
pub(crate) fn audited(principal: &str, recording: &str, whole: bool, now: Instant) -> bool {
    let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
    sent.retain(|_, at| now.saturating_duration_since(*at) < crate::video::PLAYBACK_GAP);
    let last = sent.insert((principal.to_owned(), recording.to_owned()), now);
    whole || last.is_none()
}

/// The trajectory of the recording `access` reached: kept, or built from its agent's segments
/// after pass 1.
async fn trajectory(
    state: &AppState,
    id: &str,
    access: &Access,
) -> Result<Arc<salsa_rec::Trajectory>, ApiError> {
    let Opened {
        mut file,
        indexed,
        key,
        ..
    } = open(state, id, access).await?;
    if let Some(built) = kept(&access.path, &indexed, Instant::now()) {
        return Ok(built);
    }
    let live = is_live(state, id);
    let (rid, from) = (id.to_owned(), indexed.clone());
    let built = tokio::task::spawn_blocking(move || {
        BUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut builder = salsa_rec::TrajectoryBuilder::default();
        let mut buf = Vec::new();
        for &n in &from.index.agent_segs {
            let seg = segment_at(&mut file, &from, n, &key, &mut buf).map_err(|why| {
                tracing::warn!(recording = %rid, reason = %why, "recording changed while it was read");
                ApiError::new(Code::RecordingInvalid, why)
            })?;
            for r in &seg.records {
                builder.push(r);
            }
        }
        let v = from.verified();
        let state = if live { "live" } else { v.state() };
        Ok::<_, ApiError>(builder.finish(&v.header, state))
    })
    .await
    .map_err(|e| ApiError::new(Code::Internal, e.to_string()))??;
    let built = Arc::new(built);
    keep(&access.path, indexed, built.clone(), Instant::now());
    Ok(built)
}

/// The response: `content_type`, `body` (the router's `no_store` keeps the browser from caching
/// it, as it does every API answer).
fn sent(content_type: &'static str, body: Vec<u8>) -> Response {
    ([(CONTENT_TYPE, content_type)], body).into_response()
}

fn played(state: &AppState, id: &str, principal: &Principal, whole: bool) {
    if audited(principal.id(), id, whole, Instant::now()) {
        crate::recording::played(state, id, principal, "trajectory");
    }
}

/// `recording_trajectory`: the recording's trajectory, its lines as the CLI's export writes them.
pub(crate) async fn serve(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: Access,
) -> Result<Response, ApiError> {
    let built = trajectory(state, id, &access).await?;
    played(state, id, principal, true);
    Ok(sent(CONTENT, built.lines.clone()))
}

/// `recording_image`: the image of the recording's trajectory whose SHA-256 is `sha`, a PNG or a
/// JPEG; 404 `not_found` when it has none.
pub(crate) async fn image(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: Access,
    sha: [u8; 32],
) -> Result<Response, ApiError> {
    let built = trajectory(state, id, &access).await?;
    let Some(bytes) = built.image(&sha) else {
        return Err(ApiError::new(
            Code::NotFound,
            format!(
                "recording {id} has no image {}",
                salsa_rec::anchor::hex(&sha)
            ),
        ));
    };
    played(state, id, principal, false);
    let jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    Ok(sent(
        if jpeg { "image/jpeg" } else { "image/png" },
        bytes.to_vec(),
    ))
}
