//! H.264 for RDP's AVC codecs: one parser for the adapter, `salsa frame` and
//! the browser (in WebAssembly), so that all three read the same structures the same way.
//!
//! - [`avc`]: AVC420 and AVC444 bitmap streams (MS-RDPEGFX 2.2.4.4–2.2.4.6), parsed and rebuilt,
//!   and rule 6's checks of each view.
//! - [`nal`]: an Annex B access unit's NAL units, and emulation prevention.
//! - [`sps`]: the SPS, parsed whole and written back; rule 6's limits; the codec string and the
//!   picture's size; and the gateway's rewrite, a pure function of the SPS.
//!
//! Pure Rust, no dependencies, no `unsafe`. The bit reader never reads past its input and bounds
//! every exp-Golomb code.

pub mod avc;
pub mod bits;
pub mod nal;
pub mod sps;

pub use avc::{Avc420, AvcCodec, Payload, Rect16, ViewInfo, ViewKind};
pub use sps::Sps;

/// Why an H.264 structure was refused: what came, never its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl Error {
    pub fn new(detail: impl Into<String>) -> Self {
        Self(detail.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests;
