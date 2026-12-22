//! A desktop session's clipboard gate: the one place that decides each
//! transfer, in either direction, before anything is forwarded.
//!
//! - **To the target:** the policy allows `to_remote`, else `policy`; the text is at most
//!   `max_bytes`, else `size`.
//! - **From the target:** the policy allows `from_remote`, else `policy`; at most `max_bytes`,
//!   else `size`; at least [`FROM_REMOTE_INTERVAL`] since the session's last text from the
//!   target was forwarded, else `rate`.
//! - **The audit entry is written from the decision:** `clipboard.transferred` for each text
//!   that goes on, and `clipboard.blocked` for each refusal, at most one per direction and
//!   reason in [`AUDIT_INTERVAL`], so that a target can't fill the audit log. An adapter's own
//!   refusal (a notice) is audited the same way, with no byte count.
//! - **The notice** for a refusal goes to the controller alone, at most one a second per kind;
//!   `count` adds up the refusals since the last one sent.
//!
//! - **The rich clipboard's formats:** a format beyond text that the policy doesn't take (`html`,
//!   `image`) is left out before anything else is checked, silently, as the target's settings
//!   ask. Then a format over its limit is left out too (the text and the HTML each over
//!   `max_bytes`, the image over `max_image_bytes`), and the rest goes on: the format left out
//!   gets its `size` notice and a `clipboard.blocked` entry of its own beside the transfer's.
//!   A transfer with no format left is refused: `size` if one was left out for its size, else
//!   `policy`. Each audit entry names the formats: those that crossed, or those refused; and
//!   each notice the format it is about ([`ClipReason::detail`]: text's is the reason alone).
//!
//! - **The audit's HMACs**: each entry that read a copy's formats holds each
//!   one's HMAC-SHA256 under the installation's clipboard key ([`hmac_key`]), so that an
//!   investigator holding a leaked text can match it to the entry (`salsa audit clipboard`)
//!   without the log holding the text.
//! - **The DLP webhook** (`[dlp]`, [`crate::dlp`]) decides what the gate let through; the hub
//!   asks it, and its refusal is the gate's `dlp` ([`Gate::refuse_rich`]).
//!
//! The gate never keeps, logs or prints a text: it sees a length.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use salsa_control::audit::{ClipHmacs, Event};
use salsa_ipc::{ClipDirection, ClipFormat, ClipReason, ClipboardPolicy, RichClip};
use tokio::time::Instant;

/// The least time between two texts from the target that the edge forwards.
pub(crate) const FROM_REMOTE_INTERVAL: Duration = Duration::from_millis(500);
/// A refusal for the same direction and reason is audited at most once per this.
pub(crate) const AUDIT_INTERVAL: Duration = Duration::from_secs(10);
/// A notice of the same kind goes out at most once per this.
pub(crate) const NOTICE_INTERVAL: Duration = Duration::from_secs(1);

/// What the clipboard key is derived for from the instance's edge key: no other key of the
/// edge's is.
const HMAC_KEY_PURPOSE: &[u8] = b"salsa clipboard audit key v1";

/// The installation's clipboard key, derived from its edge key (the instance's: every node's is
/// the same, `salsa_keys::instance::InstanceKey::edge_key`).
pub fn hmac_key(edge_key: &[u8]) -> ring::hmac::Key {
    let derive = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, edge_key);
    let key = zeroize::Zeroizing::new(
        ring::hmac::sign(&derive, HMAC_KEY_PURPOSE)
            .as_ref()
            .to_vec(),
    );
    ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key)
}

/// The HMAC-SHA256 of a format's bytes under the clipboard key of the instance whose edge key is
/// `edge_key`, in lowercase hex: what the audit entries hold.
pub fn hmac_hex(edge_key: &[u8], data: &[u8]) -> String {
    salsa_ipc::hex(ring::hmac::sign(&hmac_key(edge_key), data).as_ref())
}

/// What a desktop's gate is given beside its target's policy: the edge's sealer,
/// whose clipboard key makes the audit's HMACs, and the DLP webhook, if `[dlp]` sets one up.
#[derive(Clone, Default)]
pub(crate) struct Checks {
    pub(crate) sealer: Option<Arc<crate::mcp::state::Sealer>>,
    pub(crate) dlp: Option<Arc<crate::dlp::Webhook>>,
}

