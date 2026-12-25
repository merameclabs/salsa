// `salsa encode`, in-process: the test plays the edge on one socket and `salsa frame` on the
// other, with sealed memfds of its own. This file is the body of one test binary per codec
// (`tests/encode.rs`: AV1; `tests/encode_h264.rs`: H.264), each of which names its `CODEC`: the
// streams' rules are the same in both, and what is a codec's own (its codec string, its headers,
// its decoder, what its encoder spends) is told apart here by `CODEC`.

use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use nix::sys::memfd::{MFdFlags, memfd_create};
use salsa_encode::picture::{Geometry, I420, Memfd, bt709};
use salsa_encode::stream::{MAX_REFINES, Refine, SMALL};
use salsa_encode::{Fatal, serve};
use salsa_ipc::IpcSocket;
use salsa_ipc::encode::{
    FromEncode, Level, MAX_ACCESS_UNIT, Rung, ToEncode, VideoCodec, VideoColor,
};
use salsa_ipc::picture::{EncodeToFrame, FrameToEncode, Rect};
use tokio::time::Instant;

const WAIT: Duration = Duration::from_secs(60);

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

/// A memfd holding `rgba`, sealed with `seals`.
fn memfd(rgba: &[u8], seals: SealFlag) -> OwnedFd {
    let fd = memfd_create(
        "test-picture",
        MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING,
    )
    .unwrap();
    let file = File::from(fd);
    file.set_len(rgba.len() as u64).unwrap();
    file.write_all_at(rgba, 0).unwrap();
    if !seals.is_empty() {
        fcntl(&file, FcntlArg::F_ADD_SEALS(seals)).unwrap();
    }
    file.into()
}

fn sealed() -> SealFlag {
    SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL
}

/// A w × h picture of one colour.
fn plain(w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for _ in 0..usize::from(w) * usize::from(h) {
        out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    out
}

/// Noise, opaque.
fn noise(w: u16, h: u16) -> Vec<u8> {
    let mut x = 0x9E37_79B9u32;
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for i in 0..usize::from(w) * usize::from(h) * 4 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        out.push(if i % 4 == 3 { 255 } else { x as u8 });
    }
    out
}

fn whole(w: u16, h: u16) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }]
}

/// A running `salsa encode`: the edge's end, the frame's end, and its task.
struct Running {
    edge: Arc<IpcSocket>,
    frame: IpcSocket,
    task: tokio::task::JoinHandle<Result<(), Fatal>>,
    /// What the encoder sends, with when each message came, read by a task of its own as the
    /// edge reads its socket all the while: an encoder whose access units fill the socket would
    /// wait for the test, as the test (for a `Taken`) for it.
    from: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<(FromEncode, Instant)>>,
}

async fn start() -> Running {
    let (edge, theirs) = IpcSocket::pair().unwrap();
    let edge_end = IpcSocket::from_owned(theirs).unwrap();
    let (frame, theirs) = IpcSocket::pair().unwrap();
    let picture_end = IpcSocket::from_owned(theirs).unwrap();
    let task = tokio::spawn(serve(edge_end, picture_end));
    let edge = Arc::new(edge);
    let (tx, from) = tokio::sync::mpsc::unbounded_channel();
    let reader = edge.clone();
    tokio::spawn(async move {
        while let Ok(Some(m)) = reader.recv::<FromEncode>().await {
            if tx.send((m, Instant::now())).is_err() {
                break;
            }
        }
    });
    let running = Running {
        edge,
        frame,
        task,
        from: tokio::sync::Mutex::new(from),
    };
    // The session's codec, before any rung starts.
    running.send(ToEncode::Codec { codec: CODEC }).await;
    running
}

/// One decoded picture: its size and its planes, packed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decoded {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    /// The colour its stream's headers say: (primaries, transfer, matrix) and full range.
    colour: Option<((u32, u32, u32), bool)>,
}

/// A decoder of `CODEC`'s streams: libaom's for AV1, OpenH264's for H.264 (in a build with the
/// `h264` feature, the only one whose tests name that codec).
enum Decoder {
    Av1(salsa_aom::Decoder),
    #[cfg(feature = "h264")]
    H264(openh264::decoder::Decoder),
}

impl Decoder {
    fn new() -> Self {
        match CODEC {
            VideoCodec::Av1 => Self::Av1(salsa_aom::Decoder::new().unwrap()),
            #[cfg(feature = "h264")]
            VideoCodec::H264 => Self::H264(openh264::decoder::Decoder::new().unwrap()),
            #[cfg(not(feature = "h264"))]
            VideoCodec::H264 => unreachable!("H.264's tests need the h264 feature"),
        }
    }

    /// Decodes one access unit: its picture, none if it showed none, or why it didn't decode.
    fn decode(&mut self, data: &[u8]) -> Result<Option<Decoded>, String> {
        match self {
            Self::Av1(d) => d.decode(data).map(|p| {
                Some(Decoded {
                    width: p.width,
                    height: p.height,
                    y: p.y,
                    u: p.u,
                    v: p.v,
                    colour: Some(((p.primaries, p.transfer, p.matrix), p.full_range)),
                })
            }),
            #[cfg(feature = "h264")]
            Self::H264(d) => {
                use openh264::formats::YUVSource;
                let Some(p) = d.decode(data).map_err(|e| e.to_string())? else {
                    return Ok(None);
                };
                let (width, height) = p.dimensions();
                let (sy, su, sv) = p.strides();
                let pack = |plane: &[u8], stride: usize, w: usize, h: usize| -> Vec<u8> {
                    (0..h)
                        .flat_map(|row| plane[row * stride..row * stride + w].iter().copied())
                        .collect()
                };
                Ok(Some(Decoded {
                    width,
                    height,
                    y: pack(p.y(), sy, width, height),
                    u: pack(p.u(), su, width / 2, height / 2),
                    v: pack(p.v(), sv, width / 2, height / 2),
                    colour: None,
                }))
            }
        }
    }
}

/// The codec string `CODEC`'s stream of a `width` × `height` surface's native picture has.
fn codec_of(width: u16, height: u16, key_frame: &[u8]) -> String {
    match CODEC {
        VideoCodec::Av1 => salsa_encode::av1::codec_string(&Geometry::of(width, height)),
        VideoCodec::H264 => sps_codec(key_frame),
    }
}

/// A running `salsa encode` with its native rung started (nothing is encoded until a
/// rung starts), as its one stream.
async fn start_native() -> Running {
    let e = start().await;
    e.send(ToEncode::Start {
        rung: Rung::Native,
        level: Level::Full,
    })
    .await;
    e
}

impl Running {
    async fn send(&self, m: ToEncode) {
        self.edge.send(&m).await.unwrap();
    }

    async fn geometry(&self, w: u16, h: u16, fd: &OwnedFd) {
        self.frame
            .send_fds(
                &FrameToEncode::Geometry {
                    width: w,
                    height: h,
                },
                &[fd.as_fd()],
            )
            .await
            .unwrap();
    }

    /// Offers a picture and waits for `Taken`.
    /// [`Running::picture`], of which the viewer was sent `quiet` as it is.
    async fn picture_quiet(&self, source: u64, damage: Vec<Rect>, quiet: Vec<Rect>) {
        self.frame
            .send(&FrameToEncode::Quiet { rects: quiet })
            .await
            .unwrap();
        self.picture(source, damage).await;
    }

    async fn picture(&self, source: u64, damage: Vec<Rect>) {
        self.frame
            .send(&FrameToEncode::Picture { source, damage })
            .await
            .unwrap();
        let taken = tokio::time::timeout(WAIT, self.frame.recv::<EncodeToFrame>())
            .await
            .expect("Taken in time")
            .unwrap();
        assert_eq!(taken, Some(EncodeToFrame::Taken { source }));
    }

    /// The encoder's next message by `until`, with when it came; none if none came by then.
    /// The next message, but a `Settled`: the rung's word that nothing is left to sharpen, which
    /// only [`Running::collect_settled`] keeps.
    async fn recv(&self, until: Option<Instant>) -> Option<(FromEncode, Instant)> {
        loop {
            let got = self.recv_all(until).await?;
            if !matches!(got.0, FromEncode::Settled { .. }) {
                return Some(got);
            }
        }
    }

    async fn recv_all(&self, until: Option<Instant>) -> Option<(FromEncode, Instant)> {
        let mut from = self.from.lock().await;
        let m = match until {
            Some(until) => tokio::time::timeout_at(until, from.recv()).await.ok()?,
            None => from.recv().await,
        };
        Some(m.expect("the edge's socket is open"))
    }

    async fn next(&self) -> FromEncode {
        self.next_at().await.0
    }

    /// The next message, but a `Settled` (the rung's word that nothing is left to sharpen:
    /// [`Running::collect`] keeps those).
    async fn next_at(&self) -> (FromEncode, Instant) {
        let until = Instant::now() + WAIT;
        loop {
            let got = self.recv(Some(until)).await.expect("a message in time");
            if !matches!(got.0, FromEncode::Settled { .. }) {
                return got;
            }
        }
    }

    /// The next access unit: (frame, source, key, refine, size), with the time it came.
    async fn frame(&self) -> ((u64, u64, bool, bool, usize), Instant) {
        let (m, at) = self.next_at().await;
        (au(m), at)
    }

    /// Nothing from the encoder for `d`.
    async fn quiet(&self, d: Duration) -> bool {
        let until = Instant::now() + d;
        loop {
            match self.recv(Some(until)).await {
                Some((FromEncode::Settled { .. }, _)) => {}
                other => return other.is_none(),
            }
        }
    }

    /// The stats, from a `Query`'s `Reply`; what comes before the reply is dropped.
    async fn stats(&self) -> serde_json::Value {
        self.stats_after().await.0
    }

    /// The stats, and what the encoder sent before their `Reply`: access units it made while
    /// the `Query` was on its way, which a test that waits for them must take from here.
    async fn stats_after(&self) -> (serde_json::Value, Vec<FromEncode>) {
        self.edge.send(&ToEncode::Query { id: 5 }).await.unwrap();
        let mut before = Vec::new();
        loop {
            match self.next().await {
                FromEncode::Reply { id: 5, json } => {
                    return (serde_json::from_str(&json).unwrap(), before);
                }
                FromEncode::Settled { .. } => {}
                other => before.push(other),
            }
        }
    }
}

/// An access unit's (frame, source, key, refine, size).
fn au(m: FromEncode) -> (u64, u64, bool, bool, usize) {
    match m {
        FromEncode::Frame {
            frame,
            source,
            key,
            refine,
            data,
            ..
        } => {
            assert!(!data.is_empty() && data.len() <= MAX_ACCESS_UNIT);
            (frame, source, key, refine, data.len())
        }
        other => panic!("expected a Frame, got {other:?}"),
    }
}

