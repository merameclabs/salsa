//! The Display Control channel (MS-RDPEDISP): a person's session asks the
//! host for the desktop its controller's page wants, one change at a time.
//!
//! - **The channel:** `Microsoft::Windows::RDS::DisplayControl`, IronRDP's `DisplayControlClient`
//!   on the session's DRDYNVC client ([`super::drdynvc`]). The host opens it and sends its caps;
//!   a host that never does (FreeRDP's stock shadow server) keeps its size.
//! - **The state** ([`Disp`]): what the page wants, what the desktop is, the last layout sent, and
//!   the one in flight. A layout goes only when the caps came, no reactivation runs, nothing is in
//!   flight, and the newest wanted size differs from both the desktop and the last one sent. So
//!   the newest wins, the sizes between are never sent, and a layout the host didn't honour isn't
//!   sent again until the page asks for another.
//! - **The answer** is the next `ResetGraphics` (its `Layout`), whatever its size, or
//!   [`DISP_ANSWER_TIMEOUT`] without one. Windows resizes in-channel; FreeRDP's shadow server
//!   reactivates first; both then reset the graphics.
//! - **Bounded:** everything here is a handful of sizes and counters, whatever the number of
//!   `DesktopResize`s.

use std::time::{Duration, Instant};

use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_svc::SvcMessage;
use serde_json::{Value, json};

/// How long a layout waits for the host's `ResetGraphics` before the flight ends unanswered.
pub const DISP_ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// The scale of a desktop opened without `Open.scale`: 100 %.
pub const DEFAULT_SCALE: u16 = 100;

/// A desktop's size in pixels and its scale in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u16,
    pub height: u16,
    pub scale: u16,
}

impl Size {
    pub fn new(width: u16, height: u16, scale: u16) -> Self {
        Self {
            width,
            height,
            scale,
        }
    }

    fn json(self) -> Value {
        json!({"width": self.width, "height": self.height, "scale": self.scale})
    }
}

/// The host's caps (`DISPLAYCONTROL_CAPS_PDU`): the most monitors, and the largest monitor area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub monitors: u32,
    pub area: u64,
}

/// A person's session's Display Control state. The session calls [`Disp::next`]
/// after the caps come, after every `DesktopResize`, after every `Layout`, at the end of a
/// reactivation and when a wait times out, and sends what it returns.
#[derive(Debug, Clone)]
pub struct Disp {
    caps: Option<Caps>,
    wanted: Size,
    desktop: Size,
    last_sent: Option<Size>,
    /// When the layout in flight went, while it waits for its answer.
    in_flight: Option<Instant>,
    sent: u64,
    answered: u64,
    timed_out: u64,
}

impl Disp {
    /// `wanted` is `OpenRdp`'s size and scale (100 without one); `desktop` the connection's
    /// size, at the connect-time scale.
    pub fn new(wanted: Size, desktop: Size) -> Self {
        Self {
            caps: None,
            wanted,
            desktop,
            last_sent: None,
            in_flight: None,
            sent: 0,
            answered: 0,
            timed_out: 0,
        }
    }

    /// The channel is ready: the host's caps came.
    pub fn caps(&mut self, caps: Caps) {
        self.caps = Some(caps);
    }

    pub fn ready(&self) -> bool {
        self.caps.is_some()
    }

    /// The controller's `DesktopResize`: it replaces what was wanted.
    pub fn want(&mut self, wanted: Size) {
        self.wanted = wanted;
    }

    /// A `Layout` (a `ResetGraphics`): it ends the flight, whatever its size, and the desktop
    /// takes its size and the scale of the layout it answered. With nothing in flight the desktop
    /// keeps its scale.
    pub fn layout(&mut self, width: u16, height: u16) {
        let scale = match (self.in_flight.take(), self.last_sent) {
            (Some(_), Some(sent)) => {
                self.answered += 1;
                sent.scale
            }
            _ => self.desktop.scale,
        };
        self.desktop = Size::new(width, height, scale);
    }

    /// When the layout in flight times out.
    pub fn deadline(&self) -> Option<Instant> {
        self.in_flight.map(|at| at + DISP_ANSWER_TIMEOUT)
    }

    /// Ends a flight that has waited [`DISP_ANSWER_TIMEOUT`] by `now`, unanswered; whether it did.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.deadline().is_some_and(|at| at <= now) {
            self.in_flight = None;
            self.timed_out += 1;
            return true;
        }
        false
    }

    /// The layout to send now, if the rule allows one; it is then in flight from `now`.
    pub fn next(&mut self, reactivating: bool, now: Instant) -> Option<Size> {
        if self.caps.is_none()
            || reactivating
            || self.in_flight.is_some()
            || self.wanted == self.desktop
            || Some(self.wanted) == self.last_sent
        {
            return None;
        }
        self.last_sent = Some(self.wanted);
        self.in_flight = Some(now);
        self.sent += 1;
        Some(self.wanted)
    }

    /// The dev stats' `disp`: `{"ready", "caps": {"monitors", "area"} or null, "wanted",
    /// "desktop", "last_sent" or null, "in_flight", "sent", "answered", "timed_out"}`, each size
    /// `{"width", "height", "scale"}`.
    pub fn json(&self) -> Value {
        json!({
            "ready": self.ready(),
            "caps": self.caps.map(|c| json!({"monitors": c.monitors, "area": c.area})),
            "wanted": self.wanted.json(),
            "desktop": self.desktop.json(),
            "last_sent": self.last_sent.map(Size::json),
            "in_flight": self.in_flight.is_some(),
            "sent": self.sent,
            "answered": self.answered,
            "timed_out": self.timed_out,
        })
    }
}

/// The channel's processor for a person's session's DRDYNVC client. Its caps are read from it
/// after each PDU ([`super::stage::Stage::display_control_caps`]): it sends nothing of its own.
pub fn client() -> DisplayControlClient {
    DisplayControlClient::new(|_| Ok(Vec::new()))
}

/// The monitor layout for `size`: one primary monitor at (0, 0), its orientation
/// from its sides, `DesktopScaleFactor` the scale and `DeviceScaleFactor` its device scale, no
/// physical size, fitted to the host's caps (a smaller area keeps the aspect).
pub fn encode_layout(
    client: &DisplayControlClient,
    channel_id: u32,
    size: Size,
) -> ironrdp_core::EncodeResult<Vec<SvcMessage>> {
    client.encode_single_primary_monitor(
        channel_id,
        u32::from(size.width),
        u32::from(size.height),
        Some(u32::from(size.scale)),
        None,
    )
}

#[cfg(test)]
#[path = "disp_tests.rs"]
mod tests;
