//! `salsa frame`, in-process: the test plays the edge on one socket and
//! `salsa encode` on the other.

use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use salsa_frame::model::Model;
use salsa_frame::{Fatal, serve};
use salsa_ipc::IpcSocket;
use salsa_ipc::frame::{FromFrame, ToFrame};
use salsa_ipc::picture::{EncodeToFrame, FrameToEncode, MAX_DAMAGE_RECTS, Rect};
use salsa_proto::display::{
    CODEC_ALPHA, CODEC_CLEARCODEC, CODEC_PLANAR, CODEC_PROGRESSIVE, CODEC_UNCOMPRESSED,
    CODEC_ZSTD_RAW, Codec, CodecPart, DisplayMessage, EpochReason, codec_parts,
};
use sha2::{Digest, Sha256};

const WAIT: Duration = Duration::from_secs(10);

/// Log lines, captured.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    fn start() -> (Self, tracing::subscriber::DefaultGuard) {
        let logs = Self::default();
        let writer = logs.clone();
        let guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .finish(),
        );
        (logs, guard)
    }
}

/// A running `salsa frame`: the edge's end, the encoder's end, and its task.
struct Running {
    edge: IpcSocket,
    encode: IpcSocket,
    task: tokio::task::JoinHandle<Result<(), Fatal>>,
}

fn start() -> Running {
    let (edge, theirs) = IpcSocket::pair().unwrap();
    let edge_end = IpcSocket::from_owned(theirs).unwrap();
    let (encode, theirs) = IpcSocket::pair().unwrap();
    let picture_end = IpcSocket::from_owned(theirs).unwrap();
    let task = tokio::spawn(serve(edge_end, picture_end));
    Running { edge, encode, task }
}

impl Running {
    async fn display(&self, messages: &[DisplayMessage]) {
        self.edge
            .send(&ToFrame::Display(
                messages.iter().map(DisplayMessage::encode).collect(),
            ))
            .await
            .unwrap();
    }

    /// The next picture message, and its fd if it carries one.
    async fn next(&self) -> (FrameToEncode, Option<OwnedFd>) {
        let (m, mut fds) = tokio::time::timeout(WAIT, self.encode.recv_fds::<FrameToEncode>())
            .await
            .expect("a picture message in time")
            .unwrap()
            .expect("the picture socket is open");
        (m, fds.pop())
    }

    /// Nothing on the picture socket for `ms`.
    async fn quiet(&self, ms: u64) -> bool {
        tokio::time::timeout(
            Duration::from_millis(ms),
            self.encode.recv_fds::<FrameToEncode>(),
        )
        .await
        .is_err()
    }

    /// The next `Reply` on the edge's socket, and the `Done`s before it.
    async fn reply(&self) -> (u64, String, Vec<u64>) {
        let mut done = Vec::new();
        loop {
            let m = tokio::time::timeout(WAIT, self.edge.recv::<FromFrame>())
                .await
                .unwrap()
                .unwrap();
            match m {
                Some(FromFrame::Reply { id, json }) => return (id, json, done),
                Some(FromFrame::Done { frame, .. }) => done.push(frame),
                Some(FromFrame::Observation(o)) => panic!("an unasked observation: {o:?}"),
                Some(FromFrame::Tiles(t)) => panic!("unasked tiles: {t:?}"),
                Some(FromFrame::Still(s)) => panic!("an unasked still: {s:?}"),
                Some(m @ FromFrame::Exact { .. }) => panic!("unasked exact parts: {m:?}"),
                Some(m @ FromFrame::Direct { .. }) => panic!("unasked direct parts: {m:?}"),
                Some(FromFrame::XrdpLog) => panic!("an unasked xrdp log"),
                Some(FromFrame::Drawn | FromFrame::Desktop | FromFrame::Whole { .. }) => {}
                Some(FromFrame::Audit(a)) => panic!("an unasked audit sample: {a:?}"),
                Some(FromFrame::Checkpoint(p)) => panic!("an unasked checkpoint: {}", p.len()),
                Some(FromFrame::Greyed { inks }) => panic!("unasked greying: {inks:?}"),
                None => panic!("the edge's socket closed"),
            }
        }
    }

    /// Waits until everything sent on the edge's socket so far has been handled: the answer to a
    /// query comes after it. The `Done`s before it.
    async fn handled(&self) -> Vec<u64> {
        self.edge.send(&ToFrame::Query { id: 99 }).await.unwrap();
        let (id, _, done) = self.reply().await;
        assert_eq!(id, 99);
        done
    }

    /// The `Done`s up to everything sent so far handled: frame, picture size, whether blank, and
    /// the tiles changed.
    async fn dones(&self) -> Vec<(u64, (u16, u16), bool, Vec<usize>)> {
        self.edge.send(&ToFrame::Query { id: 99 }).await.unwrap();
        let mut done = Vec::new();
        loop {
            match tokio::time::timeout(WAIT, self.edge.recv::<FromFrame>())
                .await
                .unwrap()
                .unwrap()
            {
                Some(FromFrame::Reply { id: 99, .. }) => return done,
                Some(FromFrame::Done {
                    frame,
                    width,
                    height,
                    changed,
                    blank,
                    ..
                }) => {
                    let tiles = (0..changed.len() * 8)
                        .filter(|i| changed[i / 8] & (1 << (i % 8)) != 0)
                        .collect();
                    done.push((frame, (width, height), blank, tiles));
                }
                Some(FromFrame::Drawn | FromFrame::Desktop) => {}
                m => panic!("not a Done: {m:?}"),
            }
        }
    }

    /// `Taken`, after everything sent on the edge's socket so far has been handled.
    async fn taken(&self, source: u64) {
        self.handled().await;
        self.encode
            .send(&EncodeToFrame::Taken { source })
            .await
            .unwrap();
    }
}

/// Random-ish RGBA pixels of a w × h rect, opaque.
fn pixels(seed: u32, w: u16, h: u16) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for i in 0..usize::from(w) * usize::from(h) * 4 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        out.push(if i % 4 == 3 { 255 } else { x as u8 });
    }
    out
}

fn tile(seed: u32, x: u16, y: u16, w: u16, h: u16) -> DisplayMessage {
    DisplayMessage::Codec(Codec {
        surface: 1,
        codec: CODEC_ZSTD_RAW,
        x,
        y,
        width: w,
        height: h,
        payload: zstd::bulk::compress(&pixels(seed, w, h), 1).unwrap(),
    })
}

fn epoch(epoch: u64, w: u16, h: u16) -> [DisplayMessage; 2] {
    [
        DisplayMessage::Epoch {
            epoch,
            reason: if epoch == 1 {
                EpochReason::Start
            } else {
                EpochReason::Resize
            },
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: w,
            height: h,
        },
    ]
}

/// A reference composition: the surface the stream should give, drawn naively.
struct Reference {
    w: usize,
    px: Vec<u8>,
}

impl Reference {
    fn new(w: u16, h: u16) -> Self {
        let (w, h) = (usize::from(w), usize::from(h));
        let mut px = vec![0; w * h * 4];
        for i in 0..w * h {
            px[i * 4 + 3] = 255;
        }
        Self { w, px }
    }

    fn tile(&mut self, seed: u32, x: u16, y: u16, w: u16, h: u16) {
        let p = pixels(seed, w, h);
        for r in 0..usize::from(h) {
            for c in 0..usize::from(w) {
                for k in 0..4 {
                    self.px[((usize::from(y) + r) * self.w + usize::from(x) + c) * 4 + k] =
                        p[(r * usize::from(w) + c) * 4 + k];
                }
            }
        }
    }

    /// Copies a rect to each point, as if through a temporary buffer.
    fn copy(&mut self, rect: [u16; 4], points: &[(u16, u16)]) {
        let before = self.px.clone();
        let [sx, sy, w, h] = rect.map(usize::from);
        for &(dx, dy) in points {
            for r in 0..h {
                for c in 0..w {
                    for k in 0..4 {
                        self.px[((usize::from(dy) + r) * self.w + usize::from(dx) + c) * 4 + k] =
                            before[((sy + r) * self.w + sx + c) * 4 + k];
                    }
                }
            }
        }
    }
}

/// The memfd's whole contents.
fn read_all(fd: &OwnedFd, len: usize) -> Vec<u8> {
    let file = std::fs::File::from(fd.try_clone().unwrap());
    let mut out = vec![0; len];
    file.read_exact_at(&mut out, 0).unwrap();
    out
}

/// Zstd-raw tiles and overlapping `SurfaceToSurface` copies give the surface a reference
/// composition gives.
#[tokio::test]
async fn frame_composes_the_display_stream() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (64, 48);
    let mut reference = Reference::new(w, h);
    let mut first = epoch(1, w, h).to_vec();
    first.push(DisplayMessage::FrameBegin { frame: 1 });
    for (seed, x, y, tw, th) in [
        (1, 0, 0, 64, 48),
        (2, 5, 7, 20, 11),
        (3, 60, 40, 4, 8),
        (4, 0, 47, 64, 1),
    ] {
        first.push(tile(seed, x, y, tw, th));
        reference.tile(seed, x, y, tw, th);
    }
    first.push(DisplayMessage::FrameEnd { frame: 1 });
    f.display(&first).await;
    let (geometry, fd) = f.next().await;
    assert_eq!(
        geometry,
        FrameToEncode::Geometry {
            width: w,
            height: h
        }
    );
    let fd = fd.expect("Geometry carries the memfd");
    let (picture, _) = f.next().await;
    assert!(
        matches!(picture, FrameToEncode::Picture { source: 1, .. }),
        "{picture:?}"
    );
    assert!(
        read_all(&fd, reference.px.len()) == reference.px,
        "the first frame's surface"
    );

    // Overlapping copies: down and right by a few pixels, onto themselves; then a tile.
    let copies = [
        ([0, 0, 40, 30], vec![(3, 2)]),
        ([10, 10, 30, 20], vec![(0, 0), (20, 15), (12, 12)]),
        ([1, 1, 63, 47], vec![(0, 0)]),
    ];
    let mut second = vec![DisplayMessage::FrameBegin { frame: 2 }];
    for (rect, points) in &copies {
        second.push(DisplayMessage::SurfaceToSurface {
            source: 1,
            rect: *rect,
            destination: 1,
            points: points.iter().flat_map(|&(x, y)| [x, y]).collect(),
        });
        reference.copy(*rect, points);
    }
    second.push(tile(5, 30, 20, 9, 9));
    reference.tile(5, 30, 20, 9, 9);
    second.push(DisplayMessage::FrameEnd { frame: 2 });
    f.display(&second).await;
    f.taken(1).await;
    let (picture, none) = f.next().await;
    assert!(none.is_none());
    assert!(
        matches!(picture, FrameToEncode::Picture { source: 2, .. }),
        "{picture:?}"
    );
    assert!(
        read_all(&fd, reference.px.len()) == reference.px,
        "after the copies"
    );

    // The stats.
    f.edge.send(&ToFrame::Query { id: 7 }).await.unwrap();
    let (id, json, _) = f.reply().await;
    assert_eq!(id, 7);
    let stats: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(stats["frames"], 2, "{stats}");
    assert_eq!(stats["pictures"], 2, "{stats}");
    assert_eq!(stats["epochs"], 1, "{stats}");
    assert_eq!(stats["memfd_kb"], 64 * 48 * 4 / 1024, "{stats}");
    assert_eq!(stats["pid"], std::process::id(), "{stats}");
    assert!(stats["cpu_ms"].is_u64(), "{stats}");
    // Shutdown ends it cleanly.
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
    assert!(matches!(f.task.await.unwrap(), Ok(())));
}

