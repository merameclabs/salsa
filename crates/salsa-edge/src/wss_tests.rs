//! A WSS connection's sending ([`crate::wss`]): the sizes, the scheduler's order, and the writer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message as WsMessage};
use futures_util::SinkExt;
use salsa_proto::channel::{CONTROL, CURSOR, DISPLAY, VIDEO};
use salsa_proto::frame::{Frame, Reassembler, decode_frames, encode_message};
use tokio::sync::mpsc;

use crate::wss::{
    CHUNK_MAX, CHUNK_MIN, Item, LOWAT_MIN, Out, Scheduler, Writer, chunk, notsent_lowat,
};

/// A chunk is the rate × 2 ms, 1–16 KB; the socket's unsent bytes the rate × 5 ms, at least 4 KB;
/// an unknown rate is 16 Mbit/s's.
#[test]
fn the_sizes_follow_the_rate() {
    assert_eq!(chunk(16_000_000), 4000);
    assert_eq!(chunk(0), 4000);
    assert_eq!(chunk(8_000_000), 2000);
    assert_eq!(chunk(800_000), CHUNK_MIN);
    assert_eq!(chunk(1), CHUNK_MIN);
    assert_eq!(chunk(64_000_000), 16_000);
    assert_eq!(chunk(100_000_000), CHUNK_MAX);
    assert_eq!(chunk(u32::MAX), CHUNK_MAX);
    assert_eq!(notsent_lowat(16_000_000), 10_000);
    assert_eq!(notsent_lowat(0), 10_000);
    assert_eq!(notsent_lowat(32_000_000), 20_000);
    assert_eq!(notsent_lowat(800_000), LOWAT_MIN);
    assert_eq!(notsent_lowat(6_400_000), LOWAT_MIN);
    assert_eq!(notsent_lowat(u32::MAX), 2_684_354);
}

fn wire(channel: u64, payload: &[u8]) -> Vec<u8> {
    let mut wire = Vec::new();
    encode_message(channel, payload, &mut wire);
    wire
}

fn bulk(channel: u64, body: Vec<u8>) -> Item {
    let len = body.len() as u64;
    Item::Bulk {
        channel,
        body,
        len,
        timed: None,
    }
}

/// What the scheduler gives, as the frames of each WebSocket message, and whether each ended a
/// bulk message (with what it counted).
fn drain(s: &mut Scheduler, chunk: usize) -> Vec<(Vec<Frame>, Option<u64>)> {
    let mut out = Vec::new();
    while let Some(next) = s.next(chunk) {
        out.push(frames_of(next));
    }
    out
}

fn frames_of(out: Out) -> (Vec<Frame>, Option<u64>) {
    match out {
        Out::Wire(wire, _) => (decode_frames(&wire).unwrap(), None),
        Out::Chunk { wire, done } => (decode_frames(&wire).unwrap(), done.map(|(len, _)| len)),
        Out::Close(_) => (Vec::new(), None),
    }
}

/// A cursor message sent while a 100 KB access unit is going waits behind the one chunk being
/// written, not the rest; the access unit arrives whole, in chunks the rate's size, and counts once
/// its last is out.
#[test]
fn a_cursor_waits_behind_one_chunk_of_video() {
    let mut s = Scheduler::default();
    let au: Vec<u8> = (0..100_000_u32).map(|i| i as u8).collect();
    s.push(bulk(VIDEO, au.clone()));
    let size = chunk(800_000);
    let (first, done) = frames_of(s.next(size).unwrap());
    assert_eq!(first.len(), 1);
    assert_eq!((first[0].channel, first[0].payload.len()), (VIDEO, size));
    assert!(first[0].more() && done.is_none());
    s.push(Item::Wire(wire(CURSOR, b"shape"), None));
    let (cursor, _) = frames_of(s.next(size).unwrap());
    assert_eq!(cursor, vec![Frame::whole(CURSOR, b"shape".to_vec())]);
    let rest = drain(&mut s, size);
    assert_eq!(rest.len(), 100_000_usize.div_ceil(size) - 1);
    let mut video = Reassembler::default();
    let mut whole = video.push(first.into_iter().next().unwrap()).unwrap();
    for (i, (frames, done)) in rest.iter().enumerate() {
        assert_eq!(frames.len(), 1);
        assert!(frames[0].payload.len() <= size);
        let last = i == rest.len() - 1;
        assert_eq!(done.is_some(), last);
        whole = video.push(frames[0].clone()).unwrap();
        assert_eq!(whole.is_some(), last);
    }
    assert_eq!(whole.unwrap(), au);
    assert_eq!(rest.last().unwrap().1, Some(100_000));
}

