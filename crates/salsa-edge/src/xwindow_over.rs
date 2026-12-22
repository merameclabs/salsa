//! The title of the window an act is in on a desktop of another machine:
//! `[x_displays]` names the desktop's X display as `SSH_TARGET:N`, an
//! SSH target on the desktop's own machine, and the read goes over an agent session on it.
//!
//! - **The reader:** one per desktop agent session, started as the desktop opens (so the first
//!   act doesn't pay the SSH handshake), with an exec session ([`Agents::connect_ssh`]) on the
//!   SSH target as the desktop's owner: audited as an agent session whose handle is the
//!   desktop's, and recorded as every agent session is. It asks the adapter for each title
//!   (`ToAdapter::Window`, `salsa_adapter`'s `xrelay`), and ends with the desktop session, or
//!   when its own connection ends: the next act starts another, at once when the last one had
//!   opened (a connection that broke), else at most once per [`RETRY`] (an open that failed).
//! - **Whose target:** the admin's: the pairing is `[x_displays]`'s, and the session runs only
//!   Salsa's relay, never an agent's command, so the desktop's owner needs no role on it.
//! - **Bounded:** a read waits at most [`salsa_xwindow::DEADLINE`] (and a little for the IPC),
//!   the reader's open included; a read that fails is `""`, logged at debug, as a local one.
//! - **A Windows desktop** (`SSH_TARGET:windows`): the
//!   same session asks with `ToAdapter::WindowsTitle` (`salsa_adapter`'s `winrelay`), whose
//!   relay to the window reader in the account's session costs a PowerShell start: the reader
//!   asks once as its session opens, so that the relay runs by the first act.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use salsa_ipc::{FromAdapter, ToAdapter};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tracing::Instrument;

use crate::agent::{Agent, Agents};
use crate::config::Display;
use crate::session::Event;

/// How long after a reader started a new one may start in its place, when its open failed.
pub(crate) const RETRY: Duration = Duration::from_secs(10);

/// What the edge waits beyond the adapter's own deadline: the IPC's way there and back.
const SLACK: Duration = Duration::from_millis(500);

/// How often a reader checks that its desktop session still runs.
const CHECK: Duration = Duration::from_secs(1);

/// The readers, by their desktop agent session's handle.
#[derive(Debug, Default)]
pub(crate) struct Readers {
    map: Mutex<HashMap<String, Arc<Reader>>>,
}

/// A desktop session's reader: its task's inbox, when it started, and whether its session
/// opened.
#[derive(Debug)]
struct Reader {
    asks: mpsc::Sender<Ask>,
    started: Instant,
    opened: Arc<std::sync::atomic::AtomicBool>,
}

impl Reader {
    /// Whether a new reader may take its place: it ended, and either had opened (its connection
    /// broke) or failed to open more than [`RETRY`] ago.
    fn replaceable(&self) -> bool {
        self.asks.is_closed()
            && (self.opened.load(std::sync::atomic::Ordering::SeqCst)
                || self.started.elapsed() >= RETRY)
    }
}

/// A title to read: on `display`, at `at`.
#[derive(Debug)]
struct Ask {
    display: Display,
    at: Option<(u16, u16)>,
    reply: oneshot::Sender<Result<String, String>>,
}

impl Readers {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Reader>>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The desktop session `agent`'s reader of `display` over the SSH target `over`: the running
    /// one, or one started now, unless one ended less than [`RETRY`] ago (`None`).
    fn reader(
        &self,
        agents: &Arc<Agents>,
        agent: &Arc<Agent>,
        over: &str,
        display: Display,
    ) -> Option<Arc<Reader>> {
        let mut map = self.map();
        // The readers that ended and may be replaced: their sessions' too.
        map.retain(|_, r| !r.replaceable());
        if let Some(reader) = map.get(&agent.handle) {
            return (!reader.asks.is_closed()).then(|| reader.clone());
        }
        let (asks, inbox) = mpsc::channel(16);
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = Arc::new(Reader {
            asks,
            started: Instant::now(),
            opened: opened.clone(),
        });
        map.insert(agent.handle.clone(), reader.clone());
        let task = Task {
            agents: agents.clone(),
            agent: Arc::downgrade(agent),
            owner: agent.principal.clone(),
            desk: agent.handle.clone(),
            over: over.to_owned(),
            windows: display == Display::Windows,
            opened,
        };
        let span = tracing::info_span!("window reader", handle = %agent.handle, over);
        tokio::spawn(task.run(inbox).instrument(span));
        Some(reader)
    }

    /// Starts the desktop session `agent`'s reader, when `[x_displays]` reads its target's
    /// display over an SSH target.
    pub(crate) fn warm(&self, agents: &Arc<Agents>, agent: &Arc<Agent>) {
        if let Some(xd) = agents.x_display(&agent.target)
            && let Some(over) = &xd.over
        {
            self.reader(agents, agent, over, xd.display);
        }
    }

