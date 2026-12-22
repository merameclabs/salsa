//! An adapter's own clipboard refusals, as notices for the edge: at most
//! one a second per kind, each standing for the refusals since the last one sent. The edge passes
//! them to the controller alone and audits them.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use salsa_ipc::{ClipDirection, ClipFormat, ClipReason, FromAdapter, Notice};

/// A notice of one kind goes out at most once per this.
pub(crate) const NOTICE_INTERVAL: Duration = Duration::from_secs(1);

/// The refusals' rate limit, per kind: a notice's kind is its direction's.
#[derive(Debug, Default)]
pub(crate) struct Refusals {
    kinds: HashMap<ClipDirection, (Option<Instant>, u64)>,
}

impl Refusals {
    /// A refusal of a copy's `format` (text, or all of it) going `direction`, for `reason`, at
    /// `now`: its notice, unless one of the kind went out less than a second ago, in which case
    /// it is counted into the next. The notice names the format ([`ClipReason::detail`]).
    pub(crate) fn refused(
        &mut self,
        direction: ClipDirection,
        reason: ClipReason,
        format: ClipFormat,
        now: Instant,
    ) -> Option<FromAdapter> {
        let (last, pending) = self.kinds.entry(direction).or_default();
        *pending += 1;
        if last.is_some_and(|t| now.duration_since(t) < NOTICE_INTERVAL) {
            return None;
        }
        *last = Some(now);
        Some(FromAdapter::Notice(Notice {
            kind: direction.notice_kind().to_owned(),
            allowed: false,
            count: std::mem::take(pending),
            detail: Some(reason.detail(format)),
            controller_only: true,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ClipDirection::{FromRemote, ToRemote};
    use ClipFormat::{Image, Text};
    use ClipReason::{Size, Unsupported};

    #[test]
    fn refusals_are_one_notice_a_second_per_kind() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut r = Refusals::default();
        let notice = |m: Option<FromAdapter>| match m {
            Some(FromAdapter::Notice(n)) => {
                assert!(!n.allowed && n.controller_only);
                Some((n.kind, n.detail.unwrap(), n.count))
            }
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            notice(r.refused(ToRemote, Unsupported, Text, at(0))),
            Some(("clipboard_to_remote".into(), "unsupported".into(), 1))
        );
        assert_eq!(
            notice(r.refused(ToRemote, Unsupported, Text, at(999))),
            None
        );
        // Another kind has its own second.
        assert_eq!(
            notice(r.refused(FromRemote, Size, Text, at(999))),
            Some(("clipboard_from_remote".into(), "size".into(), 1))
        );
        assert_eq!(
            notice(r.refused(ToRemote, Unsupported, Text, at(1000))),
            Some(("clipboard_to_remote".into(), "unsupported".into(), 2))
        );
        // A format beyond text is named in the detail, and read back by the edge.
        let n = notice(r.refused(FromRemote, Size, Image, at(2000))).unwrap();
        assert_eq!(n.1, "size:image");
        assert_eq!(ClipReason::parse_detail(&n.1), Some((Size, Image)));
        assert_eq!(ClipReason::parse_detail("size"), Some((Size, Text)));
        assert_eq!(ClipReason::parse_detail("size:rtf"), None);
        assert_eq!(ClipReason::parse_detail("big:image"), None);
    }
}
