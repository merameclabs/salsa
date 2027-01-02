//! Files' bytes on their way to the host, in their channel's order and behind everything else.
//!
//! Keys and acks go to the host on the same connection as files do. So an answer that holds
//! file bytes isn't written whole: it waits here, and the session writes a [`SLICE`] of it when it
//! has nothing else to do. A slice ends between two PDUs, so that any other PDU may follow it. A
//! channel's later messages wait behind it too, as the host puts a message together from PDUs that
//! come in order.

use std::collections::VecDeque;

/// The most written at a time.
pub const SLICE: usize = 16 * 1024;
/// The most the kernel holds that it hasn't sent. Left alone it takes megabytes, and on a slow
/// link a key written after them waits for seconds.
const UNSENT: u32 = 64 * 1024;

/// Sets the host's socket so that what is written goes out soon: at once, and never behind more
/// than [`UNSENT`].
pub fn prompt(tcp: &tokio::net::TcpStream) {
    let set = tcp
        .set_nodelay(true)
        .and_then(|()| socket2::SockRef::from(tcp).set_tcp_notsent_lowat(UNSENT));
    if let Err(e) = set {
        tracing::warn!(error = %e, "the host's socket isn't set to send promptly");
    }
}

#[derive(Debug, Default)]
struct Lane {
    channel: u16,
    messages: VecDeque<Vec<u8>>,
    /// What of the first message is written.
    written: usize,
}

/// Each static channel's messages that wait, as encoded PDUs.
#[derive(Debug, Default)]
pub struct Bulk {
    /// The channel whose turn it is, first.
    lanes: VecDeque<Lane>,
}

impl Bulk {
    /// `pdus`, whole TPKT PDUs of `channel`, go after what waits of it.
    pub fn push(&mut self, channel: u16, pdus: Vec<u8>) {
        if pdus.is_empty() {
            return;
        }
        if let Some(lane) = self.lanes.iter_mut().find(|l| l.channel == channel) {
            lane.messages.push_back(pdus);
            return;
        }
        self.lanes.push_back(Lane {
            channel,
            messages: [pdus].into(),
            written: 0,
        });
    }

    /// Whether anything of `channel` waits.
    pub fn holds(&self, channel: u16) -> bool {
        self.lanes.iter().any(|l| l.channel == channel)
    }

    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty()
    }

    /// The bytes that wait.
    pub fn len(&self) -> usize {
        let waits = |l: &Lane| l.messages.iter().map(Vec::len).sum::<usize>() - l.written;
        self.lanes.iter().map(waits).sum()
    }

    /// The next slice to write: whole PDUs of one channel, each channel in its turn.
    pub fn next(&mut self) -> Option<Vec<u8>> {
        let mut lane = self.lanes.pop_front()?;
        let message = lane.messages.front()?;
        let waits = &message[lane.written..];
        let mut end = 0;
        while end < waits.len() {
            let next = end + pdu_len(&waits[end..]);
            if end > 0 && next > SLICE {
                break;
            }
            end = next.min(waits.len());
        }
        let slice = waits[..end].to_vec();
        lane.written += end;
        if lane.written == message.len() {
            lane.messages.pop_front();
            lane.written = 0;
        }
        if !lane.messages.is_empty() {
            self.lanes.push_back(lane);
        }
        Some(slice)
    }
}

/// The length of the TPKT PDU `bytes` begin with; all of them if it is no TPKT.
fn pdu_len(bytes: &[u8]) -> usize {
    match bytes {
        [3, _, high, low, ..] => usize::from(u16::from_be_bytes([*high, *low])).max(4),
        _ => bytes.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host that reads nothing for now: the kernel takes little for it, so a key written once
    /// it reads again has little before it.
    #[tokio::test]
    async fn the_kernel_holds_little_unsent() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        socket2::SockRef::from(&listener)
            .set_recv_buffer_size(16 * 1024)
            .unwrap();
        let tcp = tokio::net::TcpStream::connect(listener.local_addr().unwrap());
        let (tcp, host) = tokio::join!(tcp, listener.accept());
        let (tcp, _host) = (tcp.unwrap(), host.unwrap());
        prompt(&tcp);
        assert!(tcp.nodelay().unwrap());
        let mut taken = 0;
        let idle = std::time::Duration::from_millis(200);
        while tokio::time::timeout(idle, tcp.writable()).await.is_ok() {
            taken += tcp.try_write(&[0; SLICE]).unwrap_or(0);
        }
        assert!(taken <= 4 * UNSENT as usize, "{taken}");
    }

    /// A message of PDUs of these lengths, each filled with its number from `first`.
    fn message(first: u8, lengths: &[u16]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, len) in (first..).zip(lengths) {
            let [high, low] = len.to_be_bytes();
            out.extend([3, 0, high, low]);
            out.resize(out.len() + usize::from(*len) - 4, i);
        }
        out
    }

    #[test]
    fn slices_end_between_pdus_and_keep_each_channels_order() {
        let (long, next) = (message(0, &[1600; 40]), message(100, &[20]));
        let other = message(200, &[1600; 3]);
        let mut bulk = Bulk::default();
        bulk.push(1, long.clone());
        bulk.push(1, next.clone());
        bulk.push(2, other.clone());
        assert_eq!(bulk.len(), long.len() + next.len() + other.len());
        let mut slices = Vec::new();
        while let Some(slice) = bulk.next() {
            assert!(slice.len() <= SLICE && slice[0] == 3);
            let mut at = 0;
            while at < slice.len() {
                at += pdu_len(&slice[at..]);
            }
            assert_eq!(at, slice.len(), "a slice ended inside a PDU");
            slices.push(slice);
        }
        assert!(bulk.is_empty());
        // The short channel had its turn second, and didn't wait for the long one.
        assert_eq!(slices[1], other);
        slices.remove(1);
        assert_eq!(slices.concat(), [long, next].concat());
    }

    #[test]
    fn a_pdu_longer_than_a_slice_goes_whole() {
        let big = message(0, &[40_000, 1600]);
        let mut bulk = Bulk::default();
        bulk.push(1, big.clone());
        assert_eq!(bulk.next().map(|s| s.len()), Some(40_000));
        assert!(bulk.holds(1));
        assert_eq!(bulk.next().map(|s| s.len()), Some(1600));
        assert!(!bulk.holds(1));
    }
}
