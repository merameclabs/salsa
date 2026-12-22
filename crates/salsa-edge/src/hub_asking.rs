//! A tty job's watch session whose login asks keyboard-interactive questions:
//! the person who joins is there to answer them, as
//! for a terminal of their own.
//!
//! - **Waiting:** once the adapter relays the login's first prompt, the watch session's open
//!   returns ([`super::WatchOpen::Asks`]), and every `Join` until `Opened` waits for the login
//!   ([`Attach::waits`]): no slot yet, no `Joined`.
//! - **Who answers:** the session logs in with its owner's certificate (the person whose `Join`
//!   opened it), so only the owner's joins are asked ([`Link::owner`]); another person's (an
//!   admin's) waits unasked. The first of the owner's joins still waiting is sent the prompt out,
//!   and each round after it. If it leaves (its `Close`, or its connection dropping), the next of
//!   the owner's is sent the prompt out, unless it was answered; with none of the owner's left, no
//!   one can answer, and the session ends.
//! - **The end of the wait:** at `Opened` each waiting joiner gets its slot, `Joined` first, as a
//!   `Join` of an open watch session does; at a failure (`auth_failed`, `auth_timeout`, …) each
//!   gets the open's error, as an opener does.
//! - Only the owner's joins see the prompts, and only the first answers: the answer is the edge's
//!   to check, as an opener's is (`swp`'s `answer`).

use super::*;

/// A watch session's joiners waiting for its login, and the prompt out.
#[derive(Default)]
pub(crate) struct Asking {
    /// In the order they joined: the first of the owner's answers.
    waiters: Vec<Waiter>,
    /// The round relayed last, until it is answered.
    prompt: Option<salsa_proto::control::AuthPrompt>,
}

impl Asking {
    /// The prompt out was answered.
    pub(crate) fn answered(&mut self) {
        self.prompt = None;
    }
}

/// A `Join` that waits for the login: what its slot is made of at `Opened`.
struct Waiter {
    viewer_id: String,
    generation: u64,
    key: String,
    link: Link,
    egress: Egress,
}

impl HubTask {
    /// The adapter relayed a round of the login's prompts: the open's caller hears that the login
    /// asks, and the owner's first waiting join is sent it.
    pub(super) fn asked(&mut self, prompt: salsa_proto::control::AuthPrompt) {
        if let Some(opening) = self.opening.take() {
            let _ = opening.send(WatchOpen::Asks);
        }
        let asking = self.asking.get_or_insert_default();
        let echo: String = prompt
            .echo
            .iter()
            .map(|&e| if e { '1' } else { '0' })
            .collect();
        tracing::info!(
            round = prompt.round,
            prompts = prompt.prompts.len(),
            %echo,
            waiting = asking.waiters.len(),
            "a watch session's login asks"
        );
        asking.prompt = Some(prompt);
        self.send_prompt();
    }

    /// The prompt out, to the owner's first waiting join, if there is one.
    fn send_prompt(&mut self) {
        let Some(asking) = &mut self.asking else {
            return;
        };
        let Some(prompt) = asking.prompt.clone() else {
            return;
        };
        // A joiner whose connection has gone is skipped: its `Detach` follows.
        while let Some(at) = asking.waiters.iter().position(|w| w.link.owner) {
            let first = &asking.waiters[at];
            if first
                .link
                .events
                .send(ConnEvent::Prompt(prompt.clone()))
                .is_ok()
            {
                tracing::info!(viewer = %first.viewer_id, round = prompt.round, "the login's prompt relayed");
                return;
            }
            asking.waiters.remove(at);
        }
    }

    /// A `Join` while the login asks: it waits, and the owner's first is sent the prompt out.
    pub(super) fn wait_for_login(
        &mut self,
        viewer_id: String,
        generation: u64,
        key: String,
        link: Link,
        egress: Egress,
    ) {
        let Some(asking) = &mut self.asking else {
            return;
        };
        tracing::info!(viewer = %viewer_id, owner = link.owner, "a viewer waits for the watch session's login");
        // The owner's first join is the one asked.
        let asked = link.owner && !asking.waiters.iter().any(|w| w.link.owner);
        asking.waiters.push(Waiter {
            viewer_id,
            generation,
            key,
            link,
            egress,
        });
        if asked {
            self.send_prompt();
        }
    }

    /// A waiting joiner's `Close` (`closed`) or its connection's drop: `None` if `viewer_id` at
    /// `generation` isn't one. Else whether the session ends: the owner's last join left, and no
    /// one may answer (the others hear `unknown_session` at its end).
    pub(super) fn waiter_left(
        &mut self,
        viewer_id: &str,
        generation: u64,
        closed: bool,
    ) -> Option<bool> {
        let asking = self.asking.as_mut()?;
        let at = asking
            .waiters
            .iter()
            .position(|w| w.viewer_id == viewer_id && w.generation == generation)?;
        // Whether it was the one asked: the owner's first.
        let asked = asking.waiters.iter().position(|w| w.link.owner) == Some(at);
        let waiter = asking.waiters.remove(at);
        tracing::info!(viewer = %viewer_id, closed, "a viewer stopped waiting for the login");
        if closed {
            let _ = waiter
                .link
                .events
                .send(ConnEvent::Closed(closed_with(CloseReason::ClientClosed)));
        }
        // The owner's last: no one is left who may answer. (Another's join leaving before the
        // owner's arrived ends nothing: the owner's is on its way.)
        if waiter.link.owner && !asking.waiters.iter().any(|w| w.link.owner) {
            tracing::info!("no one is left to answer the login; ending the session");
            self.stop_session();
            return Some(true);
        }
        if asked {
            self.send_prompt();
        }
        Some(false)
    }

    /// The login went through: each waiting joiner gets its slot, `Joined` first.
    pub(super) async fn logged_in(&mut self) {
        let Some(asking) = self.asking.take() else {
            return;
        };
        for w in asking.waiters {
            if w.link.events.send(ConnEvent::Joined).is_err() {
                continue;
            }
            tracing::info!(viewer = %w.viewer_id, live = w.link.live, "a viewer joined");
            self.add_viewer(w.viewer_id, w.generation, w.key, w.link, w.egress)
                .await;
        }
    }

    /// The login failed, or the session ended before it: each waiting joiner hears `code`, and
    /// `said` beside it.
    pub(super) fn login_failed(&mut self, code: &str, said: Option<&str>) {
        let Some(asking) = self.asking.take() else {
            return;
        };
        for w in asking.waiters {
            let _ = w.link.events.send(ConnEvent::OpenFailed(
                code.to_owned(),
                said.map(str::to_owned),
            ));
        }
    }
}
