// The low-delay CBR on a real encoder, against a simulated link of the edge's rate. A
// 1024 × 768 desktop (a noisy wallpaper and a window of text) is encoded as `salsa encode`
// would, a millisecond at a time; the link carries the access units at its rate, and each one's
// queue on it is read as it goes. This file is the body of one test binary per codec
// (`tests/cbr.rs`: AV1 with libaom; `tests/cbr_h264.rs`: H.264 with OpenH264), each of which
// names its `CODEC`.

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::time::Duration;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use nix::sys::memfd::{MFdFlags, memfd_create};
use salsa_encode::backend::Software;
use salsa_encode::cbr::{KEY_HOLD, KEY_OVER, REFINE_HOLD};
use salsa_encode::stream::Stream;
use salsa_ipc::encode::{FromEncode, Level, Rung, VideoCodec};
use salsa_ipc::picture::Rect;
use tokio::time::Instant;

const W: u16 = 1024;
const H: u16 = 768;

fn memfd(w: u16, h: u16) -> (OwnedFd, File) {
    let fd = memfd_create("test", MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING).unwrap();
    let file = File::from(fd);
    file.set_len(u64::from(w) * u64::from(h) * 4).unwrap();
    let seals = SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL;
    fcntl(&file, FcntlArg::F_ADD_SEALS(seals)).unwrap();
    (file.try_clone().unwrap().into(), file)
}

fn hash(a: u32) -> u32 {
    let mut x = a.wrapping_mul(0x9e37_79b9);
    x ^= x >> 15;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^ (x >> 13)
}

/// The window of text, from (100, 80) to (700, 600).
fn in_window(x: u32, y: u32) -> bool {
    (100..700).contains(&x) && (80..600).contains(&y)
}

/// A desktop of `w` × `h`, its text scrolled `scroll` px: a wallpaper (a gradient, dithered
/// with noise) and a window of text, rows 18 px apart of glyphs 9 px wide.
fn desktop(w: u16, h: u16, scroll: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            if in_window(x, y) {
                let py = y + scroll;
                let (row, gy, col, gx) = (py / 18, py % 18, x / 9, x % 9);
                let glyph = hash(row * 1000 + col);
                let ink = (3..15).contains(&gy)
                    && gx < 7
                    && !glyph.is_multiple_of(7)
                    && !hash(row).is_multiple_of(5)
                    && hash(glyph ^ (gx * 31 + gy * 17)).is_multiple_of(3);
                let v = if ink { 20 } else { 245 };
                out.extend_from_slice(&[v, v, v, 255]);
            } else {
                let n = (hash(y * 4096 + x) % 12) as u8;
                let (r, g) = ((x / 4) as u8, (60 + y / 4) as u8);
                out.extend_from_slice(&[r.saturating_add(n), g.saturating_add(n), 120 + n, 255]);
            }
        }
    }
    out
}

fn whole(w: u16, h: u16) -> [Rect; 1] {
    [Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }]
}

/// The window's rect, which a scroll damages.
const WINDOW: [Rect; 1] = [Rect {
    x: 100,
    y: 80,
    width: 600,
    height: 520,
}];

/// One access unit, as the link saw it.
#[derive(Debug, Clone, Copy)]
struct Au {
    at_ms: u64,
    bytes: usize,
    key: bool,
    refine: bool,
    qp: Option<u8>,
    /// The bytes still on the link when it was made.
    queued: f64,
}

/// `salsa encode`'s stream of the desktop, and a link of `bps` that carries what it makes.
struct Run {
    stream: Stream<Software>,
    file: File,
    w: u16,
    h: u16,
    /// How far the text has scrolled, in pictures of 18 px.
    scrolled: u32,
    t0: Instant,
    now: Instant,
    /// The link's rate, and the edge's `Rate`.
    bps: u32,
    queued: f64,
    aus: Vec<Au>,
    /// Each new stream's picture, as its `Config` said, and when (ms).
    configs: Vec<(u64, u16, u16)>,
}

impl Run {
    /// A 1024 × 768 desktop session's native rung on a link of `bps`, after its first key
    /// frame, which goes before the edge knows the link (there is no `Rate` yet).
    fn new(bps: u32) -> (Self, Au) {
        Self::sized(W, H, bps)
    }

    /// The same, of `w` × `h`.
    fn sized(w: u16, h: u16, bps: u32) -> (Self, Au) {
        let (mut run, join) = Self::joined(w, h, bps);
        // The link has carried it, and the edge's rate control says the link.
        run.idle(Duration::from_secs(5));
        run.stream.rate(Rung::Native, bps);
        run.queued = 0.0;
        run.aus.clear();
        (run, join)
    }

