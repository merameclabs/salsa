//! A desktop session's sound at the edge: the frames the hub fans out, how a
//! connection sends one, and the session's counts for its dev stats' `audio_out`.
//!
//! - **Fan-out** ([`crate::hub`]): each `FromAdapter::Audio` goes to every attached slot that asked
//!   for audio and whose viewer queue is under the backpressure mark; a slot over it misses that
//!   frame, counted dropped. Audio isn't counted in the queue. Each frame carries the one before as
//!   `red` when that one's `seq` is one less.
//! - **Sending** ([`plan`]): over WebTransport, an `OpusFrame` with `red` as a datagram when it fits
//!   in the session's limit (1,000 bytes at most), else without `red`, else on the main stream; a
//!   datagram that can't be sent is dropped. Over WSS, without `red`, on the WebSocket.
//! - **AAC passthrough:** an `AacFrame` (the host's AAC access unit and its config) goes only to
//!   the slots that asked for `audio: aac`, and travels as an `OpusFrame` without `red` does; a
//!   slot that plays Opus alone misses it, counted `unplayable`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use salsa_proto::audio::{AacFrame, AudioMessage, OpusFrame};
use salsa_proto::channel::AUDIO;
use salsa_proto::frame::{MAX_DATAGRAM, encode_datagram, encoded_message_len};

/// One frame for a connection: its packet, and the packet of the frame before as `red`; or an
/// AAC access unit with its config (`aac`), which has no `red`.
#[derive(Clone)]
pub(crate) struct AudioOut {
    pub(crate) seq: u64,
    pub(crate) data: Arc<Vec<u8>>,
    pub(crate) red: Option<Arc<Vec<u8>>>,
    pub(crate) aac: Option<Arc<Vec<u8>>>,
}

/// The seq and the sizes, never the sound.
impl std::fmt::Debug for AudioOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AudioOut({}, {} {} bytes, red {:?})",
            self.seq,
            if self.aac.is_some() { "aac" } else { "opus" },
            self.data.len(),
            self.red.as_ref().map(|r| r.len())
        )
    }
}

impl AudioOut {
    /// Its `OpusFrame`, with or without `red`; or its `AacFrame`.
    pub(crate) fn message(&self, red: bool) -> Vec<u8> {
        if let Some(config) = &self.aac {
            return AudioMessage::AacFrame(AacFrame {
                seq: self.seq,
                aac: self.data.to_vec(),
                config: config.to_vec(),
            })
            .encode();
        }
        AudioMessage::OpusFrame(OpusFrame {
            seq: self.seq,
            opus: self.data.to_vec(),
            red: self.red.as_ref().filter(|_| red).map(|r| r.to_vec()),
        })
        .encode()
    }
}

/// How a connection sends a frame.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// One datagram, the whole frame.
    Datagram(Vec<u8>),
    /// A channel-7 message on the main stream (or the WebSocket): its payload.
    Stream(Vec<u8>),
}

/// How `frame` goes on a connection whose datagrams take up to `limit` bytes: 0 over WSS, or for
/// a peer that takes none; else the smaller of 1,000 and the session's `max_datagram_size()`.
pub(crate) fn plan(frame: &AudioOut, limit: usize) -> Plan {
    let limit = limit.min(MAX_DATAGRAM);
    // A datagram is one frame: its length is the message's on the stream.
    let fits = |message: &[u8]| encoded_message_len(AUDIO, message.len()) <= limit;
    if frame.red.is_some() {
        let message = frame.message(true);
        if fits(&message) {
            return Plan::Datagram(encode_datagram(AUDIO, &message));
        }
    }
    let message = frame.message(false);
    if fits(&message) {
        Plan::Datagram(encode_datagram(AUDIO, &message))
    } else {
        Plan::Stream(message)
    }
}

/// A session's frames sent, over its life: as datagrams, on the main stream, and dropped (by
/// backpressure, or a datagram that couldn't be sent); and AAC frames a slot that plays Opus alone
/// missed (`unplayable`).
#[derive(Debug, Default)]
pub(crate) struct AudioOutStats {
    datagrams: AtomicU64,
    stream: AtomicU64,
    dropped: AtomicU64,
    unplayable: AtomicU64,
}

