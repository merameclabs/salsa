//! Suppress Output: a `lean` session whose primary is away or detached asks
//! the target to stop drawing, and lets it draw again when the primary is back (MS-RDPBCGR
//! 2.2.11.3.1). The edge decides when; this keeps what the target was told.
//!
//! - **Only a server whose General capability set has `suppressOutputSupport`** gets the PDU.
//!   Without it, a `lean` session away just pauses its acks at the replay bound.
//! - **The same state twice sends nothing.**
//! - **A reactivation keeps the state:** the server forgets it, so a suppressed target is told
//!   again once the reactivation is over.

use ironrdp_core::WriteBuf;
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_pdu::rdp::headers::{ShareDataPdu, encode_share_data};
use ironrdp_pdu::rdp::suppress_output::SuppressOutputPdu;

/// What the target was told, and what the edge wants.
#[derive(Debug, Default)]
pub struct Suppression {
    /// The edge's last `SuppressOutput`.
    wanted: bool,
    /// The target's output is suppressed: the last PDU it got said so.
    sent: bool,
    /// The PDUs sent.
    pub count: u64,
}

impl Suppression {
    /// The edge's `SuppressOutput{suppress}`.
    pub fn want(&mut self, suppress: bool) {
        self.wanted = suppress;
    }

    /// Whether the target's output is suppressed now.
    pub fn suppressed(&self) -> bool {
        self.sent
    }

    /// Writes the state and the count into the stats' `gfx` counts.
    pub fn record(&self, counts: &mut super::gfx::GfxCounts) {
        counts.suppressed = self.sent;
        counts.suppress_outputs = self.count;
    }

    /// A reactivation finished: the server allows output again, and is told the state anew.
    pub fn reactivated(&mut self) {
        self.sent = false;
    }

    /// The PDU to send now, if any: none to a server without `suppressOutputSupport`, or when the
    /// target already has the state wanted. `desktop` is the current layout's size: allowing
    /// output names the whole desktop, an inclusive rect.
    pub fn next(&mut self, supported: bool, desktop: (u16, u16)) -> Option<SuppressOutputPdu> {
        if !supported || self.sent == self.wanted {
            return None;
        }
        self.sent = self.wanted;
        self.count += 1;
        Some(SuppressOutputPdu {
            desktop_rect: (!self.wanted).then(|| InclusiveRectangle {
                left: 0,
                top: 0,
                right: desktop.0.saturating_sub(1),
                bottom: desktop.1.saturating_sub(1),
            }),
        })
    }
}

/// The PDU as bytes for the server: share data on the io channel.
pub fn encode(
    user_channel_id: u16,
    io_channel_id: u16,
    share_id: u32,
    pdu: SuppressOutputPdu,
) -> Result<Vec<u8>, ironrdp_core::EncodeError> {
    let mut buf = WriteBuf::new();
    encode_share_data(
        user_channel_id,
        io_channel_id,
        share_id,
        ShareDataPdu::SuppressOutput(pdu),
        &mut buf,
    )?;
    Ok(buf.into_inner())
}