    /// The title of the window at `at` (else with the focus) on `display` of the SSH target
    /// `over`'s machine, for the desktop session `agent`.
    pub(crate) async fn title(
        &self,
        agents: &Arc<Agents>,
        agent: &Arc<Agent>,
        over: &str,
        display: Display,
        at: Option<(u16, u16)>,
    ) -> Result<String, String> {
        let deadline = Instant::now() + salsa_xwindow::DEADLINE + SLACK;
        let reader = self.reader(agents, agent, over, display).ok_or_else(|| {
            format!("the reader over {over} failed to open less than {RETRY:?} ago")
        })?;
        let (reply, answer) = oneshot::channel();
        let ask = Ask { display, at, reply };
        let asked = async {
            reader
                .asks
                .send(ask)
                .await
                .map_err(|_| "the reader ended".to_owned())?;
            answer.await.map_err(|_| "the reader ended".to_owned())?
        };
        tokio::time::timeout_at(deadline, asked)
            .await
            .map_err(|_| format!("no title from {over} by the deadline"))?
    }
}

/// A reader's task: its session, and the reads on it.
struct Task {
    agents: Arc<Agents>,
    agent: Weak<Agent>,
    owner: String,
    /// The desktop session's handle.
    desk: String,
    over: String,
    /// Its display is a Windows desktop: it starts the relay as its session opens.
    windows: bool,
    /// Set once its session opened.
    opened: Arc<std::sync::atomic::AtomicBool>,
}

impl Task {
    async fn run(self, mut inbox: mpsc::Receiver<Ask>) {
        let target = match self.agents.ssh_target(&self.over).await {
            Ok(target) => target,
            Err(why) => {
                tracing::info!(why, "the window's reader can't start");
                return;
            }
        };
        let mut session = match self.agents.connect_ssh(&self.owner, &target).await {
            Ok(session) => session,
            Err(e) => {
                tracing::info!(
                    code = e.code.as_str(),
                    "the window's reader can't connect: {}",
                    e.message
                );
                return;
            }
        };
        self.opened.store(true, std::sync::atomic::Ordering::SeqCst);
        let audit = self.agents.audit();
        audit.opened(
            &session.id,
            &self.owner,
            "agent",
            &target.name,
            &target.ssh.user,
            Some(&self.desk),
            None,
        );
        tracing::debug!(session = %session.id, "the window's reader is open");
        // The Windows relay's start, before the first act: id 0's answer is no ask's.
        if self.windows {
            session
                .send(ToAdapter::WindowsTitle { id: 0, at: None })
                .await;
        }
        let mut pending: HashMap<u64, oneshot::Sender<Result<String, String>>> = HashMap::new();
        let mut next = 0u64;
        let mut check = tokio::time::interval(CHECK);
        let shutdown = self.agents.shutdown_token();
        let end = loop {
            tokio::select! {
                _ = shutdown.cancelled() => break "shutdown",
                ask = inbox.recv() => {
                    let Some(ask) = ask else { break "closed" };
                    next += 1;
                    pending.insert(next, ask.reply);
                    let message = match ask.display {
                        Display::X(display) => ToAdapter::Window { id: next, display, at: ask.at },
                        Display::Windows => ToAdapter::WindowsTitle { id: next, at: ask.at },
                    };
                    session.send(message).await;
                }
                event = session.event() => match event {
                    // The Windows relay's start: what failed is the admin's to see.
                    Event::Message(FromAdapter::Window { id: 0, title }) => match title {
                        Ok(_) => tracing::debug!("the window's reader reaches the account's reader"),
                        Err(why) => tracing::info!(why, "the window's reader can't read titles"),
                    },
                    Event::Message(FromAdapter::Window { id, title }) => {
                        if let Some(reply) = pending.remove(&id) {
                            let _ = reply.send(title);
                        }
                    }
                    Event::Message(FromAdapter::Failed { code, message }) => {
                        tracing::info!(?code, message, "the window's reader's session ended");
                        break "failed";
                    }
                    Event::Broken(reason) => {
                        tracing::warn!(%reason, "the window's reader's IPC broke; killing it");
                        session.kill();
                        break "failed";
                    }
                    Event::Exited(_) => break "failed",
                    _ => {}
                },
                _ = check.tick() => {
                    if self.agent.upgrade().is_none_or(|a| a.ended()) {
                        break "closed";
                    }
                }
            }
        };
        // Reads still waiting see the reader end.
        drop(pending);
        inbox.close();
        session.stop();
        audit.closed(&session.id, end);
        tracing::debug!(session = %session.id, end, "the window's reader ended");
    }
}
