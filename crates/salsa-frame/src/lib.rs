//! `salsa frame`: one per desktop session (the `full` class), started by the supervisor beside the
//! session's adapter.
//!
//! It keeps the session's decoded picture. The edge relays it the adapter's display stream
//! ([`salsa_ipc::frame`], fd 3); it checks every display rule again ([`model`]), composes the
//! surface, and offers each finished picture to `salsa encode` through a sealed memfd
//! ([`offer`]; [`salsa_ipc::picture`], fd 4). It holds no credential, reaches no network, and
//! runs in the adapter's sandbox.
//!
//! A message that doesn't decode, or breaks a rule, logs error `bad display stream` and exits 1.
//! `Shutdown`, or the end of the edge's socket, exits 0. The end of the picture socket doesn't end
//! it: it offers nothing more and waits for the edge, so a failure is always seen first from the
//! process that failed.

use std::os::fd::OwnedFd;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use salsa_ipc::frame::{FromFrame, TileHashes, ToFrame, Typing};
use salsa_ipc::picture::EncodeToFrame;
use salsa_ipc::{Channel, IpcError, IpcSocket};
use salsa_proto::display::DisplayMessage;
use sha2::{Digest, Sha256};

pub mod audit;
pub mod checkpoint;
pub mod direct;
pub mod exact;
pub mod greying;
pub mod h264;
pub mod ink;
pub mod jpeg;
pub mod model;
pub mod nscodec;
pub mod observe;
pub mod offer;
pub mod planar;
pub mod replay;
pub mod sandbox;
mod standing;
pub mod still;
pub mod tiles;
pub mod xrdp;

use model::Model;
use offer::Offer;

/// The edge's IPC socket.
const EDGE_FD: i32 = 3;
/// The picture socket to `salsa encode`.
const PICTURE_FD: i32 = 4;

/// `salsa frame`'s command line.
#[derive(Debug, Clone)]
pub struct Args {
    /// The session id, for logs.
    pub session: String,
    /// The supervisor's pid: it exits at once if its parent is already someone else.
    pub parent: u32,
}

/// Runs `salsa frame` to completion.
pub fn main(args: Args) -> ExitCode {
    // Die with the supervisor, and hold only stdio (stderr is the session's pipe to the edge),
    // the edge's socket and the picture socket.
    if let Err(e) = salsa_ipc::inherit::start(args.parent, &[EDGE_FD, PICTURE_FD]) {
        eprintln!("salsa frame: {e}");
        return ExitCode::FAILURE;
    }
    // Before the sandbox, whose seccomp filter kills pidfd_getfd.
    let (edge, picture) = match salsa_ipc::inherit::claim(&[EDGE_FD, PICTURE_FD]) {
        Ok(mut fds) => {
            let picture = fds.remove(1);
            (fds.remove(0), picture)
        }
        Err(e) => {
            eprintln!("salsa frame: taking the inherited fds: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging();
    // Before the sandbox, after which nothing under /proc opens.
    salsa_sandbox::pss::open();
    // One thread: tokio's current-thread runtime starts none, so the sandbox can be applied.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            tracing::error!(session = %args.session, "starting the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(&args.session, edge, picture));
    runtime.shutdown_timeout(Duration::from_millis(100));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fatal::Reported) => ExitCode::FAILURE,
        Err(Fatal::Other(e)) => {
            tracing::error!(session = %args.session, "{e}");
            ExitCode::FAILURE
        }
    }
}

/// Logs go to stderr, the session's pipe to the edge, which tags them with the session id. No
/// timestamps: the edge adds its own. Lines stay short, so the three writers never interleave.
fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .init();
}

/// Why `salsa frame` exits 1.
#[derive(Debug)]
pub enum Fatal {
    /// Already logged, as `bad display stream`.
    Reported,
    Other(String),
}

impl From<IpcError> for Fatal {
    fn from(e: IpcError) -> Self {
        Self::Other(format!("IPC: {e}"))
    }
}

/// The hellos, the sandbox, then [`serve`].
async fn run(session: &str, edge: OwnedFd, picture: OwnedFd) -> Result<(), Fatal> {
    let edge = IpcSocket::from_owned(edge).map_err(|e| Fatal::Other(e.to_string()))?;
    let picture = IpcSocket::from_owned(picture).map_err(|e| Fatal::Other(e.to_string()))?;
    edge.hello(Channel::Frame).await?;
    picture.hello(Channel::Picture).await?;
    match sandbox::profile().and_then(|p| p.apply()) {
        Ok(applied) => applied.log(Some(session)),
        Err(e) => return Err(Fatal::Other(format!("the sandbox: {e}"))),
    }
    serve(edge, picture).await
}

