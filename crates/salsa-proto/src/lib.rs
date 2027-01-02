//! The Salsa Wire Protocol (SWP): varints, frames, the shared message layout, channels, and the
//! control, input, feedback, terminal, cursor, clipboard, display, video and audio messages. This
//! crate does no I/O. `README.md` is the protocol reference.

pub mod audio;
pub mod channel;
pub mod clipboard;
pub mod control;
pub mod cursor;
pub mod display;
mod error;
pub mod feedback;
pub mod files;
pub mod frame;
pub mod input;
pub mod message;
pub mod terminal;
pub mod varint;
pub mod video;

pub use error::DecodeError;

/// The SWP versions this implementation speaks, lowest first.
pub const SUPPORTED_VERSIONS: &[u64] = &[1];

/// The highest version in both `ours` and `theirs`.
pub fn negotiate_version(ours: &[u64], theirs: &[u64]) -> Option<u64> {
    ours.iter().copied().filter(|v| theirs.contains(v)).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation_picks_the_highest_common_version() {
        assert_eq!(negotiate_version(&[1, 2, 3], &[3, 2, 9]), Some(3));
        assert_eq!(negotiate_version(SUPPORTED_VERSIONS, &[1]), Some(1));
        assert_eq!(negotiate_version(SUPPORTED_VERSIONS, &[2, 3]), None);
        assert_eq!(negotiate_version(SUPPORTED_VERSIONS, &[]), None);
    }
}
