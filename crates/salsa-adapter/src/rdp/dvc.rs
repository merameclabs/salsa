//! Data for a dynamic channel the client hasn't open, dropped before IronRDP sees it.
//!
//! The client refuses every dynamic channel it doesn't register ([`super::drdynvc`]) with
//! `NO_LISTENER`. GNOME Remote Desktop, through FreeRDP's server, sends its sound's Formats on
//! `AUDIO_PLAYBACK_DVC` right after its Create Request, before it reads the refusal. IronRDP's
//! DRDYNVC client fails the session on data for a channel it doesn't have ("access to non
//! existing DVC channel"), so no person's session to GNOME opened. FreeRDP's own client ignores
//! such data ("Windows 8.1 tries to open channels not created"), and so does Salsa:
//! - **The guard** reads each DRDYNVC chunk's channel PDU header and, at a message's first chunk,
//!   its DVC header. A Data First, Data, or their compressed forms, for a channel that [`open`]
//!   says isn't open, is dropped with the rest of its chunks; the server's Close, if one comes,
//!   is the crate's to handle, as is every other PDU.
//! - **What passes untouched:** another channel's frames, a bulk-compressed chunk (the session
//!   negotiates no compression), and anything too short to read: IronRDP refuses those as before.

use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_dvc::DrdynvcClient;

use super::gfx;

/// A static channel PDU's flags (MS-RDPBCGR 2.2.6.1.1).
const FIRST: u32 = 0x1;
const LAST: u32 = 0x2;
const COMPRESSED: u32 = 0x0020_0000;
/// DRDYNVC's commands that carry a channel's data (MS-RDPEDYC 2.2.3 and 2.2.4).
const DATA_FIRST: u8 = 0x02;
const DATA: u8 = 0x03;
const DATA_FIRST_COMPRESSED: u8 = 0x06;
const DATA_COMPRESSED: u8 = 0x07;

/// Whether the session's DRDYNVC client has the dynamic channel `id` open: it is one of the
/// channels [`super::drdynvc`] registers, created by the server and started. Each type that
/// function registers is named here.
pub fn open(drdynvc: &DrdynvcClient, id: u32) -> bool {
    drdynvc.get_dvc_by_channel_id::<gfx::Relay>(id).is_some()
        || drdynvc
            .get_dvc_by_channel_id::<DisplayControlClient>(id)
            .is_some()
        || drdynvc
            .get_dvc_by_channel_id::<super::sound::SoundDvc>(id)
            .is_some()
}

/// The guard for the DRDYNVC static channel.
#[derive(Debug)]
pub struct Guard {
    channel_id: u16,
    /// The message in progress is dropped through its last chunk.
    dropping: bool,
    /// Messages dropped so far.
    dropped: u64,
}

impl Guard {
    /// A guard for the DRDYNVC static channel `channel_id`.
    pub fn new(channel_id: u16) -> Self {
        Self {
            channel_id,
            dropping: false,
            dropped: 0,
        }
    }

    /// Messages dropped so far.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// One X.224 frame from the server: whether it goes on to IronRDP. `open` says whether a
    /// dynamic channel is open ([`open`]); it is asked at a message's first chunk alone.
    pub fn admit(&mut self, frame: &[u8], open: impl FnOnce(u32) -> bool) -> bool {
        let Ok(ctx) = ironrdp_pdu::mcs::decode_send_data_indication(frame) else {
            return true;
        };
        if ctx.channel_id != self.channel_id {
            return true;
        }
        let data = ctx.user_data;
        let Some(flags) = data
            .get(4..8)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        else {
            return true;
        };
        let last = flags & LAST != 0;
        if flags & FIRST == 0 {
            if self.dropping {
                self.dropping = !last;
                return false;
            }
            return true;
        }
        self.dropping = false;
        if flags & COMPRESSED != 0 {
            return true;
        }
        let Some(channel) = data_channel(&data[8..]) else {
            return true;
        };
        if open(channel) {
            return true;
        }
        self.dropped += 1;
        self.dropping = !last;
        tracing::debug!(
            channel,
            dropped = self.dropped,
            "dropped the server's data for a dynamic channel that isn't open"
        );
        false
    }
}

/// The channel a DRDYNVC message's data is for, if it is a data message whose header can be read.
pub fn data_channel(pdu: &[u8]) -> Option<u32> {
    let header = *pdu.first()?;
    let cmd = header >> 4;
    if !matches!(
        cmd,
        DATA_FIRST | DATA | DATA_FIRST_COMPRESSED | DATA_COMPRESSED
    ) {
        return None;
    }
    let id = &pdu[1..];
    match header & 0x3 {
        0 => id.first().map(|&b| u32::from(b)),
        1 => id
            .get(..2)
            .map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))),
        2 => id
            .get(..4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        _ => None,
    }
}

#[cfg(test)]
#[path = "dvc_tests.rs"]
mod tests;