/// Each display rule's violation, and a message that doesn't decode, end it with `bad display
/// stream`, naming the rule.
#[tokio::test]
async fn frame_rejects_a_broken_display_stream() {
    let begin = |n| DisplayMessage::FrameBegin { frame: n };
    let end = |n| DisplayMessage::FrameEnd { frame: n };
    let e1 = epoch(1, 16, 16);
    let mut cases: Vec<(&str, Vec<Vec<u8>>)> = Vec::new();
    let encoded = |m: &[DisplayMessage]| m.iter().map(DisplayMessage::encode).collect::<Vec<_>>();
    let with = |extra: &[DisplayMessage]| {
        let mut all = e1.to_vec();
        all.extend_from_slice(extra);
        encoded(&all)
    };
    // 1: no Epoch first; an epoch that doesn't increase.
    cases.push(("1", encoded(&[begin(1)])));
    cases.push((
        "1",
        with(&[DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Refresh,
        }]),
    ));
    // 2: a second surface in one epoch.
    cases.push(("2", with(&[e1[1].clone()])));
    // 3: a Codec outside a frame; an Epoch inside one.
    cases.push(("3", with(&[tile(1, 0, 0, 1, 1)])));
    cases.push((
        "3",
        with(&[
            begin(1),
            DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Resize,
            },
        ]),
    ));
    // 4: frames that don't increase, or nest, or end another.
    cases.push(("4", with(&[begin(2), end(2), begin(2)])));
    cases.push(("4", with(&[begin(1), begin(2)])));
    cases.push(("4", with(&[begin(1), end(2)])));
    // 5: a rect outside its surface; an unknown surface; a copy outside.
    cases.push(("5", with(&[begin(1), tile(1, 10, 10, 7, 1)])));
    cases.push((
        "5",
        with(&[
            begin(1),
            DisplayMessage::Codec(Codec {
                surface: 2,
                ..match tile(1, 0, 0, 1, 1) {
                    DisplayMessage::Codec(c) => c,
                    _ => unreachable!(),
                }
            }),
        ]),
    ));
    cases.push((
        "5",
        with(&[
            begin(1),
            DisplayMessage::SurfaceToSurface {
                source: 1,
                rect: [0, 0, 8, 8],
                destination: 1,
                points: vec![9, 0],
            },
        ]),
    ));
    cases.push(("5", encoded(&[e1[0].clone(), begin(1), end(1)])));
    // 6: a payload that isn't exactly its rect's pixels, or isn't zstd.
    let short = DisplayMessage::Codec(Codec {
        surface: 1,
        codec: CODEC_ZSTD_RAW,
        x: 0,
        y: 0,
        width: 2,
        height: 2,
        payload: zstd::bulk::compress(&[0; 15], 1).unwrap(),
    });
    let long = DisplayMessage::Codec(Codec {
        payload: zstd::bulk::compress(&[0; 17], 1).unwrap(),
        ..match &short {
            DisplayMessage::Codec(c) => c.clone(),
            _ => unreachable!(),
        }
    });
    let junk = DisplayMessage::Codec(Codec {
        payload: vec![1, 2, 3],
        ..match &short {
            DisplayMessage::Codec(c) => c.clone(),
            _ => unreachable!(),
        }
    });
    for bad in [short, long, junk] {
        cases.push(("6", with(&[begin(1), bad])));
    }
    // The layout messages' rules. 2: a layout message in a single-surface epoch; a CreateSurface
    // for a surface that exists, or beyond the budgets, in a layout epoch; a layout message before
    // the epoch's Layout.
    let layout = |w, h| DisplayMessage::Layout {
        width: w,
        height: h,
    };
    let surface = |id, w, h| DisplayMessage::CreateSurface {
        surface: id,
        width: w,
        height: h,
    };
    let place = |id, x, y| DisplayMessage::MapSurfaceToOutput { surface: id, x, y };
    let e0 = e1[0].clone();
    let l1 = |extra: &[DisplayMessage]| {
        let mut all = vec![e0.clone(), layout(16, 16)];
        all.extend_from_slice(extra);
        encoded(&all)
    };
    cases.push(("2", with(&[layout(16, 16)])));
    cases.push(("2", with(&[DisplayMessage::DeleteSurface { surface: 1 }])));
    cases.push(("2", with(&[place(1, 0, 0)])));
    cases.push(("2", encoded(&[e0.clone(), place(1, 0, 0)])));
    cases.push(("2", l1(&[surface(1, 4, 4), surface(1, 4, 4)])));
    cases.push(("2", l1(&[surface(1, 8192, 4096), surface(2, 1, 1)])));
    cases.push((
        "2",
        l1(&(1..=257).map(|id| surface(id, 1, 1)).collect::<Vec<_>>()),
    ));
    // 3: a Layout inside a frame; a single-surface epoch's CreateSurface inside one.
    cases.push(("3", l1(&[begin(1), layout(8, 8)])));
    cases.push(("3", encoded(&[e0.clone(), begin(1), surface(1, 4, 4)])));
    // 5: a frame with no output; a message naming a surface that doesn't exist.
    cases.push(("5", encoded(&[e0.clone(), begin(1), end(1)])));
    cases.push(("5", l1(&[place(2, 0, 0)])));
    cases.push(("5", l1(&[DisplayMessage::DeleteSurface { surface: 2 }])));
    // 6: an uncompressed payload of the wrong size; a planar one that doesn't decode to its rect.
    let rdp_codec = |codec, w, h, payload| {
        DisplayMessage::Codec(Codec {
            surface: 1,
            codec,
            x: 0,
            y: 0,
            width: w,
            height: h,
            payload,
        })
    };
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_UNCOMPRESSED, 2, 2, vec![0; 15]),
        ]),
    ));
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_PLANAR, 2, 2, planar(1, 1, [0; 3])),
        ]),
    ));
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_PLANAR, 2, 2, vec![0x10, 0]),
        ]),
    ));
    // The fill and cache messages' rules. 2: a fill or a cache message in a single-surface epoch.
    let fill = |id, rects: &[u16]| DisplayMessage::SolidFill {
        surface: id,
        color: [1, 2, 3],
        rects: rects.to_vec(),
    };
    let store = |id, slot, rect| DisplayMessage::SurfaceToCache {
        surface: id,
        slot,
        rect,
    };
    let paste = |slot, id, points: &[u16]| DisplayMessage::CacheToSurface {
        slot,
        surface: id,
        points: points.to_vec(),
    };
    let evict = |slot| DisplayMessage::EvictCache { slot };
    cases.push(("2", with(&[begin(1), fill(1, &[0, 0, 1, 1])])));
    cases.push(("2", with(&[store(1, 1, [0, 0, 1, 1])])));
    cases.push(("2", with(&[begin(1), paste(1, 1, &[0, 0])])));
    cases.push(("2", with(&[evict(1)])));
    // 3: a fill or a paste outside a frame.
    cases.push(("3", l1(&[surface(1, 4, 4), fill(1, &[0, 0, 1, 1])])));
    cases.push((
        "3",
        l1(&[
            surface(1, 4, 4),
            store(1, 1, [0, 0, 1, 1]),
            paste(1, 1, &[0, 0]),
        ]),
    ));
    // 5: a fill's rect, a cache store's rect or a paste outside its surface; an empty slot,
    // pasted from or evicted; a surface that doesn't exist.
    cases.push((
        "5",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            fill(1, &[0, 0, 1, 1, 3, 3, 2, 1]),
        ]),
    ));
    cases.push(("5", l1(&[surface(1, 4, 4), store(1, 1, [0, 3, 1, 2])])));
    cases.push((
        "5",
        l1(&[
            surface(1, 4, 4),
            store(1, 1, [0, 0, 2, 2]),
            begin(1),
            paste(1, 1, &[0, 0, 3, 0]),
        ]),
    ));
    cases.push(("5", l1(&[surface(1, 4, 4), begin(1), paste(1, 1, &[0, 0])])));
    cases.push(("5", l1(&[surface(1, 4, 4), evict(1)])));
    cases.push(("5", l1(&[begin(1), fill(1, &[0, 0, 1, 1])])));
    cases.push(("5", l1(&[store(1, 1, [0, 0, 1, 1])])));
    // 6: a clearcodec payload that doesn't decode; a progressive one whose rect isn't its whole
    // surface, or that doesn't decode; an alpha one for another size.
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_CLEARCODEC, 2, 2, vec![0xFF; 3]),
        ]),
    ));
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_PROGRESSIVE, 4, 3, vec![0xC0, 0xCC]),
        ]),
    ));
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_PROGRESSIVE, 4, 4, vec![1, 2, 3]),
        ]),
    ));
    cases.push((
        "6",
        l1(&[
            surface(1, 4, 4),
            begin(1),
            rdp_codec(CODEC_ALPHA, 2, 2, vec![0x4C, 0x41, 0, 0, 1, 2, 3]),
        ]),
    ));
    // 7: a cache store beyond 104,857,600 bytes.
    cases.push((
        "7",
        l1(&[
            surface(1, 4096, 3200),
            store(1, 1, [0, 0, 4096, 3200]),
            store(1, 2, [0, 0, 4096, 3200]),
            store(1, 3, [0, 0, 1, 1]),
        ]),
    ));
    // A message that doesn't decode.
    cases.push(("decode", vec![vec![2, 1, 1, 0]]));

    for (rule, batch) in cases {
        let (logs, _guard) = Captured::start();
        let f = start();
        f.edge.send(&ToFrame::Display(batch)).await.unwrap();
        let ended = tokio::time::timeout(WAIT, f.task)
            .await
            .expect("it ends")
            .unwrap();
        assert!(
            matches!(ended, Err(Fatal::Reported)),
            "rule {rule}: {ended:?}"
        );
        let text = logs.text();
        let line = text
            .lines()
            .find(|l| l.contains("bad display stream"))
            .unwrap_or_else(|| panic!("rule {rule}: no bad display stream line in {text}"));
        assert!(line.contains("ERROR"), "{line}");
        let want = if rule == "decode" {
            "rule=\"decode\"".to_owned()
        } else {
            format!("rule={rule}")
        };
        assert!(line.contains(&want), "rule {rule}: {line}");
    }
}