    /// The same, as the join's key frame goes: the edge doesn't know the link yet.
    fn joined(w: u16, h: u16, bps: u32) -> (Self, Au) {
        let t0 = Instant::now();
        let mut stream = Stream::new(Software::new(CODEC), t0);
        stream.start(Rung::Native, Level::Full).unwrap();
        let (fd, file) = memfd(w, h);
        file.write_all_at(&desktop(w, h, 0), 0).unwrap();
        stream.geometry(fd, w, h).unwrap();
        let mut run = Self {
            stream,
            file,
            w,
            h,
            scrolled: 0,
            t0,
            now: t0,
            bps,
            queued: 0.0,
            aus: Vec::new(),
            configs: Vec::new(),
        };
        run.stream.picture(1, &whole(w, h)).unwrap();
        run.pump();
        let join = run.aus.remove(0);
        (run, join)
    }

    fn pump(&mut self) {
        for m in self.stream.pump(self.now).unwrap() {
            if let FromEncode::Config {
                picture_width,
                picture_height,
                ..
            } = m
            {
                self.configs
                    .push((self.at_ms(), picture_width, picture_height));
            }
            if let FromEncode::Frame {
                key, refine, data, ..
            } = m
            {
                self.aus.push(Au {
                    at_ms: self.now.duration_since(self.t0).as_millis() as u64,
                    bytes: data.len(),
                    key,
                    refine,
                    qp: self.stream.rung(Rung::Native).unwrap().qp(),
                    queued: self.queued,
                });
                self.queued += data.len() as f64;
            }
        }
    }

    /// A millisecond passes: the link carries its bytes, and what is due is made.
    fn tick(&mut self) {
        self.now += Duration::from_millis(1);
        self.queued = (self.queued - f64::from(self.bps) / 8000.0).max(0.0);
        if self.stream.deadline().is_some_and(|d| d <= self.now) {
            self.pump();
        }
    }

    fn idle(&mut self, d: Duration) {
        for _ in 0..d.as_millis() {
            self.tick();
        }
    }

    /// A person scrolls the text on `pictures` times, 18 px every 33 ms (each picture goes at
    /// once).
    fn scroll(&mut self, pictures: u32) {
        for _ in 0..pictures {
            self.scrolled += 1;
            let i = self.scrolled;
            self.file
                .write_all_at(&desktop(self.w, self.h, i * 18), 0)
                .unwrap();
            self.stream.input(self.now);
            self.stream.picture(u64::from(i) + 1, &WINDOW).unwrap();
            self.pump();
            for _ in 0..33 {
                self.tick();
            }
        }
    }

    /// The window shows a photograph (noise over a gradient, which no coarse QP shows well),
    /// moved 4 px every 33 ms, `pictures` times.
    fn photograph(&mut self, pictures: u32) {
        for _ in 0..pictures {
            self.scrolled += 1;
            let i = self.scrolled;
            let mut picture = desktop(self.w, self.h, 0);
            for y in 0..u32::from(self.h) {
                for x in 0..u32::from(self.w) {
                    if in_window(x, y) {
                        let sx = x + i * 4;
                        let n = (hash(y * 4096 + sx) % 24) as u8;
                        let at = ((y * u32::from(self.w) + x) * 4) as usize;
                        picture[at] = ((sx / 3) as u8).wrapping_add(n);
                        picture[at + 1] = ((y / 2) as u8).wrapping_add(n);
                        picture[at + 2] = 90u8.wrapping_add(n);
                    }
                }
            }
            self.file.write_all_at(&picture, 0).unwrap();
            self.stream.input(self.now);
            self.stream.picture(u64::from(i) + 1, &WINDOW).unwrap();
            self.pump();
            for _ in 0..33 {
                self.tick();
            }
        }
    }

    /// Ticks until the native rung's picture needs no refinement, for `most` at most: how
    /// long that took, in ms.
    fn settles(&mut self, most: Duration) -> Option<u64> {
        for ms in 0..most.as_millis() as u64 {
            if !self.stream.rung(Rung::Native).unwrap().refining() {
                return Some(ms);
            }
            self.tick();
        }
        None
    }

    /// The link's rate becomes `bps`, and the edge says so.
    fn set_rate(&mut self, bps: u32) {
        self.bps = bps;
        self.stream.rate(Rung::Native, bps);
    }

    /// A frame interval's bytes on the link.
    fn interval(&self) -> f64 {
        f64::from(self.bps) / 8.0 / 30.0
    }

    /// The access units from `from` on.
    fn since(&self, from: usize) -> &[Au] {
        &self.aus[from..]
    }

    /// How long the run has gone, in ms.
    fn at_ms(&self) -> u64 {
        self.now.duration_since(self.t0).as_millis() as u64
    }
}

/// The most a refinement may take of a link of `bps`, in [`REFINE_HOLD`]s: twice, and three
/// times at 300 kbit/s and under, where a step of the whole noisy desktop's picture costs about
/// as much as the hold, and its cost swings twofold from one step to the next.
fn most_holds(bps: u32) -> f64 {
    if bps <= 300_000 { 3.0 } else { 2.0 }
}