/// The SPS's three bytes after its header, as a codec string.
fn sps_codec(data: &[u8]) -> String {
    let i = data
        .windows(4)
        .position(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 7)
        .expect("an SPS");
    format!(
        "avc1.{:02x}{:02x}{:02x}",
        data[i + 4],
        data[i + 5],
        data[i + 6]
    )
}

/// An unsealed memfd, one missing a seal, and one of the wrong size are refused, before any read;
/// and so is a geometry beyond 8192.
#[tokio::test]
async fn encode_checks_the_picture_memfd() {
    let px = plain(4, 2, [1, 2, 3]);
    assert!(Memfd::check(memfd(&px, sealed()), 4, 2).is_ok());
    for (seals, why) in [
        (SealFlag::empty(), "unsealed"),
        (
            SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL,
            "no F_SEAL_SHRINK",
        ),
        (
            SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_SEAL,
            "no F_SEAL_GROW",
        ),
        (
            SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW,
            "no F_SEAL_SEAL",
        ),
    ] {
        let err = Memfd::check(memfd(&px, seals), 4, 2).unwrap_err();
        assert!(err.contains("seals"), "{why}: {err}");
    }
    let err = Memfd::check(memfd(&px, sealed()), 4, 3).unwrap_err();
    assert!(err.contains("32 bytes, not 48"), "{err}");
    let err = Memfd::check(memfd(&px, sealed()), 2, 2).unwrap_err();
    assert!(err.contains("32 bytes, not 16"), "{err}");
    let err = Memfd::check(memfd(&px, sealed()), 0, 2).unwrap_err();
    assert!(err.contains("1-8192"), "{err}");
    // Not a memfd at all: a pipe has no seals.
    let (r, _w) = nix::unistd::pipe().unwrap();
    assert!(Memfd::check(r, 4, 2).is_err());

    // In the process: a bad memfd logs `bad picture memfd` and ends it with status 1.
    let (logs, _guard) = Captured::start();
    let e = start().await;
    e.geometry(4, 2, &memfd(&px, SealFlag::empty())).await;
    let ended = tokio::time::timeout(WAIT, e.task).await.unwrap().unwrap();
    assert_eq!(ended, Err(Fatal::Reported));
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("bad picture memfd"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains("ERROR") && line.contains("seals"), "{line}");
    // So is a rect outside the picture.
    let (logs, _guard) = Captured::start();
    let e = start().await;
    e.geometry(4, 2, &memfd(&px, sealed())).await;
    e.frame
        .send(&FrameToEncode::Picture {
            source: 1,
            damage: vec![Rect {
                x: 3,
                y: 0,
                width: 2,
                height: 1,
            }],
        })
        .await
        .unwrap();
    let ended = tokio::time::timeout(WAIT, e.task).await.unwrap().unwrap();
    assert_eq!(ended, Err(Fatal::Reported));
    assert!(logs.text().contains("bad picture memfd"), "{}", logs.text());
}

