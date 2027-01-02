//! The `folder` way of a desktop session, whose own adapter has no folders: the connection that
//! moves its files.
//!
//! - **What it reaches** ([`source`]): the ssh target the admin named for the desktop
//!   (`files_via`), logged in to as a session of that target's own is, for its SFTP alone; else the
//!   file server of the Salsa client on the desktop's own computer, with nothing set up. Naming the
//!   ssh target is the admin's decision: the person needs no right to open it, and gets files, in
//!   the directions both targets' `files` settings allow.
//! - **An adapter of its own** ([`ToAdapter::OpenFiles`]), sandboxed and dialed for as any, one a
//!   session. It is started at the first use and ends with the session, or once nothing has used
//!   it for [`IDLE`]; the next use starts another.

use std::sync::Arc;
use std::time::Duration;

use salsa_control::inventory::{Target, TargetKind};
use salsa_control::store::Store;
use salsa_ipc::keys::CertKind;
use salsa_ipc::{FailCode, FileWay, FilesSource, FromAdapter, ToAdapter};
use tokio::time::Instant;
use tracing::Instrument;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::certs::CertPlan;
use crate::files::lane::Lane;
use crate::files::session::SessionFiles;
use crate::hub::Hub;
use crate::salsa_client::files_of;
use crate::session::{Event, Session};

/// How long the connection may take to open: the adapter's own dial and login are within it.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long it stays with no transfer and no folder asked for.
const IDLE: Duration = Duration::from_secs(300);
/// How often that is looked at.
const LOOK: Duration = Duration::from_secs(15);

/// Whether the computer of `target` serves its own files, through its Salsa client.
fn own_client(target: &Target) -> bool {
    target.client && target.kind == TargetKind::Vnc
}

/// The ssh target whose SFTP moves the files of `target`, if the admin named one.
pub(crate) fn named(store: &Store, target: &Target) -> anyhow::Result<Option<Target>> {
    let Some(via) = &target.files_via else {
        return Ok(None);
    };
    Ok((store.target(via)?).filter(|via| via.kind == TargetKind::Ssh))
}

/// Why the folders of `target`, whose admin named no ssh target for them, can't be reached, as far
/// as is known without trying; `None` when they can.
pub(crate) async fn why_not(
    state: &AppState,
    target: &Target,
) -> Result<Option<&'static str>, ApiError> {
    if own_client(target) {
        let files = files_of(state, &target.name).await;
        return Ok(files.map_err(ApiError::store_failed)?.why_not());
    }
    Ok(Some("needs_setup"))
}

/// The source of the files connection over the ssh target `via`: its credentials, as the sessions
/// opened on it get them.
async fn over_ssh(state: &AppState, via: &Target) -> Result<FilesSource, ApiError> {
    let unusable = |why: &str| {
        let said = format!("the files connection {} can't be used: {why}", via.name);
        ApiError::new(Code::PreconditionFailed, said)
    };
    let websocket = state.keys.websocket(via).await;
    let websocket = websocket.map_err(|refused| unusable(&refused.message))?;
    let password = crate::keys::terminal_password(&state.keys, via).await;
    let password = password.map_err(|code| match code {
        "auth_failed" => unusable("its password's secret isn't bound to it"),
        _ => unusable("the vault can't be read"),
    })?;
    Ok(FilesSource::Ssh {
        target: Box::new(via.ssh.clone()),
        password,
        websocket,
    })
}

/// What moves the files of `target`'s desktop, over `via` if the admin named one, and the
/// certificates its connection may ask for.
async fn source(
    state: &AppState,
    target: &Target,
    via: Option<&Target>,
    files: &SessionFiles,
) -> Result<(FilesSource, CertPlan), ApiError> {
    let plan = |reached: &Target, user: &str| CertPlan {
        keys: state.keys.clone(),
        target: reached.name.clone(),
        target_owner: reached.owner().to_owned(),
        user: user.to_owned(),
        kind: CertKind::Agent,
        principal: files.whose.actor.clone(),
        ttl_s: state.config.targets.cert_ttl_s,
    };
    if let Some(via) = via {
        return Ok((over_ssh(state, via).await?, plan(via, &via.ssh.user)));
    }
    if !own_client(target) {
        return Err(ApiError::new(
            Code::PreconditionFailed,
            format!("no connection for files is set up for {}", target.name),
        ));
    }
    let said = files_of(state, &target.name).await;
    let said = said.map_err(ApiError::store_failed)?;
    if let Some(why) = said.why_not() {
        let code = match why {
            "target_unavailable" => Code::TargetUnavailable,
            _ => Code::PreconditionFailed,
        };
        return Err(ApiError::new(code, said.words(&target.name)));
    }
    Ok((FilesSource::Client, plan(target, "")))
}