/// The memfd's size and seals; `Geometry` only for a new size; nothing offered between an
/// `Epoch` and its first `FrameEnd`; damage unions, merging past 64 rects, and the newest source
/// while one picture is in flight; and the pixels written are the surface's.
#[tokio::test]
async fn frame_offers_one_sealed_picture_at_a_time() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (128, 96);
    let mut reference = Reference::new(w, h);
    let mut first = epoch(1, w, h).to_vec();
    first.extend([
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 1 },
    ]);
    reference.tile(1, 0, 0, w, h);
    f.display(&first).await;
    let (geometry, fd) = f.next().await;
    assert_eq!(
        geometry,
        FrameToEncode::Geometry {
            width: w,
            height: h
        }
    );
    let fd = fd.unwrap();
    // Sealed against shrinking, growing and more seals, and exactly w × h × 4 bytes.
    let seals = SealFlag::from_bits_truncate(fcntl(&fd, FcntlArg::F_GET_SEALS).unwrap());
    assert!(
        seals.contains(SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL),
        "{seals:?}"
    );
    assert!(!seals.contains(SealFlag::F_SEAL_WRITE), "{seals:?}");
    let file = std::fs::File::from(fd.try_clone().unwrap());
    assert_eq!(
        file.metadata().unwrap().len(),
        u64::from(w) * u64::from(h) * 4
    );
    assert!(file.set_len(1).is_err(), "it can't shrink");
    let (picture, _) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: 1,
            damage: vec![Rect {
                x: 0,
                y: 0,
                width: w,
                height: h
            }]
        }
    );

    // One picture in flight: frames 2-4 merge, their rects unioned, with the newest source.
    let mut n = 1;
    let mut rects = Vec::new();
    for (seed, x, y, tw, th) in [
        (2, 0, 0, 8, 8),
        (3, 100, 50, 10, 10),
        (4, 0, 0, 8, 8),
        (5, 20, 90, 5, 6),
    ] {
        n += 1;
        f.display(&[
            DisplayMessage::FrameBegin { frame: n },
            tile(seed, x, y, tw, th),
            DisplayMessage::FrameEnd { frame: n },
        ])
        .await;
        reference.tile(seed, x, y, tw, th);
        let r = Rect {
            x,
            y,
            width: tw,
            height: th,
        };
        if !rects.contains(&r) {
            rects.push(r);
        }
    }
    assert!(
        f.quiet(200).await,
        "a second picture while the first is in flight"
    );
    f.taken(1).await;
    let (picture, _) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: n,
            damage: rects.clone()
        }
    );
    assert!(read_all(&fd, reference.px.len()) == reference.px);

    // More than 64 rects become their bounding box, and of that the tiles that changed: the
    // pixels are in columns 0 to 64 and rows 0 to 78, so in tiles (0, 0), (1, 0) and (0, 1).
    let mut frame = vec![DisplayMessage::FrameBegin { frame: n + 1 }];
    for i in 0..(MAX_DAMAGE_RECTS as u16 + 1) {
        frame.push(tile(100 + u32::from(i), i, 2 * (i % 40), 1, 1));
        reference.tile(100 + u32::from(i), i, 2 * (i % 40), 1, 1);
    }
    n += 1;
    frame.push(DisplayMessage::FrameEnd { frame: n });
    f.display(&frame).await;
    f.taken(n - 1).await;
    let (picture, _) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: n,
            damage: vec![
                Rect {
                    x: 0,
                    y: 0,
                    width: 65,
                    height: 64
                },
                Rect {
                    x: 0,
                    y: 64,
                    width: 64,
                    height: 15
                }
            ]
        }
    );
    assert!(read_all(&fd, reference.px.len()) == reference.px);
    f.taken(n).await;

    // An Epoch at the same size: nothing is offered until its first FrameEnd, then the whole
    // surface, in the same memfd (no Geometry).
    let mut refresh = epoch(2, w, h).to_vec();
    refresh.extend([
        DisplayMessage::FrameBegin { frame: n + 1 },
        tile(9, 0, 0, w, h),
    ]);
    f.display(&refresh).await;
    assert!(
        f.quiet(200).await,
        "a picture before the epoch's first FrameEnd"
    );
    n += 1;
    f.display(&[DisplayMessage::FrameEnd { frame: n }]).await;
    reference = Reference::new(w, h);
    reference.tile(9, 0, 0, w, h);
    let (picture, none) = f.next().await;
    assert!(none.is_none(), "no new memfd at the same size");
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: n,
            damage: vec![Rect {
                x: 0,
                y: 0,
                width: w,
                height: h
            }]
        }
    );
    assert!(read_all(&fd, reference.px.len()) == reference.px);

    // A picture waiting for Taken across a resize: the new memfd's Geometry goes once the
    // picture in flight is taken, and the picture waits for the new epoch's first FrameEnd, then
    // comes whole.
    n += 1;
    f.display(&[
        DisplayMessage::FrameBegin { frame: n },
        tile(10, 1, 1, 2, 2),
        DisplayMessage::FrameEnd { frame: n },
    ])
    .await;
    let (w2, h2) = (32, 16);
    let mut resize = epoch(3, w2, h2).to_vec();
    n += 1;
    resize.extend([
        DisplayMessage::FrameBegin { frame: n },
        tile(11, 0, 0, 16, 16),
    ]);
    f.display(&resize).await;
    assert!(
        f.quiet(200).await,
        "a Geometry while a picture is in flight"
    );
    f.taken(n - 2).await;
    let (geometry, fd2) = f.next().await;
    assert_eq!(
        geometry,
        FrameToEncode::Geometry {
            width: w2,
            height: h2
        }
    );
    let fd2 = fd2.unwrap();
    assert!(
        f.quiet(200).await,
        "a picture while the new epoch is half-drawn"
    );
    f.display(&[DisplayMessage::FrameEnd { frame: n }]).await;
    let (picture, _) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: n,
            damage: vec![Rect {
                x: 0,
                y: 0,
                width: w2,
                height: h2
            }]
        }
    );
    let mut reference = Reference::new(w2, h2);
    reference.tile(11, 0, 0, 16, 16);
    assert!(
        read_all(&fd2, reference.px.len()) == reference.px,
        "the black rest and the tile"
    );

    // The encoder's socket closing doesn't end it: it waits for the edge.
    let Running { edge, encode, task } = f;
    drop(encode);
    edge.send(&ToFrame::Display(
        [
            DisplayMessage::FrameBegin { frame: n + 1 },
            DisplayMessage::FrameEnd { frame: n + 1 },
        ]
        .iter()
        .map(DisplayMessage::encode)
        .collect(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!task.is_finished(), "it ended with the picture socket");
    drop(edge);
    let ended = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert!(
        matches!(ended, Ok(())),
        "the edge's socket closing ends it: {ended:?}"
    );
}

/// A small change of a still screen goes to the video's viewer as it is, once the edge says the
/// viewer takes such parts: its rects as PNGs, before the frame's `Done`, and `salsa encode` is
/// told with the picture that it needn't code them. A large change is the video's alone.
#[tokio::test]
async fn a_small_change_of_a_still_screen_goes_to_the_viewer_as_it_is() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (128, 96);
    let mut reference = Reference::new(w, h);
    let mut first = epoch(1, w, h).to_vec();
    first.extend([
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 1 },
    ]);
    reference.tile(1, 0, 0, w, h);
    f.display(&first).await;
    let (_geometry, fd) = f.next().await;
    let fd = fd.unwrap();
    let (picture, _) = f.next().await;
    assert!(matches!(picture, FrameToEncode::Picture { source: 1, .. }));
    f.taken(1).await;
    f.edge.send(&ToFrame::Direct { on: true }).await.unwrap();
    // The screen has been still for a while: a key's glyph.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let key = Rect {
        x: 16,
        y: 32,
        width: 10,
        height: 18,
    };
    f.display(&[
        DisplayMessage::FrameBegin { frame: 2 },
        tile(2, key.x, key.y, key.width, key.height),
        DisplayMessage::FrameEnd { frame: 2 },
    ])
    .await;
    reference.tile(2, key.x, key.y, key.width, key.height);
    let direct = loop {
        let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
            .await
            .expect("in time")
            .unwrap()
            .expect("the edge's socket is open");
        match m {
            FromFrame::Drawn | FromFrame::Desktop => {}
            m => break m,
        }
    };
    let FromFrame::Direct { source: 2, parts } = direct else {
        panic!("the change as it is, before its Done: {direct:?}");
    };
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].0, key);
    assert!(parts[0].1.starts_with(b"\x89PNG"), "a PNG");
    assert!(parts[0].1.len() < 2048, "{} bytes", parts[0].1.len());
    // `salsa encode` takes the picture, and is told what of it went as it is.
    let (quiet, _) = f.next().await;
    assert_eq!(quiet, FrameToEncode::Quiet { rects: vec![key] });
    let (picture, _) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: 2,
            damage: vec![key]
        }
    );
    assert_eq!(read_all(&fd, reference.px.len()), reference.px);
    f.taken(2).await;
    // A large change, on a screen as still: the video's, with nothing said of it.
    tokio::time::sleep(Duration::from_millis(250)).await;
    f.display(&[
        DisplayMessage::FrameBegin { frame: 3 },
        tile(3, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 3 },
    ])
    .await;
    let (picture, _) = f.next().await;
    assert!(matches!(picture, FrameToEncode::Picture { source: 3, .. }));
    assert_eq!(
        f.dones().await.len(),
        1,
        "its Done, and no Direct before it"
    );
}

/// A picture is never offered while a frame is being drawn: one made ready by a frame's end
/// waits, when the next frame has begun by the time `salsa encode` takes the one before it, for
/// that frame's end, and is then that frame's whole. (Offered at once, it was written from an
/// output that held half of the next frame: a moving picture torn for one access unit, about one
/// in twenty of a video's.)
#[tokio::test]
async fn frame_offers_no_picture_of_a_half_drawn_frame() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (128, 96);
    let mut reference = Reference::new(w, h);
    let mut first = epoch(1, w, h).to_vec();
    first.extend([
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 1 },
    ]);
    reference.tile(1, 0, 0, w, h);
    f.display(&first).await;
    let (_geometry, fd) = f.next().await;
    let fd = fd.unwrap();
    let (picture, _) = f.next().await;
    assert!(matches!(picture, FrameToEncode::Picture { source: 1, .. }));
    // Frame 2 ends while picture 1 is in flight, and frame 3 begins: its left half is drawn.
    f.display(&[
        DisplayMessage::FrameBegin { frame: 2 },
        tile(2, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 2 },
        DisplayMessage::FrameBegin { frame: 3 },
        tile(3, 0, 0, w / 2, h),
    ])
    .await;
    // Picture 1 is taken: frame 2's picture would be half frame 3's. Nothing is offered.
    f.taken(1).await;
    assert!(f.quiet(200).await, "a picture of a half-drawn frame");
    // Frame 3 ends: its picture, whole, with what frame 2 changed.
    f.display(&[
        tile(3, w / 2, 0, w / 2, h),
        DisplayMessage::FrameEnd { frame: 3 },
    ])
    .await;
    reference.tile(3, 0, 0, w / 2, h);
    reference.tile(3, w / 2, 0, w / 2, h);
    let (picture, _) = f.next().await;
    let FrameToEncode::Picture { source, .. } = picture else {
        panic!("{picture:?}");
    };
    assert_eq!(source, 3);
    assert_eq!(read_all(&fd, reference.px.len()), reference.px);
}