/// Serves the edge's and `salsa encode`'s sockets, after their hellos, until `Shutdown` or the
/// end of the edge's socket.
pub async fn serve(edge: IpcSocket, picture: IpcSocket) -> Result<(), Fatal> {
    let edge = Arc::new(edge);
    let picture = Arc::new(picture);
    let mut from_edge = edge.clone().spawn_reader::<ToFrame>();
    let mut from_encode = picture.clone().spawn_reader::<EncodeToFrame>();
    let mut encode_open = true;
    let mut model = Model::default();
    let mut offer = Offer::default();
    let mut direct = direct::Direct::default();
    // The newest frame composed, and when (an observation's frame and age).
    let mut composed: (u64, Option<Instant>) = (0, None);
    // The newest frame that changed the picture: a server may send again what it had shown, as a
    // vnc one does when Salsa asks whether it answers.
    let mut shown = (0u64, (0u16, 0u16));
    let mut stills = still::StillStats::default();
    // The picture before a type_secret's first key, which what it drew is told from.
    let mut kept: Option<model::Surface> = None;
    // xrdp's log window was seen, a picture more than a plain screen, and one that can't be
    // xrdp's own: the edge is told each once ([`xrdp`]).
    let (mut xrdp_log, mut drawn, mut desktop) = (false, false, false);
    // What the agent's screens greyed, followed between them as the picture changes.
    let mut greying = greying::Greying::default();
    // The audit track, once the edge asks for it, and its grid.
    let mut audit: Option<audit::Track> = None;
    let mut grid = tokio::time::interval(Duration::from_millis(audit::TICK_MS));
    grid.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The display checkpoints, once the edge asks for them, and their grid.
    let mut checkpoints: Option<checkpoint::Checkpoints> = None;
    let mut every = tokio::time::interval(Duration::from_millis(checkpoint::TICK_MS));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let follow_at = greying.due();
        tokio::select! {
            () = tokio::time::sleep_until(follow_at.unwrap_or_else(Instant::now).into()), if follow_at.is_some() => {
                follow(&mut greying, &model, &edge).await?;
            }
            at = every.tick(), if checkpoints.is_some() => {
                // A checkpoint never shows what the typings drew where it moved.
                follow(&mut greying, &model, &edge).await?;
                let c = checkpoints.as_mut().expect("the branch's condition");
                match c.tick(at.into_std(), &model, &greying.rects()) {
                    Ok(parts) => {
                        for part in parts {
                            match edge.send(&FromFrame::Checkpoint(part)).await {
                                Ok(()) | Err(IpcError::Closed) => {}
                                Err(e) => return Err(e.into()),
                            }
                        }
                    }
                    // The session goes on without them; its recording's last checkpoint stays.
                    Err(e) => {
                        tracing::error!(error = %e, "the checkpoints stopped");
                        checkpoints = None;
                    }
                }
            }
            at = grid.tick(), if audit.is_some() => {
                // Nor does the audit track's picture.
                follow(&mut greying, &model, &edge).await?;
                let track = audit.as_mut().expect("the branch's condition");
                match track.tick(at.into_std(), &model, &greying.rects()) {
                    Ok(samples) => {
                        for sample in samples {
                            match edge.send(&FromFrame::Audit(sample)).await {
                                Ok(()) | Err(IpcError::Closed) => {}
                                Err(e) => return Err(e.into()),
                            }
                        }
                    }
                    // The session goes on without it; the edge records that it stopped.
                    Err(e) => {
                        tracing::error!(error = %e, "the audit track stopped");
                        audit = None;
                        match edge.send(&FromFrame::Audit(audit::Sample::Stopped)).await {
                            Ok(()) | Err(IpcError::Closed) => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
            }
            m = from_edge.recv() => match m {
                Some(Ok((ToFrame::Display(batch), _))) => {
                    let mut done = None;
                    let mut directs = Vec::new();
                    for payload in &batch {
                        let m = match DisplayMessage::decode(payload) {
                            Ok(m) => m,
                            Err(e) => {
                                tracing::error!(rule = "decode", detail = %e, "bad display stream");
                                return Err(Fatal::Reported);
                            }
                        };
                        if let DisplayMessage::FrameEnd { frame } = m {
                            done = Some(frame);
                        }
                        match model.apply(&m) {
                            Ok(Some(ready)) => {
                                let damage = model.take_damage();
                                // A small change of a still screen goes to the viewer as it is.
                                let parts = (model.picture())
                                    .filter(|_| !ready.whole && !model.half_drawn())
                                    .and_then(|p| direct.parts(p, &damage, offer.idle(), Instant::now()));
                                match parts {
                                    Some(parts) => {
                                        directs.push(FromFrame::Direct { source: ready.frame, parts });
                                        offer.ready_quiet(ready, damage);
                                    }
                                    None => offer.ready(ready, damage),
                                }
                            }
                            Ok(None) => {}
                            Err(e) => {
                                tracing::error!(rule = e.rule, detail = %e.detail, "bad display stream");
                                return Err(Fatal::Reported);
                            }
                        }
                    }
                    for m in directs {
                        edge.send(&m).await?;
                    }
                    offer.offer(&model, &picture).await.map_err(|e| Fatal::Other(e.to_string()))?;
                    // The batch's frames are composed: the RDP adapter acks them,
                    // whether or not the picture went to salsa encode yet. A change
                    // outside a frame is told as of the newest frame: an observation takes it.
                    let recomposed = model.recompose();
                    if let Some(frame) = done.or(recomposed.then_some(composed.0)) {
                        composed = (frame, Some(Instant::now()));
                        greying.changed();
                        if let Some(track) = &mut audit {
                            track.changed();
                        }
                        if let Some(c) = &mut checkpoints {
                            c.changed();
                        }
                        // A tls target's refused sign-in: xrdp's log window, before its Done.
                        let picture = model.picture().filter(|_| !model.half_drawn());
                        let told = if !xrdp_log && picture.is_some_and(xrdp::log_window) {
                            xrdp_log = true;
                            tracing::info!(frame, "the picture shows xrdp's Connection Log");
                            Some(FromFrame::XrdpLog)
                        } else if !desktop && !xrdp_log && picture.is_some_and(xrdp::desktop) {
                            // Not xrdp's own screen at all: a held open needn't wait for more,
                            // nor hear `Drawn` after it.
                            desktop = true;
                            drawn = true;
                            Some(FromFrame::Desktop)
                        } else if !drawn && picture.is_some() && xrdp::drawn(model.tiles.plain()) {
                            drawn = true;
                            Some(FromFrame::Drawn)
                        } else {
                            None
                        };
                        // The frame that picture stands on, if it does: a held open's opener
                        // is then sent the stream from it on (standing.rs). Before `Desktop`,
                        // which opens.
                        if matches!(told, Some(FromFrame::Desktop))
                            && model.stands_on().is_none()
                        {
                            let why = model.stands_on_none().unwrap_or("no frame of every tile");
                            tracing::info!(frame, why, "the picture stands on no one frame");
                        }
                        if matches!(told, Some(FromFrame::Desktop))
                            && let Some((frame, lead)) = model.stands_on()
                        {
                            tracing::info!(frame, lead = lead.len(), "the picture stands on one frame");
                            let whole = FromFrame::Whole {
                                frame,
                                lead: lead.iter().map(DisplayMessage::encode).collect(),
                            };
                            match edge.send(&whole).await {
                                Ok(()) | Err(IpcError::Closed) => {}
                                Err(e) => return Err(e.into()),
                            }
                        }
                        if let Some(told) = told {
                            match edge.send(&told).await {
                                Ok(()) | Err(IpcError::Closed) => {}
                                Err(e) => return Err(e.into()),
                            }
                        }
                        // The tiles the batch changed, the picture's size, and the
                        // Progressive tiles still refining.
                        let (width, height) = model.tiles.size();
                        let changed = model.tiles.take_changed();
                        if !changed.is_empty() || shown.1 != (width, height) {
                            shown = (frame, (width, height));
                        }
                        let done = FromFrame::Done {
                            frame,
                            width,
                            height,
                            changed,
                            refining: model.refining.count(Instant::now()),
                            blank: model.tiles.blank(),
                        };
                        match edge.send(&done).await {
                            // Closed: the edge is gone, and its reader sees the end next.
                            Ok(()) | Err(IpcError::Closed) => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                Some(Ok((ToFrame::Audit, _))) => {
                    if audit.is_none() {
                        tracing::info!("the audit track starts");
                        grid.reset_immediately();
                        audit = Some(audit::Track::new(Instant::now()));
                    }
                }
                Some(Ok((ToFrame::Checkpoints, _))) => {
                    if checkpoints.is_none() {
                        match checkpoint::Checkpoints::new(
                            Instant::now(),
                            checkpoint::Checkpoints::run_number(),
                        ) {
                            Ok(c) => {
                                tracing::info!("the checkpoints start");
                                every.reset_immediately();
                                checkpoints = Some(c);
                            }
                            Err(e) => tracing::error!(error = %e, "the checkpoints can't start"),
                        }
                    }
                }
                Some(Ok((ToFrame::Query { id }, _))) => {
                    let json = stats(
                        &mut model,
                        &offer,
                        &stills,
                        audit.as_ref(),
                        checkpoints.as_ref(),
                    );
                    edge.send(&FromFrame::Reply { id, json }).await?;
                }
                Some(Ok((ToFrame::Observe(request), _))) => {
                    // In the loop: one at a time, and the picture can't change under it.
                    let age = composed.1.map_or(0, |at| at.elapsed().as_millis());
                    let picture = model.picture().filter(|_| !model.half_drawn());
                    // The picture's frame is the one that last changed it, so two looks at a still
                    // screen say the same frame.
                    let frame = request
                        .unless_frame
                        .filter(|f| (shown.0..=composed.0).contains(f))
                        .unwrap_or(shown.0);
                    let mut answer = observe::observe(
                        picture,
                        frame,
                        u32::try_from(age).unwrap_or(u32::MAX),
                        &request,
                    );
                    // The picture's tile hashes at its frame. Between a Layout that
                    // resized it and its FrameEnd they are still the old size's: none then, so
                    // that no base pairs this size with another's grid.
                    if let Some(p) = picture.filter(|p| model.tiles.size() == (p.width, p.height)) {
                        answer.tiles = model.tiles.hashes().to_vec();
                        answer.cells = tiles::cells(&p.pixels, p.width, p.height);
                    }
                    // What this screen greyed is greyed from now on.
                    if answer.image.is_some() {
                        greying.observed(&request.blank, &request.inks, answer.inks.clone());
                    }
                    edge.send(&FromFrame::Observation(answer)).await?;
                }
                Some(Ok((ToFrame::Direct { on }, _))) => direct.set(on),
                Some(Ok((ToFrame::Exact { id, rects, avoid, have, budget, zstd, sure }, _))) => {
                    // In the loop, as a still is. Nothing of a picture half drawn.
                    let (parts, left) = match model.picture().filter(|_| !model.half_drawn()) {
                        Some(picture) => {
                            let form = if zstd { exact::Form::Zstd { sure } } else { exact::Form::Png };
                            exact::parts(picture, rects.as_deref(), &avoid, &have, budget as usize, form)
                        }
                        None => (Vec::new(), rects.unwrap_or_default()),
                    };
                    edge.send(&FromFrame::Exact { id, source: composed.0, parts, left }).await?;
                }
                Some(Ok((ToFrame::Still { id }, _))) => {
                    // In the loop, as an observation is: one at a time.
                    let t = Instant::now();
                    let picture = model.picture().filter(|_| !model.half_drawn());
                    let answer = still::still(picture, composed.0, id);
                    stills.record(answer.jpeg.as_ref().map(Vec::len), t.elapsed().as_micros() as u64);
                    edge.send(&FromFrame::Still(answer)).await?;
                }
                Some(Ok((ToFrame::Tiles { id, typing, find }, _))) => {
                    // The current tile hashes; none before a picture. Before a
                    // type_secret's first key, the picture kept; after, what it drew since and
                    // what is around its field; and where what is around typed fields is now.
                    let picture = model.picture().filter(|_| !model.half_drawn());
                    let ((width, height), hashes) = if picture.is_some() {
                        (model.tiles.size(), model.tiles.hashes().to_vec())
                    } else {
                        ((0, 0), Vec::new())
                    };
                    let (inks, around) = match (typing, picture) {
                        (Some(Typing::Before(field)), _) => {
                            kept = picture.cloned();
                            greying.typing(field);
                            (Vec::new(), None)
                        }
                        (Some(Typing::Drew(field)), Some(after)) => {
                            let inks = kept
                                .as_ref()
                                .map(|before| ink::of(before, after))
                                .unwrap_or_default();
                            // Greyed wherever it goes from now, the agent's next screen or not.
                            if greying.drew(&inks) {
                                tell_greyed(&greying, &edge).await?;
                            }
                            (inks, ink::around(kept.as_ref(), after, field))
                        }
                        _ => (Vec::new(), None),
                    };
                    let find = &find[..find.len().min(salsa_ipc::frame::MAX_BLANKS)];
                    let places = match picture {
                        Some(p) if !find.is_empty() => ink::find_arounds(p, find),
                        _ => Vec::new(),
                    };
                    let tiles = TileHashes {
                        id,
                        frame: composed.0,
                        width,
                        height,
                        hashes,
                        inks,
                        around,
                        places,
                    };
                    edge.send(&FromFrame::Tiles(tiles)).await?;
                }
                Some(Ok((ToFrame::Shutdown, _))) | None => return Ok(()),
                // The edge went away with our Done unread.
                Some(Err(IpcError::Io(e))) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                    return Ok(());
                }
                Some(Err(e)) => return Err(e.into()),
            },
            m = from_encode.recv(), if encode_open => match m {
                Some(Ok((EncodeToFrame::Taken { .. }, _))) => {
                    offer.taken();
                    offer.offer(&model, &picture).await.map_err(|e| Fatal::Other(e.to_string()))?;
                }
                Some(Err(e)) => return Err(Fatal::Other(format!("the picture channel: {e}"))),
                None => {
                    // salsa encode is gone: offer nothing more, and wait for the edge.
                    encode_open = false;
                    offer.close();
                }
            },
        }
    }
}

/// Looks for what the typings drew again, if the picture changed ([`greying`]), and tells the
/// edge where it is when that changed.
async fn follow(
    greying: &mut greying::Greying,
    model: &Model,
    edge: &IpcSocket,
) -> Result<(), Fatal> {
    let picture = model.picture().filter(|_| !model.half_drawn());
    if greying.follow(picture) {
        tell_greyed(greying, edge).await?;
    }
    Ok(())
}

/// Tells the edge where what the typings drew is greyed now.
async fn tell_greyed(greying: &greying::Greying, edge: &IpcSocket) -> Result<(), Fatal> {
    let greyed = FromFrame::Greyed {
        inks: greying.found().to_vec(),
    };
    match edge.send(&greyed).await {
        Ok(()) | Err(IpcError::Closed) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The model's picture for the stats, the probe's report and a replay's: its size and the SHA-256
/// of its RGB bytes, rows top to bottom, once the epoch's first `FrameEnd` has come; null before.
pub fn picture_json(model: &Model) -> serde_json::Value {
    match model.picture() {
        Some(p) if !model.half_drawn() => {
            let mut sha = Sha256::new();
            // Hashed a few thousand pixels at a time, not one.
            let mut rgb = Vec::new();
            for part in p.pixels.chunks(4 * 4096) {
                rgb.clear();
                rgb.extend(part.as_chunks::<4>().0.iter().flat_map(|px| &px[..3]));
                sha.update(&rgb);
            }
            let digest = salsa_ipc::hex(&sha.finalize());
            serde_json::json!({"width": p.width, "height": p.height, "sha256": digest})
        }
        _ => serde_json::Value::Null,
    }
}

/// The stats' `tiles`: `{"cols", "rows", "refining", "passes":
/// {"partial", "final"}}`.
pub fn tiles_json(model: &mut Model) -> serde_json::Value {
    let (cols, rows) = model.tiles.grid();
    serde_json::json!({
        "cols": cols,
        "rows": rows,
        "refining": model.refining.count(Instant::now()),
        "passes": {"partial": model.refining.passes_partial, "final": model.refining.passes_final},
    })
}

/// The dev stats.
fn stats(
    model: &mut Model,
    offer: &Offer,
    stills: &still::StillStats,
    audit: Option<&audit::Track>,
    checkpoints: Option<&checkpoint::Checkpoints>,
) -> String {
    let (slots, bytes) = model.cache();
    serde_json::json!({
        "pid": std::process::id(),
        "pss_kb": salsa_sandbox::pss::pss_kb(),
        "memfd_kb": offer.memfd_kb(),
        "cpu_ms": salsa_sandbox::pss::cpu_ms(),
        "frames": model.frames,
        "pictures": offer.pictures,
        "epochs": model.epochs,
        "picture": picture_json(model),
        "decode_ms": model.decode_ms.json(),
        "clearcodec_ms": model.clearcodec_ms.json(),
        "progressive_ms": model.progressive_ms.json(),
        // Tight's JPEG: the JPEGs decoded for V, the recording, stills and observations.
        "jpeg_ms": model.jpeg_ms.json(),
        "cache": {"slots": slots, "bytes": bytes},
        // The stills made, their sizes, and request-to-reply times.
        "stills": stills.json(),
        // The tile grid, the Progressive tiles refining now, and the passes
        // decoded that weren't and were final.
        "tiles": tiles_json(model),
        // The audit track's samples, their bytes and times; null while it is off.
        "audit": audit.map(audit::Track::json),
        // The display checkpoints taken, their tiles, blobs, bytes and times; null while off.
        "checkpoints": checkpoints.map(checkpoint::Checkpoints::json),
        // The H.264 decoders open, the views decoded, and their times.
        "h264": {
            "decoders": model.h264_decoders(),
            "views": model.h264_views,
            "decode_ms": model.h264_ms.json(),
        },
    })
    .to_string()
}
