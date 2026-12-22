//! Autodetect on the person's link (`docs/design/display-and-media.md` §2.3). A
//! person's session connects with `connectionType = AUTODETECT` ([`super::connect::config`]),
//! and the target measures the link to its client with autodetect requests on the MCS message
//! channel. The client it measures is the gateway, a LAN away: answered as IronRDP answers them
//! (at once, from the target leg's bytes), they would size the target's stream to the gateway's
//! link rather than the person's. So the session answers the continuous requests itself, before
//! IronRDP sees them, from the [`Link`] the edge tells it (`ToAdapter::Link`):
//!
//! - **RTT** (`0x0001`): the answer waits the link's `rtt`, after the target leg's own.
//! - **Bandwidth** (`0x0014` … `0x0429`): every byte the target sends while the window is open
//!   counts ([MS-RDPBCGR] 3.2.5.14), and the Stop's answer reports them over the time they took
//!   on the target leg, or the time the person's link takes to carry what they became, whichever
//!   is longer. What they became is the display stream the session emitted meanwhile, which the
//!   edge's `kbps` measures too: the graphics channel's bytes come ZGFX-compressed, and leave
//!   decompressed (the edge packs them again per viewer), so the two sides' bytes differ. The
//!   target then reads its own bytes over the person's time: the rate its stream gets through.
//! - **Network Characteristics Result**: what the target concluded, for the dev stats and the
//!   log.
//!
//! A link of 0 ms and no bound (the edge's default, and an agent's session, which the edge
//! tells nothing) answers as the target leg would. Connect-time requests come before any link:
//! IronRDP's connector answers them from the target leg (the design's row without a passthrough
//! primary). Agents keep `LAN`: under `AUTODETECT` Windows ignores the
//! client's performance flags, which theirs rely on.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_core::{WriteBuf, decode};
use ironrdp_pdu::Action;
use ironrdp_pdu::rdp::autodetect::{
    AutoDetectReqPdu, AutoDetectRequest, AutoDetectResponse, AutoDetectRspPdu,
    BW_RESULTS_CONTINUOUS, BW_START_RELIABLE_UDP, BW_STOP_RELIABLE_UDP, RTT_REQUEST_CONTINUOUS,
};
use ironrdp_pdu::rdp::headers::BasicSecurityHeaderFlags;

use crate::recorder::lock;

/// The most RTT answers that wait for the link at once. The target sends the requests, so their
/// queue is bounded: one more is dropped unanswered, as a request lost on the way would be. A
/// target measuring its link has a request or a few in flight, far under this.
pub const WAITING_MAX: usize = 256;

/// The link the edge says the session's viewer is on: what the answers report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Link {
    /// An RTT answer waits this long.
    pub rtt: Duration,
    /// A bandwidth answer reports no more than this, kilobits a second; 0 for no bound.
    pub kbps: u32,
}

/// What the session's autodetect did, for the dev stats (`autodetect`).
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub link: Link,
    /// RTT requests answered, and of them the ones that waited for the link; and those dropped
    /// because [`WAITING_MAX`] answers already waited.
    pub rtt_answers: u64,
    pub rtt_delayed: u64,
    pub rtt_dropped: u64,
    /// Bandwidth measurements answered, and the newest: its bytes, the display stream's bytes
    /// they became, the target leg's time, the time reported and the rate that makes (kbit/s).
    pub bandwidth_answers: u64,
    pub last_bytes: u32,
    pub last_display_bytes: u64,
    pub last_measured_ms: u32,
    pub last_reported_ms: u32,
    pub last_kbps: u32,
    /// The target's newest Network Characteristics Result: base RTT, bandwidth (kbit/s) and
    /// average RTT, as it sent them.
    pub result: Option<(Option<u32>, Option<u32>, u32)>,
    pub results: u64,
}

impl Report {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "link": {
                "rtt_ms": u64::try_from(self.link.rtt.as_millis()).unwrap_or(u64::MAX),
                "kbps": self.link.kbps,
            },
            "rtt_answers": self.rtt_answers,
            "rtt_delayed": self.rtt_delayed,
            "rtt_dropped": self.rtt_dropped,
            "bandwidth_answers": self.bandwidth_answers,
            "last_bandwidth": (self.bandwidth_answers > 0).then(|| serde_json::json!({
                "bytes": self.last_bytes,
                "display_bytes": self.last_display_bytes,
                "measured_ms": self.last_measured_ms,
                "reported_ms": self.last_reported_ms,
                "kbps": self.last_kbps,
            })),
            "results": self.results,
            "result": self.result.map(|(base, kbps, average)| serde_json::json!({
                "base_rtt_ms": base,
                "bandwidth_kbps": kbps,
                "average_rtt_ms": average,
            })),
        })
    }
}

