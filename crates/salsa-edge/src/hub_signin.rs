//! A tls target's sign-in. A host without NLA logs on
//! the account of the Client Info PDU itself, and xrdp's refusal says nothing on the wire: its
//! window manager draws its "Connection Log" window (`salsa frame`'s [`FromFrame::XrdpLog`]) and
//! waits. So the adapter's `Opened` of an rdp target with `auth = "tls"` is held, and the session
//! with it:
//!
//! - **While held,** the display stream goes to `salsa frame` alone, which acks it, and is kept
//!   for the viewers. No one is told of the session, and nothing is audited.
//! - **A refusal** (`XrdpLog`) ends the open `auth_failed`, as an NLA target's refused CredSSP
//!   does: the opener, or the agent, hears it, and the audit records no session.
//! - **The open** goes on at once when the picture can't be xrdp's own (`salsa frame`'s
//!   [`FromFrame::Desktop`]): xrdp's screen, with its log window or without, is one colour along
//!   the screen's top and left edges, and a picture that isn't is a desktop the host drew for an
//!   account it signed in. Most desktops are told so by their first picture (a wallpaper, a
//!   panel), and their open waits for nothing.
//! - **Otherwise** it goes on [`SETTLE`] after the host drew its desktop with no refusal, or
//!   [`MOST`] after `Opened` whatever came: a host that draws nothing yet opens as it did. *Drew*
//!   is `salsa frame`'s [`FromFrame::Drawn`], a picture first more than a plain screen: xrdp's
//!   own, while it logs on, is plain (0.10's with a stray pixel). Its log window is drawn at once
//!   (and its `XrdpLog` comes before the `Done` of the picture that has it), well within `SETTLE`
//!   of a first part of it that counts as drawn: that part alone can't be told from a desktop
//!   whose edges are one colour, which is what the wait is for.
//! - **Then** the kept stream goes to the viewers, in order.
//! - **A lean target's** sessions open full ([`super::open_served`]), as a legacy host's do: only
//!   `salsa frame` tells the refusal. A lean session, had one been made, isn't held.
//!
//! [`FromFrame::XrdpLog`]: salsa_ipc::frame::FromFrame::XrdpLog
//! [`FromFrame::Drawn`]: salsa_ipc::frame::FromFrame::Drawn
//! [`FromFrame::Desktop`]: salsa_ipc::frame::FromFrame::Desktop

use std::time::Duration;

use salsa_ipc::{DisplayOut, FailCode};
use tokio::time::Instant;

use super::HubTask;

/// How long after the host drew its desktop no refusal must come before the open goes on.
pub(crate) const SETTLE: Duration = Duration::from_secs(1);
/// The longest an `Opened` is held.
pub(crate) const MOST: Duration = Duration::from_secs(20);
/// The most display bytes kept while held: past them the open goes on.
pub(crate) const MOST_BYTES: usize = 64 << 20;

/// What the open's refusal says.
pub(crate) const REFUSED: &str = "the RDP host refused the sign-in: xrdp showed its Connection Log \
     (login failed), which says nothing on the wire";

/// A held open's state.
#[derive(Debug, Default)]
pub(crate) struct SignIn {
    /// When the adapter said `Opened`: `None` before.
    opened: Option<Instant>,
    /// When the host drew its desktop (`salsa frame`'s `Drawn`).
    drawn: Option<Instant>,
    /// The picture can't be xrdp's own (`salsa frame`'s `Desktop`): the open went on at it.
    desktop: bool,
    /// The display stream since, for the viewers, and its bytes.
    kept: Vec<Vec<DisplayOut>>,
    bytes: usize,
}

impl SignIn {
    /// The adapter said `Opened`, at `now`.
    pub(crate) fn hold(&mut self, now: Instant) {
        self.opened.get_or_insert(now);
    }

    /// Whether `Opened` is held.
    pub(crate) fn holds(&self) -> bool {
        self.opened.is_some()
    }

    /// `salsa frame` said the host drew its desktop, at `now`.
    pub(crate) fn drawn(&mut self, now: Instant) {
        if self.holds() {
            self.drawn.get_or_insert(now);
        }
    }

    /// `salsa frame` said the picture can't be xrdp's own.
    pub(crate) fn desktop(&mut self) {
        self.desktop = true;
    }

    /// When the open goes on, while held.
    pub(crate) fn due(&self) -> Option<Instant> {
        let most = self.opened? + MOST;
        Some(self.drawn.map_or(most, |drawn| most.min(drawn + SETTLE)))
    }
}

impl HubTask {
    /// A batch of the display stream while `Opened` is held: kept for the viewers. Past
    /// [`MOST_BYTES`] the open goes on.
    pub(super) async fn hold_display(&mut self, batch: Vec<DisplayOut>, controller: &str) {
        let Some(signin) = &mut self.signin else {
            return;
        };
        signin.bytes += batch.iter().map(|m| m.message.len()).sum::<usize>();
        signin.kept.push(batch);
        if signin.bytes > MOST_BYTES {
            tracing::info!(bytes = signin.bytes, "the held open kept its most bytes");
            self.signin_open(controller).await;
        }
    }

    /// Whether a tls target's `Opened` is held.
    pub(super) fn signin_holds(&self) -> bool {
        self.signin.as_ref().is_some_and(SignIn::holds)
    }

    /// The held open goes on: the opener hears `Opened`, then the stream kept since.
    pub(super) async fn signin_open(&mut self, controller: &str) {
        let Some(signin) = self.signin.take_if(|s| s.holds()) else {
            return;
        };
        tracing::info!(
            waited_ms = signin.opened.map(|o| o.elapsed().as_millis()),
            drawn = signin.drawn.is_some(),
            desktop = signin.desktop,
            "the sign-in shows no refusal"
        );
        self.adapter_opened(controller).await;
        for batch in signin.kept {
            self.route_display(batch, Instant::now()).await;
        }
        // The rungs waited for the open (`ready`).
        self.update_rungs();
    }

    /// `salsa frame`'s picture shows xrdp's Connection Log: while held, the open fails
    /// `auth_failed`. After the open it is the session's own picture.
    pub(super) fn xrdp_log(&mut self, controller: &str) -> Option<Option<super::Closed>> {
        if self.signin.take_if(|s| s.holds()).is_none() {
            tracing::info!("xrdp's Connection Log, after the open: left to the session");
            return None;
        }
        tracing::info!("xrdp's Connection Log while the open was held: the sign-in was refused");
        self.stop_session();
        self.open_failed(controller, FailCode::AuthFailed, REFUSED.to_owned());
        Some(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_open_goes_on_after_the_desktop_is_drawn_or_at_the_most() {
        let mut s = SignIn::default();
        assert_eq!(s.due(), None);
        // Before `Opened`, a drawn picture doesn't count.
        let t0 = Instant::now();
        s.drawn(t0);
        assert!(!s.holds());
        s.hold(t0);
        assert_eq!(s.due(), Some(t0 + MOST));
        // Drawn: SETTLE after; a second `Drawn` or `Opened` doesn't move it.
        let drawn = t0 + Duration::from_secs(3);
        s.drawn(drawn);
        assert_eq!(s.due(), Some(drawn + SETTLE));
        s.drawn(drawn + Duration::from_millis(500));
        s.hold(t0 + Duration::from_secs(5));
        assert_eq!(s.due(), Some(drawn + SETTLE));
        // Drawn late: the most still bounds it.
        let mut s = SignIn::default();
        s.hold(t0);
        s.drawn(t0 + MOST - Duration::from_millis(100));
        assert_eq!(s.due(), Some(t0 + MOST));
    }
}
