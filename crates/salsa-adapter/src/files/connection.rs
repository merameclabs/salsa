//! A files connection: an adapter for files alone (`ToAdapter::OpenFiles`), beside the one that has
//! the desktop. It reaches an ssh target the admin named for the desktop's files, logged in to as a
//! session of its own is (the host key checked first, then the session's certificate, then the
//! target's vaulted password), or the file server of the desktop's own Salsa client. It asks the
//! target for SFTP and nothing else: no PTY, no shell, no command. The desktop's adapter never sees
//! its credentials.

use std::os::fd::OwnedFd;
use std::sync::mpsc::Sender;

use anyhow::Result;
use salsa_ipc::{FilesSource, InheritedIpc, ToAdapter};
use tokio::sync::watch;

use super::*;
use crate::certs::{self, Exchange, SessionKey};
use crate::{Dialer, Failure, login};

/// How often an SSH connection is looked at for its end, which russh tells nobody of.
const LOOK: Duration = Duration::from_secs(1);

/// Runs the files connection to its end: `Shutdown`, the edge's end, or the target's.
pub(crate) fn run(
    session: &str,
    ipc: InheritedIpc,
    source: FilesSource,
    dial: OwnedFd,
) -> Result<()> {
    let (out, messages) = std::sync::mpsc::channel::<FromAdapter>();
    let writer = std::thread::Builder::new()
        .name("ipc-writer".into())
        .spawn(move || crate::ipc_writer(ipc, messages))?;
    let (certs_tx, certs_rx) = mpsc::unbounded_channel();
    let (steps_tx, steps) = mpsc::unbounded_channel::<Step>();
    let (stop_tx, stop) = watch::channel(false);
    std::thread::Builder::new()
        .name("ipc-reader".into())
        .spawn(move || {
            loop {
                match ipc.recv::<ToAdapter>() {
                    Ok(Some(ToAdapter::File { id, transfer, step })) => {
                        let _ = steps_tx.send((id, transfer, step));
                    }
                    Ok(Some(
                        message @ (ToAdapter::Certificate { .. }
                        | ToAdapter::CertificateRefused { .. }),
                    )) => {
                        let _ = certs_tx.send(certs::answer_of(message));
                    }
                    Ok(Some(ToAdapter::Shutdown)) | Ok(None) => break,
                    Ok(Some(_)) => {
                        tracing::warn!("ignoring a message that isn't for a files connection");
                    }
                    Err(e) => {
                        tracing::warn!("IPC receive failed: {e}");
                        break;
                    }
                }
            }
            let _ = stop_tx.send(true);
        })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(connection(
        session, source, dial, certs_rx, steps, out, stop,
    ));
    runtime.shutdown_timeout(Duration::from_millis(100));
    let _ = writer.join();
    Ok(())
}

async fn connection(
    session: &str,
    source: FilesSource,
    dial: OwnedFd,
    certs: mpsc::UnboundedReceiver<certs::Answer>,
    steps: mpsc::UnboundedReceiver<Step>,
    out: Out,
    stop: watch::Receiver<bool>,
) {
    let mut stopped = stop.clone();
    let opened = tokio::select! {
        opened = open(source, dial, certs, &out) => opened,
        _ = stopped.wait_for(|&s| s) => return,
    };
    let (source, handle) = match opened {
        Ok(opened) => opened,
        Err((code, message)) => {
            tracing::warn!(%session, ?code, "the files connection failed: {message}");
            let _ = out.send(FromAdapter::Failed { code, message });
            return;
        }
    };
    tracing::info!(%session, "files connection open");
    if out.send(FromAdapter::Opened).is_err() {
        return;
    }
    // Served until `Shutdown`, or the target's end of the connection.
    let (end, ended) = watch::channel(false);
    let serving = serve(Ok(source), steps, out.clone(), None, ended);
    let watching = async {
        loop {
            tokio::select! {
                _ = stopped.wait_for(|&s| s) => break,
                () = tokio::time::sleep(LOOK) => {
                    if handle.as_ref().is_some_and(|h| h.is_closed()) {
                        break;
                    }
                }
            }
        }
        let _ = end.send(true);
        // The transfers going stop, an upload's temporary file removed while there is a connection
        // to remove it on.
        tokio::time::sleep(crate::SHUTDOWN_TIMEOUT).await;
    };
    tokio::select! {
        () = serving => {}
        () = watching => {}
    }
    if let Some(handle) = handle {
        crate::disconnect(&handle).await;
    }
    let _ = out.send(FromAdapter::Exited {
        status: None,
        signal: None,
    });
}

/// Opens the source: an ssh target's connection, logged in, with the certificate exchange running;
/// or the dialer's socket, which gives a Salsa client's streams.
async fn open(
    source: FilesSource,
    dial: OwnedFd,
    certs: mpsc::UnboundedReceiver<certs::Answer>,
    out: &Sender<FromAdapter>,
) -> Result<(Source, Option<Arc<Handle<Client>>>), Failure> {
    let (target, password, websocket) = match source {
        FilesSource::Client => {
            let dialer = Dialer::connect(dial).await?;
            return Ok((Source::Client(tokio::sync::Mutex::new(dialer)), None));
        }
        FilesSource::Ssh {
            target,
            password,
            websocket,
        } => (target, password, websocket),
    };
    let key = SessionKey::new().map_err(|e| crate::fail(FailCode::Internal, e))?;
    let mut exchange = Exchange::new(key, out.clone(), certs);
    // Nobody is there to answer a prompt: the person is at a desktop.
    let login = login::Login {
        password,
        prompts: None,
    };
    let (handle, renew_at) =
        crate::connect(&target, dial, websocket, &mut exchange, login, WINDOW).await?;
    tokio::spawn(exchange.renew(renew_at));
    let handle = Arc::new(handle);
    Ok((Source::Ssh(handle.clone()), Some(handle)))
}

/// Each channel's SSH window: as much as a transfer may have in flight, as nothing but files is on
/// the connection.
const WINDOW: u32 = 2 * sftp::WINDOW_MAX as u32;