/// An open bandwidth window: when its Start came, the bytes since, and the display stream's
/// count then.
#[derive(Debug, Clone, Copy)]
struct Window {
    started: Instant,
    bytes: u64,
    display_at: u64,
}

/// The session's autodetect: the requests it answers, and the answers that wait.
#[derive(Debug)]
pub struct Autodetect {
    message_channel_id: Option<u16>,
    user_channel_id: u16,
    window: Option<Window>,
    /// RTT answers that wait for the link's RTT, as bytes for the server, oldest first.
    later: VecDeque<(Instant, Vec<u8>)>,
    report: Arc<Mutex<Report>>,
    /// The session's stats: the display stream's bytes emitted. Without them (`salsa rdp
    /// probe`), a window's display bytes are its own.
    display: Option<Arc<super::Stats>>,
}

/// What [`Autodetect::frame`] made of a PDU.
#[derive(Debug, PartialEq, Eq)]
pub enum Intercepted {
    /// Not an autodetect request: it goes on to IronRDP.
    Pass,
    /// An autodetect request, answered here: these bytes go to the server now, if any.
    Answered(Option<Vec<u8>>),
}

impl Autodetect {
    pub fn new(message_channel_id: Option<u16>, user_channel_id: u16) -> Self {
        Self {
            message_channel_id,
            user_channel_id,
            window: None,
            later: VecDeque::new(),
            report: Arc::default(),
            display: None,
        }
    }

    /// The report the dev stats read.
    pub fn report(&self) -> Arc<Mutex<Report>> {
        self.report.clone()
    }

    /// Reports into the session's stats from now on, and counts its display stream.
    pub fn share(&mut self, stats: Arc<super::Stats>) {
        *lock(&stats.autodetect) = lock(&self.report).clone();
        self.report = stats.autodetect.clone();
        self.display = Some(stats);
    }

    /// The display stream's bytes emitted so far.
    fn display_bytes(&self) -> Option<u64> {
        use crate::vnc::DisplayBytes as _;
        self.display
            .as_ref()
            .map(|s| s.display_bytes().load(std::sync::atomic::Ordering::Relaxed))
    }

    /// The edge's link from now on. Answers already waiting keep their time.
    pub fn set_link(&mut self, link: Link) {
        lock(&self.report).link = link;
    }

    fn link(&self) -> Link {
        lock(&self.report).link
    }

    /// One PDU from the server, read at `now`: counted while a bandwidth window is open, and
    /// answered here when it is an autodetect request on the message channel.
    pub fn frame(&mut self, action: Action, frame: &[u8], now: Instant) -> Intercepted {
        if let Some(window) = &mut self.window {
            window.bytes += frame.len() as u64;
        }
        let Some(message_channel_id) = self.message_channel_id else {
            return Intercepted::Pass;
        };
        if action != Action::X224 {
            return Intercepted::Pass;
        }
        let Ok(ctx) = ironrdp_pdu::mcs::decode_send_data_indication(frame) else {
            return Intercepted::Pass;
        };
        if ctx.channel_id != message_channel_id {
            return Intercepted::Pass;
        }
        // IronRDP's own test of the header: the sequence-number flags don't count.
        let Ok(pdu) = decode::<AutoDetectReqPdu>(ctx.user_data) else {
            return Intercepted::Pass;
        };
        let flags = pdu.security_header.flags.difference(
            BasicSecurityHeaderFlags::RESET_SEQNO | BasicSecurityHeaderFlags::IGNORE_SEQNO,
        );
        if flags != BasicSecurityHeaderFlags::AUTODETECT_REQ {
            return Intercepted::Pass;
        }
        Intercepted::Answered(self.request(pdu.request, now))
    }

