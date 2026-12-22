//! A client's datagrams (`salsa-proto`'s README §3a and §6b): what one
//! may hold, and the rule that passes pointer motion on, newest first, without ever changing the
//! buttons. The connection ([`crate::swp`]) reads them; this module holds no I/O.

use std::sync::atomic::{AtomicU64, Ordering};

use salsa_proto::channel::INPUT;
use salsa_proto::frame::decode_datagram;
use salsa_proto::input::{InputMessage, Pointer};

/// The one thing a client may send as a datagram: channel 1's `Pointer`, with `seq` and without
/// `wheel` or relative motion, as exactly one whole frame of at most 1,000 bytes. Anything else is the reason the
/// connection closes with 4000 (`bad datagram: …`). Whether channel 1 is open is the caller's
/// check: a datagram for a closed channel is dropped, not refused.
pub(crate) fn pointer_motion(datagram: &[u8]) -> Result<Pointer, String> {
    let frame = decode_datagram(datagram).map_err(|e| e.to_string())?;
    if frame.channel != INPUT {
        return Err(format!("channel {}", frame.channel));
    }
    match InputMessage::decode(&frame.payload).map_err(|e| e.to_string())? {
        InputMessage::Pointer(Pointer { wheel: Some(_), .. }) => {
            Err("a Pointer with a wheel".into())
        }
        InputMessage::Pointer(Pointer { seq: None, .. }) => Err("a Pointer without seq".into()),
        // A locked pointer's motion goes on the main stream: a lost datagram would lose it.
        InputMessage::Pointer(Pointer {
            relative: Some(_), ..
        }) => Err("a Pointer with relative motion".into()),
        InputMessage::Pointer(p) => Ok(p),
        other => Err(format!("a {}", other.name())),
    }
}

/// The pointer rule, for one attachment: a `Pointer` from the main stream always passes, and a
/// datagram passes only when its `seq` is past every one passed on, with the buttons held.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PointerRule {
    /// The greatest `seq` passed on: 0 at the attachment.
    high: u64,
    /// The buttons of the last `Pointer` passed on: 0 at the attachment.
    held: u8,
}

impl PointerRule {
    /// A `Pointer` from the main stream, which is passed on, always and in order.
    pub(crate) fn stream(&mut self, p: &Pointer) {
        self.held = p.buttons;
        if let Some(seq) = p.seq {
            self.high = self.high.max(seq);
        }
    }

    /// Whether a `Pointer` datagram is passed on. One that isn't is stale: older than motion or a
    /// button already passed on, or after a press or release still on its way.
    pub(crate) fn datagram(&mut self, p: &Pointer) -> bool {
        let Some(seq) = p.seq else {
            return false;
        };
        if seq <= self.high || p.buttons != self.held {
            return false;
        }
        self.high = seq;
        true
    }

    /// The greatest `seq` passed on.
    pub(crate) fn high(&self) -> u64 {
        self.high
    }
}

/// A desktop session's input counters, for its dev stats' `input`: over the session,
/// the `Pointer` datagrams passed on and those dropped as stale, and the controller's
/// attachment's `high`.
#[derive(Debug, Default)]
pub(crate) struct InputStats {
    pointer_datagrams: AtomicU64,
    pointer_stale: AtomicU64,
    pointer_seq: AtomicU64,
}

impl InputStats {
    /// Counts a datagram the rule passed on (`true`) or dropped.
    pub(crate) fn counted(&self, passed: bool) {
        let counter = if passed {
            &self.pointer_datagrams
        } else {
            &self.pointer_stale
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// The controller's attachment's `high`.
    pub(crate) fn set_seq(&self, high: u64) {
        self.pointer_seq.store(high, Ordering::Relaxed);
    }

    /// `{"pointer_datagrams", "pointer_stale", "pointer_seq"}`.
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "pointer_datagrams": self.pointer_datagrams.load(Ordering::Relaxed),
            "pointer_stale": self.pointer_stale.load(Ordering::Relaxed),
            "pointer_seq": self.pointer_seq.load(Ordering::Relaxed),
        })
    }
}

#[cfg(test)]
mod tests {
    use salsa_proto::channel::TERMINAL;
    use salsa_proto::frame::{FLAG_MORE, Frame, encode_datagram};
    use salsa_proto::input::Wheel;

    use super::*;

    fn pointer(x: u16, buttons: u8, seq: Option<u64>) -> Pointer {
        Pointer {
            x,
            y: 0,
            buttons,
            wheel: None,
            seq,
            relative: None,
        }
    }

