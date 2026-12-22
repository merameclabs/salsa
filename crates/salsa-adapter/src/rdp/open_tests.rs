//! An open's deadlines (`open_expired`): the connection's and the GFX wait's limits are the time
//! the adapter ran, so a pause of the whole VM doesn't fail an open, and a server that really
//! doesn't answer still fails within them. On tokio's paused clock, where `advance` jumps 15 s
//! at once as the VM's pause does and `sleep` runs the clock tick by tick.

use std::time::Duration;

use salsa_ipc::FailCode;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{GFX_TIMEOUT, OPEN_TIMEOUT, open_expired, open_timeout};
use crate::Failure;
use crate::pause::Deadline;

/// What the server sends after activation.
#[derive(Debug, Clone, Copy)]
enum Frame {
    /// Anything else: it ends the loop's turn, and the turn's wait on the deadlines.
    Other,
    /// The graphics channel started.
    Channel,
    /// The first `CapabilitiesConfirm`.
    Opened,
}

/// An open as a session's (`session`, `Serve::run`) and a watch's (`Watching::run`) waits: the
/// connection within the open's deadline, then a loop whose every frame ends a turn, waiting on
/// `open_expired` until the pipeline opens.
async fn open(
    connection: oneshot::Receiver<()>,
    mut frames: mpsc::UnboundedReceiver<Frame>,
) -> Result<(), Failure> {
    let mut deadline = Deadline::after(OPEN_TIMEOUT);
    if deadline.within(connection).await.is_err() {
        return Err(open_timeout(false));
    }
    let mut gfx_deadline = Deadline::after(GFX_TIMEOUT);
    let mut channel = false;
    loop {
        tokio::select! {
            biased;
            frame = frames.recv() => match frame {
                Some(Frame::Other) => {}
                Some(Frame::Channel) => channel = true,
                Some(Frame::Opened) | None => return Ok(()),
            },
            failure = open_expired(&mut deadline, &mut gfx_deadline, !channel) => {
                return Err(failure);
            }
        }
    }
}

/// Sends a frame every 100 ms for `time`.
async fn frames_for(frames: &mpsc::UnboundedSender<Frame>, time: Duration) {
    let ends = Instant::now() + time;
    while Instant::now() < ends {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = frames.send(Frame::Other);
    }
}

fn s(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

/// A 15 s pause in the connection and another in the GFX wait, with frames coming all the while
/// and one at once after the pause: 9 s of running time in all, under both limits, so it opens.
/// The deadlines as instants (`timeout_at`, `sleep_until`) failed it at the first pause's end.
#[tokio::test(start_paused = true)]
async fn an_open_across_pauses_opens() {
    let (connected, connection) = oneshot::channel();
    let (frames, inbox) = mpsc::unbounded_channel();
    let opening = tokio::spawn(open(connection, inbox));
    tokio::time::sleep(s(2)).await;
    tokio::time::advance(s(15)).await;
    tokio::time::sleep(s(2)).await;
    connected.send(()).unwrap();
    frames_for(&frames, s(3)).await;
    tokio::time::advance(s(15)).await;
    frames.send(Frame::Other).unwrap();
    tokio::time::sleep(s(1)).await;
    frames.send(Frame::Channel).unwrap();
    tokio::time::sleep(s(1)).await;
    assert!(!opening.is_finished());
    frames.send(Frame::Opened).unwrap();
    assert_eq!(opening.await.unwrap(), Ok(()));
}

/// A server that never answers the connection fails as it did: `timed out` at [`OPEN_TIMEOUT`].
#[tokio::test(start_paused = true)]
async fn a_silent_connection_fails_at_the_open_limit() {
    let started = Instant::now();
    let (_connected, connection) = oneshot::channel();
    let (_frames, inbox) = mpsc::unbounded_channel();
    let failed = open(connection, inbox).await.unwrap_err();
    assert_eq!(failed, (FailCode::TargetUnreachable, "timed out".into()));
    assert_eq!(started.elapsed(), OPEN_TIMEOUT);
}

/// A server that never starts the graphics channel fails at [`GFX_TIMEOUT`] of activation, its
/// frames notwithstanding; with a pause in that wait, the pause later.
#[tokio::test(start_paused = true)]
async fn no_graphics_channel_fails_at_the_gfx_limit() {
    for pause in [None, Some(s(15))] {
        let started = Instant::now();
        let (connected, connection) = oneshot::channel();
        let (frames, inbox) = mpsc::unbounded_channel();
        let opening = tokio::spawn(open(connection, inbox));
        tokio::time::sleep(s(1)).await;
        connected.send(()).unwrap();
        frames_for(&frames, s(3)).await;
        if let Some(pause) = pause {
            tokio::time::advance(pause).await;
        }
        let failed = opening.await.unwrap().unwrap_err();
        assert_eq!(failed.0, FailCode::TargetUnsupported, "{failed:?}");
        let took = started.elapsed() - pause.unwrap_or_default();
        assert!(
            took >= s(11) && took <= s(11) + crate::pause::TICK,
            "{pause:?}: {took:?}"
        );
    }
}

/// A server that starts the channel and never confirms fails at the open's deadline, counted
/// from the dial: what the connection took is gone from it.
#[tokio::test(start_paused = true)]
async fn no_confirm_fails_at_the_open_limit() {
    let started = Instant::now();
    let (connected, connection) = oneshot::channel();
    let (frames, inbox) = mpsc::unbounded_channel();
    let opening = tokio::spawn(open(connection, inbox));
    tokio::time::sleep(s(4)).await;
    connected.send(()).unwrap();
    frames.send(Frame::Channel).unwrap();
    tokio::spawn(async move { frames_for(&frames, s(20)).await });
    let failed = opening.await.unwrap().unwrap_err();
    assert_eq!(failed, (FailCode::TargetUnreachable, "timed out".into()));
    let took = started.elapsed();
    assert!(
        took >= OPEN_TIMEOUT && took <= OPEN_TIMEOUT + crate::pause::TICK,
        "{took:?}"
    );
}
