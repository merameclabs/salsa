//! Frames: `channel: varint | flags: u8 | len: varint | payload`, and `MORE` reassembly.

use std::collections::HashMap;

use zeroize::Zeroize;

use crate::{DecodeError, varint};

/// Flag bit 0: the message continues in the next frame on the same channel.
pub const FLAG_MORE: u8 = 0x01;
/// Flag bits 1–7 are reserved and must be 0.
pub const RESERVED_FLAGS: u8 = !FLAG_MORE;
/// The largest payload one frame may carry.
pub const MAX_FRAME_PAYLOAD: usize = 65_536;
/// The largest message a channel may reassemble. A channel may set a lower limit.
pub const MAX_MESSAGE_LEN: usize = 16 * 1024 * 1024;

/// One frame. Zeroizing it zeroizes its payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub channel: u64,
    pub flags: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    /// A frame that carries a whole message.
    pub fn whole(channel: u64, payload: Vec<u8>) -> Self {
        Self {
            channel,
            flags: 0,
            payload,
        }
    }

    /// Whether the message continues in the next frame on this channel.
    pub fn more(&self) -> bool {
        self.flags & FLAG_MORE != 0
    }

    /// Appends the encoded frame to `out`.
    ///
    /// # Panics
    ///
    /// If the payload exceeds [`MAX_FRAME_PAYLOAD`], a reserved flag is set, or the channel
    /// exceeds [`varint::MAX`]: these are bugs in the caller.
    pub fn encode(&self, out: &mut Vec<u8>) {
        encode_frame(self.channel, self.flags, &self.payload, out);
    }
}

/// Appends one frame of `payload` to `out`, with no copy of its own: see [`Frame::encode`]. A
/// sender that splits a message its own way (WSS's chunks) sets [`FLAG_MORE`] on all but the last.
pub fn encode_frame(channel: u64, flags: u8, payload: &[u8], out: &mut Vec<u8>) {
    assert!(
        payload.len() <= MAX_FRAME_PAYLOAD,
        "frame payload of {} bytes exceeds {MAX_FRAME_PAYLOAD}",
        payload.len()
    );
    assert_eq!(flags & RESERVED_FLAGS, 0, "reserved frame flags set");
    varint::encode(channel, out);
    out.push(flags);
    varint::encode(payload.len() as u64, out);
    out.extend_from_slice(payload);
}

impl Zeroize for Frame {
    fn zeroize(&mut self) {
        self.payload.zeroize();
    }
}

/// Decodes one frame from the start of `buf`, returning it and the bytes it used.
///
/// Checks run in wire order: the channel, the flags (reserved bits), `len` (against
/// [`MAX_FRAME_PAYLOAD`], before any payload is read), then the payload.
pub fn decode_frame(buf: &[u8]) -> Result<(Frame, usize), DecodeError> {
    let (channel, mut pos) = varint::decode(buf)?;
    let flags = *buf.get(pos).ok_or(DecodeError::Truncated)?;
    pos += 1;
    if flags & RESERVED_FLAGS != 0 {
        return Err(DecodeError::ReservedFlags);
    }
    let (len, n) = varint::decode(&buf[pos..])?;
    pos += n;
    if len > MAX_FRAME_PAYLOAD as u64 {
        return Err(DecodeError::FrameTooLarge);
    }
    let end = pos + len as usize;
    let payload = buf.get(pos..end).ok_or(DecodeError::Truncated)?.to_vec();
    Ok((
        Frame {
            channel,
            flags,
            payload,
        },
        end,
    ))
}

/// Decodes a buffer that holds whole frames only, such as one WebSocket message. On a fault, the
/// frames decoded before it are zeroized.
pub fn decode_frames(mut buf: &[u8]) -> Result<Vec<Frame>, DecodeError> {
    let mut frames = zeroize::Zeroizing::new(Vec::new());
    while !buf.is_empty() {
        let (frame, used) = decode_frame(buf)?;
        frames.push(frame);
        buf = &buf[used..];
    }
    Ok(std::mem::take(&mut *frames))
}

