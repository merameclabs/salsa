//! The side-effect policy's bookkeeping on the engine thread: the dev
//! endpoint's history and totals, `terminal_policy` log lines, notices for the viewers, and
//! ZMODEM's cancel.
//!
//! - **Logs:** `terminal_policy kind= action= detail= bytes=`, at WARN when blocked and INFO
//!   when allowed; at most [`LOG_LINES`] a second per kind, the next line after a suppression
//!   carrying `suppressed=`. Payloads, URIs beyond the scheme, and clipboard text never appear:
//!   an event carries none.
//! - **Notices:** per kind and action, at most one a second. The first event opens a one-second
//!   window; every event in it is counted, and the notice goes out when the window closes,
//!   whether or not more events follow, with the count and the latest event's detail.
//! - **ZMODEM:** a transfer's start is answered with lrzsz's cancel, at most once a second.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::{Duration, Instant};

use salsa_term::{Kind, PolicyEvent};

/// The window for notices, log lines and ZMODEM cancels.
pub const WINDOW: Duration = Duration::from_secs(1);
/// Log lines per kind per [`WINDOW`].
pub const LOG_LINES: u32 = 10;
/// Events the dev endpoint keeps.
pub const HISTORY: usize = 256;
/// lrzsz's cancel: 10 × CAN, then 10 × BS.
pub const ZMODEM_CANCEL: &[u8] =
    b"\x18\x18\x18\x18\x18\x18\x18\x18\x18\x18\x08\x08\x08\x08\x08\x08\x08\x08\x08\x08";

/// A notice due to the viewers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: Kind,
    pub allowed: bool,
    pub count: u64,
    pub detail: String,
}

/// A notice window: events counted since it opened.
#[derive(Debug)]
struct Window {
    opened: Instant,
    count: u64,
    detail: String,
}

/// Log lines for one kind in the current second.
#[derive(Debug, Default)]
struct LogWindow {
    opened: Option<Instant>,
    lines: u32,
    suppressed: u64,
}

/// What the engine thread keeps about the policy.
#[derive(Debug, Default)]
pub struct PolicyState {
    history: VecDeque<PolicyEvent>,
    /// Per kind: (blocked, allowed).
    totals: BTreeMap<Kind, (u64, u64)>,
    notices: HashMap<(Kind, bool), Window>,
    logs: HashMap<Kind, LogWindow>,
    last_cancel: Option<Instant>,
}

impl PolicyState {
    /// Records an event at `now`: history, totals, the log line, the notice window. Returns
    /// whether to cancel a ZMODEM transfer.
    pub fn record(&mut self, event: PolicyEvent, now: Instant) -> bool {
        self.log(&event, now);
        let totals = self.totals.entry(event.kind).or_default();
        if event.allowed {
            totals.1 += 1;
        } else {
            totals.0 += 1;
        }
        let window = self
            .notices
            .entry((event.kind, event.allowed))
            .or_insert_with(|| Window {
                opened: now,
                count: 0,
                detail: String::new(),
            });
        window.count += 1;
        window.detail.clone_from(&event.detail);
        let cancel = event.kind == Kind::FileTransfer
            && event.detail == "zmodem"
            && self
                .last_cancel
                .is_none_or(|t| now.saturating_duration_since(t) >= WINDOW);
        if cancel {
            self.last_cancel = Some(now);
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(event);
        cancel
    }

    fn log(&mut self, e: &PolicyEvent, now: Instant) {
        let w = self.logs.entry(e.kind).or_default();
        if w.opened
            .is_none_or(|t| now.saturating_duration_since(t) >= WINDOW)
        {
            w.opened = Some(now);
            w.lines = 0;
        }
        if w.lines >= LOG_LINES {
            w.suppressed += 1;
            return;
        }
        w.lines += 1;
        // `None` records no field at all.
        let suppressed = Some(std::mem::take(&mut w.suppressed)).filter(|&n| n > 0);
        let (kind, detail) = (e.kind.as_str(), e.detail.as_str());
        if e.allowed {
            tracing::info!(
                kind = %kind,
                action = %"allowed",
                detail = %detail,
                bytes = e.bytes,
                suppressed,
                "terminal_policy"
            );
        } else {
            tracing::warn!(
                kind = %kind,
                action = %"blocked",
                detail = %detail,
                bytes = e.bytes,
                suppressed,
                "terminal_policy"
            );
        }
    }

    /// When the next notice window closes.
    pub fn next_due(&self) -> Option<Instant> {
        self.notices.values().map(|w| w.opened + WINDOW).min()
    }

    /// The notices whose window has closed by `now`.
    pub fn due(&mut self, now: Instant) -> Vec<Notice> {
        let closed: Vec<(Kind, bool)> = self
            .notices
            .iter()
            .filter(|(_, w)| w.opened + WINDOW <= now)
            .map(|(k, _)| *k)
            .collect();
        let mut out: Vec<Notice> = closed
            .into_iter()
            .filter_map(|key| {
                let w = self.notices.remove(&key)?;
                Some(Notice {
                    kind: key.0,
                    allowed: key.1,
                    count: w.count,
                    detail: w.detail,
                })
            })
            .collect();
        out.sort_by_key(|n| (n.kind, n.allowed));
        out
    }

    /// Every notice still open, for the end of the session.
    pub fn flush(&mut self) -> Vec<Notice> {
        self.due(Instant::now() + WINDOW * 2)
    }

    /// `{"events":[{"kind","action","detail","bytes"}],"totals":{"<kind>":{"blocked","allowed"}}}`.
    pub fn json(&self) -> String {
        let events: Vec<_> = self
            .history
            .iter()
            .map(|e| {
                serde_json::json!({
                    "kind": e.kind.as_str(),
                    "action": if e.allowed { "allowed" } else { "blocked" },
                    "detail": e.detail,
                    "bytes": e.bytes,
                })
            })
            .collect();
        let totals: serde_json::Map<String, serde_json::Value> = Kind::ALL
            .iter()
            .map(|k| {
                let (blocked, allowed) = self.totals.get(k).copied().unwrap_or_default();
                (
                    k.as_str().to_owned(),
                    serde_json::json!({"blocked": blocked, "allowed": allowed}),
                )
            })
            .collect();
        serde_json::json!({"events": events, "totals": totals}).to_string()
    }
}