/// [`REFINE_HOLD`] of a link of `bps`, in bytes.
fn refine_hold(bps: u32) -> f64 {
    f64::from(bps) / 8.0 * REFINE_HOLD.as_secs_f64()
}

/// A key frame asked for on a link of 800 kbit/s (the bitrate rule for the picture is 3 Mbit/s)
/// is at most [`KEY_OVER`] × [`KEY_HOLD`] of the link: about a third of a second, where the join's,
/// which OpenH264's rate control coded before the edge knew the link, was several seconds of it
/// (libaom's, which the CBR codes for the rule's rate, is under two holds of this link).
/// It comes once the link has carried what was queued, from the same stream.
#[test]
fn a_key_frame_fits_a_slow_link() {
    let (mut run, join) = Run::new(800_000);
    let hold = f64::from(run.bps) / 8.0 * KEY_HOLD.as_secs_f64();
    match CODEC {
        VideoCodec::H264 => {
            assert!(join.key && join.qp.is_none(), "{join:?}");
            assert!(
                join.bytes as f64 > 4.0 * hold,
                "the join's key frame: {join:?}"
            );
        }
        VideoCodec::Av1 => {
            assert!(join.key && join.qp.is_some(), "{join:?}");
            assert!(
                join.bytes as f64 <= 2.0 * hold,
                "the join's key frame: {join:?}"
            );
        }
    }
    for _ in 0..3 {
        let from = run.aus.len();
        run.stream.keyframe(Rung::Native);
        run.pump();
        // Its refinements end within about 3 s, and the link has carried them.
        run.idle(Duration::from_secs(4));
        let key = run.since(from)[0];
        assert!(key.key, "{:?}", run.since(from));
        assert!(
            key.bytes as f64 <= KEY_OVER * hold || key.qp == Some(51),
            "a key frame of {} bytes on a link that carries {hold} in {KEY_HOLD:?}: {key:?}",
            key.bytes
        );
        assert!(key.queued <= run.interval() + 1.0, "{key:?}");
    }
}

/// The VBV: on a link of 2 Mbit/s, through a scroll, its refinement, a key frame and another
/// scroll, every access unit's QP is the CBR's, the stream makes no more than the link carries, and
/// the queue it leaves on the link stays short: a few intervals at most, what a refinement takes
/// (twice [`REFINE_HOLD`] of the link) when the scroll starts behind one, and more only in the key
/// frame's quarter second.
#[test]
fn the_stream_makes_what_the_link_carries_with_a_short_queue() {
    let (mut run, _) = Run::new(2_000_000);
    run.scroll(60);
    run.idle(Duration::from_secs(2));
    run.stream.keyframe(Rung::Native);
    run.pump();
    run.idle(Duration::from_secs(1));
    run.scroll(30);
    run.idle(Duration::from_secs(2));
    let aus = run.since(0);
    let i = run.interval();
    let refine = 2.0 * f64::from(run.bps) / 8.0 * REFINE_HOLD.as_secs_f64();
    assert!(aus.len() > 60, "{aus:?}");
    let key_at = aus.iter().find(|a| a.key).expect("the key frame").at_ms;
    let mut behind = None;
    for (n, au) in aus.iter().enumerate() {
        assert!(au.qp.is_some(), "the CBR picks every QP: {au:?}");
        if (key_at..key_at + 400).contains(&au.at_ms) {
            continue;
        }
        // Behind a refinement, until the link has carried it.
        if n > 0 && aus[n - 1].refine && !au.refine {
            behind = Some(au.at_ms + (refine * 8000.0 / f64::from(run.bps)) as u64);
        }
        let most = match behind {
            Some(until) if au.at_ms <= until => refine + i,
            _ => 3.0 * i,
        };
        assert!(
            au.queued <= most,
            "{au:?} with {most} at most, an interval {i}: {aus:?}"
        );
    }
    let (first, last) = (aus[0].at_ms, aus[aus.len() - 1].at_ms);
    let bytes: usize = aus.iter().map(|a| a.bytes).sum();
    let carried = f64::from(run.bps) / 8000.0 * (last - first) as f64;
    assert!(
        bytes as f64 <= carried + 2.0 * i + aus[aus.len() - 1].bytes as f64,
        "{bytes} bytes made in {} ms, a link carries {carried}",
        last - first
    );
}

