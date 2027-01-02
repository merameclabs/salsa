//! A lane: the edge's side of something that moves files. Behind it is a session's own adapter,
//! the adapter of a files connection, or a task of the edge's own that plays one (a way with no
//! adapter). It carries [`ToAdapter::File`] steps, each answered by its number, and the few other
//! messages about files; what comes back unasked is its owner's ([`super::session`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use salsa_ipc::{FileAnswer, FileStep, JobError, JobErrorCode, ToAdapter};
use salsa_proto::files;
use tokio::sync::{mpsc, oneshot};

use crate::hub::FileReply;

/// Steps waiting for their answers, by number.
type Waiting = HashMap<u64, oneshot::Sender<FileReply>>;

#[derive(Debug)]
pub(crate) struct Lane {
    to: mpsc::Sender<ToAdapter>,
    next_step: AtomicU64,
    next_transfer: AtomicU64,
    /// `None` once the other side is gone.
    waiting: Mutex<Option<Waiting>>,
}

/// A step on its way. Its answer is dropped with it.
#[derive(Debug)]
pub(crate) struct Pending {
    lane: Arc<Lane>,
    id: u64,
    answer: oneshot::Receiver<FileReply>,
}

impl Pending {
    pub(crate) async fn answer(mut self) -> FileReply {
        (&mut self.answer).await.unwrap_or_else(|_| Err(gone()))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(waiting) = self.lane.waiting().as_mut() {
            waiting.remove(&self.id);
        }
    }
}

/// The error of a step whose lane is gone.
fn gone() -> JobError {
    JobError {
        code: JobErrorCode::TargetUnavailable,
        message: "the connection that moves the files has ended".into(),
    }
}

impl Lane {
    /// A lane to what reads `to`. Its transfers are numbered from `first`: past those an earlier
    /// edge may have left open there ([`FileStep::Held`]).
    pub(crate) fn new(to: mpsc::Sender<ToAdapter>, first: u64) -> Arc<Self> {
        Arc::new(Self {
            to,
            next_step: AtomicU64::new(1),
            next_transfer: AtomicU64::new(first),
            waiting: Mutex::new(Some(HashMap::new())),
        })
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Option<Waiting>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new transfer's (or offer's) number.
    pub(crate) fn number(&self) -> u64 {
        self.next_transfer.fetch_add(1, Ordering::Relaxed)
    }

    /// Queues a step, once there is room, behind those queued before it.
    pub(crate) async fn start(self: &Arc<Self>, transfer: u64, step: FileStep) -> Pending {
        let id = self.next_step.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        // Without a map the reply drops here, and the answer is that the lane is gone.
        if let Some(waiting) = self.waiting().as_mut() {
            waiting.insert(id, reply);
        }
        let pending = Pending {
            lane: self.clone(),
            id,
            answer,
        };
        if !self.tell(ToAdapter::File { id, transfer, step }).await {
            self.close();
        }
        pending
    }

    /// A step, and its answer.
    pub(crate) async fn step(self: &Arc<Self>, transfer: u64, step: FileStep) -> FileReply {
        self.start(transfer, step).await.answer().await
    }

    /// Stops a transfer, wherever it is, and waits until the other side has (its file closed, an
    /// upload's temporary file removed), at most [`super::CANCEL_WAIT`].
    pub(crate) async fn cancel(self: &Arc<Self>, transfer: u64) {
        let stopped = self.step(transfer, FileStep::Cancel);
        let _ = tokio::time::timeout(super::CANCEL_WAIT, stopped).await;
    }

    /// Queues another message; false once nothing reads it.
    pub(crate) async fn tell(&self, message: ToAdapter) -> bool {
        self.to.send(message).await.is_ok()
    }

    /// `FromAdapter::File`.
    pub(crate) fn answered(&self, id: u64, answer: Result<FileAnswer, JobError>) {
        let waiter = self.waiting().as_mut().and_then(|w| w.remove(&id));
        if let Some(waiter) = waiter {
            let _ = waiter.send(answer.map(sized));
        }
    }

    /// The other side is gone: every step waiting, and every later one, fails.
    pub(crate) fn close(&self) {
        *self.waiting() = None;
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.waiting().is_none() || self.to.is_closed()
    }
}

/// `answer` without the sizes nobody can mean: no page holds them, and sums of them overflow.
fn sized(mut answer: FileAnswer) -> FileAnswer {
    match &mut answer {
        FileAnswer::Opened { size, .. } => *size = files::size(*size),
        FileAnswer::Item(Some(item)) => item.size = files::size(item.size),
        FileAnswer::Stat { entry, .. } => entry.size = files::size(entry.size),
        FileAnswer::Listing { entries, .. } => {
            for entry in entries {
                entry.size = files::size(entry.size);
            }
        }
        _ => {}
    }
    answer
}