/// How many bytes [`encode_message`] appends for a payload of `payload_len` bytes on `channel`.
pub fn encoded_message_len(channel: u64, payload_len: usize) -> usize {
    let header = |len: usize| varint::encoded_len(channel) + 1 + varint::encoded_len(len as u64);
    let whole = payload_len / MAX_FRAME_PAYLOAD;
    let rest = payload_len % MAX_FRAME_PAYLOAD;
    let last = if rest > 0 || whole == 0 {
        header(rest)
    } else {
        0
    };
    payload_len + whole * header(MAX_FRAME_PAYLOAD) + last
}

/// Appends `payload` to `out` as one message on `channel`, split into frames of at most
/// [`MAX_FRAME_PAYLOAD`] bytes with `MORE` set on all but the last.
///
/// The payload may be a secret (a clipboard's text), so nothing is copied but into `out`, and
/// `out` has room reserved for the whole message first: an empty `out` is allocated once, at
/// its exact size, and leaves no freed copy behind for its owner to miss.
pub fn encode_message(channel: u64, payload: &[u8], out: &mut Vec<u8>) {
    out.reserve(encoded_message_len(channel, payload.len()));
    let mut chunks = payload.chunks(MAX_FRAME_PAYLOAD).peekable();
    if chunks.peek().is_none() {
        encode_frame(channel, 0, &[], out);
    }
    while let Some(chunk) = chunks.next() {
        let flags = if chunks.peek().is_some() {
            FLAG_MORE
        } else {
            0
        };
        encode_frame(channel, flags, chunk, out);
    }
}

/// The largest datagram either side sends or takes, the frame's header included (README §3a).
/// Safari hard-codes 1,024, and the session's own header comes on top.
pub const MAX_DATAGRAM: usize = 1000;

/// Why a datagram was refused (README §3a): the receiver closes the connection with 4000.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DatagramError {
    /// Over [`MAX_DATAGRAM`] bytes.
    #[error("{0} bytes is over {MAX_DATAGRAM}")]
    TooLarge(usize),
    /// Its frame failed to decode: truncated, or with a reserved flag.
    #[error("{0}")]
    Frame(DecodeError),
    /// Its frame has `MORE` set: a datagram holds one whole message.
    #[error("a frame with MORE set")]
    More,
    /// Bytes follow its frame.
    #[error("bytes after the frame")]
    Trailing,
}

/// One datagram: exactly one whole frame, flags 0, holding `payload` on `channel`. The caller
/// checks its length against its limit ([`MAX_DATAGRAM`] at most) and sends it on the stream
/// instead when it is over.
pub fn encode_datagram(channel: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(encoded_message_len(channel, payload.len()));
    encode_frame(channel, 0, payload, &mut out);
    out
}

/// Decodes a datagram: exactly one whole frame, flags 0, of at most [`MAX_DATAGRAM`] bytes in
/// all, with nothing after it. Which channel and message it may hold is the receiver's rule.
pub fn decode_datagram(buf: &[u8]) -> Result<Frame, DatagramError> {
    if buf.len() > MAX_DATAGRAM {
        return Err(DatagramError::TooLarge(buf.len()));
    }
    let (frame, used) = decode_frame(buf).map_err(DatagramError::Frame)?;
    if frame.more() {
        return Err(DatagramError::More);
    }
    if used != buf.len() {
        return Err(DatagramError::Trailing);
    }
    Ok(frame)
}

/// Cuts a byte stream that carries frames back to back into frames (README §3a): a WebTransport
/// stream delivers bytes in pieces of any size, and a frame may straddle them.
///
/// The bytes it holds may be part of a secret (an `AuthAnswer`'s answers), so its buffer is
/// zeroized as it is compacted and when it drops. It never holds more than one frame's bytes and
/// the last piece pushed.
#[derive(Debug, Default)]
pub struct StreamDecoder {
    buf: Vec<u8>,
    /// Where the next frame starts in `buf`.
    start: usize,
}