/// A scroll after a still screen: on a link of 2 Mbit/s, OpenH264's rate control began it with
/// frames of several intervals each (its QP moves at most 4 from the last frame's, which the still
/// screen's refinement had brought low). The CBR's first frames are about an interval each.
#[test]
fn a_scroll_after_a_still_screen_starts_at_the_link_s_rate() {
    let (mut run, _) = Run::new(2_000_000);
    // The still screen refines first.
    run.stream.keyframe(Rung::Native);
    run.pump();
    run.idle(Duration::from_secs(3));
    let from = run.aus.len();
    run.scroll(30);
    let scroll: Vec<Au> = run
        .since(from)
        .iter()
        .copied()
        .filter(|a| !a.refine)
        .collect();
    let i = run.interval();
    assert!(scroll.len() >= 10, "{scroll:?}");
    for au in &scroll[..5] {
        assert!(
            au.bytes as f64 <= 3.0 * i,
            "{au:?}, an interval {i}: {scroll:?}"
        );
    }
    let mean = scroll.iter().map(|a| a.bytes).sum::<usize>() as f64 / scroll.len() as f64;
    assert!(
        mean <= 1.5 * i,
        "{mean} bytes an access unit, an interval {i}: {scroll:?}"
    );
}

/// Refinement sharpens the still picture as far as the link pays for: on a link of 2 Mbit/s,
/// after a key frame, each refinement codes the picture at a finer QP than the one before, and
/// none is more than twice [`REFINE_HOLD`] of the link.
#[test]
fn refinement_sharpens_within_the_link() {
    let (mut run, _) = Run::new(2_000_000);
    let from = run.aus.len();
    run.stream.keyframe(Rung::Native);
    run.pump();
    run.idle(Duration::from_secs(3));
    let aus = run.since(from);
    let key = aus[0];
    let refines: Vec<Au> = aus[1..].iter().copied().filter(|a| a.refine).collect();
    assert!(refines.len() >= 3, "{aus:?}");
    let hold = f64::from(run.bps) / 8.0 * REFINE_HOLD.as_secs_f64();
    for r in &refines {
        assert!(r.bytes as f64 <= 2.0 * hold, "{r:?}: {aus:?}");
    }
    let last = refines[refines.len() - 1].qp.unwrap();
    assert!(
        last + 6 <= key.qp.unwrap(),
        "from {key:?} to QP {last}: {aus:?}"
    );
}

/// A link at or over the bitrate rule leaves the QP to OpenH264's rate control, as before. Not
/// to libaom's: the CBR codes its stream at the rule's rate, each access unit within an interval
/// of it, down to its model's finest QP.
#[test]
fn a_link_over_the_rule_leaves_the_encoder_s_rate_control() {
    let (mut run, _) = Run::new(4_000_000);
    run.scroll(10);
    run.idle(Duration::from_secs(1));
    assert!(run.aus.len() >= 10);
    match CODEC {
        VideoCodec::H264 => assert!(run.aus.iter().all(|a| a.qp.is_none()), "{:?}", run.aus),
        VideoCodec::Av1 => {
            let rule = run.stream.rung(Rung::Native).unwrap().bitrate().unwrap();
            assert!(rule < 4_000_000, "the rule's rate, not the link's: {rule}");
            let interval = f64::from(rule) / 8.0 / 30.0;
            let finest = salsa_encode::cbr::Model::AV1.finest;
            let content: Vec<&Au> = run.aus.iter().filter(|a| !a.refine).collect();
            assert!(content.len() >= 10);
            for au in &content {
                assert!(au.qp.is_some_and(|qp| qp >= finest), "{au:?}");
                assert!(au.bytes as f64 <= interval, "{au:?}, an interval {interval}");
            }
            assert_eq!(content[content.len() - 1].qp, Some(finest), "{:?}", run.aus);
        }
    }
}