/// A session's first epoch: its `Geometry` goes as soon as the surface exists, before the
/// target's first update has drawn it (so that salsa encode makes its encoder meanwhile), and its
/// first picture into that memfd goes whole, whatever its frame drew.
#[tokio::test]
async fn frame_offers_the_geometry_before_the_first_frame() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (64, 48);
    f.display(&epoch(1, w, h)).await;
    let (geometry, fd) = f.next().await;
    assert_eq!(
        geometry,
        FrameToEncode::Geometry {
            width: w,
            height: h
        }
    );
    let fd = fd.expect("Geometry carries the memfd");
    assert!(f.quiet(200).await, "a picture before the first FrameEnd");
    f.display(&[
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 8, 8, 16, 16),
        DisplayMessage::FrameEnd { frame: 1 },
    ])
    .await;
    let (picture, none) = f.next().await;
    assert!(none.is_none(), "no second memfd");
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: 1,
            damage: vec![Rect {
                x: 0,
                y: 0,
                width: w,
                height: h
            }]
        }
    );
    let mut reference = Reference::new(w, h);
    reference.tile(1, 8, 8, 16, 16);
    assert!(
        read_all(&fd, reference.px.len()) == reference.px,
        "the black rest and the tile"
    );
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
    f.task.await.unwrap().unwrap();
}

/// A raw (no RLE, no alpha) Planar stream of `w` × `h` pixels of colour `rgb`.
fn planar(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    let n = usize::from(w) * usize::from(h);
    let mut out = vec![0x20];
    for c in rgb {
        out.extend(std::iter::repeat_n(c, n));
    }
    out.push(0);
    out
}

/// A raw Planar stream of the given pixels (RGB).
fn planar_of(w: u16, h: u16, rgb: &[u8]) -> Vec<u8> {
    let mut out = vec![0x20];
    for c in 0..3 {
        out.extend(rgb.as_chunks::<3>().0.iter().map(|px| px[c]));
    }
    debug_assert_eq!(out.len(), 1 + usize::from(w) * usize::from(h) * 3);
    out.push(0);
    out
}

fn codec_on(
    surface: u16,
    codec: u64,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    payload: Vec<u8>,
) -> DisplayMessage {
    DisplayMessage::Codec(Codec {
        surface,
        codec,
        x,
        y,
        width: w,
        height: h,
        payload,
    })
}

/// Applies every message, which must keep every rule.
fn apply_all(model: &mut Model, messages: &[DisplayMessage]) {
    for m in messages {
        model
            .apply(m)
            .unwrap_or_else(|e| panic!("{m:?} broke a rule: {e:?}"));
    }
}

/// The picture's RGBA at (x, y).
fn at(model: &Model, x: usize, y: usize) -> [u8; 4] {
    let p = model.picture().expect("a picture");
    let i = (y * usize::from(p.width) + x) * 4;
    p.pixels[i..i + 4].try_into().unwrap()
}

/// A layout epoch: the output, placed and unplaced surfaces, the order they were placed in
/// where they overlap, moves, deletion, a Layout that resizes the output and keeps the surfaces,
/// the budgets, and the picture's size.
#[test]
fn frame_composes_layout_epochs() {
    let red = [200, 0, 0];
    let green = [0, 200, 0];
    let blue = [0, 0, 200];
    let mut m = Model::default();
    apply_all(
        &mut m,
        &[
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: 40,
                height: 30,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 20,
                height: 20,
            },
            DisplayMessage::CreateSurface {
                surface: 2,
                width: 10,
                height: 10,
            },
            // Surface 3 is never placed.
            DisplayMessage::CreateSurface {
                surface: 3,
                width: 40,
                height: 30,
            },
            DisplayMessage::FrameBegin { frame: 1 },
            codec_on(1, CODEC_PLANAR, 0, 0, 20, 20, planar(20, 20, red)),
            codec_on(2, CODEC_PLANAR, 0, 0, 10, 10, planar(10, 10, green)),
            codec_on(3, CODEC_PLANAR, 0, 0, 40, 30, planar(40, 30, blue)),
            DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            },
            // Overlapping 1, and placed later: it shows on top.
            DisplayMessage::MapSurfaceToOutput {
                surface: 2,
                x: 15,
                y: 15,
            },
            DisplayMessage::FrameEnd { frame: 1 },
        ],
    );
    let p = m.picture().unwrap();
    assert_eq!((p.width, p.height), (40, 30), "the picture is the output");
    assert_eq!(at(&m, 0, 0), [200, 0, 0, 255]);
    assert_eq!(at(&m, 16, 16), [0, 200, 0, 255], "the one placed last");
    assert_eq!(at(&m, 24, 24), [0, 200, 0, 255]);
    assert_eq!(
        at(&m, 30, 5),
        [0, 0, 0, 255],
        "black where nothing is placed"
    );
    assert_eq!(
        at(&m, 39, 29),
        [0, 0, 0, 255],
        "the unplaced surface isn't shown"
    );
    // Placing 1 again moves it and puts it on top.
    apply_all(
        &mut m,
        &[
            DisplayMessage::FrameBegin { frame: 2 },
            DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 10,
                y: 10,
            },
            DisplayMessage::FrameEnd { frame: 2 },
        ],
    );
    assert_eq!(at(&m, 0, 0), [0, 0, 0, 255], "its old place is black");
    assert_eq!(at(&m, 16, 16), [200, 0, 0, 255], "placed last, on top");
    assert_eq!(at(&m, 29, 29), [200, 0, 0, 255]);
    // Pixels beyond the output's edge aren't shown: surface 1 reaches (30, 30).
    // Deleting 1 uncovers 2 and the black.
    apply_all(
        &mut m,
        &[
            DisplayMessage::FrameBegin { frame: 3 },
            DisplayMessage::DeleteSurface { surface: 1 },
            DisplayMessage::FrameEnd { frame: 3 },
        ],
    );
    assert_eq!(at(&m, 16, 16), [0, 200, 0, 255]);
    assert_eq!(at(&m, 29, 29), [0, 0, 0, 255]);
    // A Layout resizes the output; surfaces, their pixels and places survive it.
    apply_all(
        &mut m,
        &[
            DisplayMessage::Layout {
                width: 20,
                height: 20,
            },
            DisplayMessage::FrameBegin { frame: 4 },
            DisplayMessage::FrameEnd { frame: 4 },
        ],
    );
    let p = m.picture().unwrap();
    assert_eq!((p.width, p.height), (20, 20));
    assert_eq!(at(&m, 16, 16), [0, 200, 0, 255]);
    assert_eq!(at(&m, 5, 5), [0, 0, 0, 255]);
    // Surface 3 placed now shows its pixels; 2 was placed earlier, so 3 covers it.
    apply_all(
        &mut m,
        &[
            DisplayMessage::MapSurfaceToOutput {
                surface: 3,
                x: 0,
                y: 0,
            },
            DisplayMessage::FrameBegin { frame: 5 },
            DisplayMessage::FrameEnd { frame: 5 },
        ],
    );
    assert_eq!(at(&m, 16, 16), [0, 0, 200, 255]);
    // The budgets: 256 surfaces, and 8192 × 4096 pixels.
    let mut m = Model::default();
    let mut setup = vec![
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: 8,
            height: 8,
        },
    ];
    setup.extend((1..=256).map(|id| DisplayMessage::CreateSurface {
        surface: id,
        width: 1,
        height: 1,
    }));
    apply_all(&mut m, &setup);
    let e = m
        .apply(&DisplayMessage::CreateSurface {
            surface: 257,
            width: 1,
            height: 1,
        })
        .unwrap_err();
    assert_eq!(e.rule, 2, "{e:?}");
    apply_all(&mut m, &[DisplayMessage::DeleteSurface { surface: 256 }]);
    apply_all(
        &mut m,
        &[DisplayMessage::CreateSurface {
            surface: 257,
            width: 1,
            height: 1,
        }],
    );
    let mut m = Model::default();
    apply_all(
        &mut m,
        &[
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: 8,
                height: 8,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 8192,
                height: 4095,
            },
            DisplayMessage::CreateSurface {
                surface: 2,
                width: 8192,
                height: 1,
            },
        ],
    );
    let e = m
        .apply(&DisplayMessage::CreateSurface {
            surface: 3,
            width: 1,
            height: 1,
        })
        .unwrap_err();
    assert_eq!(e.rule, 2, "{e:?}");
}

/// A 24-bit BMP's pixels as RGB, rows top to bottom.
fn bmp_rgb(bmp: &[u8]) -> (u16, u16, Vec<u8>) {
    let le32 = |i: usize| u32::from_le_bytes(bmp[i..i + 4].try_into().unwrap());
    let offset = le32(10) as usize;
    let (w, h) = (le32(18) as usize, le32(22) as i32);
    assert_eq!(u16::from_le_bytes([bmp[28], bmp[29]]), 24, "a 24-bit BMP");
    let bottom_up = h > 0;
    let h = h.unsigned_abs() as usize;
    let stride = (w * 3).div_ceil(4) * 4;
    let mut out = Vec::with_capacity(w * h * 3);
    for row in 0..h {
        let src = if bottom_up { h - 1 - row } else { row };
        for px in bmp[offset + src * stride..][..w * 3].as_chunks::<3>().0 {
            out.extend_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    (w as u16, h as u16, out)
}

/// The RGB of a single-surface model's picture.
fn picture_rgb(m: &Model) -> Vec<u8> {
    m.picture().unwrap().rgb()
}

/// Decodes `payload` as one Planar `Codec` of a `w` × `h` layout epoch: its picture's RGB.
fn decode_planar(payload: &[u8], w: u16, h: u16) -> Vec<u8> {
    let mut m = Model::default();
    apply_all(
        &mut m,
        &[
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: w,
                height: h,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: w,
                height: h,
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            },
            DisplayMessage::FrameBegin { frame: 1 },
            codec_on(1, CODEC_PLANAR, 0, 0, w, h, payload.to_vec()),
            DisplayMessage::FrameEnd { frame: 1 },
        ],
    );
    assert!(
        m.picture()
            .unwrap()
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[3] == 255),
        "opaque"
    );
    picture_rgb(&m)
}

fn testdata(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../testdata/rdp/planar/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// T8: IronRDP's six reference streams (raw, RLE, ARGB, and YCoCg with chroma subsampling and
/// colour loss) and two payloads captured from FreeRDP's shadow server decode to their pixels
/// exactly, through the model, and the decode times reach the stats.
#[test]
fn frame_decodes_planar_bit_exact() {
    for name in [
        "32x64_rgb_raw",
        "64x24_argb_rle",
        "64x35_ycocg_rle_ss",
        "64x64_aycocg_rle",
        "64x64_ycocg_raw_ss",
        "64x64_ycocg_rle_ss",
    ] {
        let (w, h, want) = bmp_rgb(&testdata(&format!("{name}.bmp")));
        let got = decode_planar(&testdata(&format!("{name}.bin")), w, h);
        assert!(got == want, "{name}: the pixels differ");
    }
    let expected: serde_json::Value = serde_json::from_slice(&testdata("expected.json")).unwrap();
    for (name, e) in expected.as_object().unwrap() {
        let (w, h) = (
            e["width"].as_u64().unwrap() as u16,
            e["height"].as_u64().unwrap() as u16,
        );
        let got = decode_planar(&testdata(name), w, h);
        let sha = salsa_ipc::hex(&Sha256::digest(&got));
        assert_eq!(
            sha, e["rgb_sha256"],
            "{name}: the pixels aren't the X screen's"
        );
    }
    // The decode times.
    let mut m = Model::default();
    apply_all(
        &mut m,
        &[
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: 4,
                height: 4,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 4,
                height: 4,
            },
            DisplayMessage::FrameBegin { frame: 1 },
            codec_on(1, CODEC_PLANAR, 0, 0, 4, 4, planar(4, 4, [1, 2, 3])),
            DisplayMessage::FrameEnd { frame: 1 },
        ],
    );
    let times = m.decode_ms.json();
    assert_eq!(times["n"], 1, "{times}");
    assert!(times["p50"].is_number(), "{times}");
}