/// Messages on channels 0–15 go in their order, ahead of every bulk channel, those queued together
/// in one WebSocket message while they fit in a chunk; each hears it was written.
#[test]
fn channels_below_16_go_first_in_their_order() {
    let mut s = Scheduler::default();
    s.push(bulk(DISPLAY, vec![1; 3000]));
    let (tx, mut heard) = mpsc::unbounded_channel();
    let mut told = Vec::new();
    for (i, channel) in [CONTROL, CURSOR, CONTROL].into_iter().enumerate() {
        let (written, rx) = tokio::sync::oneshot::channel();
        told.push(rx);
        s.push(Item::Wire(wire(channel, &[i as u8; 10]), Some(written)));
    }
    // Too big to join the others: its own message.
    s.push(Item::Wire(wire(CONTROL, &[9; 2000]), None));
    let Some(Out::Wire(first, written)) = s.next(1024) else {
        panic!("frames on 0-15 first");
    };
    let frames = decode_frames(&first).unwrap();
    let order: Vec<_> = frames.iter().map(|f| (f.channel, f.payload[0])).collect();
    assert_eq!(order, [(CONTROL, 0), (CURSOR, 1), (CONTROL, 2)]);
    for w in written {
        tx.send(w.send(())).unwrap();
    }
    for mut rx in told {
        assert_eq!(rx.try_recv(), Ok(()));
    }
    assert_eq!(heard.try_recv(), Ok(Ok(())));
    let (big, _) = frames_of(s.next(1024).unwrap());
    assert_eq!((big[0].channel, big[0].payload.len()), (CONTROL, 2000));
    let rest = drain(&mut s, 1024);
    assert!(rest.iter().all(|(f, _)| f[0].channel == DISPLAY));
    assert_eq!(rest.len(), 3);
}

/// Bulk channels share by weight, each in its order: display and video alike, turn and turn
/// about; a file's channel (any other) a fifth of the link against video's four.
#[test]
fn bulk_channels_share_the_link_by_weight() {
    let size = 1000;
    let mut s = Scheduler::default();
    s.push(bulk(DISPLAY, vec![0; 40_000]));
    s.push(bulk(VIDEO, vec![1; 20_000]));
    s.push(bulk(VIDEO, vec![2; 20_000]));
    let out = drain(&mut s, size);
    let channels: Vec<u64> = out.iter().map(|(f, _)| f[0].channel).collect();
    // Turns of four chunks each.
    assert_eq!(
        channels[..12],
        [16, 16, 16, 16, 17, 17, 17, 17, 16, 16, 16, 16]
    );
    // Over any stretch both are under way, each has half.
    let display = channels[..40].iter().filter(|&&c| c == DISPLAY).count();
    assert_eq!(display, 20);
    // Video's two messages in order.
    let video: Vec<u8> = out
        .iter()
        .filter(|(f, _)| f[0].channel == VIDEO)
        .map(|(f, _)| f[0].payload[0])
        .collect();
    assert!(video.windows(2).all(|w| w[0] <= w[1]) && video.contains(&2));

    let file = 18;
    let mut s = Scheduler::default();
    s.push(bulk(file, vec![0; 50_000]));
    s.push(bulk(VIDEO, vec![0; 50_000]));
    let out = drain(&mut s, size);
    let first: Vec<u64> = out[..50].iter().map(|(f, _)| f[0].channel).collect();
    assert_eq!(first.iter().filter(|&&c| c == file).count(), 10);
    assert_eq!(first.iter().filter(|&&c| c == VIDEO).count(), 40);
}

/// What an attachment queued on its bulk channels goes before what follows its end, its `Closed`
/// and the next attachment's `Opened`; the next attachment's bulk messages wait behind those.
#[test]
fn an_attachment_s_bulk_goes_before_its_end() {
    let mut s = Scheduler::default();
    s.push(bulk(DISPLAY, vec![1; 3000]));
    s.push(bulk(VIDEO, vec![2; 1500]));
    s.push(Item::EndBulk);
    s.push(Item::Wire(wire(CONTROL, b"closed"), None));
    s.push(Item::Wire(wire(CONTROL, b"opened"), None));
    s.push(bulk(VIDEO, vec![3; 2000]));
    s.push(bulk(DISPLAY, vec![4; 500]));
    let out = drain(&mut s, 1000);
    let seen: Vec<(u64, u8)> = out
        .iter()
        .map(|(f, _)| (f[0].channel, f[0].payload[0]))
        .collect();
    let control = seen.iter().position(|&(c, _)| c == CONTROL).unwrap();
    assert!(seen[..control].iter().all(|&(_, b)| b == 1 || b == 2));
    assert_eq!(seen[..control].len(), 5);
    // Both control messages, in one WebSocket message.
    assert_eq!(out[control].0.len(), 2);
    assert_eq!(out[control].0[1].payload, b"opened");
    assert!(seen[control + 1..].iter().all(|&(_, b)| b == 3 || b == 4));
    assert_eq!(seen[control + 1..].len(), 3);
}