impl AudioOutStats {
    pub(crate) fn datagram(&self) {
        self.datagrams.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn stream(&self) {
        self.stream.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn unplayable(&self) {
        self.unplayable.fetch_add(1, Ordering::Relaxed);
    }

    /// `{"viewers", "datagrams", "stream", "dropped", "unplayable"}`, with the slots attached now
    /// that asked.
    pub(crate) fn json(&self, viewers: usize) -> serde_json::Value {
        serde_json::json!({
            "viewers": viewers,
            "datagrams": self.datagrams.load(Ordering::Relaxed),
            "stream": self.stream.load(Ordering::Relaxed),
            "dropped": self.dropped.load(Ordering::Relaxed),
            "unplayable": self.unplayable.load(Ordering::Relaxed),
        })
    }
}

#[cfg(test)]
mod tests {
    use salsa_proto::frame::decode_datagram;

    use super::*;

    fn frame(seq: u64, opus: usize, red: Option<usize>) -> AudioOut {
        AudioOut {
            seq,
            data: Arc::new(vec![0xfc; opus]),
            red: red.map(|n| Arc::new(vec![0xfd; n])),
            aac: None,
        }
    }

    fn decoded(bytes: &[u8]) -> OpusFrame {
        let AudioMessage::OpusFrame(f) = AudioMessage::decode(bytes).unwrap() else {
            panic!("an OpusFrame");
        };
        f
    }

    #[test]
    fn frames_ride_datagrams_with_red_when_they_fit() {
        // Both fit: one datagram, with red.
        let Plan::Datagram(d) = plan(&frame(2, 300, Some(300)), 1000) else {
            panic!("a datagram");
        };
        let f = decode_datagram(&d).unwrap();
        assert_eq!(f.channel, AUDIO);
        let m = decoded(&f.payload);
        assert_eq!(
            (m.seq, m.opus.len(), m.red.map(|r| r.len())),
            (2, 300, Some(300))
        );
        // With red too large: without it.
        let Plan::Datagram(d) = plan(&frame(3, 600, Some(600)), 1000) else {
            panic!("a datagram");
        };
        assert!(decoded(&decode_datagram(&d).unwrap().payload).red.is_none());
        // The session's own limit counts: under it, the stream.
        assert!(matches!(plan(&frame(4, 600, None), 500), Plan::Stream(_)));
        // A limit over 1,000 is held to 1,000.
        assert!(matches!(plan(&frame(5, 990, None), 1200), Plan::Stream(_)));
        // WSS (no datagrams): the stream, never with red.
        let Plan::Stream(p) = plan(&frame(6, 300, Some(300)), 0) else {
            panic!("the stream");
        };
        let m = decoded(&p);
        assert_eq!((m.seq, m.red), (6, None));
        let stats = AudioOutStats::default();
        stats.datagram();
        stats.stream();
        stats.stream();
        stats.dropped();
        stats.unplayable();
        assert_eq!(
            stats.json(2),
            serde_json::json!({
                "viewers": 2, "datagrams": 1, "stream": 2, "dropped": 1, "unplayable": 1
            })
        );
    }

    /// AAC passthrough: an AAC frame is an `AacFrame` with its config and no `red`, as a datagram
    /// when it fits, else on the stream.
    #[test]
    fn aac_frames_ride_as_aac_frames_without_red() {
        let aac = |seq, n| AudioOut {
            seq,
            data: Arc::new(vec![0x21; n]),
            red: Some(Arc::new(vec![0xfd; 10])),
            aac: Some(Arc::new(vec![0x12, 0x10])),
        };
        let Plan::Datagram(d) = plan(&aac(9, 300), 1000) else {
            panic!("a datagram");
        };
        let payload = decode_datagram(&d).unwrap().payload;
        assert_eq!(
            AudioMessage::decode(&payload).unwrap(),
            AudioMessage::AacFrame(AacFrame {
                seq: 9,
                aac: vec![0x21; 300],
                config: vec![0x12, 0x10],
            })
        );
        let Plan::Stream(p) = plan(&aac(10, 1200), 1000) else {
            panic!("the stream");
        };
        assert!(matches!(
            AudioMessage::decode(&p).unwrap(),
            AudioMessage::AacFrame(f) if f.seq == 10 && f.aac.len() == 1200
        ));
    }
}