/// A drag: with a pointer button held (`Pressed`), a picture that moves is coded one
/// refinement step (the model's) over the finest QP from its run's fourth access unit on,
/// exactly, and its first three as finely as with no button held. What is dropped is as the
/// screen shows it again: text decodes so at either QP and needs nothing, and a photograph,
/// which the coarser QP doesn't show well, is refined at the finest QP, every block of it,
/// within `DROPPED_SHARP` of the drop. A click that changes the screen once is no run, and is
/// coded at the finest. With no button held nothing is coded coarser (here, and
/// `a_link_over_the_rule_leaves_the_encoder_s_rate_control`'s scroll).
#[test]
fn a_drag_is_coded_a_step_coarser_and_what_is_dropped_comes_back_to_the_finest() {
    /// A dropped picture that the coarser QP didn't show well is refined at the finest QP,
    /// every block of it, within this many ms of the drop (67 here: refinement starts
    /// `REFINE_AFTER` after the drag's last access unit, and one refinement does it).
    const DROPPED_SHARP: u64 = 100;
    if CODEC != VideoCodec::Av1 {
        // (OpenH264's own rate control picks the QP over the rule: the CBR picks none there.)
        return;
    }
    use salsa_encode::stream::MOVING_RUN;
    let finest = salsa_encode::cbr::Model::AV1.finest;
    let over = salsa_encode::cbr::Model::AV1.step;
    let content = |aus: &[Au]| -> Vec<Au> { aus.iter().copied().filter(|a| !a.refine).collect() };
    let (mut run, _) = Run::new(4_000_000);
    // (The CBR comes down to the finest QP over a scroll's first pictures.)
    run.scroll(12);
    run.idle(Duration::from_secs(1));
    // No button held: every picture of a scroll at the finest.
    let from = run.aus.len();
    run.scroll(10);
    run.idle(Duration::from_secs(1));
    let plain = content(run.since(from));
    assert_eq!(plain.len(), 10, "{plain:?}");
    assert!(plain.iter().all(|a| a.qp == Some(finest)), "{plain:?}");

    // The same with one held.
    let from = run.aus.len();
    run.stream.pressed(true);
    run.scroll(10);
    let drag = content(run.since(from));
    assert_eq!(drag.len(), 10, "{drag:?}");
    let run_len = MOVING_RUN as usize;
    assert!(
        drag[..run_len].iter().all(|a| a.qp == Some(finest)),
        "the run's first: {drag:?}"
    );
    assert!(
        drag[run_len..].iter().all(|a| a.qp == Some(finest + over)),
        "the drag: {drag:?}"
    );
    let moved: usize = drag[run_len..].iter().map(|a| a.bytes).sum();
    let still: usize = plain[run_len..].iter().map(|a| a.bytes).sum();
    assert!(moved * 3 < still * 2, "{moved} bytes against {still}: a third fewer at least");

    // Dropped: the text is as the screen shows it again within the time.
    run.stream.pressed(false);
    let settled = run.settles(Duration::from_secs(5));
    assert!(
        settled.is_some_and(|ms| ms <= DROPPED_SHARP),
        "text dropped: settled after {settled:?} ms"
    );
    run.idle(Duration::from_secs(1));

    // A click: the button is down, and the screen changes once.
    let from = run.aus.len();
    run.stream.pressed(true);
    run.scroll(1);
    run.idle(Duration::from_millis(500));
    let click = content(run.since(from));
    assert_eq!(click.len(), 1, "{click:?}");
    assert_eq!(click[0].qp, Some(finest), "{click:?}");
    run.stream.pressed(false);
    run.idle(Duration::from_secs(1));

    // A photograph, which a coarse QP doesn't show well (and whose QP the CBR picks by the
    // rule's rate: no picture of it is at the finest by itself). With no button held:
    run.photograph(10);
    let plain_settled = run.settles(Duration::from_secs(5));
    run.idle(Duration::from_secs(2));
    // Dragged: a step coarser, and when dropped every block of it is refined at the finest QP
    // within `DROPPED_SHARP` of the drop.
    let from = run.aus.len();
    run.stream.pressed(true);
    run.photograph(10);
    let drag = content(run.since(from));
    assert!(
        drag[run_len..].iter().all(|a| a.qp >= Some(finest + over)),
        "the photograph dragged: {drag:?}"
    );
    let dropped = run.aus.len();
    run.stream.pressed(false);
    let settled = run.settles(Duration::from_secs(5));
    let refined: Vec<Au> = run.since(dropped).to_vec();
    assert!(
        settled.is_some_and(|ms| ms <= DROPPED_SHARP),
        "settled after {settled:?} ms (with no button held, {plain_settled:?}): {refined:?}"
    );
    // No later than the same photograph moved with no button held, whose pictures the rule's
    // rate left coarser still.
    assert!(settled <= plain_settled, "{settled:?} against {plain_settled:?}");
    assert!(
        !refined.is_empty() && refined.iter().all(|a| a.refine && a.qp == Some(finest)),
        "refined at the finest: {refined:?}"
    );
    run.idle(Duration::from_secs(1));

}

/// Refinement sharpens a still picture on a slow link and a large picture too, each refinement a
/// step finer than the one before at least, within twice [`REFINE_HOLD`] of the link (three
/// times on a 300 kbit/s link, where a step of the whole noisy desktop's picture costs about
/// as much as the hold, and its cost swings twofold from one step to the next), until a step
/// costs more than the link's hold pays for. It once stayed at QP 51 on a slow link, its
/// refinements a few bytes each at the QP shown, and at 1920 × 1080 a refinement was 3.4 times
/// the hold.
#[test]
fn refinement_sharpens_on_a_slow_link_and_a_large_picture() {
    for (w, h, bps, finest) in [
        (W, H, 300_000, 47),
        (W, H, 800_000, 30),
        (1920, 1080, 1_500_000, 30),
        (1920, 1080, 2_500_000, 30),
        (1920, 1080, 5_000_000, 30),
    ] {
        let (mut run, _) = Run::sized(w, h, bps);
        let from = run.aus.len();
        run.stream.keyframe(Rung::Native);
        run.pump();
        run.idle(Duration::from_secs(10));
        sharpens(&run, from, finest, &format!("{w} × {h}"));
    }
}