impl std::fmt::Debug for Checks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checks")
            .field("hmac", &self.sealer.is_some())
            .field("dlp", &self.dlp)
            .finish()
    }
}

/// A notice for the controller: its kind, its detail, and the refusals it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Blocked {
    pub(crate) direction: ClipDirection,
    pub(crate) reason: ClipReason,
    /// The format refused: text for a whole transfer that had text.
    pub(crate) format: ClipFormat,
    pub(crate) count: u64,
}

impl Blocked {
    /// The notice's `detail`.
    pub(crate) fn detail(&self) -> String {
        self.reason.detail(self.format)
    }
}

/// What the gate decided of one text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Verdict {
    /// The text goes on.
    pub(crate) forward: bool,
    /// The audit entry to write, if any.
    pub(crate) audit: Option<Event>,
    /// Of a transfer that goes on, the entry for the formats left out of it for their size.
    pub(crate) left_out: Option<Event>,
    /// The notice to send the controller, if any.
    pub(crate) notice: Option<Blocked>,
}

/// What a refused transfer held, as its audit entry and its notice name it.
struct Held {
    /// Its bytes, if they were read.
    bytes: Option<u64>,
    /// Its formats, for the audit (`text,html`).
    formats: Option<String>,
    /// The format the notice names.
    format: ClipFormat,
    /// Its formats' HMACs, if they were read.
    hmac: ClipHmacs,
}

/// One kind's notices: when the last went out, and the refusals since.
#[derive(Debug, Default)]
struct NoticeLimit {
    last: Option<Instant>,
    pending: u64,
}

/// A desktop session's gate.
#[derive(Debug)]
pub(crate) struct Gate {
    policy: ClipboardPolicy,
    /// When the last text from the target was forwarded.
    last_from_remote: Option<Instant>,
    /// When a refusal was last audited, by direction and reason.
    audited: HashMap<(ClipDirection, ClipReason), Instant>,
    notices: HashMap<ClipDirection, NoticeLimit>,
    checks: Checks,
}

impl Gate {
    pub(crate) fn new(policy: ClipboardPolicy) -> Self {
        Self {
            policy,
            last_from_remote: None,
            audited: HashMap::new(),
            notices: HashMap::new(),
            checks: Checks::default(),
        }
    }

    /// The gate, with the edge's HMAC key and DLP webhook.
    pub(crate) fn checked(mut self, checks: Checks) -> Self {
        self.checks = checks;
        self
    }

    /// The DLP webhook that decides what the gate lets through, if there is one.
    pub(crate) fn dlp(&self) -> Option<&Arc<crate::dlp::Webhook>> {
        self.checks.dlp.as_ref()
    }

    /// `clip`'s formats' HMACs: none without a key.
    fn hmacs(&self, clip: &RichClip) -> ClipHmacs {
        let Some(sealer) = &self.checks.sealer else {
            return ClipHmacs::default();
        };
        let mut out = Vec::new();
        if let Some(t) = &clip.text {
            out.push(("text", sealer.clipboard_hmac(t.as_str().as_bytes())));
        }
        if let Some(h) = &clip.html {
            out.push(("html", sealer.clipboard_hmac(h.as_str().as_bytes())));
        }
        if let Some(p) = &clip.png {
            out.push(("image", sealer.clipboard_hmac(p.as_slice())));
        }
        ClipHmacs(out)
    }

    /// Its policy.
    pub(crate) fn policy(&self) -> ClipboardPolicy {
        self.policy
    }

    /// Whether the policy lets text go to the target.
    pub(crate) fn to_remote(&self) -> bool {
        self.policy.to_remote
    }

    /// Decides a text of `bytes` UTF-8 bytes going `direction` at `now`: the tests' shorthand
    /// for [`Self::decide_rich`] of text alone.
    #[cfg(test)]
    pub(crate) fn decide(
        &mut self,
        direction: ClipDirection,
        bytes: usize,
        now: Instant,
    ) -> Verdict {
        let text = "x".repeat(bytes);
        self.decide_rich(direction, &mut RichClip::from(text.as_str()), now)
    }