/// Black, white, grey 128, red, green and blue give BT.709 full-range Y, Cb and Cr; chroma is the
/// mean of each 2 × 2 cell; and only the damaged rects change.
#[tokio::test]
async fn encode_converts_with_bt709_full_range() {
    let colours: [([u8; 3], (u8, u8, u8)); 6] = [
        ([0, 0, 0], (0, 128, 128)),
        ([255, 255, 255], (255, 128, 128)),
        ([128, 128, 128], (128, 128, 128)),
        ([255, 0, 0], (54, 99, 255)),
        ([0, 255, 0], (182, 30, 12)),
        ([0, 0, 255], (18, 255, 116)),
    ];
    for (rgb, want) in colours {
        let [r, g, b] = rgb.map(f32::from);
        assert_eq!(bt709(r, g, b), want, "{rgb:?}");
    }
    // A 12 × 2 picture: one 2 × 2 cell of each colour.
    let (w, h) = (12u16, 2u16);
    let mut px = vec![0u8; usize::from(w) * usize::from(h) * 4];
    for (i, (rgb, _)) in colours.iter().enumerate() {
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let at = (y * usize::from(w) + 2 * i + x) * 4;
            px[at..at + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    let fd = memfd(&px, sealed());
    let m = Memfd::check(fd.try_clone().unwrap(), w, h).unwrap();
    let g = Geometry::of(w, h);
    assert_eq!(
        (g.coded_width, g.coded_height),
        (16, 16),
        "padded to 16 × 16"
    );
    let mut pic = I420::new(g);
    pic.update(&m, &whole(w, h)).unwrap();
    let cw = usize::from(g.coded_width);
    for (i, (_, (y, cb, cr))) in colours.iter().enumerate() {
        for (x, row) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            assert_eq!(pic.y[row * cw + 2 * i + x], *y, "colour {i}");
        }
        assert_eq!((pic.u[i], pic.v[i]), (*cb, *cr), "colour {i}");
    }
    // The padding repeats the last column and row.
    assert_eq!(pic.y[cw + 15], pic.y[cw + 11]);
    assert_eq!(pic.y[15 * cw + 3], pic.y[cw + 3]);
    // A cell of two reds and two blues: the mean colour's chroma.
    let mut mixed = px.clone();
    for (x, y, c) in [
        (0, 0, [255, 0, 0]),
        (1, 0, [0, 0, 255]),
        (0, 1, [0, 0, 255]),
        (1, 1, [255, 0, 0]),
    ] {
        let at = (y * usize::from(w) + x) * 4;
        mixed[at..at + 3].copy_from_slice(&c);
    }
    let fd2 = memfd(&mixed, sealed());
    let m2 = Memfd::check(fd2, w, h).unwrap();
    let before = (pic.y.clone(), pic.u.clone(), pic.v.clone());
    // Only the damaged rect changes: the cell at 0, and nothing else.
    pic.update(
        &m2,
        &[Rect {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        }],
    )
    .unwrap();
    let (_, cb, cr) = bt709(127.5, 0.0, 127.5);
    assert_eq!((pic.u[0], pic.v[0]), (cb, cr), "the mean of the cell");
    assert_eq!(pic.y[0], bt709(255.0, 0.0, 0.0).0);
    assert_eq!(pic.y[1], bt709(0.0, 0.0, 255.0).0);
    for i in 1..6 {
        assert_eq!(
            (pic.u[i], pic.v[i]),
            (before.1[i], before.2[i]),
            "cell {i} changed"
        );
        for x in 2 * i..2 * i + 2 {
            assert_eq!(pic.y[x], before.0[x]);
        }
    }
}

/// A desktop beyond H.264's limits is scaled: 4096 × 2160 by 2, 8192 × 8192 by 4; 2160 × 3840
/// stays as it is; odd and tiny sizes pad; and each picture pixel is its block's mean, clipped at
/// the edges.
#[tokio::test]
async fn encode_scales_desktops_beyond_h264_limits() {
    let g = Geometry::of(4096, 2160);
    assert_eq!(
        (g.scale, g.picture_width, g.picture_height),
        (2, 2048, 1080)
    );
    assert_eq!((g.coded_width, g.coded_height), (2048, 1080));
    let g = Geometry::of(8192, 8192);
    assert_eq!(
        (g.scale, g.picture_width, g.picture_height),
        (4, 2048, 2048)
    );
    let g = Geometry::of(2160, 3840);
    assert_eq!(
        (g.scale, g.picture_width, g.picture_height),
        (1, 2160, 3840)
    );
    let g = Geometry::of(3840, 2160);
    assert_eq!(
        (g.scale, g.picture_width, g.picture_height),
        (1, 3840, 2160)
    );
    let g = Geometry::of(3841, 100);
    assert_eq!((g.scale, g.picture_width, g.picture_height), (2, 1921, 50));
    assert_eq!(
        (g.coded_width, g.coded_height),
        (1922, 50),
        "odd sides pad to even"
    );
    let g = Geometry::of(1023, 767);
    assert_eq!(
        (
            g.picture_width,
            g.picture_height,
            g.coded_width,
            g.coded_height
        ),
        (1023, 767, 1024, 768)
    );
    let g = Geometry::of(5, 3);
    assert_eq!(
        (
            g.picture_width,
            g.picture_height,
            g.coded_width,
            g.coded_height
        ),
        (5, 3, 16, 16)
    );

    // Block means, clipped: 4097 × 3 scales by 2 to 2049 × 2. Grey levels by column pair.
    let (w, h) = (4097u16, 3u16);
    let mut px = vec![0u8; usize::from(w) * usize::from(h) * 4];
    for y in 0..usize::from(h) {
        for x in 0..usize::from(w) {
            let v = if y == 2 { 200 } else { (x % 4 * 20) as u8 };
            px[(y * usize::from(w) + x) * 4..][..4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let m = Memfd::check(memfd(&px, sealed()), w, h).unwrap();
    let g = Geometry::of(w, h);
    assert_eq!((g.scale, g.picture_width, g.picture_height), (2, 2049, 2));
    let mut pic = I420::new(g);
    pic.update(&m, &whole(w, h)).unwrap();
    let cw = usize::from(g.coded_width);
    // Row 0: columns 0-1 are 0 and 20, so 10; columns 2-3 are 40 and 60, so 50.
    assert_eq!(pic.y[0], 10);
    assert_eq!(pic.y[1], 50);
    // Row 1 is source row 2 alone, clipped: 200.
    assert_eq!(pic.y[cw], 200);
    // The last column is source column 4096 alone (4096 % 4 = 0: grey 0) in row 0.
    assert_eq!(pic.y[2048], 0);

    // In the process: a 4096 × 2160 desktop's stream is 2048 × 1080.
    let (logs, _guard) = Captured::start();
    let e = start_native().await;
    let fd = memfd(&plain(4096, 2160, [30, 60, 90]), sealed());
    e.geometry(4096, 2160, &fd).await;
    e.picture(1, whole(4096, 2160)).await;
    match e.next().await {
        FromEncode::Config {
            rung,
            codec,
            width,
            height,
            picture_width,
            picture_height,
            color: VideoColor::Bt709Full,
        } => {
            assert_eq!(rung, Rung::Native);
            assert_eq!(
                (width, height, picture_width, picture_height),
                (4096, 2160, 2048, 1080)
            );
            match CODEC {
                // The level of a 2048 × 1080 picture: 4.0.
                VideoCodec::Av1 => assert_eq!(codec, "av01.0.08M.08"),
                VideoCodec::H264 => assert!(codec.starts_with("avc1.42"), "{codec}"),
            }
        }
        other => panic!("expected Config, got {other:?}"),
    }
    let ((frame, source, key, refine, _), _) = e.frame().await;
    assert_eq!((frame, source, key, refine), (1, 1, true, false));
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("video stream"))
        .unwrap_or_else(|| panic!("{text}"));
    for field in [
        "width=4096",
        "height=2160",
        "picture_width=2048",
        "picture_height=1080",
        "bitrate=8533333",
        "rung=\"native\"",
        "layers=1",
    ] {
        assert!(line.contains(field), "{field}: {line}");
    }
}

/// `Config`, then a key frame, at each `Geometry`, with the stream's codec string; `Keyframe`
/// gives a key frame, at once when nothing waits; refinement starts after 100 ms and repeats
/// every 33 ms, and stops at 30 or after three small ones where the encoder's rate control
/// picks the QPs (OpenH264), and once the picture is as fine as the CBR makes it where the CBR
/// does (libaom: a few long steps); `Hold` makes nothing, then the newest picture.
#[tokio::test(start_paused = true)]
async fn encode_makes_key_frames_and_refines() {
    // The policy, alone: 30 at most, three small ones in a row stop it, and a big one resets
    // the run.
    let t0 = Instant::now();
    let mut r = Refine::default();
    r.content(t0);
    assert_eq!(r.next, Some(t0 + Duration::from_millis(100)));
    for i in 1..=MAX_REFINES {
        assert!(r.next.is_some(), "stopped after {}", i - 1);
        r.refined(t0, SMALL);
    }
    assert_eq!((r.count, r.next), (30, None), "30 at most");
    r.content(t0);
    for size in [10, 10, SMALL, 10, 10] {
        r.refined(t0, size);
        assert!(r.next.is_some());
    }
    r.refined(t0, 10);
    assert_eq!(r.next, None, "three small ones in a row");

    let (_logs, _guard) = Captured::start();
    // The native rung, started before the first Geometry, is only recorded until it.
    let e = start_native().await;
    // Before the first Geometry, Keyframe changes nothing. The Geometry comes on the other
    // socket, and the encoder takes whichever it finds first: the stats' reply, which follows the
    // Keyframe on the edge's socket, says the Keyframe has been taken.
    e.send(ToEncode::Keyframe { rung: Rung::Native }).await;
    let stats = e.stats().await;
    assert_eq!(stats["frames"], 0, "{stats}");
    // A picture its encoder doesn't code as finely as it gets at once: a small one of fine
    // detail for OpenH264; for libaom a desktop's (a noisy wallpaper), whose first key frame the
    // CBR codes at a middling QP (a picture this small it would code at its finest).
    let (w, h): (u16, u16) = match CODEC {
        VideoCodec::Av1 => (640, 360),
        VideoCodec::H264 => (64, 48),
    };
    let px = match CODEC {
        VideoCodec::Av1 => desktop(w, h),
        VideoCodec::H264 => {
            let mut px = plain(w, h, [250, 250, 250]);
            for i in (0..px.len()).step_by(4 * 7) {
                px[i] = 0;
            }
            px
        }
    };
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let codec = match e.next().await {
        FromEncode::Config {
            rung: Rung::Native,
            codec,
            width,
            height,
            picture_width,
            picture_height,
            color: VideoColor::Bt709Full,
        } => {
            assert_eq!((width, height, picture_width, picture_height), (w, h, w, h));
            codec
        }
        other => panic!("expected Config first, got {other:?}"),
    };
    let FromEncode::Frame {
        rung: Rung::Native,
        frame: 1,
        source: 1,
        key: true,
        layer: 0,
        refine: false,
        data,
        droppable: _,
        coded: _,
    } = e.next().await
    else {
        panic!("expected the first IDR");
    };
    assert_eq!(
        codec,
        codec_of(w, h, &data),
        "the codec string is the stream's"
    );
    match CODEC {
        VideoCodec::Av1 => assert_eq!(codec, "av01.0.01M.08", "Main, level 2.1, 8 bits"),
        VideoCodec::H264 => assert!(
            codec.starts_with("avc1.42c0"),
            "Constrained Baseline: {codec}"
        ),
    }
    // And the key frame decodes on its own, to the picture's size.
    let first = Decoder::new().decode(&data).unwrap().expect("a picture");
    assert_eq!((first.width, first.height), (usize::from(w), usize::from(h)));
    let idr_at = Instant::now();

    // Refinement: 100 ms after, then every 33 ms: until three small ones in a row (OpenH264),
    // or in the CBR's few long steps to its finest QP (libaom).
    let mut times = Vec::new();
    loop {
        let Some((m, at)) = e
            .recv(Some(Instant::now() + Duration::from_secs(2)))
            .await
        else {
            assert_eq!(CODEC, VideoCodec::Av1, "refinement ended with no small run");
            break;
        };
        let (frame, source, key, refine, size) = au(m);
        assert!(
            refine && !key && source == 1,
            "{frame}: refine {refine}, key {key}"
        );
        times.push((at, size));
        if CODEC == VideoCodec::H264
            && times.len() >= 3
            && times[times.len() - 3..].iter().all(|(_, s)| *s < SMALL)
        {
            break;
        }
        assert!(times.len() <= 30);
    }
    if CODEC == VideoCodec::Av1 {
        assert!((1..=4).contains(&times.len()), "{times:?}");
        let stats = e.stats().await;
        assert_eq!(
            stats["rungs"]["native"]["qp"],
            salsa_encode::cbr::Model::AV1.finest,
            "sharpened to the CBR's finest: {stats}"
        );
    }
    assert!(
        times[0].0 - idr_at >= Duration::from_millis(100),
        "{:?}",
        times[0].0 - idr_at
    );
    for pair in times.windows(2) {
        assert!(pair[1].0 - pair[0].0 >= Duration::from_millis(33));
    }
    assert!(
        e.quiet(Duration::from_secs(2)).await,
        "refinement didn't stop"
    );
    let refines = times.len() as u64;

    // Keyframe with nothing waiting: an IDR of the current picture, at once.
    e.send(ToEncode::Keyframe { rung: Rung::Native }).await;
    let ((frame, source, key, refine, _), _) = e.frame().await;
    assert_eq!((source, key, refine), (1, true, false), "frame {frame}");
    // ...which counts as new content: refinement starts again.
    let ((_, _, key, refine, _), _) = e.frame().await;
    assert!(refine && !key);

    // Hold: pictures are taken, and nothing is made; then only the newest.
    e.send(ToEncode::Hold {
        rung: Rung::Native,
        held: true,
    })
    .await;
    let stats = e.stats().await;
    assert_eq!(stats["held"], true);
    let mut drained = 0;
    while !e.quiet(Duration::from_millis(500)).await {
        drained += 1;
        assert!(drained < 40);
    }
    for source in 2..=4 {
        let at = (source as usize) * 4 * 9;
        let mut changed = px.clone();
        changed[at..at + 3].copy_from_slice(&[0, 0, 0]);
        fd_write(&fd, &changed);
        e.picture(
            source,
            vec![Rect {
                x: 0,
                y: 0,
                width: 16,
                height: 2,
            }],
        )
        .await;
    }
    assert!(
        e.quiet(Duration::from_secs(1)).await,
        "an access unit while held"
    );
    e.send(ToEncode::Hold {
        rung: Rung::Native,
        held: false,
    })
    .await;
    let ((_, source, key, refine, _), _) = e.frame().await;
    assert_eq!(
        (source, key, refine),
        (4, false, false),
        "the newest picture alone"
    );
    let ((_, source, _, refine, _), _) = e.frame().await;
    assert_eq!((source, refine), (4, true), "then its refinement");

    // A new Geometry: a new Config, and an IDR.
    let fd2 = memfd(&plain(32, 16, [9, 9, 9]), sealed());
    e.geometry(32, 16, &fd2).await;
    e.picture(5, whole(32, 16)).await;
    loop {
        match e.next().await {
            FromEncode::Config {
                width: 32,
                height: 16,
                ..
            } => break,
            FromEncode::Frame { refine: true, .. } => {}
            other => panic!("expected the new Config, got {other:?}"),
        }
    }
    let ((_, source, key, refine, _), _) = e.frame().await;
    assert_eq!((source, key, refine), (5, true, false));
    let stats = e.stats().await;
    assert!(stats["refines"].as_u64().unwrap() >= refines + 2, "{stats}");
    assert!(stats["keyframes"].as_u64().unwrap() >= 3, "{stats}");
    assert_eq!(stats["held"], false);
    assert_eq!(stats["bitrate"], 1_000_000, "the floor of the bitrate rule");
    assert!(stats["encode_us"]["n"].as_u64().unwrap() >= 5, "{stats}");
    // IPC 2's stats: the native rung's own, and no watch rung.
    let native = &stats["rungs"]["native"];
    assert_eq!(native["level"], "full", "{stats}");
    assert_eq!(native["frames"], stats["frames"], "{stats}");
    assert_eq!(native["picture"], serde_json::json!([32, 16]), "{stats}");
    assert_eq!(
        (native["layers"].as_u64(), native["droppable"].as_u64()),
        (Some(1), Some(0))
    );
    assert!(
        native["fps"].is_null() && stats["rungs"]["watch"].is_null(),
        "{stats}"
    );
    e.edge.send(&ToEncode::Shutdown).await.unwrap();
    assert_eq!(
        tokio::time::timeout(WAIT, e.task).await.unwrap().unwrap(),
        Ok(())
    );
}

fn fd_write(fd: &OwnedFd, px: &[u8]) {
    File::from(fd.try_clone().unwrap())
        .write_all_at(px, 0)
        .unwrap();
}

/// 3840 × 2160 noise never yields an access unit over `MAX_ACCESS_UNIT`: the encoder is rebuilt
/// with a higher QP floor, and its IDR follows; the floor resets at the next `Geometry`.
#[tokio::test]
async fn encode_caps_access_units() {
    let (logs, _guard) = Captured::start();
    let e = start_native().await;
    let (w, h) = (3840, 2160);
    let fd = memfd(&noise(w, h), sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    assert!(matches!(
        e.next().await,
        FromEncode::Config { width: 3840, .. }
    ));
    let ((frame, source, key, refine, size), _) = e.frame().await;
    assert_eq!((frame, source, key, refine), (1, 1, true, false));
    assert!(size <= MAX_ACCESS_UNIT, "{size}");
    // The refinements go on while the Query is on its way: three small ones, 33 ms apart, then
    // no more. A test slow to send it (a loaded machine) gets all three before the Reply, so the
    // first is taken from what came before it. The Query goes late here, as on such a machine.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (stats, before) = e.stats_after().await;
    let floor = stats["qp_floor"].as_u64().unwrap();
    assert!(
        floor >= 8 && floor % 8 == 0,
        "the encoder was rebuilt: {stats}"
    );
    assert!(
        logs.text().contains("an access unit over the cap"),
        "{}",
        logs.text()
    );
    // A refinement of noise stays under the cap too. (libaom's stream has none where the QP
    // floor that brought the key frame under the cap leaves the CBR nothing finer to go to.)
    let first = match before.into_iter().next() {
        Some(m) => Some(m),
        None if CODEC == VideoCodec::Av1 => e
            .recv(Some(Instant::now() + Duration::from_secs(2)))
            .await
            .map(|(m, _)| m),
        None => Some(e.next().await),
    };
    if let Some(first) = first {
        let (_, _, _, refine, size) = au(first);
        assert!(refine && size <= MAX_ACCESS_UNIT);
    }
    // The next Geometry starts at floor 0.
    let fd2 = memfd(&plain(64, 48, [1, 2, 3]), sealed());
    e.geometry(64, 48, &fd2).await;
    e.picture(2, whole(64, 48)).await;
    loop {
        if let FromEncode::Config { width: 64, .. } = e.next().await {
            break;
        }
    }
    let ((_, source, key, _, _), _) = e.frame().await;
    assert_eq!((source, key), (2, true));
    let stats = e.stats().await;
    assert_eq!(stats["qp_floor"], 0, "{stats}");
}

/// An AV1 access unit of a one-layer stream says what it codes (`Frame.coded`), and decodes
/// everywhere else to what the one before it does: the same samples, but for the decoder's
/// deblocking of a few block edges, which moves a sample there by a level (under 1% of them,
/// none by more than 2). A page that draws only those parts shows what one that draws every
/// frame whole shows, to within that. A key frame names nothing (it is the whole
/// picture). And once a picture is out and has nothing left to sharpen, the rung says it is
/// settled, once, after its last access unit.
#[tokio::test(start_paused = true)]
async fn an_access_unit_names_what_it_codes_and_the_rung_says_when_it_is_settled() {
    if CODEC != VideoCodec::Av1 {
        return;
    }
    let e = start().await;
    start_rungs(&e, &[(Rung::Native, Level::Full)]).await;
    let (w, h) = (320u16, 240u16);
    let mut px = moving(w, h, 0);
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let mut got = e.collect_settled(Duration::from_secs(4)).await;
    // A small change, and its own refinement.
    let rect = Rect {
        x: 100,
        y: 120,
        width: 40,
        height: 20,
    };
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let i = (usize::from(y) * usize::from(w) + usize::from(x)) * 4;
            px[i..i + 3].copy_from_slice(&[(x * 5) as u8, (y * 9) as u8, 200]);
        }
    }
    fd_write(&fd, &px);
    e.picture(2, vec![rect]).await;
    got.extend(e.collect_settled(Duration::from_secs(4)).await);

    let native = aus(&got, Rung::Native);
    assert!(native[0].key && native[0].coded.is_none(), "{:?}", native[0]);
    let second = native.iter().position(|a| a.source == 2).expect("the change");
    assert!(second >= 2, "the first picture was refined: {second}");
    let mut decoder = Decoder::new();
    let mut before: Option<Decoded> = None;
    let mut parts = 0;
    for (i, a) in native.iter().enumerate() {
        let shown = decoder.decode(&a.data).unwrap().expect("a picture");
        if let (Some(coded), Some(before)) = (&a.coded, &before) {
            parts += 1;
            assert!(!coded.is_empty() && coded.len() <= 64, "access unit {i}");
            let inside = |x: usize, y: usize| {
                coded.iter().any(|r| {
                    (usize::from(r.x)..usize::from(r.x + r.width)).contains(&x)
                        && (usize::from(r.y)..usize::from(r.y + r.height)).contains(&y)
                })
            };
            let (mut outside, mut moved) = (0u32, 0u32);
            for y in 0..usize::from(h) {
                for x in 0..usize::from(w) {
                    if inside(x, y) {
                        continue;
                    }
                    let (l, c) = (y * shown.width + x, y / 2 * (shown.width / 2) + x / 2);
                    let now = [shown.y[l], shown.u[c], shown.v[c]];
                    let was = [before.y[l], before.u[c], before.v[c]];
                    let off = (0..3).map(|k| now[k].abs_diff(was[k])).max().unwrap();
                    assert!(
                        off <= 2,
                        "access unit {i} at ({x}, {y}), outside {coded:?}: {now:?} after {was:?}"
                    );
                    outside += 1;
                    moved += u32::from(off > 0);
                }
            }
            assert!(
                moved * 100 < outside.max(1),
                "access unit {i}: {moved} of {outside} samples outside {coded:?} moved"
            );
        }
        before = Some(shown);
    }
    assert!(parts >= 2, "access units that say what they code: {parts}");
    // The change's own access unit codes the superblocks around it, not the picture.
    let coded = native[second].coded.as_ref().expect("the change says what it codes");
    let area: u32 = coded.iter().map(|r| u32::from(r.width) * u32::from(r.height)).sum();
    // (The four superblocks its blocks are in, and a ring of blocks around them.)
    assert!(area <= 160 * 160, "{coded:?}");
    assert!(
        coded.iter().any(|r| r.x <= rect.x && r.y <= rect.y),
        "{coded:?}"
    );
    // Settled, once after each picture's last access unit, with its display frame.
    let settled: Vec<(usize, u64)> = (got.iter().enumerate())
        .filter_map(|(i, o)| match o {
            Out::Settled(Rung::Native, source) => Some((i, *source)),
            _ => None,
        })
        .collect();
    assert_eq!(settled.iter().map(|s| s.1).collect::<Vec<_>>(), [1, 2], "{settled:?}");
    let last_of = |source: u64| {
        (got.iter())
            .rposition(|o| matches!(o, Out::Au(a) if a.source == source))
            .unwrap()
    };
    assert!(settled[0].0 > last_of(1) && settled[0].0 < last_of(2));
    assert!(settled[1].0 > last_of(2));
}

/// One message from the encoder in the rung tests: a `Config` or an access unit, with when it
/// came (the paused clock's time).
#[derive(Debug)]
enum Out {
    Config(Rung, (u16, u16), (u16, u16)),
    Au(Au),
    /// `Settled`: the rung, and the display frame its picture shows.
    Settled(Rung, u64),
}

#[derive(Debug, Clone)]
struct Au {
    rung: Rung,
    frame: u64,
    source: u64,
    key: bool,
    layer: u8,
    /// The encoder's word that no later access unit refers to it.
    droppable: bool,
    refine: bool,
    data: Vec<u8>,
    /// What it codes, where its encoder was told.
    coded: Option<Vec<Rect>>,
    at: Instant,
}

impl Running {
    /// Everything the encoder sends within `d`, replies to queries and `Settled`s left out.
    async fn collect(&self, d: Duration) -> Vec<Out> {
        let mut out = self.collect_settled(d).await;
        out.retain(|o| !matches!(o, Out::Settled(..)));
        out
    }

    /// [`Running::collect`], and the `Settled`s.
    async fn collect_settled(&self, d: Duration) -> Vec<Out> {
        let until = Instant::now() + d;
        let mut out = Vec::new();
        while let Some((m, at)) = self.recv_all(Some(until)).await {
            match m {
                FromEncode::Config {
                    rung,
                    width,
                    height,
                    picture_width,
                    picture_height,
                    ..
                } => out.push(Out::Config(
                    rung,
                    (width, height),
                    (picture_width, picture_height),
                )),
                FromEncode::Frame {
                    rung,
                    frame,
                    source,
                    key,
                    layer,
                    refine,
                    data,
                    droppable,
                    coded,
                } => out.push(Out::Au(Au {
                    rung,
                    frame,
                    source,
                    key,
                    layer,
                    droppable,
                    refine,
                    data,
                    coded,
                    at,
                })),
                FromEncode::Settled { rung, source } => out.push(Out::Settled(rung, source)),
                FromEncode::Reply { .. } => {}
            }
        }
        out
    }
}

fn aus(out: &[Out], rung: Rung) -> Vec<Au> {
    out.iter()
        .filter_map(|o| match o {
            Out::Au(a) if a.rung == rung => Some(a.clone()),
            _ => None,
        })
        .collect()
}

/// A picture that differs from frame to frame: noise with a moving grey bar.
fn moving(w: u16, h: u16, step: u16) -> Vec<u8> {
    let mut px = noise(w, h);
    let x0 = (step * 8) % w;
    for y in 0..usize::from(h) {
        for x in usize::from(x0)..usize::from((x0 + 8).min(w)) {
            px[(y * usize::from(w) + x) * 4..][..3].copy_from_slice(&[128, 128, 128]);
        }
    }
    px
}

/// A native rung told that its viewer takes exact parts (`ToEncode::Exact`) refines nothing by
/// itself, and doesn't say it is settled; at the edge's word (`ToEncode::Sharpen`) it refines
/// what changed but for what the viewer has exact, then says it is settled. Told that its viewer
/// no longer takes them, it refines what it held back by itself.
#[tokio::test(start_paused = true)]
async fn a_rung_whose_viewer_takes_exact_parts_refines_at_the_edge_s_word() {
    if CODEC != VideoCodec::Av1 {
        return;
    }
    let e = start().await;
    start_rungs(&e, &[(Rung::Native, Level::Full)]).await;
    let exact = |on| ToEncode::Exact {
        rung: Rung::Native,
        on,
    };
    e.send(exact(true)).await;
    let (w, h) = (320u16, 240u16);
    let px = moving(w, h, 0);
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    // The key frame alone: its refinement is held, and the rung isn't settled.
    let got = e.collect_settled(Duration::from_secs(2)).await;
    let native = aus(&got, Rung::Native);
    assert_eq!(native.len(), 1, "{native:?}");
    assert!(native[0].key && !native[0].refine);
    assert!(!got.iter().any(|o| matches!(o, Out::Settled(..))), "held");

    // The edge's word, with the picture's left 128 columns exact at the viewer: the rest is
    // refined, and no refinement codes the left (but the ring of blocks beside what it codes).
    e.send(ToEncode::Sharpen {
        rung: Rung::Native,
        exact: vec![Rect {
            x: 0,
            y: 0,
            width: 128,
            height: h,
        }],
    })
    .await;
    let got = e.collect_settled(Duration::from_secs(4)).await;
    let native = aus(&got, Rung::Native);
    assert!(!native.is_empty() && native.iter().all(|a| a.refine), "{native:?}");
    for a in &native {
        let coded = a.coded.as_ref().expect("a refinement of a part");
        assert!(coded.iter().all(|r| r.x >= 128 - 16), "{coded:?}");
    }
    assert!(got.iter().any(|o| matches!(o, Out::Settled(Rung::Native, 1))));

    // A change, held again; and the rung refines it by itself once its viewer takes no parts.
    let px = moving(w, h, 5);
    fd_write(&fd, &px);
    e.picture(2, whole(w, h)).await;
    let got = e.collect_settled(Duration::from_secs(2)).await;
    let native = aus(&got, Rung::Native);
    assert!(!native.is_empty() && native.iter().all(|a| !a.refine), "{native:?}");
    assert!(!got.iter().any(|o| matches!(o, Out::Settled(..))), "held");
    e.send(exact(false)).await;
    let got = e.collect_settled(Duration::from_secs(4)).await;
    let native = aus(&got, Rung::Native);
    assert!(!native.is_empty() && native.iter().all(|a| a.refine), "{native:?}");
    assert!(got.iter().any(|o| matches!(o, Out::Settled(Rung::Native, 2))));
}

async fn start_rungs(e: &Running, rungs: &[(Rung, Level)]) {
    for &(rung, level) in rungs {
        e.send(ToEncode::Start { rung, level }).await;
    }
}

/// With both rungs started, a picture gives the native rung's access unit, then the
/// watch rung's; one frame counter numbers both, increasing from 1; each rung's `Config` comes
/// before its first access unit, which is a key frame.
#[tokio::test(start_paused = true)]
async fn rungs_number_their_access_units_from_one_counter() {
    let e = start().await;
    start_rungs(
        &e,
        &[(Rung::Native, Level::Full), (Rung::Watch, Level::Full)],
    )
    .await;
    let (w, h) = (64, 48);
    let fd = memfd(&moving(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let first = e.collect(Duration::from_millis(20)).await;
    match first.as_slice() {
        [
            Out::Config(Rung::Native, (64, 48), (64, 48)),
            Out::Au(n),
            Out::Config(Rung::Watch, (64, 48), (64, 48)),
            Out::Au(wa),
        ] => {
            assert_eq!(
                (n.rung, n.frame, n.key, n.source),
                (Rung::Native, 1, true, 1)
            );
            assert_eq!(
                (wa.rung, wa.frame, wa.key, wa.source),
                (Rung::Watch, 2, true, 1)
            );
        }
        other => panic!("expected native's Config and IDR, then watch's: {other:?}"),
    }
    // More pictures, each 50 ms apart, as a person types (`Input`: the native rung sends every
    // picture): native first, then watch, the numbers increasing.
    let mut all = Vec::new();
    for source in 2..=6u16 {
        fd_write(&fd, &moving(w, h, source));
        e.send(ToEncode::Input).await;
        e.picture(u64::from(source), whole(w, h)).await;
        let got = e.collect(Duration::from_millis(50)).await;
        let rungs: Vec<Rung> = got
            .iter()
            .filter_map(|o| match o {
                Out::Au(a) if !a.refine => Some(a.rung),
                _ => None,
            })
            .collect();
        assert_eq!(
            rungs,
            [Rung::Native, Rung::Watch],
            "picture {source}: {got:?}"
        );
        assert!(!got.iter().any(|o| matches!(o, Out::Config(..))));
        all.extend(got);
    }
    let numbers: Vec<u64> = all
        .iter()
        .filter_map(|o| match o {
            Out::Au(a) => Some(a.frame),
            _ => None,
        })
        .collect();
    assert_eq!(numbers.first(), Some(&3), "{numbers:?}");
    for pair in numbers.windows(2) {
        assert_eq!(pair[1], pair[0] + 1, "one counter, no gaps: {numbers:?}");
    }
    let stats = e.stats().await;
    let (native, watch) = (&stats["rungs"]["native"], &stats["rungs"]["watch"]);
    assert_eq!(
        stats["frames"].as_u64(),
        Some(native["frames"].as_u64().unwrap() + watch["frames"].as_u64().unwrap()),
        "{stats}"
    );
    assert_eq!(stats["frames"].as_u64(), numbers.last().copied(), "{stats}");
}

/// A 2560 × 1440 desktop's watch rung is 1280 × 720 and its native rung 2560 × 1440; the
/// watch rung makes at most one access unit per 33 ms at `full` and 66 ms at `half_rate`,
/// refinements included, and encodes the newest picture of those taken meanwhile; at `half_rate`
/// its bitrate is half.
#[tokio::test(start_paused = true)]
async fn the_watch_rung_fits_1080p_and_paces_its_frames() {
    let (logs, _guard) = Captured::start();
    let e = start().await;
    start_rungs(
        &e,
        &[(Rung::Native, Level::Full), (Rung::Watch, Level::Full)],
    )
    .await;
    let (w, h) = (2560, 1440);
    let fd = memfd(&moving(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let first = e.collect(Duration::from_millis(10)).await;
    let configs: Vec<_> = first
        .iter()
        .filter_map(|o| match o {
            Out::Config(r, s, p) => Some((*r, *s, *p)),
            _ => None,
        })
        .collect();
    assert_eq!(
        configs,
        [
            (Rung::Native, (2560, 1440), (2560, 1440)),
            (Rung::Watch, (2560, 1440), (1280, 720))
        ]
    );
    let stats = e.stats().await;
    assert_eq!(
        stats["rungs"]["watch"]["picture"],
        serde_json::json!([1280, 720])
    );
    assert_eq!(stats["rungs"]["watch"]["bitrate"], 3_555_556, "{stats}");
    assert_eq!(stats["rungs"]["native"]["bitrate"], 14_222_222, "{stats}");
    assert_eq!(stats["bitrate"], 14_222_222, "the native rung's: {stats}");
    assert_eq!(stats["rungs"]["watch"]["fps"], 30, "{stats}");
    let text = logs.text();
    let watch_line = text
        .lines()
        .find(|l| l.contains("video stream") && l.contains("rung=\"watch\""))
        .unwrap_or_else(|| panic!("{text}"));
    for field in [
        "picture_width=1280",
        "picture_height=720",
        "fps=30",
        "layers=3",
    ] {
        assert!(watch_line.contains(field), "{field}: {watch_line}");
    }

    for (level, pace) in [(Level::Full, 33), (Level::HalfRate, 66)] {
        e.send(ToEncode::Start {
            rung: Rung::Watch,
            level,
        })
        .await;
        // Settle: the level's IDR, and refinement until it stops.
        let _ = e.collect(Duration::from_secs(3)).await;
        let base = 10 * pace;
        // Four pictures at once, as a person types (`Input`): native encodes each; watch the
        // newest alone, after its pace.
        e.send(ToEncode::Input).await;
        for s in 0..4 {
            fd_write(&fd, &moving(w, h, (base + s) as u16));
            e.picture(base + s, whole(w, h)).await;
        }
        let burst = e.collect(Duration::from_millis(20)).await;
        let native: Vec<u64> = aus(&burst, Rung::Native).iter().map(|a| a.source).collect();
        assert_eq!(native, [base, base + 1, base + 2, base + 3], "{level:?}");
        let watch = aus(&burst, Rung::Watch);
        assert!(
            watch.len() <= 1,
            "at most one watch access unit in 20 ms: {watch:?}"
        );
        if watch.is_empty() {
            let later = aus(&e.collect(Duration::from_millis(pace)).await, Rung::Watch);
            assert_eq!(
                later.first().map(|a| a.source),
                Some(base + 3),
                "the newest"
            );
        } else {
            assert!(watch[0].source <= base + 3);
        }
        // A picture every 10 ms for 1 s, and refinement after: watch's access units are at least
        // the pace apart.
        let mut got = Vec::new();
        for s in 4..104 {
            fd_write(&fd, &moving(w, h, (base + s) as u16));
            e.picture(base + s, whole(w, h)).await;
            got.extend(e.collect(Duration::from_millis(10)).await);
        }
        got.extend(e.collect(Duration::from_millis(1500)).await);
        let watch = aus(&got, Rung::Watch);
        assert!(
            watch.iter().any(|a| a.refine),
            "refinements counted: {level:?}"
        );
        let n = watch.iter().filter(|a| !a.refine).count();
        let most = 1000 / pace as usize + 1;
        assert!(
            n <= most && n >= most / 2,
            "{level:?}: {n} watch pictures in 1 s"
        );
        for pair in watch.windows(2) {
            assert!(
                pair[1].at - pair[0].at >= Duration::from_millis(pace),
                "{level:?}: {:?} apart",
                pair[1].at - pair[0].at
            );
        }
        let stats = e.stats().await;
        let want = match level {
            Level::Full => (3_555_556, 30),
            Level::HalfRate => (3_555_556 / 2, 15),
        };
        let watch = &stats["rungs"]["watch"];
        assert_eq!(
            (watch["bitrate"].as_u64(), watch["fps"].as_u64()),
            (Some(want.0), Some(want.1)),
            "{stats}"
        );
        assert_eq!(watch["level"], level.name());
    }
}

/// About every other watch access unit is droppable (no later one refers to it: the top
/// layer, L1T2's upper one and now L1T3's; an H.264 one's every VCL NAL unit has `nal_ref_idc`
/// 0), none of the native rung's is; and a decoder decodes the watch stream with the droppable
/// ones removed. The layer count is [`the_watch_rung_has_three_temporal_layers`]'.
#[tokio::test(start_paused = true)]
async fn the_watch_rung_has_two_temporal_layers() {
    let e = start().await;
    start_rungs(
        &e,
        &[(Rung::Native, Level::Full), (Rung::Watch, Level::Full)],
    )
    .await;
    let (w, h) = (320, 240);
    let fd = memfd(&moving(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    let mut got = Vec::new();
    for s in 0..40u16 {
        fd_write(&fd, &moving(w, h, s));
        // A person's input: the native rung sends every picture.
        e.send(ToEncode::Input).await;
        e.picture(u64::from(s) + 1, whole(w, h)).await;
        got.extend(e.collect(Duration::from_millis(40)).await);
    }
    let watch: Vec<Au> = aus(&got, Rung::Watch)
        .into_iter()
        .filter(|a| !a.refine)
        .collect();
    let native = aus(&got, Rung::Native);
    assert!(
        watch.len() >= 35 && native.len() >= 35,
        "{} {}",
        watch.len(),
        native.len()
    );
    let droppable: Vec<bool> = watch.iter().map(|a| a.droppable).collect();
    if CODEC == VideoCodec::H264 {
        // The encoder's word is the NAL headers'.
        for a in watch.iter().chain(&native) {
            assert_eq!(a.droppable, salsa_h264::nal::droppable(&a.data));
        }
    }
    assert!(!droppable[0] && watch[0].key, "the key frame isn't droppable");
    let n = droppable.iter().filter(|d| **d).count();
    assert!(
        n * 100 >= watch.len() * 40 && n * 100 <= watch.len() * 60,
        "about every other: {n} of {} ({droppable:?})",
        watch.len()
    );
    // Never two droppable in a row (the top layer is every other access unit).
    assert!(
        droppable.windows(2).all(|p| !(p[0] && p[1])),
        "{droppable:?}"
    );
    assert!(
        !native.iter().any(|a| a.droppable),
        "a native access unit is droppable"
    );
    // The watch stream decodes with the droppable access units removed.
    let mut decoder = Decoder::new();
    let mut decoded = 0;
    for a in watch.iter().filter(|a| !a.droppable) {
        if decoder.decode(&a.data).unwrap().is_some() {
            decoded += 1;
        }
    }
    assert!(decoded >= watch.len() - n - 1, "{decoded} decoded");
    let stats = e.stats().await;
    assert_eq!(stats["rungs"]["native"]["droppable"], 0);
    assert!(stats["rungs"]["watch"]["droppable"].as_u64().unwrap() >= n as u64);
}

/// L1T3 on the watch rung: each access unit names its
/// temporal layer, in the order from each key frame (0, 2, 1, 2); the top layer's are droppable,
/// the middle layer's references that only the top layer refers to; and a decoder decodes the
/// stream as a watcher gets it when the edge drops the middle layer: with every upper-layer
/// access unit after a missed middle-layer one gone until the base layer's next, and with the
/// base layer alone. An H.264 stream says the layers in its NAL headers (`nal_ref_idc` 3, 1 and
/// 0), and its SPS allows the gaps in `frame_num` that a missed reference layer leaves.
#[tokio::test(start_paused = true)]
async fn the_watch_rung_has_three_temporal_layers() {
    let e = start().await;
    start_rungs(&e, &[(Rung::Watch, Level::Full)]).await;
    let (w, h) = (320, 240);
    let fd = memfd(&moving(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    let mut got = Vec::new();
    for s in 0..48u16 {
        fd_write(&fd, &moving(w, h, s));
        e.picture(u64::from(s) + 1, whole(w, h)).await;
        got.extend(e.collect(Duration::from_millis(40)).await);
    }
    let watch = aus(&got, Rung::Watch);
    assert!(watch.len() >= 40, "{}", watch.len());
    assert!(watch[0].key);
    let layers: Vec<u8> = watch.iter().map(|a| a.layer).collect();
    for (i, a) in watch.iter().enumerate() {
        assert_eq!(a.layer, [0, 2, 1, 2][i % 4], "access unit {i}: {layers:?}");
        assert_eq!(a.key, i == 0, "access unit {i}");
        // The top layer is droppable; the middle one is a reference.
        assert_eq!(a.droppable, a.layer == 2, "access unit {i}");
        if CODEC != VideoCodec::H264 {
            continue;
        }
        assert_eq!(
            salsa_h264::nal::droppable(&a.data),
            a.layer == 2,
            "access unit {i}"
        );
        let refs: Vec<u8> = salsa_h264::nal::split(&a.data)
            .unwrap()
            .iter()
            .filter(|n| matches!(n.kind(), 1 | 5))
            .map(|n| n.bytes[0] >> 5 & 3)
            .collect();
        let want = match a.layer {
            0 => 3,
            1 => 1,
            _ => 0,
        };
        assert!(
            refs.iter().all(|r| *r == want),
            "access unit {i}: nal_ref_idc {refs:?}"
        );
    }
    if CODEC == VideoCodec::H264 {
        let sps = salsa_h264::nal::split(&watch[0].data)
            .unwrap()
            .into_iter()
            .find(|n| n.kind() == 7)
            .expect("the IDR's SPS");
        let sps = salsa_h264::sps::Sps::parse(sps.bytes).unwrap();
        assert!(sps.gaps_in_frame_num_value_allowed_flag, "{sps:?}");
    }

    // The browsers' copy of the stream (`testdata/av1/README.md`), written when asked: the first
    // 32 access units, each as its layer, its key flag, its length and its bytes.
    if let Ok(path) = std::env::var("SALSA_WATCH_L1T3_OUT") {
        let mut out = Vec::new();
        for a in &watch[..32] {
            out.extend([a.layer, u8::from(a.key)]);
            out.extend((a.data.len() as u32).to_be_bytes());
            out.extend(&a.data);
        }
        std::fs::write(path, out).unwrap();
    }

    // Decoded as a watcher gets it (`kept` says which access units it got): each picture, by
    // the access unit's index.
    let decode = |kept: &dyn Fn(usize, &Au) -> bool| {
        let mut decoder = Decoder::new();
        let mut pictures = Vec::new();
        for (i, a) in watch.iter().enumerate().filter(|(i, a)| kept(*i, a)) {
            match decoder.decode(&a.data) {
                Ok(Some(picture)) => pictures.push((i, picture)),
                Ok(None) => {}
                Err(err) => panic!("access unit {i} (layer {}): {err}", a.layer),
            }
        }
        pictures
    };
    let full = decode(&|_, _| true);
    assert_eq!(full.len(), watch.len(), "the whole stream");
    // Each picture is the one the whole stream decodes to: nothing it refers to was missed.
    let same = |got: &[(usize, Decoded)], what: &str| {
        for (i, picture) in got {
            assert!(
                full[*i].1 == *picture,
                "{what}: access unit {i} decodes to another picture"
            );
        }
    };
    let base = decode(&|_, a| a.layer == 0);
    assert_eq!(base.len(), watch.len().div_ceil(4), "the base layer alone");
    same(&base, "the base layer alone");
    // The edge misses the middle-layer access units of the second, fourth and fifth groups of
    // four, and the upper-layer ones after each until the base layer's next.
    let missed = |i: usize, a: &Au| a.layer > 0 && matches!(i / 4, 1 | 3 | 4) && i % 4 >= 2;
    let got = decode(&|i, a| !missed(i, a));
    assert_eq!(got.len(), watch.len() - 6, "middle layers missed");
    same(&got, "middle layers missed");

    let stats = e.stats().await;
    assert_eq!(stats["rungs"]["watch"]["layers"], 3);
}

/// `Start{watch, HalfRate}` on a started watch rung rebuilds its encoder: its next access
/// unit is a key frame, and no `Config` comes; the same level again changes nothing.
#[tokio::test(start_paused = true)]
async fn a_rung_level_change_rebuilds_its_encoder_with_a_key_frame() {
    let (logs, _guard) = Captured::start();
    let e = start().await;
    start_rungs(&e, &[(Rung::Watch, Level::Full)]).await;
    let (w, h) = (64, 48);
    let fd = memfd(&moving(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let first = e.collect(Duration::from_secs(3)).await;
    assert!(
        matches!(first[0], Out::Config(Rung::Watch, ..)),
        "{first:?}"
    );
    assert!(e.quiet(Duration::from_secs(1)).await, "refinement stopped");
    e.send(ToEncode::Start {
        rung: Rung::Watch,
        level: Level::HalfRate,
    })
    .await;
    let after = e.collect(Duration::from_millis(100)).await;
    match after.first() {
        Some(Out::Au(a)) => assert!(a.key && a.rung == Rung::Watch && a.source == 1, "{a:?}"),
        other => panic!("expected a key frame and no Config: {other:?}"),
    }
    assert!(!after.iter().any(|o| matches!(o, Out::Config(..))));
    let stats = e.stats().await;
    assert_eq!(stats["rungs"]["watch"]["level"], "half_rate", "{stats}");
    assert_eq!(stats["rungs"]["watch"]["fps"], 15, "{stats}");
    assert_eq!(
        stats["rungs"]["watch"]["bitrate"], 500_000,
        "half of 1 Mbps: {stats}"
    );
    assert!(
        logs.text()
            .lines()
            .any(|l| l.contains("video stream") && l.contains("fps=15")),
        "{}",
        logs.text()
    );
    // Settle, then the same level: nothing.
    let _ = e.collect(Duration::from_secs(4)).await;
    let keys = e.stats().await["keyframes"].as_u64().unwrap();
    e.send(ToEncode::Start {
        rung: Rung::Watch,
        level: Level::HalfRate,
    })
    .await;
    assert!(
        e.quiet(Duration::from_secs(1)).await,
        "the same level made something"
    );
    assert_eq!(e.stats().await["keyframes"].as_u64(), Some(keys));
    // And back to full: a key frame again.
    e.send(ToEncode::Start {
        rung: Rung::Watch,
        level: Level::Full,
    })
    .await;
    let back = e.collect(Duration::from_millis(100)).await;
    assert!(
        matches!(back.first(), Some(Out::Au(a)) if a.key),
        "{back:?}"
    );
}

/// After `Stop`, nothing comes from the rung, whatever pictures come; `Start` gives its
/// `Config` and a key frame at once, without a new picture; the native rung refuses `HalfRate`.
#[tokio::test(start_paused = true)]
async fn a_stopped_rung_sends_nothing_until_started() {
    let e = start().await;
    // Nothing is started: a picture makes nothing.
    let (w, h) = (64, 48);
    let fd = memfd(&moving(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    assert!(
        e.quiet(Duration::from_secs(1)).await,
        "no rung, no access unit"
    );
    let stats = e.stats().await;
    assert!(stats["rungs"]["native"].is_null() && stats["rungs"]["watch"].is_null());
    assert_eq!(stats["held"], true, "no rung producing: {stats}");
    // Start after the first picture: Config and an IDR of it at once.
    start_rungs(&e, &[(Rung::Watch, Level::Full)]).await;
    let got = e.collect(Duration::from_millis(10)).await;
    match got.as_slice() {
        [Out::Config(Rung::Watch, ..), Out::Au(a)] => assert!(a.key && a.source == 1),
        other => panic!("expected Config and an IDR at once: {other:?}"),
    }
    e.send(ToEncode::Stop { rung: Rung::Watch }).await;
    let _ = e.stats().await;
    for s in 2..=5u16 {
        fd_write(&fd, &moving(w, h, s));
        e.picture(u64::from(s), whole(w, h)).await;
    }
    assert!(
        e.quiet(Duration::from_secs(2)).await,
        "a stopped rung sent something"
    );
    let stats = e.stats().await;
    assert!(stats["rungs"]["watch"].is_null(), "{stats}");
    // Started again: a new Config, and an IDR of the newest picture.
    start_rungs(&e, &[(Rung::Watch, Level::HalfRate)]).await;
    let got = e.collect(Duration::from_millis(10)).await;
    match got.as_slice() {
        [Out::Config(Rung::Watch, ..), Out::Au(a)] => assert!(a.key && a.source == 5),
        other => panic!("expected Config and an IDR at once: {other:?}"),
    }
    // The native rung refuses HalfRate: it doesn't start.
    start_rungs(&e, &[(Rung::Native, Level::HalfRate)]).await;
    let got = e.collect(Duration::from_secs(2)).await;
    assert!(aus(&got, Rung::Native).is_empty(), "{got:?}");
    assert!(e.stats().await["rungs"]["native"].is_null());
    // At full it does.
    start_rungs(&e, &[(Rung::Native, Level::Full)]).await;
    let got = e.collect(Duration::from_millis(10)).await;
    assert!(
        matches!(got.as_slice(), [Out::Config(Rung::Native, ..), Out::Au(a)] if a.key),
        "{got:?}"
    );
}

/// The VUI's video signal of an H.264 access unit's SPS.
fn vui_signal(data: &[u8]) -> salsa_h264::sps::VideoSignal {
    let nals = salsa_h264::nal::split(data).unwrap();
    let sps = nals.iter().find(|n| n.kind() == 7).expect("an SPS");
    salsa_h264::sps::Sps::parse(sps.bytes)
        .unwrap()
        .vui
        .expect("a VUI")
        .video_signal
        .expect("a video signal")
}

/// `salsa encode`'s stream is BT.709 at full range, and it says so: its
/// `Config`'s `color`, its stream's headers (primaries 1, transfer 13, matrix 1, full range: an
/// AV1 sequence header's colour, an H.264 SPS's VUI), and its stats' `color` and `encoder`.
#[tokio::test]
async fn salsa_encode_says_bt709_full() {
    for rung in Rung::ALL {
        let e = start().await;
        e.send(ToEncode::Start {
            rung,
            level: Level::Full,
        })
        .await;
        let fd = memfd(&plain(64, 48, [200, 40, 20]), sealed());
        e.geometry(64, 48, &fd).await;
        e.picture(1, whole(64, 48)).await;
        match e.next().await {
            FromEncode::Config { color, rung: r, .. } => {
                assert_eq!((r, color), (rung, VideoColor::Bt709Full));
            }
            other => panic!("expected Config, got {other:?}"),
        }
        match e.next().await {
            FromEncode::Frame {
                key: true, data, ..
            } => match CODEC {
                VideoCodec::Av1 => {
                    let picture = Decoder::new().decode(&data).unwrap().expect("a picture");
                    assert_eq!(picture.colour, Some(((1, 13, 1), true)));
                }
                VideoCodec::H264 => {
                    let signal = vui_signal(&data);
                    assert_eq!(
                        (
                            signal.video_format,
                            signal.video_full_range_flag,
                            signal.colour
                        ),
                        (5, true, Some((1, 13, 1)))
                    );
                }
            },
            other => panic!("expected a key frame, got {other:?}"),
        }
        let stats = e.stats().await;
        assert_eq!(stats["color"], "bt709-full", "{stats}");
        let backend = match CODEC {
            VideoCodec::Av1 => "libaom",
            VideoCodec::H264 => "openh264",
        };
        assert_eq!(
            stats["encoder"],
            serde_json::json!({"kind": "process", "backend": backend}),
            "{stats}"
        );
        e.send(ToEncode::Shutdown).await;
        assert_eq!(e.task.await.unwrap(), Ok(()));
    }
}

/// A desktop's kind of picture: a wallpaper (a gradient, dithered with noise) and a terminal
/// window (black) from (64, 48) to (576, 312).
fn desktop(w: u16, h: u16) -> Vec<u8> {
    let mut n = noise(w, h);
    for y in 0..usize::from(h) {
        for x in 0..usize::from(w) {
            let i = (y * usize::from(w) + x) * 4;
            let base = [(x / 4) as u8, (60 + y / 4) as u8, 120];
            for c in 0..3 {
                n[i + c] = if (64..576).contains(&x) && (48..312).contains(&y) {
                    0
                } else {
                    base[c].saturating_add(n[i + c] % 12)
                };
            }
        }
    }
    n
}

/// What a viewer decodes is the picture as it is now, in every block, whatever changed and
/// whenever: a moving scene in which a different part of the blocks changes with each picture
/// (a clock's digits, a video's bands that repeat) shows no block as it was some pictures ago.
/// Each picture's damage is what changed in it, as `salsa frame` says it.
#[tokio::test(start_paused = true)]
async fn every_block_shows_the_picture_as_it_is_now() {
    if CODEC != VideoCodec::Av1 {
        return;
    }
    let (w, h) = (320u16, 240u16);
    let (across, down) = (usize::from(w) / 16, usize::from(h) / 16);
    let e = start_native().await;
    // Black and white blocks, as the bench's motion scene's clock has them.
    let mut white = vec![false; across * down];
    let mut px = vec![0u8; usize::from(w) * usize::from(h) * 4];
    for p in px.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let mut decoder = Decoder::new();
    let mut shown: Option<Decoded> = None;
    let mut seed = 0x2545_f491u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for n in 2..=150u64 {
        // The access units of the picture before: decoded, as a viewer does.
        while let Some((m, _)) = e.recv(Some(Instant::now() + Duration::from_millis(33))).await {
            if let FromEncode::Frame { data, .. } = m
                && let Some(p) = decoder.decode(&data).unwrap()
            {
                shown = Some(p);
            }
        }
        if let Some(p) = &shown {
            for (i, is_white) in white.iter().enumerate() {
                let (bx, by) = (i % across, i / across);
                let centre = p.y[(by * 16 + 8) * p.width + bx * 16 + 8];
                assert_eq!(
                    centre > 128,
                    *is_white,
                    "after picture {}: block ({bx}, {by}) shows {centre}",
                    n - 1
                );
            }
        }
        // A few blocks flip: a run in one row of blocks, and some single ones.
        let mut rects = Vec::new();
        let flip = |bx: usize, by: usize, white: &mut Vec<bool>, px: &mut Vec<u8>| {
            let i = by * across + bx;
            white[i] = !white[i];
            let v = if white[i] { 255 } else { 0 };
            for y in by * 16..by * 16 + 16 {
                for x in bx * 16..bx * 16 + 16 {
                    let at = (y * usize::from(w) + x) * 4;
                    px[at..at + 3].copy_from_slice(&[v, v, v]);
                }
            }
        };
        let (row, from, len) = (
            next() as usize % down,
            next() as usize % across,
            1 + next() as usize % 8,
        );
        let to = (from + len).min(across);
        for bx in from..to {
            flip(bx, row, &mut white, &mut px);
        }
        rects.push(Rect {
            x: (from * 16) as u16,
            y: (row * 16) as u16,
            width: ((to - from) * 16) as u16,
            height: 16,
        });
        for _ in 0..next() % 6 {
            let (bx, by) = (next() as usize % across, next() as usize % down);
            if by == row && (from..to).contains(&bx) {
                continue;
            }
            flip(bx, by, &mut white, &mut px);
            rects.push(Rect {
                x: (bx * 16) as u16,
                y: (by * 16) as u16,
                width: 16,
                height: 16,
            });
        }
        fd_write(&fd, &px);
        // (A person's input: the picture goes at once, not at text's pace.)
        e.send(ToEncode::Input).await;
        e.picture(n, rects).await;
    }
}

/// A change that went to the viewer as it is (`Quiet`) makes no access unit, and no later one
/// shows the reference's old picture of it: an access unit that codes beside it, so that what
/// it says it codes covers the change, codes the change too; one that codes elsewhere says
/// nothing of it. A viewer that draws what each access unit codes, over the exact parts it was
/// sent, shows the picture.
#[tokio::test(start_paused = true)]
async fn a_change_sent_as_it_is_is_coded_only_where_an_access_unit_shows_it() {
    if CODEC != VideoCodec::Av1 {
        return;
    }
    let (w, h) = (640u16, 368u16);
    let e = start_native().await;
    e.send(ToEncode::Exact {
        rung: Rung::Native,
        on: true,
    })
    .await;
    let mut px = vec![0u8; usize::from(w) * usize::from(h) * 4];
    for p in px.as_chunks_mut::<4>().0 {
        p.copy_from_slice(&[40, 40, 40, 255]);
    }
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let mut decoder = Decoder::new();
    let mut shown: Option<Decoded> = None;
    // The access units of the next `ms`, decoded: what each said it codes.
    let mut take = async |ms: u64, shown: &mut Option<Decoded>| {
        let mut coded = Vec::new();
        while let Some((m, _)) = e.recv(Some(Instant::now() + Duration::from_millis(ms))).await {
            if let FromEncode::Frame { data, coded: c, .. } = m {
                *shown = decoder.decode(&data).unwrap().or(shown.take());
                coded.push(c);
            }
        }
        coded
    };
    assert_eq!(take(500, &mut shown).await.len(), 1, "the key frame");
    let fill = |px: &mut Vec<u8>, r: Rect, v: u8| {
        for y in r.y..r.y + r.height {
            for x in r.x..r.x + r.width {
                let at = (usize::from(y) * usize::from(w) + usize::from(x)) * 4;
                px[at..at + 3].copy_from_slice(&[v, v, v]);
            }
        }
    };
    let rect = |x, y| Rect {
        x,
        y,
        width: 16,
        height: 16,
    };
    let luma = |p: &Decoded, r: Rect| p.y[(usize::from(r.y) + 8) * p.width + usize::from(r.x) + 8];
    // A glyph, sent to the viewer as it is: no access unit.
    let glyph = rect(96, 64);
    fill(&mut px, glyph, 250);
    fd_write(&fd, &px);
    e.picture_quiet(2, vec![glyph], vec![glyph]).await;
    assert!(take(500, &mut shown).await.is_empty(), "nothing to code");
    assert!(luma(shown.as_ref().unwrap(), glyph) < 100, "the reference has the old picture");
    // A change far from it: its access unit says nothing of the glyph, which the viewer keeps.
    let far = rect(480, 288);
    fill(&mut px, far, 250);
    fd_write(&fd, &px);
    e.send(ToEncode::Input).await;
    e.picture(3, vec![far]).await;
    let coded = take(40, &mut shown).await;
    assert_eq!(coded.len(), 1);
    let touches = |c: &Option<Vec<Rect>>, r: Rect| {
        c.as_ref().is_none_or(|c| {
            c.iter().any(|c| {
                c.x < r.x + r.width && r.x < c.x + c.width && c.y < r.y + r.height && r.y < c.y + c.height
            })
        })
    };
    assert!(!touches(&coded[0], glyph), "{:?}", coded[0]);
    assert!(touches(&coded[0], far));
    // A change beside it: what its access unit codes covers the glyph, and it codes the glyph.
    let beside = rect(112, 64);
    fill(&mut px, beside, 250);
    fd_write(&fd, &px);
    e.send(ToEncode::Input).await;
    e.picture(4, vec![beside]).await;
    let coded = take(40, &mut shown).await;
    assert_eq!(coded.len(), 1);
    assert!(touches(&coded[0], glyph), "{:?}", coded[0]);
    let p = shown.as_ref().unwrap();
    assert!(luma(p, glyph) > 200 && luma(p, beside) > 200, "{} {}", luma(p, glyph), luma(p, beside));
    // And a glyph that the viewer no longer takes as it is, is the stream's to show.
    let last = rect(320, 160);
    fill(&mut px, last, 250);
    fd_write(&fd, &px);
    e.picture_quiet(5, vec![last], vec![last]).await;
    assert!(take(200, &mut shown).await.is_empty());
    e.send(ToEncode::Exact {
        rung: Rung::Native,
        on: false,
    })
    .await;
    assert!(!take(500, &mut shown).await.is_empty());
    assert!(luma(shown.as_ref().unwrap(), last) > 200);
}

/// A video in a window, as the bench's motion scene shows one: bands of colour that move by a
/// few pixels a picture and repeat, under a strip of black and white blocks that say which
/// picture it is. Every access unit decodes to the picture it was made of: the strip reads as
/// that picture's number, in every one. (At its speed 10, libaom's real-time encoder showed a
/// superblock as the picture before had it where two of the strip's blocks had swapped black
/// and white, in two access units of these 240: `salsa-aom`'s `Encoder::speed`.)
#[tokio::test(start_paused = true)]
async fn a_moving_picture_s_every_access_unit_shows_that_picture() {
    if CODEC != VideoCodec::Av1 {
        return;
    }
    let (w, h) = (1280u16, 800u16);
    let (wx, wy, ww, wh) = (400usize, 220usize, 480usize, 360usize);
    let strip = 40usize;
    let e = start_native().await;
    // A desktop around the window.
    let mut px = desktop(w, h);
    let palette: [[i32; 3]; 8] = [
        [220, 60, 50],
        [240, 170, 40],
        [60, 160, 90],
        [40, 120, 200],
        [130, 80, 180],
        [230, 230, 220],
        [30, 40, 60],
        [90, 200, 210],
    ];
    let texture: Vec<Vec<[u8; 3]>> = (0..64usize)
        .map(|r| {
            (0..ww)
                .map(|x| {
                    let c = palette[((x + r * 5) / 40) % 8];
                    let shade = (((x + r * 5) % 40) * 2 + (r % 8) * 3) as i32;
                    c.map(|v| (v - shade).max(0) as u8)
                })
                .collect()
        })
        .collect();
    // The strip's 20 bits of `code`: 16 of the number, 4 of its check.
    let bits = |code: u32| -> Vec<bool> {
        let v = code & 0xffff;
        let check = ((v >> 12) + (v >> 8) + (v >> 4) + v + 5) & 0xf;
        (0..16)
            .map(|i| (v >> (15 - i)) & 1 == 1)
            .chain((0..4).map(|i| (check >> (3 - i)) & 1 == 1))
            .collect()
    };
    let draw = |px: &mut Vec<u8>, k: usize, code: u32| {
        let bits = bits(code);
        for y in 0..wh {
            for x in 0..ww {
                let rgb = if y < strip {
                    [if bits[x / 24] { 255 } else { 0 }; 3]
                } else {
                    texture[(y - strip + 2 * k) % 64][(x + k * 6) % ww]
                };
                let at = ((wy + y) * usize::from(w) + wx + x) * 4;
                px[at..at + 3].copy_from_slice(&rgb);
            }
        }
    };
    draw(&mut px, 0, 1000);
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let window = vec![Rect {
        x: wx as u16,
        y: wy as u16,
        width: ww as u16,
        height: wh as u16,
    }];
    let mut decoder = Decoder::new();
    let mut bad = Vec::new();
    for k in 1..=240usize {
        let code = 1000 + 33 * (k as u32 - 1);
        // The access units of the picture before: each decodes to that picture's strip.
        while let Some((m, _)) = e.recv(Some(Instant::now() + Duration::from_millis(33))).await {
            if let FromEncode::Frame { data, frame, .. } = m
                && let Some(p) = decoder.decode(&data).unwrap()
            {
                let read: Vec<bool> = (0..20)
                    .map(|i| p.y[(wy + strip / 2) * p.width + wx + i * 24 + 12] > 128)
                    .collect();
                if read != bits(code) {
                    bad.push((frame, k - 1));
                }
            }
        }
        draw(&mut px, k, code + 33);
        fd_write(&fd, &px);
        e.send(ToEncode::Input).await;
        e.picture(k as u64 + 1, window.clone()).await;
    }
    assert!(bad.is_empty(), "(access unit, picture) with another picture's strip: {bad:?}");
}

/// Once refinement has settled a picture, an access unit
/// codes only what changed. A noisy area that didn't change costs nothing more (before, the rate
/// control's low QP coded its residual again in every access unit, a key's and each refinement's),
/// and a change the access unit already shows within 48 dB gets no refinement after it. What a
/// viewer decodes is the picture, the unchanged area as refinement left it.
#[tokio::test(start_paused = true)]
async fn an_access_unit_codes_only_what_changed() {
    let (w, h) = (640u16, 360u16);
    let e = start_native().await;
    let mut px = desktop(w, h);
    let fd = memfd(&px, sealed());
    e.geometry(w, h, &fd).await;
    e.picture(1, whole(w, h)).await;
    let mut decoder = Decoder::new();
    // What a viewer shows: the decoded luma.
    let mut shown = vec![0u8; usize::from(w) * usize::from(h)];
    let mut decode = |data: &[u8], shown: &mut Vec<u8>| {
        if let Some(p) = decoder.decode(data).unwrap() {
            assert_eq!((p.width, p.height), (usize::from(w), usize::from(h)));
            *shown = p.y;
        }
    };
    let mut aus = Vec::new();
    // The IDR and its refinement, until it ends: a second with nothing.
    while let Some((m, _)) = e.recv(Some(Instant::now() + Duration::from_secs(1))).await {
        match m {
            FromEncode::Config { .. } => {}
            FromEncode::Frame { data, refine, .. } => {
                decode(&data, &mut shown);
                aus.push((refine, data.len()));
            }
            other => panic!("expected the IDR and refinements, got {other:?}"),
        }
        assert!(aus.len() <= 32, "refinement didn't end: {aus:?}");
    }

    // A key typed in the terminal (a glyph, of one block): one small access unit, and no
    // refinement after it.
    for y in 68..78 {
        for x in 98..106 {
            let i = (y * usize::from(w) + x) * 4;
            px[i..i + 4].copy_from_slice(&[240, 240, 240, 255]);
        }
    }
    fd_write(&fd, &px);
    e.picture(
        2,
        vec![Rect {
            x: 96,
            y: 64,
            width: 16,
            height: 16,
        }],
    )
    .await;
    let FromEncode::Frame {
        source: 2,
        refine: false,
        data,
        ..
    } = e.next().await
    else {
        panic!("expected picture 2's access unit");
    };
    decode(&data, &mut shown);
    assert!(
        data.len() < 400,
        "a 16x16 change cost {} bytes (the IDR and its refinements: {aus:?})",
        data.len()
    );
    assert!(
        e.quiet(Duration::from_secs(2)).await,
        "a refinement of a change already shown well"
    );

    // What a viewer shows is the picture: the changed block within a level of luma, the rest
    // within refinement's reach of it.
    let diff = |x0: usize, y0: usize, x1: usize, y1: usize| {
        let mut sum = 0f64;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * usize::from(w) + x) * 4;
                let f = |c: usize| f32::from(px[i + c]);
                let (luma, _, _) = bt709(f(0), f(1), f(2));
                sum += f64::from(shown[y * usize::from(w) + x].abs_diff(luma));
            }
        }
        sum / ((x1 - x0) * (y1 - y0)) as f64
    };
    assert!(
        diff(96, 64, 112, 80) < 1.0,
        "the block: {}",
        diff(96, 64, 112, 80)
    );
    let all = diff(0, 0, usize::from(w), usize::from(h));
    assert!(all < 3.0, "the picture: mean error {all}");
}

/// A picture of a pattern that moves `step` × 3 px to the left: every block changes from one
/// picture to the next, as a page scrolling sideways does.
fn sliding(w: u16, h: u16, step: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            let u = x + 3 * u32::from(step);
            let v = (u * 7) ^ (y * 13) ^ ((u * y) >> 3);
            out.extend_from_slice(&[v as u8, (v >> 3) as u8, (u + y) as u8, 255]);
        }
    }
    out
}

/// `Rate` retargets the native rung's encoder as it goes: its access units shrink to the
/// new bitrate with no key frame and no new `Config`, the stats say the rate and the bitrate it
/// gives, a rate over the bitrate rule gives the rule, and one under the least gives the least.
#[tokio::test(start_paused = true)]
async fn rate_retargets_the_native_rung_without_a_key_frame() {
    let e = start_native().await;
    let (w, h) = (320, 240);
    let fd = memfd(&sliding(w, h, 0), sealed());
    e.geometry(w, h, &fd).await;
    // `frames` pictures 33 ms apart from `from`, each with a person's input (every picture goes
    // at once): the access units' bytes over the last second of them.
    let run = |from: u16, frames: u16| {
        let (e, fd) = (&e, &fd);
        async move {
            let mut out = Vec::new();
            for step in from..from + frames {
                fd_write(fd, &sliding(w, h, step));
                e.send(ToEncode::Input).await;
                e.picture(u64::from(step) + 1, whole(w, h)).await;
                out.extend(e.collect(Duration::from_millis(33)).await);
            }
            out
        }
    };
    let last_second = |out: &[Out]| -> usize {
        let aus = aus(out, Rung::Native);
        aus[aus.len().saturating_sub(30)..]
            .iter()
            .map(|a| a.data.len())
            .sum()
    };
    let before = run(0, 90).await;
    assert!(
        matches!(before[0], Out::Config(Rung::Native, ..)),
        "{before:?}"
    );
    let at_rule = last_second(&before);
    let stats = e.stats().await;
    assert_eq!(stats["rungs"]["native"]["bitrate"], 1_000_000, "{stats}");
    assert_eq!(
        stats["rungs"]["native"]["rate"],
        serde_json::Value::Null,
        "{stats}"
    );

    e.send(ToEncode::Rate {
        rung: Rung::Native,
        bps: 250_000,
    })
    .await;
    let after = run(90, 90).await;
    assert!(
        !after.iter().any(|o| matches!(o, Out::Config(..))),
        "no new stream: {after:?}"
    );
    assert!(
        !aus(&after, Rung::Native).iter().any(|a| a.key),
        "no key frame after a Rate"
    );
    let at_rate = last_second(&after);
    // Within a fifth of 1 Mbps (125 kB a second) before, and of 250 kbps after.
    assert!(
        (100_000..150_000).contains(&at_rule),
        "{at_rule} bytes a second at the rule's 1 Mbps"
    );
    assert!(
        (25_000..37_500).contains(&at_rate),
        "{at_rate} bytes a second at 250 kbps"
    );
    let stats = e.stats().await;
    assert_eq!(stats["rungs"]["native"]["rate"], 250_000, "{stats}");
    assert_eq!(stats["rungs"]["native"]["bitrate"], 250_000, "{stats}");
    assert_eq!(stats["bitrate"], 250_000, "{stats}");

    // Over the rule, the rule; under the least, the least.
    e.send(ToEncode::Rate {
        rung: Rung::Native,
        bps: 9_000_000,
    })
    .await;
    let stats = e.stats().await;
    assert_eq!(stats["rungs"]["native"]["bitrate"], 1_000_000, "{stats}");
    e.send(ToEncode::Rate {
        rung: Rung::Native,
        bps: 1_000,
    })
    .await;
    let stats = e.stats().await;
    assert_eq!(
        stats["rungs"]["native"]["rate"],
        salsa_encode::stream::MIN_RATE,
        "{stats}"
    );
}