/// The access units from `from` on, a still picture's first and its refinements: each
/// refinement a step finer than the one before at least, within [`most_holds`] of the link,
/// to `finest` or finer, and ended well before the still screen did. A stream sharpened in
/// bands (libaom's): each refinement a band of the picture at the CBR's least QP, within
/// [`most_holds`] of the link, until the whole picture is settled.
fn sharpens(run: &Run, from: usize, finest: u8, what: &str) {
    let aus = run.since(from);
    let (first, refines) = (aus[0], &aus[1..]);
    let (bps, hold) = (run.bps, refine_hold(run.bps));
    let at = format!("{what} at {bps}: {first:?} then {refines:?}");
    assert!(!first.refine && refines.iter().all(|a| a.refine), "{at}");
    let mut shown = first.qp.unwrap();
    let bands = CODEC == VideoCodec::Av1;
    for r in refines {
        match bands {
            true => assert_eq!(r.qp, Some(salsa_encode::cbr::MIN_QP), "{r:?}, {at}"),
            false => assert!(r.qp.unwrap() < shown, "a step finer at least: {r:?}, {at}"),
        }
        let most = most_holds(bps);
        assert!(
            r.bytes as f64 <= most * hold,
            "{r:?} over {most} × {hold}: {at}"
        );
        shown = r.qp.unwrap();
    }
    assert!(shown <= finest, "sharpened to QP {shown} only: {at}");
    if bands {
        assert!(
            !run.stream.rung(Rung::Native).unwrap().refining(),
            "bands of the picture are left: {at}"
        );
    }
    let last = refines.last().unwrap().at_ms;
    assert!(last + 2_000 < run.at_ms(), "{at}");
}

/// Every still picture on a slow link sharpens as the first does: each key frame's, and a
/// scroll's last picture. Each run of refinements once learnt from the last one's finest steps,
/// and on a 300 kbit/s link every key frame after the first stayed at QP 51; on an 800 kbit/s
/// one the second's first step jumped four QPs, at more than twice the hold.
#[test]
fn every_still_picture_on_a_slow_link_sharpens_as_the_first_does() {
    for (bps, finest) in [(300_000, 47), (800_000, 30)] {
        let (mut run, _) = Run::new(bps);
        for n in 0..4 {
            let from = run.aus.len();
            run.stream.keyframe(Rung::Native);
            run.pump();
            run.idle(Duration::from_secs(9));
            sharpens(&run, from, finest, &format!("key frame {n}"));
        }
        // A scroll at the link's rate, then its last picture held still.
        run.scroll(20);
        run.idle(Duration::from_secs(3));
        let from = run.aus.iter().rposition(|a| !a.refine).unwrap();
        run.idle(Duration::from_secs(9));
        sharpens(&run, from, finest, "a scroll's last picture");
    }
}

/// A refinement fits the link at the rate in force when it goes: not at the rate when it was
/// asked for, where one went a step at least regardless. A rate cut in the middle of a key
/// frame's refinement made one of 3.7 (2 to 0.3 Mbit/s) and 6.4 (2.9 to 0.5 Mbit/s) times
/// the new rate's hold, 3.1 times from 4 Mbit/s (OpenH264's rate control) to 1 Mbit/s; and the
/// CBR taking over the join's refinement from OpenH264's rate control at 238 kbit/s, 5 times.
#[test]
fn a_refinement_fits_the_link_at_the_rate_in_force() {
    let check = |run: &Run, cut_at: u64| {
        let (bps, hold) = (run.bps, refine_hold(run.bps));
        let after: Vec<&Au> = run.aus.iter().filter(|a| a.at_ms >= cut_at).collect();
        for r in after.iter().filter(|a| a.refine) {
            let most = most_holds(bps);
            assert!(
                r.bytes as f64 <= most * hold,
                "{r:?} over {most} × {hold} at {bps} from {cut_at} ms: {:?}",
                run.aus
            );
        }
    };
    for (from, to) in [
        (2_000_000, 300_000),
        (2_900_000, 500_000),
        (4_000_000, 1_000_000),
    ] {
        let (mut run, _) = Run::new(from);
        run.stream.keyframe(Rung::Native);
        run.pump();
        run.idle(Duration::from_millis(600));
        run.set_rate(to);
        let cut_at = run.at_ms();
        run.idle(Duration::from_secs(9));
        check(&run, cut_at);
    }
    // The edge's first `Rate` while OpenH264's rate control refines the join's key frame.
    let (mut run, _) = Run::joined(W, H, 238_000);
    run.idle(Duration::from_millis(500));
    run.set_rate(238_000);
    let cut_at = run.at_ms();
    run.idle(Duration::from_secs(9));
    assert!(
        run.aus.iter().any(|a| a.refine && a.at_ms < cut_at),
        "{:?}",
        run.aus
    );
    check(&run, cut_at);
}