    /// An autodetect request at `now`: the answer that goes now, if any (an RTT answer that
    /// waits goes by [`Self::due`]).
    fn request(&mut self, request: AutoDetectRequest, now: Instant) -> Option<Vec<u8>> {
        let link = self.link();
        match request {
            AutoDetectRequest::RttRequest {
                sequence_number,
                request_type: RTT_REQUEST_CONTINUOUS,
            } => {
                let answer = self.encode(AutoDetectResponse::RttResponse { sequence_number })?;
                let mut report = lock(&self.report);
                if link.rtt.is_zero() {
                    report.rtt_answers += 1;
                    return Some(answer);
                }
                if self.later.len() >= WAITING_MAX {
                    report.rtt_dropped += 1;
                    tracing::debug!(sequence_number, "dropping an RTT request: too many wait");
                    return None;
                }
                report.rtt_answers += 1;
                report.rtt_delayed += 1;
                // Answers go in order: each waits for the one before it.
                let at = self
                    .later
                    .back()
                    .map_or(now + link.rtt, |(at, _)| (*at).max(now + link.rtt));
                self.later.push_back((at, answer));
                None
            }
            AutoDetectRequest::BandwidthMeasureStart {
                request_type: BW_START_RELIABLE_UDP,
                ..
            } => {
                self.window = Some(Window {
                    started: now,
                    bytes: 0,
                    display_at: self.display_bytes().unwrap_or(0),
                });
                None
            }
            AutoDetectRequest::BandwidthMeasureStop {
                sequence_number,
                request_type: BW_STOP_RELIABLE_UDP,
                ..
            } => {
                let (bytes, display, measured) = match self.window.take() {
                    Some(w) => (
                        w.bytes,
                        self.display_bytes()
                            .map_or(w.bytes, |d| d.saturating_sub(w.display_at)),
                        now.saturating_duration_since(w.started),
                    ),
                    None => (0, 0, Duration::ZERO),
                };
                let measured_ms = millis(measured);
                let reported_ms = reported_ms(display, measured_ms, link.kbps);
                let byte_count = u32::try_from(bytes).unwrap_or(u32::MAX);
                {
                    let mut report = lock(&self.report);
                    report.bandwidth_answers += 1;
                    report.last_bytes = byte_count;
                    report.last_display_bytes = display;
                    report.last_measured_ms = measured_ms;
                    report.last_reported_ms = reported_ms;
                    report.last_kbps = kbps(bytes, reported_ms);
                }
                self.encode(AutoDetectResponse::BandwidthMeasureResults {
                    sequence_number,
                    response_type: BW_RESULTS_CONTINUOUS,
                    time_delta_ms: reported_ms,
                    byte_count,
                })
            }
            AutoDetectRequest::NetworkCharacteristicsResult {
                base_rtt_ms,
                bandwidth_kbps,
                average_rtt_ms,
                ..
            } => {
                tracing::info!(
                    base_rtt_ms,
                    bandwidth_kbps,
                    average_rtt_ms,
                    "rdp network characteristics"
                );
                let mut report = lock(&self.report);
                report.results += 1;
                report.result = Some((base_rtt_ms, bandwidth_kbps, average_rtt_ms));
                None
            }
            // Connect-time requests belong to the connection sequence, and lossy UDP's to a
            // transport that is off: neither is answered here.
            request => {
                tracing::debug!(?request, "not answering an autodetect request");
                None
            }
        }
    }

    /// When the oldest waiting answer is due.
    pub fn due(&self) -> Option<Instant> {
        self.later.front().map(|(at, _)| *at)
    }

    /// The waiting answers due at `now`, in order.
    pub fn take_due(&mut self, now: Instant) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while self.later.front().is_some_and(|(at, _)| *at <= now) {
            out.extend(self.later.pop_front().map(|(_, a)| a));
        }
        out
    }

    fn encode(&self, response: AutoDetectResponse) -> Option<Vec<u8>> {
        let mut buf = WriteBuf::new();
        let channel = self.message_channel_id?;
        match ironrdp_pdu::mcs::encode_send_data_request(
            self.user_channel_id,
            channel,
            &AutoDetectRspPdu::new(response),
            &mut buf,
        ) {
            Ok(_) => Some(buf.into_inner()),
            Err(e) => {
                tracing::warn!("encoding an autodetect answer: {e}");
                None
            }
        }
    }
}

fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

/// The `timeDelta` a bandwidth answer reports for a window the target leg carried in
/// `measured_ms`, whose display stream was `bytes`: at least the time they take at `kbps`
/// (rounded up), and at least 1 ms, which the target divides by. `kbps` 0 is no bound.
pub fn reported_ms(bytes: u64, measured_ms: u32, kbps: u32) -> u32 {
    let at_link = if kbps == 0 {
        0
    } else {
        // bits / (kbit/s) = ms.
        u32::try_from((bytes * 8).div_ceil(u64::from(kbps))).unwrap_or(u32::MAX)
    };
    measured_ms.max(at_link).max(1)
}

/// The rate (kbit/s) `bytes` over `ms` makes, as the target computes it.
pub fn kbps(bytes: u64, ms: u32) -> u32 {
    u32::try_from(bytes * 8 / u64::from(ms.max(1))).unwrap_or(u32::MAX)
}

#[cfg(test)]
#[path = "autodetect_tests.rs"]
mod tests;