/// Uncompressed: B, G, R and an ignored byte become R, G, B, 255; a wrong size breaks rule 6.
#[test]
fn frame_decodes_uncompressed() {
    let mut m = Model::default();
    apply_all(
        &mut m,
        &[
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: 2,
                height: 1,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: 2,
                height: 1,
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            },
            DisplayMessage::FrameBegin { frame: 1 },
            codec_on(
                1,
                CODEC_UNCOMPRESSED,
                0,
                0,
                2,
                1,
                vec![0x10, 0x20, 0x30, 0x00, 0x40, 0x50, 0x60, 0x7F],
            ),
            DisplayMessage::FrameEnd { frame: 1 },
        ],
    );
    assert_eq!(at(&m, 0, 0), [0x30, 0x20, 0x10, 255]);
    assert_eq!(at(&m, 1, 0), [0x60, 0x50, 0x40, 255]);
    apply_all(&mut m, &[DisplayMessage::FrameBegin { frame: 2 }]);
    for len in [7, 9] {
        let e = m
            .apply(&codec_on(1, CODEC_UNCOMPRESSED, 0, 0, 2, 1, vec![0; len]))
            .unwrap_err();
        assert_eq!(e.rule, 6, "{len} bytes: {e:?}");
    }
    assert_eq!(
        at(&m, 0, 0),
        [0x30, 0x20, 0x10, 255],
        "a broken message changes nothing"
    );
}

/// Rule 9: `CodecPart`s join, in order, to the `Codec` after them, which the other rules then
/// check: an uncompressed payload of 2 MiB in two parts and its `Codec` draws as one. A part
/// outside a frame breaks rule 3; a part followed by anything but a part or a `Codec` of its codec,
/// or parts and a `Codec` over 16 MiB, break rule 9; and parts that join to the wrong size break
/// rule 6, as one `Codec` would.
#[test]
fn frame_joins_codec_parts() {
    let (w, h) = (1024u16, 512u16);
    let mut pixels = Vec::new();
    for i in 0..u32::from(w) * u32::from(h) {
        pixels.extend([(i % 251) as u8, (i % 241) as u8, (i % 239) as u8, 0]);
    }
    let start = |m: &mut Model| {
        apply_all(
            m,
            &[
                DisplayMessage::Epoch {
                    epoch: 1,
                    reason: EpochReason::Start,
                },
                DisplayMessage::Layout {
                    width: w,
                    height: h,
                },
                DisplayMessage::CreateSurface {
                    surface: 1,
                    width: w,
                    height: h,
                },
                DisplayMessage::MapSurfaceToOutput {
                    surface: 1,
                    x: 0,
                    y: 0,
                },
                DisplayMessage::FrameBegin { frame: 1 },
            ],
        );
    };
    let codec = Codec {
        surface: 1,
        codec: CODEC_UNCOMPRESSED,
        x: 0,
        y: 0,
        width: w,
        height: h,
        payload: pixels.clone(),
    };
    let parts = codec_parts(codec.clone());
    assert_eq!(parts.len(), 3);
    assert!(parts.iter().all(|p| p.encode().len() <= 1024 * 1024));

    let mut m = Model::default();
    start(&mut m);
    for p in &parts[..2] {
        assert_eq!(m.apply(p).unwrap(), None);
    }
    apply_all(
        &mut m,
        &[parts[2].clone(), DisplayMessage::FrameEnd { frame: 1 }],
    );
    for (x, y) in [(0, 0), (1023, 511), (517, 300)] {
        let i = (y * usize::from(w) + x) * 4;
        assert_eq!(
            at(&m, x, y),
            [pixels[i + 2], pixels[i + 1], pixels[i], 255],
            "({x}, {y})"
        );
    }

    // A part outside a frame.
    let e = m.apply(&parts[0]).unwrap_err();
    assert_eq!(e.rule, 3, "{e:?}");
    // A part followed by a fill, or by a Codec of another codec.
    let part = |codec: u64, len: usize| {
        DisplayMessage::CodecPart(CodecPart {
            codec,
            payload: vec![0; len],
        })
    };
    for after in [
        DisplayMessage::FrameEnd { frame: 1 },
        codec_on(1, CODEC_PLANAR, 0, 0, 1, 1, vec![0]),
        part(CODEC_PLANAR, 1),
    ] {
        let mut m = Model::default();
        start(&mut m);
        m.apply(&part(CODEC_UNCOMPRESSED, 4)).unwrap();
        let e = m.apply(&after).unwrap_err();
        assert_eq!(e.rule, 9, "{after:?}: {e:?}");
    }
    // Over 16 MiB once joined.
    let mut m = Model::default();
    start(&mut m);
    for _ in 0..16 {
        m.apply(&part(CODEC_UNCOMPRESSED, 1024 * 1024 - 4)).unwrap();
    }
    let e = m
        .apply(&codec_on(1, CODEC_UNCOMPRESSED, 0, 0, 1, 1, vec![0; 65]))
        .unwrap_err();
    assert_eq!(e.rule, 9, "{e:?}");
    // Parts that join to the wrong size: rule 6, on the Codec.
    let mut m = Model::default();
    start(&mut m);
    let mut short = codec;
    short.payload.pop();
    let parts = codec_parts(short);
    for p in &parts[..2] {
        m.apply(p).unwrap();
    }
    assert_eq!(m.apply(&parts[2]).unwrap_err().rule, 6);
}

/// Damage is what changed: an unchanged redraw leaves none and offers no picture; a one-pixel
/// change damages that pixel, moved by its surface's place.
#[tokio::test]
async fn frame_damage_counts_changed_pixels() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (16u16, 8u16);
    let mut rgb = vec![0x40; usize::from(w) * usize::from(h) * 3];
    f.display(&[
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: 64,
            height: 48,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: w,
            height: h,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 10,
            y: 20,
        },
        DisplayMessage::FrameBegin { frame: 1 },
        codec_on(1, CODEC_PLANAR, 0, 0, w, h, planar_of(w, h, &rgb)),
        DisplayMessage::FrameEnd { frame: 1 },
    ])
    .await;
    let (geometry, fd) = f.next().await;
    assert_eq!(
        geometry,
        FrameToEncode::Geometry {
            width: 64,
            height: 48
        }
    );
    let fd = fd.unwrap();
    let (picture, _) = f.next().await;
    assert!(matches!(picture, FrameToEncode::Picture { source: 1, .. }));
    f.taken(1).await;
    // The same pixels again: no picture.
    f.display(&[
        DisplayMessage::FrameBegin { frame: 2 },
        codec_on(1, CODEC_PLANAR, 0, 0, w, h, planar_of(w, h, &rgb)),
        DisplayMessage::FrameEnd { frame: 2 },
    ])
    .await;
    assert!(f.quiet(200).await, "an unchanged redraw offered a picture");
    // One pixel, (3, 2) of the surface: (13, 22) of the output.
    let i = (2 * usize::from(w) + 3) * 3;
    rgb[i] = 0xEE;
    f.display(&[
        DisplayMessage::FrameBegin { frame: 3 },
        codec_on(1, CODEC_PLANAR, 0, 0, w, h, planar_of(w, h, &rgb)),
        DisplayMessage::FrameEnd { frame: 3 },
    ])
    .await;
    let (picture, _) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: 3,
            damage: vec![Rect {
                x: 13,
                y: 22,
                width: 1,
                height: 1
            }]
        }
    );
    let px = read_all(&fd, 64 * 48 * 4);
    let at = (22 * 64 + 13) * 4;
    assert_eq!(&px[at..at + 4], &[0xEE, 0x40, 0x40, 255]);
    // A surface that isn't placed changes no output pixel.
    f.taken(3).await;
    f.display(&[
        DisplayMessage::CreateSurface {
            surface: 2,
            width: 4,
            height: 4,
        },
        DisplayMessage::FrameBegin { frame: 4 },
        codec_on(2, CODEC_PLANAR, 0, 0, 4, 4, planar(4, 4, [9, 9, 9])),
        DisplayMessage::FrameEnd { frame: 4 },
    ])
    .await;
    assert!(
        f.quiet(200).await,
        "an unplaced surface's draw offered a picture"
    );
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}

/// A `Layout` that resizes the output, and back, while a picture is in flight leaves no rect of
/// the other size in the next picture's damage: it goes whole, into the memfd it already has.
#[tokio::test]
async fn frame_offers_whole_pictures_across_layout_resizes() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (16u16, 8u16);
    let small = DisplayMessage::Layout {
        width: 64,
        height: 48,
    };
    let large = DisplayMessage::Layout {
        width: 128,
        height: 96,
    };
    let whole = vec![Rect {
        x: 0,
        y: 0,
        width: 64,
        height: 48,
    }];
    // A frame that paints the surface one colour: each differs from the last, so each changes
    // pixels.
    let paint = |frame: u64| {
        [
            DisplayMessage::FrameBegin { frame },
            codec_on(1, CODEC_PLANAR, 0, 0, w, h, planar(w, h, [frame as u8; 3])),
            DisplayMessage::FrameEnd { frame },
        ]
    };
    let mut first = vec![
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        small.clone(),
        DisplayMessage::CreateSurface {
            surface: 1,
            width: w,
            height: h,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 10,
            y: 20,
        },
    ];
    first.extend(paint(1));
    f.display(&first).await;
    let (geometry, fd) = f.next().await;
    assert_eq!(
        geometry,
        FrameToEncode::Geometry {
            width: 64,
            height: 48
        }
    );
    let fd = fd.unwrap();
    let (picture, _) = f.next().await;
    assert!(matches!(picture, FrameToEncode::Picture { source: 1, .. }));

    // Picture 1 is in flight. The output grows, a frame ends, it shrinks back, and another ends:
    // the pending damage held the large output's rect, which reaches past the small one.
    let mut there_and_back = vec![large.clone()];
    there_and_back.extend(paint(2));
    there_and_back.push(small.clone());
    there_and_back.extend(paint(3));
    f.display(&there_and_back).await;
    f.taken(1).await;
    let (picture, fds) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: 3,
            damage: whole.clone()
        },
        "the memfd's geometry is the output's again: no Geometry, and the whole picture"
    );
    assert!(fds.is_none());
    let px = read_all(&fd, 64 * 48 * 4);
    assert_eq!(&px[..4], &[0, 0, 0, 255], "black where no surface is");
    let at = (20 * 64 + 10) * 4;
    assert_eq!(&px[at..at + 4], &[3, 3, 3, 255]);

    // Picture 3 is in flight. A frame ends on the large output, and the output shrinks back
    // with no frame after it: the pending damage is the large output's alone.
    let mut there = vec![large];
    there.extend(paint(4));
    there.push(small);
    f.display(&there).await;
    f.taken(3).await;
    let (picture, fds) = f.next().await;
    assert_eq!(
        picture,
        FrameToEncode::Picture {
            source: 4,
            damage: whole
        }
    );
    assert!(fds.is_none());
    let px = read_all(&fd, 64 * 48 * 4);
    assert_eq!(&px[at..at + 4], &[4, 4, 4, 255]);
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
    f.task.await.unwrap().unwrap();
}

