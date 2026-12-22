//! The link a person's rdp session answers its target's autodetect requests from
//! (`docs/design/display-and-media.md` §2.3). The adapter answers them ([`ToAdapter::Link`]);
//! this decides what it says, after each turn of the hub's loop.
//!
//! - **With a visible passthrough primary** (the acks paced by its egress: `primary` or `both`):
//!   RTT answers wait its smoothed RTT, and bandwidth answers report no more than its link's
//!   capacity ([`crate::primary`]), at least [`MIN_KBPS`]. Before the link has a sample, the
//!   target leg's.
//! - **Without one** (everyone on V, the primary hidden or away, `lean` replaying): RTT is the
//!   target leg's, and bandwidth at most [`TOP_RUNG_SHARE`] × the native rung's rate,
//!   or the target leg's while no native rung runs. A weak viewer then never degrades the source
//!   for recordings, agents or other viewers more than the rung it is sent.
//! - **The bound's unit** is the display stream's: the bytes of channel 16's messages before
//!   they are packed, which the primary's rate counts and the adapter counts as it emits them.
//!   The adapter reports the target its own (ZGFX-compressed) bytes over the time the link takes
//!   to carry what they became. The native rung's share is a rule of thumb in the same unit.
//! - **When it is told:** when the RTT moved by [`RTT_STEP`] or more, or the bound by
//!   [`KBPS_STEP`] of itself or more (a bound and none always differ). An agent's session is
//!   told nothing: it connects as `LAN`, and its target's answers are the target leg's.
//!
//! **A person's vnc session** has no autodetect: RFB's source rate is its client's requests.
//! Its adapter is told when the opener's link is full ([`ToAdapter::LinkFull`];
//! `docs/design/display-and-media.md` §6), and asks its server for nothing meanwhile:
//!
//! - **Full** is the native rung's rate control's window ([`super::rate`]): for 2 s after
//!   the link showed a queue, more bytes sent and not yet received than its incoming rate
//!   carries over its least round trip and two frame intervals: the link's bandwidth-delay
//!   product, in V's bytes, which are what crosses it. It is exactly while that window holds the
//!   rung, so a picture the encoder would drop is one the server is never asked for; a link that
//!   shows no queue has no window, and holds nothing. (A link's start, which the window holds
//!   before anything is known of the link, holds the
//!   encoder alone: a fast link's first round trip isn't a full one.)
//! - **Whose:** the slot on the native rung, the person who opened the desktop. A watcher's link
//!   holds nobody's desktop, and a rects viewer's is paced by its queue at the edge
//!   (`ViewerBackpressure`): it sends no receipts to measure a link by.
//!
//! **Tight's JPEG** (`docs/design/display-and-media.md` §6: "A passthrough primary on a LAN gets
//! self-contained rects. Every other viewer gets V."): a person's vnc opener that asked for
//! passthrough is served V, and returns to passthrough as a `full` rdp primary does
//! (at the next `Epoch`, which the hub may force, the adapter's refresh) once its V link is a
//! LAN's:
//!
//! - **A LAN** is a link whose least round trip over V (an access unit sent to its
//!   `VideoReceived`, the native rung's rate control) is at most [`LAN_TRIP`]. Back on
//!   passthrough it stays there as an rdp primary does: a page away lapses to V, and a link
//!   that falls short after the shaping goes to V until it has been healthy for 30 s
//!   ([`crate::degraded`]), a LAN again among the health's parts.
//! - **The adapter asks its server for JPEG** ([`ToAdapter::Jpeg`]) while that primary is on
//!   passthrough and visible and no rects viewer is attached: the rects path decodes no JPEG on
//!   a page without the passthrough primary's, and a rects viewer's refresh `Epoch` must come
//!   after the lossless SetEncodings, so it is told before the viewer's `AddViewer` or `Resume`.
//!   `salsa frame` decodes the same JPEGs for V, the recording, stills and agents' observations;
//!   an agent's session is never told.

use super::*;

/// The least round trip over V of a LAN (Tight's JPEG): a vnc opener on V returns to passthrough
/// once its link's is at most this.
pub(crate) const LAN_TRIP: Duration = Duration::from_millis(5);

/// Without a visible primary, a bandwidth answer reports at most this many times the native
/// rung's rate: room for `salsa frame` to compose a picture worth encoding at it.
pub(crate) const TOP_RUNG_SHARE: u32 = 2;
/// The least bound a primary's link gives: the native rung's least rate.
pub(crate) const MIN_KBPS: u32 = rate::MIN_BPS / 1000;
/// The adapter hears of an RTT that moved this much, or of a bound that moved this share.
pub(crate) const RTT_STEP: Duration = Duration::from_millis(5);
pub(crate) const KBPS_STEP: f64 = 0.1;

/// What the adapter answers from: `ToAdapter::Link`'s fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AdapterLink {
    pub(crate) rtt_ms: u32,
    /// 0 for no bound.
    pub(crate) kbps: u32,
}

impl AdapterLink {
    /// Whether the adapter, told `told`, should hear of this.
    pub(crate) fn differs(self, told: Self) -> bool {
        let rtt = self.rtt_ms.abs_diff(told.rtt_ms) >= ms(RTT_STEP);
        let kbps = match (self.kbps, told.kbps) {
            (0, 0) => false,
            (0, _) | (_, 0) => true,
            (now, then) => f64::from(now.abs_diff(then)) >= KBPS_STEP * f64::from(then),
        };
        rtt || kbps
    }
}

