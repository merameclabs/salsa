//! Whether a Windows computer's screen is locked, from what safe crates can tell: the rule alone,
//! which [`crate::windows::locked`] feeds.
//!
//! Windows' own answer is `WTSQuerySessionInformationW`'s `SessionFlags`, which no safe crate
//! offers. What stands in for it, each able to say "locked" alone:
//!
//! - **The service's word:** Windows tells a service of each lock and unlock. Documented, but a
//!   service hears nothing of a screen that was locked before it started, and a person's own
//!   program hears nothing at all.
//! - **`LogonUI.exe` in the session,** which draws the lock screen and the password's. Windows
//!   doesn't document that it is there exactly while the screen is locked. Seen so on Windows
//!   Server 2025; it is also there for the menu of Ctrl+Alt+Del. (`LockApp.exe` is no sign: it
//!   stays once the screen is unlocked.)
//! - **The input desktop,** which the account can't open while it is Winlogon's: the password's
//!   screen and a UAC prompt, but not the lock screen with the clock, which is on the person's own.
//!
//! What can't be read counts as locked.

/// Whether `LogonUI.exe` is among the `processes` (each one's session and name) of `session`.
/// `None` for a list that can't be trusted: `winlogon.exe` runs in every session that has a
/// screen, as the system, as `LogonUI.exe` does, so a list without it doesn't show such programs.
pub fn sign_in_shown<'a>(
    session: u32,
    processes: impl IntoIterator<Item = (u32, Option<&'a str>)>,
) -> Option<bool> {
    let (mut trusted, mut shown) = (false, false);
    for (_, name) in processes.into_iter().filter(|(of, _)| *of == session) {
        let is = |program: &str| name.is_some_and(|name| name.eq_ignore_ascii_case(program));
        trusted |= is("winlogon.exe");
        shown |= is("LogonUI.exe");
    }
    trusted.then_some(shown)
}

/// The rule: open only if everything that can be asked says so. `service` is the service's word
/// (`true` for locked), `None` where no service is there to give one.
pub fn locked(service: Option<bool>, sign_in: Option<bool>, desktop_opens: bool) -> bool {
    service == Some(true) || sign_in != Some(false) || !desktop_opens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_only_if_every_sign_says_so() {
        for service in [None, Some(false), Some(true)] {
            for sign_in in [None, Some(false), Some(true)] {
                for desktop_opens in [false, true] {
                    let open = service != Some(true) && sign_in == Some(false) && desktop_opens;
                    assert_eq!(
                        locked(service, sign_in, desktop_opens),
                        !open,
                        "{service:?} {sign_in:?} {desktop_opens}"
                    );
                }
            }
        }
        // The lock screen with the clock, whose desktop is the person's own.
        assert!(locked(None, Some(true), true));
    }

    #[test]
    fn the_sign_in_program_counts_in_its_own_session_and_a_partial_list_says_nothing() {
        let unlocked = [
            (0, Some("services.exe")),
            (1, Some("winlogon.exe")),
            (1, Some("explorer.exe")),
            (1, None),
            (2, Some("winlogon.exe")),
            (2, Some("LogonUI.exe")),
        ];
        assert_eq!(sign_in_shown(1, unlocked), Some(false));
        assert_eq!(sign_in_shown(2, unlocked), Some(true));
        // Session 0 has no screen, and a list may leave out the system's programs.
        assert_eq!(sign_in_shown(0, unlocked), None);
        assert_eq!(sign_in_shown(1, [(1, Some("explorer.exe"))]), None);
        assert_eq!(sign_in_shown(1, []), None);
        let shouted = [(1, Some("WINLOGON.EXE")), (1, Some("logonui.exe"))];
        assert_eq!(sign_in_shown(1, shouted), Some(true));
    }
}