/// `Done` follows each `Display` batch that holds a `FrameEnd`, with its last frame, whether or
/// not that picture went to salsa encode at once; a batch without one sends none (unless it
/// changed the picture outside a frame: `frame_tells_a_change_outside_a_frame`).
#[tokio::test]
async fn frame_reports_done_frames() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let mut first = epoch(1, 8, 8).to_vec();
    first.extend([
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, 8, 8),
        DisplayMessage::FrameEnd { frame: 1 },
        DisplayMessage::FrameBegin { frame: 2 },
        tile(2, 0, 0, 1, 1),
        DisplayMessage::FrameEnd { frame: 2 },
    ]);
    f.display(&first).await;
    assert_eq!(
        f.handled().await,
        [2],
        "one Done, with the batch's last frame"
    );
    // A batch with no FrameEnd: none.
    f.display(&[DisplayMessage::FrameBegin { frame: 3 }, tile(3, 1, 1, 1, 1)])
        .await;
    assert!(f.handled().await.is_empty());
    // Its FrameEnd, while picture 1 is still in flight: Done all the same.
    f.display(&[DisplayMessage::FrameEnd { frame: 3 }]).await;
    assert_eq!(f.handled().await, [3]);
    // A frame that changed nothing is composed too.
    f.display(&[
        DisplayMessage::FrameBegin { frame: 4 },
        DisplayMessage::FrameEnd { frame: 4 },
    ])
    .await;
    assert_eq!(f.handled().await, [4]);
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}

/// A change to the picture outside a frame is told as one inside: Windows Server 2022, taking a
/// disconnected session back, deletes its logon screen's only surface between frames and makes
/// the desktop's 3 s later. The output is black meanwhile, and an observation takes that: a `Done`
/// under the newest frame says so (blank, every tile changed), or the edge's open would settle on
/// the black as quiet. A change that leaves the picture as it was, one while a frame is open, and
/// a `Layout` that resizes the output are told at their `FrameEnd`.
#[tokio::test]
async fn frame_tells_a_change_outside_a_frame() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let all: Vec<usize> = (0..8).collect();
    let (create, place) = (
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 256,
            height: 128,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
    );
    // Windows' logon screen, on a 4 × 2 tile output.
    f.display(&[
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: 256,
            height: 128,
        },
        create.clone(),
        place.clone(),
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, 256, 128),
        DisplayMessage::FrameEnd { frame: 1 },
    ])
    .await;
    assert_eq!(f.dones().await, [(1, (256, 128), false, all.clone())]);
    // Its surface deleted between frames: the output is black, and the edge hears of it.
    f.display(&[DisplayMessage::DeleteSurface { surface: 1 }])
        .await;
    assert_eq!(
        f.dones().await,
        [(1, (256, 128), true, all.clone())],
        "the black, under the newest frame"
    );
    // The desktop's surface, made and placed between frames: black on black, nothing to tell.
    f.display(std::slice::from_ref(&create)).await;
    f.display(std::slice::from_ref(&place)).await;
    assert_eq!(f.dones().await, []);
    // Its first frame draws a tile: that tile, from the black.
    f.display(&[
        DisplayMessage::FrameBegin { frame: 2 },
        tile(2, 0, 0, 64, 64),
        DisplayMessage::FrameEnd { frame: 2 },
    ])
    .await;
    assert_eq!(f.dones().await, [(2, (256, 128), false, vec![0])]);
    // Deleted inside a frame: told at its FrameEnd.
    f.display(&[
        DisplayMessage::FrameBegin { frame: 3 },
        DisplayMessage::DeleteSurface { surface: 1 },
    ])
    .await;
    assert_eq!(f.dones().await, []);
    f.display(&[DisplayMessage::FrameEnd { frame: 3 }]).await;
    assert_eq!(f.dones().await, [(3, (256, 128), true, vec![0])]);
    // A resize between frames: its FrameEnd tells the new grid.
    f.display(&[DisplayMessage::Layout {
        width: 128,
        height: 128,
    }])
    .await;
    assert_eq!(f.dones().await, []);
    f.display(&[
        DisplayMessage::FrameBegin { frame: 4 },
        DisplayMessage::FrameEnd { frame: 4 },
    ])
    .await;
    assert_eq!(f.dones().await, [(4, (128, 128), true, vec![0, 1, 2, 3])]);
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}

/// An `Observation`'s `tiles` are its picture's. Between a `Layout`
/// that resizes the output and its `FrameEnd`, the hashes are still the old grid's, so the
/// observation carries none rather than another size's: an agent's next act is then checked
/// against no hash, and is stale, never compared tile for tile with the wrong grid.
#[tokio::test]
async fn an_observation_carries_only_its_pictures_tiles() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let paint = |frame: u64| {
        [
            DisplayMessage::FrameBegin { frame },
            codec_on(
                1,
                CODEC_PLANAR,
                0,
                0,
                16,
                8,
                planar(16, 8, [frame as u8; 3]),
            ),
            DisplayMessage::FrameEnd { frame },
        ]
    };
    let mut first = vec![
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: 64,
            height: 48,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: 16,
            height: 8,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
    ];
    first.extend(paint(1));
    f.display(&first).await;
    let observe = |id: u64| {
        ToFrame::Observe(salsa_ipc::frame::ObserveRequest {
            id,
            region: None,
            box_width: 256,
            box_height: 256,
            cursor: None,
            max_bytes: salsa_ipc::frame::MAX_OBSERVE_BYTES,
            unless_frame: None,
            blank: Vec::new(),
            inks: Vec::new(),
        })
    };
    let edge = &f.edge;
    let observed = |id: u64| async move {
        edge.send(&observe(id)).await.unwrap();
        loop {
            match tokio::time::timeout(WAIT, edge.recv::<FromFrame>())
                .await
                .unwrap()
                .unwrap()
            {
                Some(FromFrame::Observation(o)) => return o,
                Some(
                    FromFrame::Done { .. }
                    | FromFrame::Reply { .. }
                    | FromFrame::Drawn
                    | FromFrame::Desktop,
                ) => {}
                other => panic!("{other:?}"),
            }
        }
    };
    let grid = |o: &salsa_ipc::frame::Observation| {
        let (c, r) = salsa_ipc::frame::grid(o.width, o.height);
        c * r
    };
    let o = observed(1).await;
    assert_eq!((o.width, o.height, o.tiles.len()), (64, 48, 1));
    // The output grows; its frame hasn't ended.
    f.display(&[DisplayMessage::Layout {
        width: 128,
        height: 96,
    }])
    .await;
    let o = observed(2).await;
    assert!(
        o.tiles.is_empty() || o.tiles.len() == grid(&o),
        "{}x{} with {} hashes",
        o.width,
        o.height,
        o.tiles.len()
    );
    // Once it has, the new grid's.
    f.display(&paint(2)).await;
    let o = observed(3).await;
    assert_eq!((o.width, o.height, o.tiles.len()), (128, 96, 4));
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
    f.task.await.unwrap().unwrap();
}

/// A smooth RGBA picture: red across, green down, blue the other way.
fn gradient(w: u16, h: u16) -> Vec<u8> {
    let (w, h) = (u32::from(w), u32::from(h));
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            out.extend_from_slice(&[
                (x * 255 / (w - 1)) as u8,
                (y * 255 / (h - 1)) as u8,
                (255 - (x + y) * 255 / (w + h - 2)) as u8,
                255,
            ]);
        }
    }
    out
}

/// A picture of `w` × `h` from `rgba`, sent as zstd-raw tiles of at most 480 × 270, in frame
/// `frame` of epoch `epoch`.
fn painted(epoch_no: u64, frame: u64, w: u16, h: u16, rgba: &[u8]) -> Vec<DisplayMessage> {
    let mut out: Vec<DisplayMessage> = epoch(epoch_no, w, h).into();
    out.push(DisplayMessage::FrameBegin { frame });
    for ty in (0..h).step_by(270) {
        for tx in (0..w).step_by(480) {
            let (tw, th) = (480.min(w - tx), 270.min(h - ty));
            let mut px = Vec::with_capacity(usize::from(tw) * usize::from(th) * 4);
            for y in ty..ty + th {
                let row = (usize::from(y) * usize::from(w) + usize::from(tx)) * 4;
                px.extend_from_slice(&rgba[row..row + usize::from(tw) * 4]);
            }
            out.push(DisplayMessage::Codec(Codec {
                surface: 1,
                codec: CODEC_ZSTD_RAW,
                x: tx,
                y: ty,
                width: tw,
                height: th,
                payload: zstd::bulk::compress(&px, 1).unwrap(),
            }));
        }
    }
    out.push(DisplayMessage::FrameEnd { frame });
    out
}

/// A still is the whole picture fitted into 1280 × 720 (720 × 1280 upright)
/// as a JPEG within 30 dB of it; a picture that fits stays its size; none before a picture; its
/// `frame` is the newest `FrameEnd`; the stats count it.
#[tokio::test]
async fn stills_are_jpegs_of_the_picture_fitted_into_1280x720() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let edge = &f.edge;
    let still = |id: u64| async move {
        edge.send(&ToFrame::Still { id }).await.unwrap();
        loop {
            match tokio::time::timeout(WAIT, edge.recv::<FromFrame>())
                .await
                .unwrap()
                .unwrap()
            {
                Some(FromFrame::Still(s)) => return s,
                Some(FromFrame::Done { .. } | FromFrame::Reply { .. }) => {}
                other => panic!("{other:?}"),
            }
        }
    };
    // Before any picture: none.
    let s = still(1).await;
    assert_eq!(
        (s.id, s.frame, s.width, s.height, s.surface),
        (1, 0, 0, 0, (0, 0))
    );
    assert!(s.jpeg.is_none());

    let mut epoch_no = 0;
    for (w, h, want, frame) in [
        (1920u16, 1080u16, (1280u16, 720u16), 7u64),
        (1024, 768, (960, 720), 8),
        (800, 600, (800, 600), 9),
        (1080, 1920, (720, 1280), 10),
    ] {
        epoch_no += 1;
        let rgba = gradient(w, h);
        f.display(&painted(epoch_no, frame, w, h, &rgba)).await;
        f.handled().await;
        let s = still(frame).await;
        assert_eq!((s.id, s.frame, s.surface), (frame, frame, (w, h)));
        assert_eq!((s.width, s.height), want, "{w}x{h}");
        let jpeg = s.jpeg.expect("a JPEG");
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9]);
        assert!(jpeg.len() <= salsa_ipc::frame::MAX_STILL_BYTES);
        let mut decoder = jpeg_decoder::Decoder::new(&jpeg[..]);
        let rgb = decoder.decode().unwrap();
        let info = decoder.info().unwrap();
        assert_eq!((info.width, info.height), want);
        assert_eq!(info.pixel_format, jpeg_decoder::PixelFormat::RGB24);
        // PSNR against the picture sampled at each still pixel's centre (the picture is linear,
        // so that is its area mean).
        let (sw, sh) = (u32::from(want.0), u32::from(want.1));
        let mut se = 0f64;
        for y in 0..sh {
            for x in 0..sw {
                let px = ((2 * x + 1) * u32::from(w) / (2 * sw)) as usize;
                let py = ((2 * y + 1) * u32::from(h) / (2 * sh)) as usize;
                let src = &rgba[(py * usize::from(w) + px) * 4..][..3];
                let got = &rgb[((y * sw + x) * 3) as usize..][..3];
                for c in 0..3 {
                    let d = f64::from(src[c]) - f64::from(got[c]);
                    se += d * d;
                }
            }
        }
        let mse = se / f64::from(sw * sh * 3);
        let psnr = 10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10();
        assert!(psnr >= 30.0, "{w}x{h}: {psnr:.1} dB");
    }
    // The stats count them; the one before a picture made none.
    f.edge.send(&ToFrame::Query { id: 5 }).await.unwrap();
    let (_, json, _) = f.reply().await;
    let stats: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(stats["stills"]["made"], 4, "{stats}");
    assert_eq!(stats["stills"]["us"]["n"], 5, "{stats}");
    assert!(
        stats["stills"]["bytes"]["max"].as_u64().unwrap() > 0,
        "{stats}"
    );
}