fn ms(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

/// The rule: `primary` is a visible passthrough primary's smoothed RTT and capacity (bytes a
/// second), when there is one; `native_bps` the native rung's rate, while it runs.
pub(crate) fn link(
    primary: Option<(Option<Duration>, Option<f64>)>,
    native_bps: Option<u32>,
) -> AdapterLink {
    match primary {
        Some((srtt, capacity)) => AdapterLink {
            rtt_ms: srtt.map_or(0, ms),
            kbps: capacity.map_or(0, |c| {
                // Bytes a second to kilobits a second, never under the floor.
                let kbps = (c * 8.0 / 1000.0).round();
                (kbps.min(f64::from(u32::MAX)) as u32).max(MIN_KBPS)
            }),
        },
        None => AdapterLink {
            rtt_ms: 0,
            kbps: native_bps.map_or(0, |bps| (bps / 1000).saturating_mul(TOP_RUNG_SHARE)),
        },
    }
}

impl HubTask {
    /// The link the adapter should answer from now.
    pub(super) fn adapter_link(&self) -> AdapterLink {
        let primary = match self.pacing() {
            primary_hub::Pacing::Primary | primary_hub::Pacing::Both => self
                .slots
                .values()
                .filter(|s| s.conn.is_some() && s.visibility == Visibility::Visible)
                .find_map(|s| s.primary.as_deref())
                .map(|p| (p.srtt(), p.capacity())),
            _ => None,
        };
        let native = self.video.rungs[Rung::Native.index()]
            .started
            .then(|| self.video.rate.as_ref().map(rate::RateControl::target))
            .flatten();
        link(primary, native)
    }

    /// Each WSS viewer's rate, which sizes its chunks and its socket's unsent bytes
    /// ([`crate::wss`]): the native rung's target for the slot on it, a passthrough primary's
    /// link's capacity for the primary, and nothing (0) for anyone else.
    pub(super) fn wss_rates(&self) {
        let native = self.video.rate.as_ref().map(rate::RateControl::target);
        for slot in self.slots.values() {
            let Some((
                _,
                Link {
                    transport: Transport::Wss { link },
                    ..
                },
            )) = &slot.conn
            else {
                continue;
            };
            let bps = if self.takes(slot, Rung::Native) {
                native
            } else {
                slot.primary
                    .as_deref()
                    .and_then(Primary::capacity)
                    .map(|c| (c * 8.0).min(f64::from(u32::MAX)) as u32)
            };
            link.rate.store(bps.unwrap_or(0), Ordering::Relaxed);
        }
    }

    /// Tells a person's rdp session's adapter the link, when it changed enough (module doc).
    pub(super) async fn tell_link(&mut self) {
        if !self.hub.rdp || self.agent.is_some() {
            return;
        }
        let now = self.adapter_link();
        let due = match self.told_link {
            Some(told) => now.differs(told),
            None => now != AdapterLink::default(),
        };
        if !due {
            return;
        }
        self.told_link = Some(now);
        self.session
            .send(ToAdapter::Link {
                rtt_ms: now.rtt_ms,
                kbps: now.kbps,
            })
            .await;
    }

    /// The viewer whose full link holds a person's vnc session's requests now (module doc): the
    /// slot on the native rung, while its rate control's window holds the rung after the link
    /// showed a queue.
    fn full_link(&self) -> Option<String> {
        let vnc = self.desktop && !self.hub.rdp && self.agent.is_none();
        // A hold of a link's start isn't of a full link: its first round trip may be a fast one.
        let full = self.video.rate_held
            && (self.video.rate.as_ref()).is_some_and(|r| r.queued(Instant::now()));
        if !vnc || self.session.display.is_none() || !full {
            return None;
        }
        self.slots
            .iter()
            .find(|(_, s)| self.takes(s, Rung::Native))
            .map(|(id, _)| id.clone())
    }

    /// Tells a person's vnc session's adapter that the opener's link filled, or has room again.
    pub(super) async fn tell_full_link(&mut self) {
        let now = self.full_link();
        if now == self.told_full {
            return;
        }
        if let Some(viewer_id) = self.told_full.take() {
            let full = false;
            self.session
                .send(ToAdapter::LinkFull { viewer_id, full })
                .await;
        }
        if let Some(viewer_id) = now.clone() {
            let full = true;
            self.session
                .send(ToAdapter::LinkFull { viewer_id, full })
                .await;
        }
        self.told_full = now;
    }

    /// A person's vnc opener's V link is a LAN's: its least round trip is at most [`LAN_TRIP`].
    pub(super) fn lan_on_v(&self) -> bool {
        (self.video.rate.as_ref())
            .and_then(rate::RateControl::min_trip)
            .is_some_and(|trip| trip <= LAN_TRIP)
    }

    /// Whether a person's vnc session's adapter should ask for Tight's JPEG now (module doc).
    fn jpeg_wanted(&self) -> bool {
        let vnc = self.desktop && !self.hub.rdp && self.agent.is_none();
        let primary =
            (self.slots.values()).any(|s| s.passthrough() && s.visibility == Visibility::Visible);
        let rects = (self.slots.values()).any(|s| s.conn.is_some() && s.egress == Egress::Rects);
        vnc && primary && !rects
    }

    /// Tells a person's vnc session's adapter whether to ask for Tight's JPEG, when that changed.
    pub(super) async fn tell_jpeg(&mut self) {
        let on = self.jpeg_wanted();
        if on == self.told_jpeg {
            return;
        }
        tracing::info!(on, "Tight's JPEG");
        self.told_jpeg = on;
        self.session.send(ToAdapter::Jpeg { on }).await;
    }

    /// The dev stats' `video.link`: what the adapter was last told, null before.
    pub(super) fn link_json(&self) -> serde_json::Value {
        self.told_link.map_or(
            serde_json::Value::Null,
            |l| serde_json::json!({"rtt_ms": l.rtt_ms, "kbps": l.kbps}),
        )
    }
}