impl StreamDecoder {
    /// Adds the stream's next bytes.
    pub fn push(&mut self, bytes: &[u8]) {
        if self.start > 0 {
            // What was decoded is zeroized as the rest moves down over it.
            let rest = self.buf.len() - self.start;
            self.buf.copy_within(self.start.., 0);
            self.buf[rest..].zeroize();
            self.buf.truncate(rest);
            self.start = 0;
        }
        if self.buf.capacity() - self.buf.len() < bytes.len() {
            // Grown by hand, so the old allocation is zeroized rather than freed as is.
            let mut grown =
                Vec::with_capacity((self.buf.len() + bytes.len()).max(2 * self.buf.capacity()));
            grown.extend_from_slice(&self.buf);
            self.buf.zeroize();
            self.buf = grown;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole frame, or `None` until more bytes complete one. An error is the frame's
    /// own fault (reserved flags, a `len` over the limit): the stream can't be read further.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, DecodeError> {
        match decode_frame(&self.buf[self.start..]) {
            Ok((frame, used)) => {
                self.buf[self.start..self.start + used].zeroize();
                self.start += used;
                Ok(Some(frame))
            }
            Err(DecodeError::Truncated) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether the stream stands between two frames: an end here is clean, and an end anywhere
    /// else is inside a frame.
    pub fn is_empty(&self) -> bool {
        self.start == self.buf.len()
    }
}

impl Drop for StreamDecoder {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

/// Joins `MORE` frames into messages, one partial message per channel.
///
/// A message may hold secrets (an `AuthAnswer`'s answers), so every buffer the reassembler drops
/// is zeroized: a frame's payload once copied, a partial message's old allocation as it grows, and
/// a partial message refused or left at drop.
#[derive(Debug)]
pub struct Reassembler {
    default_limit: usize,
    limits: HashMap<u64, usize>,
    partial: HashMap<u64, Vec<u8>>,
}

impl Default for Reassembler {
    fn default() -> Self {
        Self::new(MAX_MESSAGE_LEN)
    }
}

impl Reassembler {
    /// A reassembler whose channels allow messages of up to `default_limit` bytes (capped at
    /// [`MAX_MESSAGE_LEN`]).
    pub fn new(default_limit: usize) -> Self {
        Self {
            default_limit: default_limit.min(MAX_MESSAGE_LEN),
            limits: HashMap::new(),
            partial: HashMap::new(),
        }
    }

    /// Sets a lower message limit for one channel (capped at [`MAX_MESSAGE_LEN`]).
    pub fn set_limit(&mut self, channel: u64, limit: usize) {
        self.limits.insert(channel, limit.min(MAX_MESSAGE_LEN));
    }

    /// The message limit on `channel`.
    pub fn limit(&self, channel: u64) -> usize {
        self.limits
            .get(&channel)
            .copied()
            .unwrap_or(self.default_limit)
    }

    /// Adds a frame. Returns the channel's whole message when this frame completes one.
    pub fn push(&mut self, mut frame: Frame) -> Result<Option<Vec<u8>>, DecodeError> {
        let limit = self.limit(frame.channel);
        let buffered = self.partial.get(&frame.channel).map_or(0, Vec::len);
        if buffered + frame.payload.len() > limit {
            if let Some(mut partial) = self.partial.remove(&frame.channel) {
                partial.zeroize();
            }
            frame.zeroize();
            return Err(DecodeError::MessageTooLarge);
        }
        let more = frame.more();
        let message = match self.partial.remove(&frame.channel) {
            Some(mut buf) => {
                let needed = buf.len() + frame.payload.len();
                if buf.capacity() < needed {
                    // Grown by hand, so the old allocation is zeroized rather than freed as is.
                    let mut grown = Vec::with_capacity(needed.max(2 * buf.capacity()).min(limit));
                    grown.extend_from_slice(&buf);
                    buf.zeroize();
                    buf = grown;
                }
                buf.extend_from_slice(&frame.payload);
                frame.zeroize();
                buf
            }
            None => std::mem::take(&mut frame.payload),
        };
        if more {
            self.partial.insert(frame.channel, message);
            Ok(None)
        } else {
            Ok(Some(message))
        }
    }

    /// Whether a message on `channel` is waiting for more frames.
    pub fn is_partial(&self, channel: u64) -> bool {
        self.partial.contains_key(&channel)
    }
}

impl Drop for Reassembler {
    fn drop(&mut self) {
        self.partial.values_mut().for_each(Zeroize::zeroize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(channel: u64, flags: u8, payload: &[u8]) -> Frame {
        Frame {
            channel,
            flags,
            payload: payload.to_vec(),
        }
    }

    /// A message is its payload's chunks, `MORE` on all but the last, written straight into an
    /// output whose room is reserved first: an empty one is allocated once, at the message's
    /// exact size, so a secret payload leaves no freed copy behind.
    #[test]
    fn a_message_is_encoded_in_one_allocation_of_its_exact_size() {
        for channel in [6, 64, 16_384] {
            for len in [
                0,
                1,
                MAX_FRAME_PAYLOAD - 1,
                MAX_FRAME_PAYLOAD,
                MAX_FRAME_PAYLOAD + 1,
                2 * MAX_FRAME_PAYLOAD,
                1024 * 1024 + 40,
            ] {
                let payload: Vec<u8> = (0..len).map(|i| i as u8).collect();
                let mut wire = Vec::new();
                encode_message(channel, &payload, &mut wire);
                assert_eq!(
                    wire.len(),
                    encoded_message_len(channel, len),
                    "{channel} {len}"
                );
                if wire.len() >= 8 {
                    assert_eq!(wire.capacity(), wire.len(), "{channel} {len}");
                }
                let frames = decode_frames(&wire).unwrap();
                let mut want: Vec<Frame> = payload
                    .chunks(MAX_FRAME_PAYLOAD)
                    .map(|c| frame(channel, FLAG_MORE, c))
                    .collect();
                if want.is_empty() {
                    want.push(frame(channel, 0, b""));
                }
                want.last_mut().unwrap().flags = 0;
                assert_eq!(frames, want, "{channel} {len}");
            }
        }
        // After what `out` already holds, the same frames follow.
        let mut wire = vec![1, 2, 3];
        encode_message(6, b"text", &mut wire);
        assert_eq!(wire, [1, 2, 3, 6, 0, 4, b't', b'e', b'x', b't']);
    }

    #[test]
    fn a_stream_decoder_cuts_frames_from_pieces_of_any_size() {
        let frames = [
            frame(0, 0, b"hello"),
            frame(3, FLAG_MORE, &[7; 300]),
            frame(3, 0, b""),
            frame(17, 0, &[9; MAX_FRAME_PAYLOAD]),
        ];
        let mut wire = Vec::new();
        for f in &frames {
            f.encode(&mut wire);
        }
        for piece in [1, 2, 7, 4096, wire.len()] {
            let mut decoder = StreamDecoder::default();
            let mut got = Vec::new();
            for bytes in wire.chunks(piece) {
                decoder.push(bytes);
                while let Some(f) = decoder.next_frame().unwrap() {
                    got.push(f);
                }
            }
            assert_eq!(got, frames, "pieces of {piece}");
            assert!(decoder.is_empty());
        }
        // An end inside a frame is seen: after the channel, and inside the payload.
        let mut decoder = StreamDecoder::default();
        decoder.push(&wire[..1]);
        assert_eq!(decoder.next_frame(), Ok(None));
        assert!(!decoder.is_empty());
        decoder.push(&wire[1..5]);
        assert_eq!(decoder.next_frame(), Ok(None));
        assert!(!decoder.is_empty());
        // A frame's own fault isn't waited out.
        let mut decoder = StreamDecoder::default();
        decoder.push(&[0, 0x80, 0]);
        assert_eq!(decoder.next_frame(), Err(DecodeError::ReservedFlags));
        let mut decoder = StreamDecoder::default();
        let mut big = vec![0, 0];
        varint::encode(MAX_FRAME_PAYLOAD as u64 + 1, &mut big);
        decoder.push(&big);
        assert_eq!(decoder.next_frame(), Err(DecodeError::FrameTooLarge));
    }

    #[test]
    fn decode_checks_len_before_reading_the_payload() {
        // channel 0, flags 0, len 65_537 as a 4-byte varint, and no payload.
        assert_eq!(
            decode_frame(&[0x00, 0x00, 0x80, 0x01, 0x00, 0x01]),
            Err(DecodeError::FrameTooLarge)
        );
        assert!(decode_frame(&[0x00, 0x00, 0x80, 0x01, 0x00, 0x00]).is_err());
    }

    #[test]
    fn reserved_flags_are_rejected() {
        for flags in [0x02, 0x80, 0xff] {
            assert_eq!(
                decode_frame(&[0x00, flags, 0x00]),
                Err(DecodeError::ReservedFlags)
            );
        }
    }

    #[test]
    fn largest_frame_round_trips() {
        let f = frame(5, 0, &vec![7; MAX_FRAME_PAYLOAD]);
        let mut out = Vec::new();
        f.encode(&mut out);
        assert_eq!(decode_frame(&out), Ok((f, out.len())));
    }

    #[test]
    fn encode_message_splits_and_reassembles() {
        let payload: Vec<u8> = (0..MAX_FRAME_PAYLOAD * 2 + 10).map(|i| i as u8).collect();
        let mut out = Vec::new();
        encode_message(3, &payload, &mut out);
        let frames = decode_frames(&out).unwrap();
        assert_eq!(frames.len(), 3);
        assert!(frames[0].more() && frames[1].more() && !frames[2].more());
        let mut r = Reassembler::default();
        let mut got = None;
        for f in frames {
            got = r.push(f).unwrap();
        }
        assert_eq!(got, Some(payload));
        assert!(!r.is_partial(3));
    }

    #[test]
    fn many_small_frames_reassemble_as_the_buffer_grows() {
        let payload: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let mut r = Reassembler::new(1000);
        let mut chunks = payload.chunks(7).peekable();
        let mut got = None;
        while let Some(chunk) = chunks.next() {
            let flags = if chunks.peek().is_some() {
                FLAG_MORE
            } else {
                0
            };
            got = r.push(frame(4, flags, chunk)).unwrap();
        }
        assert_eq!(got, Some(payload));
        assert!(!r.is_partial(4));
    }

    #[test]
    fn empty_message_is_one_empty_frame() {
        let mut out = Vec::new();
        encode_message(0, &[], &mut out);
        assert_eq!(out, [0, 0, 0]);
    }

    #[test]
    fn channels_reassemble_independently() {
        let mut r = Reassembler::default();
        assert_eq!(r.push(frame(1, FLAG_MORE, b"ab")), Ok(None));
        assert_eq!(r.push(frame(2, FLAG_MORE, b"xy")), Ok(None));
        assert_eq!(r.push(frame(1, 0, b"c")), Ok(Some(b"abc".to_vec())));
        assert_eq!(r.push(frame(2, 0, b"z")), Ok(Some(b"xyz".to_vec())));
    }

    #[test]
    fn reassembly_enforces_the_channel_limit() {
        let mut r = Reassembler::new(MAX_MESSAGE_LEN);
        r.set_limit(0, 4);
        assert_eq!(r.limit(0), 4);
        assert_eq!(r.push(frame(0, FLAG_MORE, b"abc")), Ok(None));
        assert_eq!(
            r.push(frame(0, 0, b"de")),
            Err(DecodeError::MessageTooLarge)
        );
        assert!(!r.is_partial(0), "a failed message is dropped");
        assert_eq!(r.push(frame(0, 0, b"abcd")), Ok(Some(b"abcd".to_vec())));
        assert_eq!(r.limit(9), MAX_MESSAGE_LEN);
    }

    #[test]
    fn default_limit_is_16_mib() {
        let mut r = Reassembler::default();
        let chunk = vec![0; MAX_FRAME_PAYLOAD];
        for _ in 0..MAX_MESSAGE_LEN / MAX_FRAME_PAYLOAD {
            assert_eq!(r.push(frame(0, FLAG_MORE, &chunk)), Ok(None));
        }
        assert_eq!(r.push(frame(0, 0, b"x")), Err(DecodeError::MessageTooLarge));
    }
}
