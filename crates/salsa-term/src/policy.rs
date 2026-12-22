//! The side-effect policy: what a remote program may do beyond drawing.
//!
//! Enforcement lives in the engine and the diff encoder and never depends on the scanner:
//! clipboard writes go through `on_clipboard_write`, links reach a browser only if
//! [`link_verdict`] passes, OSC 52 reads, OSC 1337 files and inline graphics are dropped by the
//! engine. Detection, for logs and notices, comes from the scanner, except for clipboard writes.

use crate::scan::Kind;

/// The most bytes a clipboard write may carry to the controller.
pub use salsa_proto::terminal::MAX_CLIPBOARD;
/// The longest link forwarded to a browser.
pub const MAX_LINK: usize = 2048;
/// The longest scheme reported in an event's `detail`.
const MAX_SCHEME_DETAIL: usize = 32;

/// A session's policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    /// OSC 52 writes reach the controller's clipboard.
    pub clipboard_write: bool,
    /// The link schemes forwarded to a browser, lowercase.
    pub hyperlink_schemes: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            clipboard_write: false,
            hyperlink_schemes: vec!["http".into(), "https".into()],
        }
    }
}

/// One decision of the policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyEvent {
    pub kind: Kind,
    pub allowed: bool,
    /// Such as `clipboard`, `zmodem`, `javascript` or `invalid`. Never a payload.
    pub detail: String,
    /// The decoded size for a clipboard write, the sequence's length otherwise.
    pub bytes: usize,
}

/// Whether `uri` may reach a browser under `schemes`: it starts with `<allowed scheme>:` (the
/// scheme compared case-insensitively), is at most [`MAX_LINK`] bytes, and has no whitespace or
/// controls. Otherwise the event's `detail`: the disallowed scheme, lowercased and cut to 32
/// characters, or `invalid`.
pub fn link_verdict(uri: &str, schemes: &[String]) -> Result<(), String> {
    let scheme = uri
        .split_once(':')
        .map(|(s, _)| s)
        .filter(|s| {
            s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        })
        .ok_or_else(|| "invalid".to_owned())?;
    if !schemes.iter().any(|s| s.eq_ignore_ascii_case(scheme)) {
        return Err(scheme
            .to_ascii_lowercase()
            .chars()
            .take(MAX_SCHEME_DETAIL)
            .collect());
    }
    if uri.len() > MAX_LINK || uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("invalid".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        let schemes = Policy::default().hyperlink_schemes;
        assert_eq!(link_verdict("https://example.com", &schemes), Ok(()));
        assert_eq!(link_verdict("HTTP://example.com", &schemes), Ok(()));
        assert_eq!(
            link_verdict("file:///etc/passwd", &schemes),
            Err("file".into())
        );
        assert_eq!(
            link_verdict("JavaScript:alert(1)", &schemes),
            Err("javascript".into())
        );
        assert_eq!(link_verdict("no-scheme", &schemes), Err("invalid".into()));
        assert_eq!(link_verdict(":x", &schemes), Err("invalid".into()));
        assert_eq!(link_verdict("1ab:x", &schemes), Err("invalid".into()));
        assert_eq!(link_verdict("https://a b", &schemes), Err("invalid".into()));
        let long = format!("https://{}", "a".repeat(MAX_LINK));
        assert_eq!(link_verdict(&long, &schemes), Err("invalid".into()));
        let scheme = "a".repeat(40);
        assert_eq!(
            link_verdict(&format!("{scheme}:x"), &schemes),
            Err("a".repeat(32))
        );
    }
}