    /// Decides one copy's formats going `direction` at `now` (the rich clipboard), in this
    /// order: the direction, the formats the policy doesn't take (left out of `clip`), the
    /// formats over their limits (left out too), then the rate.
    pub(crate) fn decide_rich(
        &mut self,
        direction: ClipDirection,
        clip: &mut RichClip,
        now: Instant,
    ) -> Verdict {
        if !self.allows(direction) {
            return self.refused_clip(direction, ClipReason::Policy, clip, now);
        }
        // The formats the target doesn't take: left out, and named if nothing is left.
        let mut unwanted = RichClip::default();
        if !self.policy.html {
            unwanted.html = clip.html.take();
        }
        if !self.policy.image {
            unwanted.png = clip.png.take();
        }
        // The formats over their limits.
        let max = self.policy.max_bytes as usize;
        let large = RichClip {
            text: clip.text.take_if(|t| t.len() > max),
            html: clip.html.take_if(|t| t.len() > max),
            png: clip
                .png
                .take_if(|p| p.len() > self.policy.max_image_bytes as usize),
        };
        if clip.is_empty() {
            return if large.is_empty() {
                self.refused_clip(direction, ClipReason::Policy, &unwanted, now)
            } else {
                self.refused_clip(direction, ClipReason::Size, &large, now)
            };
        }
        if direction == ClipDirection::FromRemote
            && self
                .last_from_remote
                .is_some_and(|t| now.duration_since(t) < FROM_REMOTE_INTERVAL)
        {
            return self.refused_clip(direction, ClipReason::Rate, clip, now);
        }
        if direction == ClipDirection::FromRemote {
            self.last_from_remote = Some(now);
        }
        let (left_out, notice) = if large.is_empty() {
            (None, None)
        } else {
            let v = self.refused_clip(direction, ClipReason::Size, &large, now);
            (v.audit, v.notice)
        };
        Verdict {
            forward: true,
            audit: Some(Event::ClipboardTransferred {
                direction: direction.as_str(),
                bytes: clip.len() as u64,
                formats: clip.formats(),
                hmac: self.hmacs(clip),
            }),
            left_out,
            notice,
        }
    }

    /// Refuses `clip`'s formats going `direction` for `reason`: audited with its bytes and its
    /// formats, the notice naming its format.
    fn refused_clip(
        &mut self,
        direction: ClipDirection,
        reason: ClipReason,
        clip: &RichClip,
        now: Instant,
    ) -> Verdict {
        let held = Held {
            bytes: Some(clip.len() as u64),
            formats: Some(clip.formats()),
            format: ClipFormat::named(clip),
            hmac: self.hmacs(clip),
        };
        self.refused(direction, reason, held, 1, now)
    }

    /// Refuses a copy of `clip`'s formats for a `reason` the caller found: the hub's, when the
    /// controller's connection isn't taking what it is sent (`rate`), or when the DLP webhook
    /// didn't allow what the gate let through (`dlp`).
    pub(crate) fn refuse_rich(
        &mut self,
        direction: ClipDirection,
        reason: ClipReason,
        clip: &RichClip,
        now: Instant,
    ) -> Verdict {
        self.refused_clip(direction, reason, clip, now)
    }

    fn allows(&self, direction: ClipDirection) -> bool {
        match direction {
            ClipDirection::ToRemote => self.policy.to_remote,
            ClipDirection::FromRemote => self.policy.from_remote,
        }
    }

    /// Refuses a text of `bytes` for a `reason` the caller found: the tests' shorthand for
    /// [`Self::refuse_rich`] of text alone.
    #[cfg(test)]
    pub(crate) fn refuse(
        &mut self,
        direction: ClipDirection,
        reason: ClipReason,
        bytes: usize,
        now: Instant,
    ) -> Verdict {
        let held = Held {
            bytes: Some(bytes as u64),
            formats: Some("text".into()),
            format: ClipFormat::Text,
            hmac: ClipHmacs::default(),
        };
        self.refused(direction, reason, held, 1, now)
    }

    /// An adapter's own refusal of `format` (its notice, standing for `count` refusals):
    /// audited and passed on like the edge's, with no byte count, as no text was read. A format
    /// beyond text is the audit entry's `formats`.
    pub(crate) fn adapter_refused(
        &mut self,
        direction: ClipDirection,
        reason: ClipReason,
        format: ClipFormat,
        count: u64,
        now: Instant,
    ) -> Verdict {
        let formats = (format != ClipFormat::Text).then(|| format.as_str().to_owned());
        let held = Held {
            bytes: None,
            formats,
            format,
            hmac: ClipHmacs::default(),
        };
        self.refused(direction, reason, held, count, now)
    }