/// A picture `salsa rdp probe` saved on a lab host, from `testdata/rdp/xrdp`, as RGBA.
fn xrdp_picture(name: &str) -> (u16, u16, Vec<u8>) {
    let path = format!(
        "{}/../../testdata/rdp/xrdp/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    let rgba = rgb[..info.buffer_size()]
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|px| [px[0], px[1], px[2], 255])
        .collect();
    (info.width as u16, info.height as u16, rgba)
}

/// A tls target's sign-in: the first picture more
/// than a plain screen is told to the edge, `Drawn`; the first that can't be xrdp's own (its
/// edges aren't one colour), `Desktop`; and the first that shows xrdp's Connection Log,
/// `XrdpLog`: each once and before its `Done`. xrdp's screen while it logs on (black, with
/// 0.10's stray pixel) is plain.
#[tokio::test]
async fn frame_tells_the_edge_of_xrdps_log_window_once() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    // The messages on the edge's socket until the answer to a query.
    let until_reply = async |f: &Running| {
        f.edge.send(&ToFrame::Query { id: 7 }).await.unwrap();
        let mut seen = Vec::new();
        loop {
            match tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
                .await
                .unwrap()
                .unwrap()
            {
                Some(FromFrame::Reply { .. }) => return seen,
                Some(FromFrame::Done { frame, .. }) => seen.push(format!("done {frame}")),
                Some(FromFrame::XrdpLog) => seen.push("xrdp".to_owned()),
                Some(FromFrame::Drawn) => seen.push("drawn".to_owned()),
                Some(FromFrame::Desktop) => seen.push("desktop".to_owned()),
                other => panic!("{other:?}"),
            }
        }
    };
    // xrdp 0.10 while it logs on: plain.
    let mut plain = vec![0u8; 1024 * 768 * 4];
    for alpha in plain.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
    let at = (3 * 1024 + 374) * 4;
    plain[at..at + 3].copy_from_slice(&[1, 80, 161]);
    f.display(&painted(1, 1, 1024, 768, &plain)).await;
    assert_eq!(until_reply(&f).await, ["done 1"]);
    // The host's desktop: not xrdp's own screen, told once, and no `Drawn` after it.
    let (w, h, desktop) = xrdp_picture("desktop-0.9.png");
    f.display(&painted(2, 2, w, h, &desktop)).await;
    assert_eq!(until_reply(&f).await, ["desktop", "done 2"]);
    f.display(&painted(3, 3, w, h, &desktop)).await;
    assert_eq!(until_reply(&f).await, ["done 3"]);
    // xrdp 0.10's refusal, then the same window again: told once, before its Done.
    let (w, h, refused) = xrdp_picture("refused-0.10.png");
    f.display(&painted(4, 4, w, h, &refused)).await;
    assert_eq!(until_reply(&f).await, ["xrdp", "done 4"]);
    f.display(&painted(5, 5, w, h, &refused)).await;
    assert_eq!(until_reply(&f).await, ["done 5"]);
    f.edge.send(&ToFrame::Shutdown).await.unwrap();

    // Another session: a picture more than plain whose edges are one colour, as the first part
    // of xrdp's log window is, is `Drawn` and no more; the desktop after it is still told.
    let f = start();
    let mut part = plain.clone();
    for y in 100..500 {
        for x in 100..500 {
            let at = (y * 1024 + x) * 4;
            part[at..at + 3].copy_from_slice(&[222, 222, 222]);
        }
    }
    f.display(&painted(1, 1, 1024, 768, &part)).await;
    assert_eq!(until_reply(&f).await, ["drawn", "done 1"]);
    let (w, h, desktop) = xrdp_picture("desktop-0.9.png");
    f.display(&painted(2, 2, w, h, &desktop)).await;
    assert_eq!(until_reply(&f).await, ["desktop", "done 2"]);
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}

/// A decoder of the audit track's AV1, and each picture's pixels as `salsa frame` converts them.
struct AuditDecoder(salsa_aom::Decoder);

struct AuditPicture(salsa_aom::Decoded);

impl AuditDecoder {
    fn new() -> Self {
        Self(salsa_aom::Decoder::new().unwrap())
    }

    fn decode(&mut self, access_unit: &[u8]) -> Result<AuditPicture, String> {
        self.0.decode(access_unit).map(AuditPicture)
    }
}

impl AuditPicture {
    /// Row `row` from `x`, `width` pixels, as RGBA, appended to `out`.
    fn rgba_row(&self, x: usize, row: usize, width: usize, out: &mut Vec<u8>) {
        let p = &self.0;
        for col in x..x + width {
            let c = (row / 2) * p.width.div_ceil(2) + col / 2;
            let [r, g, b] = salsa_frame::h264::yuv_to_rgb(p.y[row * p.width + col], p.u[c], p.v[c]);
            out.extend([r, g, b, 255]);
        }
    }
}

/// The audit track recorded at the source: once the edge asks for it, `salsa frame` sends the
/// video's size and an IDR of its first picture, then a picture each time it changes, on its
/// half-second grid; its stats count them.
#[tokio::test]
async fn frame_sends_the_audit_track_once_asked() {
    use salsa_ipc::frame::AuditSample;
    let (_logs, _guard) = Captured::start();
    let f = start();
    f.edge.send(&ToFrame::Audit).await.unwrap();
    let (w, h) = (64, 48);
    let mut first = epoch(1, w, h).to_vec();
    first.extend([
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 1 },
    ]);
    f.display(&first).await;
    let sample = || async {
        loop {
            let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
                .await
                .expect("an audit sample in time")
                .unwrap()
                .expect("the edge's socket is open");
            if let FromFrame::Audit(a) = m {
                return a;
            }
        }
    };
    assert_eq!(
        sample().await,
        AuditSample::Size {
            width: 64,
            height: 48,
            codec: salsa_ipc::encode::VideoCodec::Av1,
        }
    );
    let key = sample().await;
    // A key frame that decodes on its own, to the track's size: it has its sequence header.
    let decodes = |data: &[u8]| {
        salsa_aom::Decoder::new()
            .unwrap()
            .decode(data)
            .is_ok_and(|p| (p.width, p.height) == (64, 48))
    };
    assert!(
        matches!(&key, AuditSample::Video { key: true, data } if decodes(data)),
        "a key frame with its sequence header: {key:?}"
    );
    f.display(&[
        DisplayMessage::FrameBegin { frame: 2 },
        tile(2, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 2 },
    ])
    .await;
    assert!(matches!(
        sample().await,
        AuditSample::Video { key: false, .. }
    ));
    f.edge.send(&ToFrame::Query { id: 7 }).await.unwrap();
    let json = loop {
        if let Some(FromFrame::Reply { json, .. }) = f.edge.recv::<FromFrame>().await.unwrap() {
            break json;
        }
    };
    let stats: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(stats["audit"]["pictures"], 2, "{stats}");
    assert_eq!(stats["audit"]["keys"], 1, "{stats}");
    assert_eq!(stats["audit"]["size"], serde_json::json!([64, 48]));
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
    f.task.await.unwrap().unwrap();
}

/// The audit track greys a type_secret's field from
/// before its first key (the edge's `Typing::Before`), then what each observation with an image
/// painted over (its `blank`s; what typings drew, where it found it, is the observation's
/// `inks`), until one that painted nothing.
#[tokio::test]
async fn the_audit_track_greys_what_the_agents_screens_greyed() {
    use salsa_ipc::frame::{AuditSample, ObserveRequest, Typing};
    let (_logs, _guard) = Captured::start();
    let f = start();
    f.edge.send(&ToFrame::Audit).await.unwrap();
    let (w, h) = (128, 64);
    f.display(&[
        DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        },
        DisplayMessage::Layout {
            width: w,
            height: h,
        },
        DisplayMessage::CreateSurface {
            surface: 1,
            width: w,
            height: h,
        },
        DisplayMessage::MapSurfaceToOutput {
            surface: 1,
            x: 0,
            y: 0,
        },
        DisplayMessage::FrameBegin { frame: 1 },
        codec_on(1, CODEC_PLANAR, 0, 0, w, h, planar(w, h, [255; 3])),
        DisplayMessage::FrameEnd { frame: 1 },
    ])
    .await;
    let mut stream = AuditDecoder::new();
    // The next picture of the track: (`x`, `y`)'s red at each of `points`.
    let mut next = async |points: &[(usize, usize)]| loop {
        let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
            .await
            .expect("an audit sample in time")
            .unwrap()
            .expect("the edge's socket is open");
        if let FromFrame::Audit(AuditSample::Video { data, .. }) = m {
            let picture = stream.decode(&data).unwrap();
            let mut px = Vec::new();
            for &(x, y) in points {
                picture.rgba_row(x, y, 1, &mut px);
            }
            return px.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        }
    };
    let (field, moved) = ((64, 48), (64, 24));
    let grey = salsa_frame::observe::BLANK_RGB[0];
    let near = |got: Vec<u8>, want: [u8; 2]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 12);
    let got = next(&[field, moved]).await;
    assert!(near(got.clone(), [255, 255]), "{got:?}");
    let rect = |y| Rect {
        x: 16,
        y,
        width: 96,
        height: 16,
    };
    let typing = Some(Typing::Before(rect(40)));
    let tiles = ToFrame::Tiles {
        id: 1,
        typing,
        find: Vec::new(),
    };
    f.edge.send(&tiles).await.unwrap();
    let got = next(&[field, moved]).await;
    assert!(
        near(got.clone(), [grey, 255]),
        "the field typed into: {got:?}"
    );
    let observe = |id, blank| {
        ToFrame::Observe(ObserveRequest {
            id,
            region: None,
            box_width: 256,
            box_height: 256,
            cursor: None,
            max_bytes: salsa_ipc::frame::MAX_OBSERVE_BYTES,
            unless_frame: None,
            blank,
            inks: Vec::new(),
        })
    };
    f.edge.send(&observe(2, vec![rect(16)])).await.unwrap();
    let got = next(&[field, moved]).await;
    assert!(near(got.clone(), [255, grey]), "the field moved: {got:?}");
    f.edge.send(&observe(3, Vec::new())).await.unwrap();
    let got = next(&[field, moved]).await;
    assert!(near(got.clone(), [255, 255]), "nothing greyed: {got:?}");
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}