/// The lane to the target's folders, connected at its first use.
pub(crate) async fn open(
    state: &AppState,
    target: &Target,
    hub: &Hub,
) -> Result<Arc<Lane>, ApiError> {
    let missing = || ApiError::new(Code::NotFound, "no open session of yours has that id");
    let files = hub.files.clone().ok_or_else(missing)?;
    // One connection a session: whoever asks while it opens waits for it.
    let _opening = files.opening.lock().await;
    if let Some(lane) = files.attached(FileWay::Folder) {
        return Ok(lane);
    }
    let of = target.clone();
    let via = state.db.run(move |s| named(s, &of)).await;
    let via = via.map_err(ApiError::store_failed)?;
    let (source, plan) = source(state, target, via.as_ref(), &files).await?;
    let span = tracing::info_span!("files", desktop = %files.whose.session);
    let connected = connect(state, source, plan).instrument(span.clone()).await;
    if via.is_some() {
        files.logged_in(matches!(&connected, Err(e) if e.code == Code::AuthFailed));
    }
    let mut session = connected.map_err(|mut e| {
        // The same login is refused again until someone puts it right there.
        if e.code == Code::AuthFailed {
            e.code = Code::PreconditionFailed;
        }
        e
    })?;
    let ends = session.take_files().ok_or_else(|| {
        ApiError::new(
            Code::Internal,
            "the connection for files has no files' ends",
        )
    })?;
    let may_ask = (via.is_none() && own_client(target)).then(|| {
        let clients = &state.salsa_clients;
        clients.may_ask_files(&session.id, &target.name)
    });
    let lane = files.attach(FileWay::Folder, ends);
    let over = via.map(|via| (state.clone(), target.name.clone(), via));
    let keeping = keep(files.clone(), lane.clone(), session, over).instrument(span);
    state.tracker.spawn(async move {
        keeping.await;
        drop(may_ask);
    });
    Ok(lane)
}

/// Starts the adapter and waits until it has opened.
async fn connect(
    state: &AppState,
    source: FilesSource,
    plan: CertPlan,
) -> Result<Session, ApiError> {
    let open = ToAdapter::OpenFiles { source };
    let spawned = Session::spawn(&state.supervisor, plan, open, None).await;
    let mut session = spawned.map_err(|e| {
        tracing::error!(error = %e, "couldn't start an adapter for files");
        ApiError::new(Code::Internal, format!("starting the adapter: {e}"))
    })?;
    let opened = async {
        loop {
            match session.event().await {
                Event::Message(FromAdapter::Opened) => return Ok(()),
                Event::Message(FromAdapter::Failed { code, message }) => {
                    let code = match code {
                        FailCode::TargetDenied => Code::TargetDenied,
                        FailCode::AuthFailed => Code::AuthFailed,
                        FailCode::Internal => Code::Internal,
                        _ => Code::TargetUnavailable,
                    };
                    return Err(ApiError::new(code, message));
                }
                Event::Broken(why) => return Err(ApiError::new(Code::Internal, why)),
                Event::Exited(_) => {
                    let why = "the adapter that moves the files ended before it opened";
                    return Err(ApiError::new(Code::Internal, why));
                }
                _ => {}
            }
        }
    };
    let opened = tokio::time::timeout(OPEN_TIMEOUT, opened).await;
    let opened = opened.unwrap_or_else(|_| {
        let why = "the connection that moves the files didn't open in time";
        Err(ApiError::new(Code::TargetUnavailable, why))
    });
    if let Err(e) = opened {
        session.kill();
        return Err(e);
    }
    Ok(session)
}

/// Whether the desktop `name` still has the ssh target `via` for its files, as it was logged in to.
/// A store that can't be read says nothing against it.
async fn still(state: &AppState, name: &str, via: &Target) -> bool {
    let (name, via_name) = (name.to_owned(), via.name.clone());
    let now = state.db.run(move |s| {
        let desktop = s.target(&name)?;
        Ok((desktop.and_then(|d| d.files_via), s.target(&via_name)?))
    });
    match now.await {
        Ok((named, there)) => {
            named.as_deref() == Some(via.name.as_str())
                && there.is_some_and(|t| {
                    (&t.ssh, &t.password_ref, &t.websocket)
                        == (&via.ssh, &via.password_ref, &via.websocket)
                })
        }
        Err(_) => true,
    }
}

/// Keeps the connection until the desktop's session ends, its adapter does, or nothing uses it; and
/// one `over` an ssh target (the desktop's name, and the target) until an admin changes either.
async fn keep(
    files: Arc<SessionFiles>,
    lane: Arc<Lane>,
    mut session: Session,
    over: Option<(AppState, String, Target)>,
) {
    tracing::info!(session = %session.id, "the connection for files is open");
    let mut used = Instant::now();
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = files.ended() => break,
            _ = look.tick() => {
                if let Some((state, name, via)) = &over
                    && !still(state, name, via).await
                {
                    tracing::info!("the connection for files was changed by an admin");
                    lane.close();
                    break;
                }
                if in_use(&lane) {
                    used = Instant::now();
                } else if used.elapsed() >= IDLE {
                    // Nobody is given it meanwhile, and whoever was is using it.
                    let _opening = files.opening.lock().await;
                    if !in_use(&lane) {
                        lane.close();
                        break;
                    }
                }
            }
            event = session.event() => match event {
                Event::Exited(_) => {
                    tracing::info!("the connection for files ended");
                    return;
                }
                Event::Broken(why) => {
                    tracing::warn!("the connection for files: {why}");
                    session.kill();
                }
                _ => {}
            }
        }
    }
    // It removes what an upload left unfinished, then goes.
    session.stop();
    while !matches!(session.event().await, Event::Exited(_)) {}
    tracing::info!("the connection for files is closed");
}

/// Whether anyone but its two keepers, the session's table and its reader, and [`keep`], has
/// `lane`: a transfer, or a request.
fn in_use(lane: &Arc<Lane>) -> bool {
    Arc::strong_count(lane) > 3
}