    fn refused(
        &mut self,
        direction: ClipDirection,
        reason: ClipReason,
        held: Held,
        count: u64,
        now: Instant,
    ) -> Verdict {
        let Held {
            bytes,
            formats,
            format,
            hmac,
        } = held;
        let audit = match self.audited.get(&(direction, reason)) {
            Some(last) if now.duration_since(*last) < AUDIT_INTERVAL => None,
            _ => {
                self.audited.insert((direction, reason), now);
                Some(Event::ClipboardBlocked {
                    direction: direction.as_str(),
                    bytes,
                    formats,
                    reason: reason.as_str(),
                    hmac,
                })
            }
        };
        let limit = self.notices.entry(direction).or_default();
        limit.pending += count;
        let notice = match limit.last {
            Some(last) if now.duration_since(last) < NOTICE_INTERVAL => None,
            _ => {
                limit.last = Some(now);
                Some(Blocked {
                    direction,
                    reason,
                    format,
                    count: std::mem::take(&mut limit.pending),
                })
            }
        };
        Verdict {
            forward: false,
            audit,
            left_out: None,
            notice,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(mode: &str, max_bytes: u32) -> ClipboardPolicy {
        ClipboardPolicy {
            max_bytes,
            ..ClipboardPolicy::from_mode(mode).unwrap()
        }
    }

    fn blocked(direction: ClipDirection, bytes: Option<u64>, reason: ClipReason) -> Option<Event> {
        Some(Event::ClipboardBlocked {
            direction: direction.as_str(),
            bytes,
            formats: bytes.map(|_| "text".into()),
            reason: reason.as_str(),
            hmac: ClipHmacs::default(),
        })
    }

    /// The gate's order, the notices' limit and the audit's, on the gate alone.
    #[tokio::test(start_paused = true)]
    async fn gate_orders_its_checks_and_limits_what_it_writes() {
        use ClipDirection::{FromRemote, ToRemote};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);

        // Policy before size: an oversized text on a closed direction is `policy`.
        let mut gate = Gate::new(policy("from-remote", 4));
        let v = gate.decide(ToRemote, 100, at(0));
        assert!(!v.forward);
        assert_eq!(v.audit, blocked(ToRemote, Some(100), ClipReason::Policy));
        assert_eq!(
            v.notice.map(|n| (n.reason, n.count)),
            Some((ClipReason::Policy, 1))
        );
        // Size before rate, and a refusal doesn't start the rate's clock.
        let v = gate.decide(FromRemote, 5, at(0));
        assert_eq!(v.audit, blocked(FromRemote, Some(5), ClipReason::Size));
        let v = gate.decide(FromRemote, 4, at(1));
        assert!(v.forward && v.notice.is_none());
        assert_eq!(
            v.audit,
            Some(Event::ClipboardTransferred {
                direction: "from_remote",
                bytes: 4,
                formats: "text".into(),
                hmac: ClipHmacs::default(),
            })
        );
        // Within 500 ms: rate. Its notice is held back (one a second per kind), and counted.
        let v = gate.decide(FromRemote, 1, at(500));
        assert_eq!(v.audit, blocked(FromRemote, Some(1), ClipReason::Rate));
        assert_eq!(v.notice, None);
        // At 501 ms the next goes on.
        assert!(gate.decide(FromRemote, 1, at(501)).forward);
        // The next refusal's notice, a second after the first, adds up the one held back.
        let v = gate.decide(FromRemote, 9, at(1000));
        assert_eq!(v.audit, None, "size was audited within 10 s");
        assert_eq!(
            v.notice,
            Some(Blocked {
                direction: FromRemote,
                reason: ClipReason::Size,
                format: ClipFormat::Text,
                count: 2
            })
        );
        // Ten seconds after its first entry, the reason is audited again.
        let v = gate.decide(FromRemote, 9, at(10_000));
        assert_eq!(v.audit, blocked(FromRemote, Some(9), ClipReason::Size));

        // An adapter's refusal: no bytes, and the same limits.
        use ClipFormat::{Image, Text};
        let v = gate.adapter_refused(ToRemote, ClipReason::Unsupported, Text, 1, at(10_000));
        assert_eq!(v.audit, blocked(ToRemote, None, ClipReason::Unsupported));
        assert!(v.notice.is_some());
        let v = gate.adapter_refused(ToRemote, ClipReason::Unsupported, Text, 3, at(10_100));
        assert_eq!((v.audit, v.notice), (None, None));
        let v = gate.adapter_refused(ToRemote, ClipReason::Unsupported, Image, 1, at(11_000));
        assert_eq!(
            v.notice.map(|n| (n.count, n.detail())),
            Some((4, "unsupported:image".into()))
        );
        // The hub's own refusal, for a controller that isn't keeping up.
        let v = gate.refuse(FromRemote, ClipReason::Rate, 7, at(20_500));
        assert_eq!(v.audit, blocked(FromRemote, Some(7), ClipReason::Rate));

        // The names.
        for d in [ToRemote, FromRemote] {
            assert_eq!(ClipDirection::of_notice(d.notice_kind()), Some(d));
        }
        assert_eq!(ClipDirection::of_notice("recording"), None);
        for r in [
            ClipReason::Policy,
            ClipReason::Size,
            ClipReason::Rate,
            ClipReason::Unsupported,
        ] {
            assert_eq!(ClipReason::parse(r.as_str()), Some(r));
        }
        assert_eq!(ClipReason::parse("other"), None);
    }

    fn rich(text: Option<&str>, html: Option<&str>, png: Option<usize>) -> RichClip {
        RichClip {
            text: text.map(Into::into),
            html: html.map(Into::into),
            png: png.map(|n| salsa_ipc::ClipBytes::new(vec![7; n])),
        }
    }

    /// The rich clipboard: formats the policy doesn't take are left out, the sizes are each
    /// format's, and the audit names the formats.
    #[tokio::test(start_paused = true)]
    async fn gate_leaves_out_the_formats_its_policy_refuses() {
        use ClipDirection::{FromRemote, ToRemote};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let transferred = |direction: ClipDirection, bytes: u64, formats: &str| {
            Some(Event::ClipboardTransferred {
                direction: direction.as_str(),
                bytes,
                formats: formats.into(),
                hmac: ClipHmacs::default(),
            })
        };

        // Every format, by default.
        let mut gate = Gate::new(ClipboardPolicy::default());
        let mut clip = rich(Some("ab"), Some("<b>ab</b>"), Some(10));
        let v = gate.decide_rich(ToRemote, &mut clip, at(0));
        assert!(v.forward);
        assert_eq!(v.audit, transferred(ToRemote, 21, "text,html,image"));

        // Text only: HTML and the image are left out, and the text goes on.
        let mut text_only = ClipboardPolicy::default();
        text_only.set_formats("text").unwrap();
        let mut gate = Gate::new(text_only);
        let mut clip = rich(Some("ab"), Some("<b>ab</b>"), Some(10));
        let v = gate.decide_rich(ToRemote, &mut clip, at(0));
        assert!(v.forward);
        assert_eq!(clip, rich(Some("ab"), None, None));
        assert_eq!(v.audit, transferred(ToRemote, 2, "text"));
        // An image alone has no format left: `policy`, with the formats it held.
        let mut clip = rich(None, None, Some(10));
        let v = gate.decide_rich(FromRemote, &mut clip, at(0));
        assert!(!v.forward);
        assert_eq!(
            v.audit,
            Some(Event::ClipboardBlocked {
                direction: "from_remote",
                bytes: Some(10),
                formats: Some("image".into()),
                reason: "policy",
                hmac: ClipHmacs::default(),
            })
        );

        // An image alone on a target that takes text alone: `policy`, naming the image.
        let mut text_only = ClipboardPolicy::default();
        text_only.set_formats("text").unwrap();
        let mut gate = Gate::new(text_only);
        let v = gate.decide_rich(ToRemote, &mut rich(None, None, Some(10)), at(0));
        assert_eq!(v.notice.map(|n| n.detail()), Some("policy:image".into()));
        // Its HTML over the limit is left out before it is judged: the text goes, no notice.
        let mut clip = rich(Some("ab"), Some(&"x".repeat(2 << 20)), None);
        let v = gate.decide_rich(ToRemote, &mut clip, at(2000));
        assert!(v.forward && v.notice.is_none() && v.left_out.is_none());
        assert_eq!(clip, rich(Some("ab"), None, None));

        // The sizes: the HTML by `max_bytes`, the image by `max_image_bytes`. A format over its
        // limit is left out, the rest goes, and the one left out is named and audited.
        let policy = ClipboardPolicy {
            max_bytes: 4,
            max_image_bytes: 8,
            ..ClipboardPolicy::default()
        };
        let mut gate = Gate::new(policy);
        let mut clip = rich(Some("ab"), Some("<b>ab</b>"), None);
        let v = gate.decide_rich(ToRemote, &mut clip, at(0));
        assert!(v.forward);
        assert_eq!(clip, rich(Some("ab"), None, None));
        assert_eq!(v.audit, transferred(ToRemote, 2, "text"));
        assert_eq!(
            v.left_out,
            Some(Event::ClipboardBlocked {
                direction: "to_remote",
                bytes: Some(9),
                formats: Some("html".into()),
                reason: "size",
                hmac: ClipHmacs::default(),
            })
        );
        assert_eq!(v.notice.map(|n| n.detail()), Some("size:html".into()));
        // A text with an image over its limit: the text goes, the image is named.
        let mut clip = rich(Some("text"), None, Some(9));
        let v = gate.decide_rich(ToRemote, &mut clip, at(2000));
        assert!(v.forward);
        assert_eq!(v.audit, transferred(ToRemote, 4, "text"));
        assert_eq!(v.notice.map(|n| n.detail()), Some("size:image".into()));
        let mut clip = rich(None, Some("<b>"), Some(9));
        let v = gate.decide_rich(ToRemote, &mut clip, at(4000));
        assert!(v.forward);
        assert_eq!(v.audit, transferred(ToRemote, 3, "html"));
        // Nothing left within the limits: `size`, naming the image.
        let mut clip = rich(None, None, Some(9));
        let v = gate.decide_rich(ToRemote, &mut clip, at(6000));
        assert!(!v.forward);
        assert_eq!(v.notice.map(|n| n.detail()), Some("size:image".into()));
        // A text over the limit with its image: the image goes, the text is named (the reason
        // alone).
        let mut clip = rich(Some("abcde"), None, Some(8));
        let v = gate.decide_rich(FromRemote, &mut clip, at(8000));
        assert!(v.forward);
        assert_eq!(v.audit, transferred(FromRemote, 8, "image"));
        assert_eq!(v.notice.map(|n| n.detail()), Some("size".into()));
        let mut clip = rich(Some("abcd"), Some("<b>"), Some(8));
        let v = gate.decide_rich(ToRemote, &mut clip, at(10_000));
        assert!(v.forward && v.notice.is_none() && v.left_out.is_none());
        // A closed direction is `policy` whatever the formats, and none is left out.
        let mut gate = Gate::new(ClipboardPolicy::from_mode("to-remote").unwrap());
        let mut clip = rich(Some("ab"), Some("<i>"), None);
        let v = gate.decide_rich(FromRemote, &mut clip, at(0));
        assert_eq!(v.notice.map(|n| n.reason), Some(ClipReason::Policy));
        assert_eq!(clip.formats(), "text,html");
        // The rate holds for rich copies too.
        let mut gate = Gate::new(ClipboardPolicy::default());
        assert!(
            gate.decide_rich(FromRemote, &mut rich(None, Some("<i>"), None), at(0))
                .forward
        );
        let v = gate.decide_rich(FromRemote, &mut rich(None, Some("<i>"), None), at(100));
        assert_eq!(v.notice.map(|n| n.reason), Some(ClipReason::Rate));

        // The formats' names.
        let mut p = ClipboardPolicy::default();
        assert_eq!(p.formats(), "text-html-image");
        for set in ClipboardPolicy::FORMAT_SETS {
            p.set_formats(set).unwrap();
            assert_eq!(p.formats(), set);
        }
        for bad in [
            "html",
            "text-text",
            "image-text",
            "text,html",
            "text-rtf",
            "",
        ] {
            assert_eq!(p.set_formats(bad), None, "{bad}");
        }
    }
}
