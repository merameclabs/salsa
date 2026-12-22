//! Keeps Windows' idle lock away while a session is open.
//!
//! The client runs in the logged-on account's session, so a locked session can't be unlocked
//! through it: the sign-in prompt is on Winlogon's secure desktop, which a program on the user's
//! desktop can't send input to, and Ctrl+Alt+Del can't be sent at all. So while a session of the
//! computer's own screen is open, the client keeps the idle timer (the screen saver's, the
//! "machine inactivity limit", the display's) from running out: when nothing has been sent for
//! [`QUIET`], it sends a pointer move of no distance ([`crate::windows`]), which counts as input
//! and moves nothing. Once the last session ends the timer runs as it would. A lock that doesn't
//! wait for the timer (Win+L, a policy) has to be undone at the computer, or by its restart, unless
//! the client runs as a service ([`crate::service`]), whose helper serves the lock screen too.
//!
//! This is the rule alone, with no clock or Win32 of its own, so that tests on any platform run it.

use std::time::{Duration, Instant};

/// How long a session may be quiet before the idle timer is nudged: half the shortest idle lock
/// Windows offers (the screen saver's one minute).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const QUIET: Duration = Duration::from_secs(30);

/// How often the nudger looks: the longest a session is quiet is [`QUIET`] and this.
#[cfg_attr(not(windows), allow(dead_code))]
pub const LOOK: Duration = Duration::from_secs(5);

/// The open sessions, and when the computer last got input from one, or a nudge.
#[derive(Debug, Default)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub struct Awake {
    open: usize,
    last: Option<Instant>,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl Awake {
    pub const fn new() -> Self {
        Self {
            open: 0,
            last: None,
        }
    }

    /// A session opened. The first nudges at once: the computer may have been idle until now.
    pub fn opened(&mut self) {
        self.open += 1;
    }

    /// A session ended: with none left, nothing is nudged, and the next to open nudges at once.
    pub fn closed(&mut self) {
        self.open = self.open.saturating_sub(1);
        if self.open == 0 {
            self.last = None;
        }
    }

    /// A session sent the computer input at `now`, which keeps the idle timer back itself.
    pub fn input(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// Whether to nudge at `now`; when so, the nudge is counted as sent.
    pub fn due(&mut self, now: Instant) -> bool {
        let due = self.open > 0
            && self
                .last
                .is_none_or(|last| now.saturating_duration_since(last) >= QUIET);
        if due {
            self.last = Some(now);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_idle_timer_is_nudged_only_while_a_session_is_quiet() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut awake = Awake::new();
        // No session: never.
        assert!(!awake.due(at(0)));
        assert!(!awake.due(at(600)));
        // A session opens: at once, then each QUIET.
        awake.opened();
        assert!(awake.due(at(600)));
        assert!(!awake.due(at(601)));
        assert!(!awake.due(at(629)));
        assert!(awake.due(at(630)));
        // Input from the session puts the next nudge off.
        awake.input(at(650));
        assert!(!awake.due(at(660)));
        assert!(!awake.due(at(679)));
        assert!(awake.due(at(680)));
        // Two sessions: one ending leaves the other's nudges.
        awake.opened();
        awake.closed();
        assert!(!awake.due(at(690)));
        assert!(awake.due(at(710)));
        // The last ends: none, and the next session nudges at once.
        awake.closed();
        assert!(!awake.due(at(800)));
        awake.closed();
        awake.opened();
        assert!(awake.due(at(801)));
    }
}