/// Crossing the rule upward mid-scroll, and from a refined still screen, keeps the CBR with its
/// encoder: OpenH264's rate control, taking up from the state it had, began with frames of 6 to 15
/// intervals. Every content access unit stays within a few intervals of the link, both ways,
/// and a key frame asked for over the rule gives the QP back to OpenH264's rate control, with a
/// new encoder.
#[test]
fn crossing_the_rule_makes_no_burst() {
    // The bitrate rule for the picture is about 3 Mbit/s.
    let (mut run, _) = Run::new(2_900_000);
    run.scroll(20);
    run.set_rate(3_200_000);
    run.scroll(20);
    run.set_rate(2_900_000);
    run.scroll(20);
    // A still screen refined under the rule, then a scroll over it.
    run.set_rate(2_000_000);
    run.idle(Duration::from_secs(3));
    run.set_rate(3_200_000);
    run.scroll(20);
    run.set_rate(2_000_000);
    run.scroll(20);
    let i = 2_000_000.0 / 8.0 / 30.0;
    for au in run.since(0).iter().filter(|a| !a.refine) {
        assert!(au.qp.is_some(), "the CBR keeps the encoder: {au:?}");
        assert!(
            au.bytes as f64 <= 3.0 * i,
            "{au:?}, an interval {i}: {:?}",
            run.aus
        );
    }
    run.set_rate(3_200_000);
    let from = run.aus.len();
    run.stream.keyframe(Rung::Native);
    run.pump();
    run.scroll(5);
    let after = run.since(from);
    assert!(after[0].key, "{after:?}");
    match CODEC {
        VideoCodec::H264 => assert!(after.iter().all(|a| a.qp.is_none()), "{after:?}"),
        // libaom's stream stays the CBR's, at the rule's rate.
        VideoCodec::Av1 => assert!(after.iter().all(|a| a.qp.is_some()), "{after:?}"),
    }
}

/// The CBR takes over from OpenH264's rate control (a link that was over the rule falls under
/// it, mid-scroll) where that rate control left the stream, having learnt from its access units
/// what the content costs at its QP: within the link, at about the same QP.
#[test]
fn the_cbr_takes_over_from_the_encoder_s_rate_control_without_a_burst() {
    // The CBR refines a still screen under the rule; over it, a key frame gives the QP back to
    // OpenH264's rate control, which refines it and codes a scroll.
    let (mut run, _) = Run::new(2_000_000);
    run.idle(Duration::from_secs(3));
    run.set_rate(4_000_000);
    let from = run.aus.len();
    run.stream.keyframe(Rung::Native);
    run.pump();
    run.idle(Duration::from_secs(3));
    run.scroll(30);
    let rc = run.since(from);
    match CODEC {
        VideoCodec::H264 => assert!(rc.iter().all(|a| a.qp.is_none()), "{rc:?}"),
        // (libaom's stream is the CBR's over the rule too: there is nothing to take over.)
        VideoCodec::Av1 => assert!(rc.iter().all(|a| a.qp.is_some()), "{rc:?}"),
    }
    let from = run.aus.len();
    run.set_rate(2_000_000);
    run.queued = 0.0;
    run.scroll(30);
    let i = run.interval();
    let cbr = run.since(from);
    assert!(cbr.iter().all(|a| a.qp.is_some()), "{cbr:?}");
    for au in &cbr[..5] {
        assert!(
            au.bytes as f64 <= 2.0 * i,
            "{au:?}, an interval {i}: {cbr:?}"
        );
    }
    // Nor does the picture fall to a coarse QP for its first frames, as from a model that
    // learnt nothing since (at QP 51, 3 finer a frame).
    assert!(cbr[0].qp.unwrap() <= 36, "{cbr:?}");
}