/// The close frame goes last: after the bulk channels' messages queued before it.
#[test]
fn the_close_frame_goes_last() {
    let mut s = Scheduler::default();
    s.push(bulk(VIDEO, vec![1; 2500]));
    s.push(Item::Close(CloseFrame {
        code: 1000,
        reason: "bye".into(),
    }));
    let mut outs = Vec::new();
    while let Some(out) = s.next(1000) {
        outs.push(out);
    }
    assert_eq!(outs.len(), 4);
    assert!(matches!(outs.last(), Some(Out::Close(f)) if f.code == 1000));
}

/// A sink that hands each message on, waiting while nobody reads them: a link that is full.
fn link_sink(
    tx: mpsc::Sender<WsMessage>,
) -> std::pin::Pin<Box<impl futures_util::Sink<WsMessage, Error = ()>>> {
    Box::pin(futures_util::sink::unfold(tx, |tx, m| async move {
        tx.send(m).await.map_err(|_| ())?;
        Ok::<_, ()>(tx)
    }))
}

/// The writer, on a link that takes a message when the test reads one: a cursor message sent once
/// a 64 KB access unit is under way comes after the chunk being written, and the access unit's
/// bytes count once it is whole.
#[tokio::test]
async fn the_writer_puts_the_cursor_between_chunks() {
    let (tx, mut link) = mpsc::channel(1);
    let mut writer = Writer::new(link_sink(tx), Duration::ZERO, None);
    writer.link.rate.store(800_000, Ordering::Relaxed);
    let au = bulk(VIDEO, vec![7; 65_536]);
    writer.send_with(Vec::new(), vec![au]).await.unwrap();
    // The first chunk is out: the writer waits on the link.
    let first = link.recv().await.unwrap();
    let cursor = {
        let writer = &writer;
        async move { writer.send(wire(CURSOR, b"shape")).await }
    };
    let reader = async {
        let mut channels = Vec::new();
        while let Some(WsMessage::Binary(data)) = link.recv().await {
            channels.push(decode_frames(&data).unwrap()[0].channel);
            // The 63 chunks after the first, and the cursor.
            if channels.len() == 64 {
                break;
            }
        }
        channels
    };
    let (sent, channels) = tokio::join!(cursor, reader);
    sent.unwrap();
    let WsMessage::Binary(first) = first else {
        panic!("a binary message");
    };
    assert_eq!(decode_frames(&first).unwrap()[0].payload.len(), CHUNK_MIN);
    let at = channels.iter().position(|&c| c == CURSOR).unwrap();
    // One chunk in the link's buffer, and the one being written when it came.
    assert!(
        at <= 2,
        "the cursor came after {at} more chunks: {channels:?}"
    );
    assert_eq!(writer.taken().await, 65_536);
}

/// The writer sets its socket's `TCP_NOTSENT_LOWAT` to the rate × 5 ms as the rate moves; read
/// back from the socket.
#[tokio::test]
async fn the_writer_sets_the_socket_s_unsent_by_the_rate() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let client = tokio::spawn(tokio::net::TcpStream::connect(addr));
    let (tcp, _, handle) = crate::accept(&listener).await.unwrap();
    let _client = client.await.unwrap().unwrap();
    let sink = Box::pin(futures_util::sink::drain().sink_map_err(|_| ()));
    let writer = Writer::new(sink, Duration::ZERO, handle);
    let lowat = || socket2::SockRef::from(&tcp).tcp_notsent_lowat().unwrap();
    for (bps, want) in [(800_000, 4096), (32_000_000, 20_000), (0, 10_000)] {
        writer.link.rate.store(bps, Ordering::Relaxed);
        writer.send(wire(CONTROL, b"x")).await.unwrap();
        assert_eq!(lowat(), want, "at {bps} bit/s");
        assert_eq!(writer.link.json()["notsent_lowat"], want);
    }
    assert_eq!(writer.link.json()["rate"], serde_json::Value::Null);
    assert_eq!(writer.link.json()["chunk"], 4000);
}

/// A batch's frames on 0–15 go ahead of its bulk messages, however soon the writer looks: a
/// viewer's first batch, its display stream's start and the cursor's shape, brings the shape
/// first, every time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_s_cursor_goes_ahead_of_its_display() {
    for _ in 0..50 {
        let (tx, mut link) = mpsc::channel(8);
        let writer = Writer::new(link_sink(tx), Duration::ZERO, None);
        let display: Vec<Item> = (0..4_u8).map(|i| bulk(DISPLAY, vec![i; 10])).collect();
        writer
            .send_with(wire(CURSOR, b"shape"), display)
            .await
            .unwrap();
        let mut channels = Vec::new();
        for _ in 0..5 {
            let Some(WsMessage::Binary(data)) = link.recv().await else {
                panic!("a binary message");
            };
            channels.push(decode_frames(&data).unwrap()[0].channel);
        }
        assert_eq!(channels, [CURSOR, DISPLAY, DISPLAY, DISPLAY, DISPLAY]);
    }
}