/// A frame that draws what was there already isn't a change to whoever has the frame before it: the
/// answer is that frame, with no image. The frame of a look is the last that changed the picture.
#[tokio::test]
async fn a_frame_that_changes_nothing_leaves_a_picture_unchanged() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    let (w, h) = (100, 70);
    let frame = |n: u64, seed: u32| {
        [
            DisplayMessage::FrameBegin { frame: n },
            tile(seed, 0, 0, w, h),
            DisplayMessage::FrameEnd { frame: n },
        ]
    };
    let mut first = epoch(1, w, h).to_vec();
    first.extend(frame(1, 1));
    f.display(&first).await;
    // (the frame drawn, its picture, what the asker has) and what it hears: a frame, and an image.
    for (n, seed, has, want) in [
        (2, 1, 1, (1, false)),
        (3, 1, 2, (2, false)),
        (4, 2, 3, (4, true)),
        (5, 2, 4, (4, false)),
        (6, 2, 3, (4, true)),
    ] {
        f.display(&frame(n, seed)).await;
        let observe = ToFrame::Observe(salsa_ipc::frame::ObserveRequest {
            id: n,
            region: None,
            box_width: 256,
            box_height: 256,
            cursor: None,
            max_bytes: salsa_ipc::frame::MAX_OBSERVE_BYTES,
            unless_frame: Some(has),
            blank: Vec::new(),
            inks: Vec::new(),
        });
        let mut done = false;
        let o = loop {
            let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>());
            match m.await.expect("an answer in time").unwrap() {
                // Asked once the frame is composed.
                Some(FromFrame::Done { frame, .. }) if frame == n => {
                    assert!(!std::mem::replace(&mut done, true));
                    f.edge.send(&observe).await.unwrap();
                }
                Some(FromFrame::Observation(o)) => break o,
                Some(_) => {}
                None => panic!("the socket closed"),
            }
        };
        assert_eq!(
            (o.frame, o.image.is_some()),
            want,
            "frame {n}, asked with {has}"
        );
    }
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}

/// Display checkpoints: once the edge asks for them, `salsa frame` sends a key of its first
/// picture at once, which draws it; its stats count them.
#[tokio::test]
async fn frame_sends_checkpoints_once_asked() {
    let (_logs, _guard) = Captured::start();
    let f = start();
    f.edge.send(&ToFrame::Checkpoints).await.unwrap();
    let (w, h) = (100, 70);
    let mut first = epoch(1, w, h).to_vec();
    first.extend([
        DisplayMessage::FrameBegin { frame: 1 },
        tile(1, 0, 0, w, h),
        DisplayMessage::FrameEnd { frame: 1 },
    ]);
    f.display(&first).await;
    let part = loop {
        let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
            .await
            .expect("a checkpoint in time")
            .unwrap()
            .expect("the edge's socket is open");
        if let FromFrame::Checkpoint(p) = m {
            break p;
        }
    };
    let p = salsa_rec::checkpoint::Part::parse(&part).unwrap();
    assert_eq!(
        (p.form, p.seq, p.last, p.width, p.height, p.tiles.len()),
        (salsa_rec::checkpoint::KEY, 0, true, 100, 70, 4)
    );
    let (dw, dh, _) = salsa_frame::checkpoint::draw(&[&part]).unwrap();
    assert_eq!((dw, dh), (100, 70));
    f.edge.send(&ToFrame::Query { id: 7 }).await.unwrap();
    let json = loop {
        if let Some(FromFrame::Reply { json, .. }) = f.edge.recv::<FromFrame>().await.unwrap() {
            break json;
        }
    };
    let stats: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(stats["checkpoints"]["checkpoints"], 1, "{stats}");
    assert_eq!(stats["checkpoints"]["keys"], 1, "{stats}");
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
    f.task.await.unwrap().unwrap();
}

/// Writes `text` on the RGBA picture `px`, `width` wide, as 6 × 13 glyphs at `x`, `y`: each
/// character's own pattern of dark pixels, as a terminal's font draws it; a space all white.
fn glyphs(px: &mut [u8], width: u16, x: u16, y: u16, text: &str) {
    for (n, c) in text.bytes().enumerate() {
        for gy in 0..13u16 {
            for gx in 0..6u16 {
                let bit = u32::from(c)
                    .wrapping_mul(2_654_435_761u32)
                    .rotate_left(u32::from(gy * 6 + gx) % 32)
                    & 1;
                let on = c != b' ' && gy > 1 && gy < 11 && gx > 0 && bit == 1;
                let at = (usize::from(y + gy) * usize::from(width)
                    + usize::from(x + n as u16 * 6 + gx))
                    * 4;
                let v = if on { [20; 3] } else { [255; 3] };
                px[at..at + 3].copy_from_slice(&v);
            }
        }
    }
}

/// A terminal's echo of a type_secret, which the next
/// lines scroll up with no screen taken for the agent after it, is greyed at its new place from
/// the first picture where it moved: `salsa frame` tells the edge where (`Greyed`, which the
/// recording marks), the audit track's picture of it is grey there, and so is a checkpoint of it.
#[tokio::test]
async fn an_echo_that_scrolls_is_greyed_where_it_went_between_the_agents_screens() {
    use salsa_ipc::frame::{AuditSample, Typing};
    let (_logs, _guard) = Captured::start();
    let f = start();
    f.edge.send(&ToFrame::Audit).await.unwrap();
    let (w, h) = (600u16, 400u16);
    // A terminal at a `read -r` on its last line, the line typed into its field.
    let mut term: Vec<String> = (0..28)
        .map(|n| format!("$ seq {n}; line {n} of it"))
        .collect();
    term.push("$ read -r P".into());
    term.push("Otp: ".into());
    let picture = |lines: &[String]| {
        let mut px = vec![255u8; usize::from(w) * usize::from(h) * 4];
        // The last 30 lines: those before are scrolled off.
        for (n, line) in lines.iter().rev().take(30).enumerate() {
            glyphs(&mut px, w, 0, 380 - 13 * n as u16, line);
        }
        px
    };
    let frame_of = |frame: u64, px: &[u8]| {
        let mut m = painted(1, frame, w, h, px);
        // Only the first has the epoch.
        if frame > 1 {
            m.drain(..2);
        }
        m
    };
    f.display(&frame_of(1, &picture(&term))).await;
    let field = Rect {
        x: 30,
        y: 380,
        width: 240,
        height: 13,
    };
    // Messages until the answer to the tiles' query `id`, the Greyed and audit samples kept.
    let mut seen: Vec<FromFrame> = Vec::new();
    async fn until(f: &Running, seen: &mut Vec<FromFrame>, done: impl Fn(&FromFrame) -> bool) {
        loop {
            let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
                .await
                .expect("in time")
                .unwrap()
                .expect("the edge's socket is open");
            let end = done(&m);
            if matches!(m, FromFrame::Greyed { .. } | FromFrame::Audit(_)) {
                seen.push(m);
            }
            if end {
                return;
            }
        }
    }
    let ask = |id, typing| ToFrame::Tiles {
        id,
        typing: Some(typing),
        find: Vec::new(),
    };
    f.edge.send(&ask(1, Typing::Before(field))).await.unwrap();
    until(
        &f,
        &mut seen,
        |m| matches!(m, FromFrame::Tiles(t) if t.id == 1),
    )
    .await;
    // The secret typed, echoed.
    term.last_mut().unwrap().push_str("fifth-bottom-OTP-555");
    f.display(&frame_of(2, &picture(&term))).await;
    f.edge.send(&ask(2, Typing::Drew(field))).await.unwrap();
    until(
        &f,
        &mut seen,
        |m| matches!(m, FromFrame::Tiles(t) if t.id == 2),
    )
    .await;
    let greyed = |seen: &[FromFrame]| -> Vec<Vec<Rect>> {
        seen.iter()
            .filter_map(|m| match m {
                FromFrame::Greyed { inks } => Some(inks.clone()),
                _ => None,
            })
            .collect()
    };
    // What it drew is greyed where it is, from now.
    let drew = greyed(&seen);
    assert_eq!(drew.len(), 1, "{seen:?}");
    let echo = drew[0][0];
    assert!(
        echo.y.abs_diff(380) <= 2 && echo.x <= 30 && echo.right() >= 150,
        "{echo:?}"
    );
    // Return, and three lines of output: the echo five lines up.
    term.extend(["$ seq -f more-%g 3", "more-1", "more-2", "more-3", "$ "].map(String::from));
    f.display(&frame_of(3, &picture(&term))).await;
    let n = seen.len();
    until(&f, &mut seen, |m| matches!(m, FromFrame::Greyed { .. })).await;
    let moved = Rect {
        y: echo.y - 5 * 13,
        ..echo
    };
    let after = greyed(&seen[n..]);
    let [found] = after.as_slice() else {
        panic!("{after:?}")
    };
    // Where it was drawn moved, and a pixel around it ([`salsa_frame::ink::moved`]).
    let contains = |a: &Rect, b: &Rect| {
        a.x <= b.x && a.y <= b.y && a.right() >= b.right() && a.bottom() >= b.bottom()
    };
    assert!(
        found.len() == 1 && contains(&found[0], &moved) && found[0].y + 2 >= moved.y,
        "{found:?}"
    );
    // The audit track's next picture, the scrolled one, has it grey there.
    until(&f, &mut seen, |m| {
        matches!(m, FromFrame::Audit(AuditSample::Video { .. }))
    })
    .await;
    let mut stream = AuditDecoder::new();
    let mut last = None;
    for m in &seen {
        if let FromFrame::Audit(AuditSample::Video { data, .. }) = m {
            last = Some(stream.decode(data).unwrap());
        }
    }
    let last = last.expect("a picture");
    let grey = salsa_frame::observe::BLANK_RGB[0];
    let luma = |x: usize, y: usize| {
        let mut px = Vec::new();
        last.rgba_row(x, y, 1, &mut px);
        px[0]
    };
    for x in [echo.x as usize + 2, 100, 130] {
        let y = usize::from(moved.y) + 6;
        assert!(
            luma(x, y).abs_diff(grey) <= 12,
            "({x}, {y}) is {}",
            luma(x, y)
        );
    }
    // A line it scrolled past isn't.
    assert!(luma(200, usize::from(moved.y) + 6 + 13 * 2) > 200);
    // A checkpoint of it has it grey there too.
    f.edge.send(&ToFrame::Checkpoints).await.unwrap();
    let mut parts: Vec<Vec<u8>> = Vec::new();
    while parts
        .last()
        .is_none_or(|p| !salsa_rec::checkpoint::Part::parse(p).unwrap().last)
    {
        let m = tokio::time::timeout(WAIT, f.edge.recv::<FromFrame>())
            .await
            .expect("a checkpoint in time")
            .unwrap()
            .expect("the edge's socket is open");
        if let FromFrame::Checkpoint(p) = m {
            parts.push(p);
        }
    }
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let (cw, _, rgba) = salsa_frame::checkpoint::draw(&parts).unwrap();
    let at = |x: usize, y: usize| rgba[(y * usize::from(cw) + x) * 4];
    assert_eq!(at(100, usize::from(moved.y) + 6), grey);
    assert_eq!(at(200, usize::from(moved.y) + 6 + 13 * 2), 255);
    f.edge.send(&ToFrame::Shutdown).await.unwrap();
}