/// Under constraint: a person scrolls the desktop's
/// text for 20 s on a link of 300 kbit/s, where its CBR codes every picture at QP 51. The native
/// rung goes to fewer pictures, 15 a second (none of its access units with new content closer
/// than the step's interval), then to a picture of half the size at 15, a new stream with its
/// `Config` and an IDR, whose QP is finer than the full picture's was at 15 a second; it never
/// steps back up while the link stays. On a link of 2.5 Mbit/s, under the bitrate rule, the full
/// picture comes back a step at a time and stays; and once the rate is over the rule (3 Mbit/s)
/// from the halved picture, the next picture is the full one again, every picture at once.
#[test]
fn under_constraint_fewer_pictures_then_a_smaller_one() {
    use salsa_encode::constraint::STEPS;
    let (mut run, _) = Run::new(300_000);
    let mut seen = vec![(0, STEPS[0])];
    let content_qp = |aus: &[Au]| {
        let qps: Vec<u8> = aus
            .iter()
            .filter(|a| !a.refine && !a.key)
            .filter_map(|a| a.qp)
            .collect();
        f64::from(qps.iter().map(|&q| u32::from(q)).sum::<u32>()) / qps.len().max(1) as f64
    };
    let mut at_step = vec![Vec::new(); STEPS.len()];
    for _ in 0..600 {
        let from = run.aus.len();
        run.scroll(1);
        let c = run.stream.rung(Rung::Native).unwrap().constraint();
        let step = STEPS.iter().position(|s| *s == c.step()).unwrap();
        if seen.last().unwrap().1 != c.step() {
            seen.push((run.at_ms(), c.step()));
        }
        at_step[step].extend_from_slice(run.since(from));
    }
    let steps: Vec<_> = seen.iter().map(|&(_, s)| s).collect();
    assert_eq!(steps, STEPS.to_vec(), "{seen:?}");
    // Fewer pictures: at 15 a second, access units with new content an interval apart.
    for (step, aus) in at_step.iter().enumerate().skip(1) {
        let interval = 1000 / u64::from(STEPS[step].fps.unwrap());
        let content: Vec<&Au> = aus.iter().filter(|a| !a.refine).collect();
        assert!(content.len() >= 10, "step {step}: {aus:?}");
        for pair in content.windows(2) {
            assert!(
                pair[1].at_ms - pair[0].at_ms >= interval,
                "step {step}: {pair:?}"
            );
        }
    }
    // A smaller picture: a new stream of 512 × 384, its first access unit an IDR.
    let halved_at = seen[2].0;
    let (at, w, h) = *run.configs.last().unwrap();
    assert_eq!((w, h), (512, 384), "{:?}", run.configs);
    assert!(at <= halved_at + 100, "{:?} {seen:?}", run.configs);
    let first = run.aus.iter().find(|a| a.at_ms >= at).unwrap();
    assert!(first.key, "{first:?}");
    let (full, half) = (content_qp(&at_step[1]), content_qp(&at_step[2][1..]));
    // How much finer: a quarter of the pixels is 12 QPs by the model's `2^(-QP / 6)`, which
    // OpenH264's bytes follow half of on this text, and libaom's less (text costs it nearly as
    // much at a coarse QP as at a middling one).
    let finer = match CODEC {
        VideoCodec::H264 => 6.0,
        VideoCodec::Av1 => 3.0,
    };
    assert!(
        half + finer <= full,
        "QP {full} at 15 a second, {half} halved: {:?}",
        at_step[2]
    );
    // The link lifts to 2.5 Mbit/s, under the rule: the halved picture's QP falls with the rate,
    // and the full picture comes back a step at a time, and stays.
    run.set_rate(2_500_000);
    let mut back = Vec::new();
    for _ in 0..450 {
        let before = run.stream.rung(Rung::Native).unwrap().constraint().step();
        run.scroll(1);
        let after = run.stream.rung(Rung::Native).unwrap().constraint().step();
        if after != before {
            back.push((run.at_ms(), after));
        }
    }
    let steps: Vec<_> = back.iter().map(|&(_, s)| s).collect();
    assert_eq!(steps, vec![STEPS[1], STEPS[0]], "{back:?}");
    assert_eq!(run.configs.last().unwrap().1, W, "{:?}", run.configs);
    // Slow again, to the halved picture; then over the rule: the full picture again, every
    // picture at once.
    run.set_rate(300_000);
    for _ in 0..600 {
        run.scroll(1);
        if run
            .stream
            .rung(Rung::Native)
            .unwrap()
            .constraint()
            .step()
            .halved
        {
            break;
        }
    }
    assert_eq!(run.configs.last().unwrap().1, 512, "{:?}", run.configs);
    let configs = run.configs.len();
    run.set_rate(4_000_000);
    let from = run.aus.len();
    run.scroll(10);
    assert_eq!(run.configs.len(), configs + 1, "{:?}", run.configs);
    assert_eq!(run.configs[configs].1, W);
    assert!(run.since(from)[0].key, "{:?}", run.since(from));
    let c = run.stream.rung(Rung::Native).unwrap().constraint();
    assert_eq!(c.step(), STEPS[0]);
    assert!(run.since(from).len() >= 10, "{:?}", run.since(from));
}

/// An encoder made on a slow link takes a faster one:
/// a desktop's new geometry while the edge's rate is 300 kbit/s makes its encoder at that rate,
/// and OpenH264 refused any bitrate over the one it was made with (its spatial layer's own
/// maximum, which the vendored `set_bitrate` didn't raise), so `salsa encode` failed when the link
/// grew to 2.9 Mbit/s. A picture halved under constraint is always made so.
#[test]
fn an_encoder_made_on_a_slow_link_takes_a_faster_one() {
    let (mut run, _) = Run::new(300_000);
    let (fd, file) = memfd(W, H);
    file.write_all_at(&desktop(W, H, 0), 0).unwrap();
    run.stream.geometry(fd, W, H).unwrap();
    run.file = file;
    run.stream.picture(1, &whole(W, H)).unwrap();
    run.pump();
    run.scroll(10);
    run.set_rate(2_900_000);
    let from = run.aus.len();
    run.scroll(10);
    assert_eq!(
        run.stream.rung(Rung::Native).unwrap().bitrate(),
        Some(2_900_000)
    );
    assert!(run.since(from).len() >= 10, "{:?}", run.since(from));
}