    /// The rule, case by case.
    #[test]
    fn pointer_datagrams_pass_only_newer_motion_with_the_held_buttons() {
        let mut rule = PointerRule::default();
        assert_eq!((rule.high(), rule.held), (0, 0));
        // Motion passes past `high`, with the buttons held; then `high` is its seq.
        assert!(rule.datagram(&pointer(1, 0, Some(1))));
        assert!(rule.datagram(&pointer(2, 0, Some(3))));
        assert_eq!(rule.high(), 3);
        // Older motion, or the same seq again, is stale: the newest wins.
        assert!(!rule.datagram(&pointer(3, 0, Some(2))));
        assert!(!rule.datagram(&pointer(3, 0, Some(3))));
        assert_eq!(rule.high(), 3);
        // A datagram never presses a button: one with other buttons than those held is stale,
        // even past `high`, and changes nothing.
        assert!(!rule.datagram(&pointer(4, 1, Some(9))));
        assert_eq!((rule.high(), rule.held), (3, 0));
        // A stream press always passes, sets `held`, and raises `high`.
        rule.stream(&pointer(5, 1, Some(4)));
        assert_eq!((rule.high(), rule.held), (4, 1));
        // Motion that left before the press (its seq lower, its buttons the old ones) is stale.
        assert!(!rule.datagram(&pointer(6, 0, Some(3))));
        // Motion after the press, with the press's buttons, passes.
        assert!(rule.datagram(&pointer(7, 1, Some(5))));
        // A datagram never releases a button either.
        assert!(!rule.datagram(&pointer(8, 0, Some(6))));
        // A stream Pointer passes whatever its seq: one below `high` keeps `high`, and one
        // without a seq leaves it.
        rule.stream(&pointer(9, 0, Some(2)));
        assert_eq!((rule.high(), rule.held), (5, 0));
        rule.stream(&pointer(9, 4, None));
        assert_eq!((rule.high(), rule.held), (5, 4));
        // Motion with the release still on its way (the buttons held by then are 4, but this
        // motion carries the old buttons 1) is stale.
        assert!(!rule.datagram(&pointer(10, 1, Some(6))));
        assert!(rule.datagram(&pointer(10, 4, Some(6))));
        // A datagram without a seq never passes.
        assert!(!rule.datagram(&pointer(11, 4, None)));
        // Each attachment starts at 0.
        let fresh = PointerRule::default();
        assert_eq!((fresh.high(), fresh.held), (0, 0));
        let mut fresh = fresh;
        assert!(fresh.datagram(&pointer(1, 0, Some(1))));

        // The counters.
        let stats = InputStats::default();
        stats.counted(true);
        stats.counted(true);
        stats.counted(false);
        stats.set_seq(6);
        assert_eq!(
            stats.json(),
            serde_json::json!({"pointer_datagrams": 2, "pointer_stale": 1, "pointer_seq": 6})
        );
    }

    /// A datagram's form, and what it may hold.
    #[test]
    fn a_datagram_holds_one_numbered_motion_pointer() {
        let dgram = |m: &InputMessage| encode_datagram(INPUT, &m.encode());
        let p = pointer(10, 1, Some(7));
        assert_eq!(pointer_motion(&dgram(&InputMessage::Pointer(p))), Ok(p));
        let refused = |bytes: &[u8], why: &str| {
            let e = pointer_motion(bytes).unwrap_err();
            assert!(e.contains(why), "{e:?} lacks {why:?}");
        };
        refused(
            &dgram(&InputMessage::Pointer(Pointer {
                wheel: Some(Wheel::Up),
                ..p
            })),
            "wheel",
        );
        refused(
            &dgram(&InputMessage::Pointer(pointer(1, 0, None))),
            "without seq",
        );
        refused(
            &dgram(&InputMessage::Pointer(Pointer {
                relative: Some((3, -1)),
                ..p
            })),
            "relative motion",
        );
        refused(
            &dgram(&InputMessage::KeySym {
                keysym: 0x61,
                down: true,
                code: None,
            }),
            "KeySym",
        );
        let ok = InputMessage::Pointer(p).encode();
        refused(&encode_datagram(TERMINAL, &ok), "channel 3");
        let mut more = Vec::new();
        Frame {
            channel: INPUT,
            flags: FLAG_MORE,
            payload: ok.clone(),
        }
        .encode(&mut more);
        refused(&more, "MORE");
        let mut trailing = dgram(&InputMessage::Pointer(p));
        trailing.push(0);
        refused(&trailing, "after the frame");
        refused(&[0x01, 0x00, 0x02, 0x01], "truncated");
        refused(&encode_datagram(INPUT, &[0x01, 0x01]), "truncated");
        refused(&vec![0; 1001], "1001 bytes");
    }
}
