//! `Stream` runs on any backend. A scripted backend stands in for OpenH264 (and
//! for the GPU broker's), and the stream's decisions are checked against what it was asked: the
//! `Config` and the first IDR, holds, levels, a key frame, refinement (and the picture told when it
//! ends, or none when the picture needs none), and the QP floor's rebuild.

use std::cell::RefCell;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::rc::Rc;
use std::time::Duration;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use nix::sys::memfd::{MFdFlags, memfd_create};
use salsa_encode::backend::{AccessUnit, Backend, Picture, Settings};
use salsa_encode::picture::{Geometry, Memfd};
use salsa_encode::stream::{
    INPUT_WINDOW, OUTPUT_PACE, PICTURES_WINDOW, REFINE_AFTER, Stream, StreamError,
};
use salsa_ipc::encode::{FromEncode, Level, MAX_ACCESS_UNIT, Rung, VideoColor};
use salsa_ipc::picture::Rect;
use tokio::time::Instant;

/// What the scripted backend was asked, in order.
#[derive(Debug, Clone, PartialEq)]
enum Call {
    Picture(Rung, Geometry),
    Update(Rung, usize),
    Drop(Rung),
    /// A new encoder, with its settings.
    Encoder(Rung, Settings),
    Encode(Rung, bool),
    /// Refinement ended.
    Settled(Rung),
}

#[derive(Default)]
struct Script {
    calls: Vec<Call>,
    /// Access units are over the cap while the QP floor is below this.
    oversize_below: u8,
    /// Refinements' access units are this small.
    small: bool,
    /// The pictures say a refinement wouldn't sharpen them.
    sharp: bool,
}

#[derive(Clone, Default)]
struct Scripted(Rc<RefCell<Script>>);

struct ScriptedPicture {
    rung: Rung,
    geometry: Geometry,
    encoder: Option<Settings>,
    script: Scripted,
}

impl Scripted {
    fn take(&self) -> Vec<Call> {
        std::mem::take(&mut self.0.borrow_mut().calls)
    }

    fn call(&self, c: Call) {
        self.0.borrow_mut().calls.push(c);
    }
}

impl Backend for Scripted {
    type Picture = ScriptedPicture;

    fn color(&self) -> VideoColor {
        VideoColor::Bt601Limited
    }

    fn codec(&self) -> salsa_ipc::encode::VideoCodec {
        salsa_ipc::encode::VideoCodec::H264
    }

    fn picture(&mut self, rung: Rung, geometry: Geometry) -> Result<ScriptedPicture, StreamError> {
        self.call(Call::Picture(rung, geometry));
        Ok(ScriptedPicture {
            rung,
            geometry,
            encoder: None,
            script: self.clone(),
        })
    }

    fn encoder(&self) -> serde_json::Value {
        serde_json::json!({"kind": "test"})
    }
}

/// An SPS of the High profile (`avc1.640028`), a PPS and an IDR slice.
const IDR: [u8; 18] = [
    0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 1, 0x65,
];

impl Picture for ScriptedPicture {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    fn update(&mut self, _memfd: &Memfd, damage: &[Rect]) -> Result<(), StreamError> {
        self.script.call(Call::Update(self.rung, damage.len()));
        Ok(())
    }

    fn has_encoder(&self) -> bool {
        self.encoder.is_some()
    }

    fn drop_encoder(&mut self) {
        self.script.call(Call::Drop(self.rung));
        self.encoder = None;
    }

    fn encode(
        &mut self,
        settings: &Settings,
        _at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError> {
        let new = self.encoder.is_none();
        if new {
            self.script.call(Call::Encoder(self.rung, *settings));
            self.encoder = Some(*settings);
        }
        self.script.call(Call::Encode(self.rung, key));
        let s = self.script.0.borrow();
        let key = key || new;
        let mut data = if key {
            IDR.to_vec()
        } else {
            vec![0, 0, 0, 1, 0x41, 0x9a]
        };
        if settings.qp_floor < s.oversize_below {
            data.resize(MAX_ACCESS_UNIT + 1, 0x55);
        } else if !s.small {
            data.resize(8192, 0x55);
        }
        Ok(Some(AccessUnit {
            codec: key.then(|| "avc1.640028".to_owned()),
            droppable: false,
            data,
            key,
            layer: 0,
            qp: None,
        }))
    }

    fn settled(&mut self) {
        self.script.call(Call::Settled(self.rung));
    }

    fn refining(&self) -> bool {
        !self.script.0.borrow().sharp
    }
}

fn memfd(w: u16, h: u16) -> OwnedFd {
    let fd = memfd_create("test", MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING).unwrap();
    let file = File::from(fd);
    file.set_len(u64::from(w) * u64::from(h) * 4).unwrap();
    file.write_all_at(&[7], 0).unwrap();
    fcntl(
        &file,
        FcntlArg::F_ADD_SEALS(
            SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL,
        ),
    )
    .unwrap();
    file.into()
}

/// A memfd of `w` × `h` painted with [`paint`], and a handle that paints it again.
fn painted(w: u16, h: u16, grey: impl Fn(u16, u16) -> u8) -> (OwnedFd, File) {
    let file = File::from(memfd(w, h));
    paint(&file, w, h, grey);
    (file.try_clone().unwrap().into(), file)
}

/// Paints every pixel of a `w` × `h` memfd the grey `grey(x, y)`.
fn paint(file: &File, w: u16, h: u16, grey: impl Fn(u16, u16) -> u8) {
    let rgba: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let v = grey(x, y);
            [v, v, v, 255]
        })
        .collect();
    file.write_all_at(&rgba, 0).unwrap();
}

/// Text: a stroke of ink two pixels wide in every six, on white.
fn text(x: u16, _y: u16) -> u8 {
    if x % 6 < 2 { 0 } else { 255 }
}

/// A video's frame: small steps everywhere.
fn film(x: u16, y: u16) -> u8 {
    ((u32::from(x) * 3 + u32::from(y) * 5) % 251) as u8
}

fn whole(w: u16, h: u16) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }]
}

/// The access units in `out`: (rung, frame, key, refine, size).
fn frames(out: &[FromEncode]) -> Vec<(Rung, u64, bool, bool, usize)> {
    out.iter()
        .filter_map(|m| match m {
            FromEncode::Frame {
                rung,
                frame,
                key,
                refine,
                data,
                ..
            } => Some((*rung, *frame, *key, *refine, data.len())),
            _ => None,
        })
        .collect()
}

#[test]
fn streams_run_on_any_backend() {
    let script = Scripted::default();
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let mut stream = Stream::new(script.clone(), t0);
    // A person is typing: the native rung sends every picture (its pacing has a test of its own).
    stream.input(t0);

    // A started native rung takes a picture of its fit at the Geometry, and the first Picture's
    // damage; its first access unit is an IDR after a Config, with the backend's colour.
    stream.start(Rung::Native, Level::Full).unwrap();
    assert_eq!(script.take(), [], "nothing before a Geometry");
    stream.geometry(memfd(64, 48), 64, 48).unwrap();
    let native = Geometry::fit(64, 48, Rung::Native.fit_box());
    assert_eq!(script.take(), [Call::Picture(Rung::Native, native)]);
    stream.picture(1, &whole(64, 48)).unwrap();
    let out = stream.pump(ms(0)).unwrap();
    match &out[0] {
        FromEncode::Config {
            rung: Rung::Native,
            codec,
            width: 64,
            height: 48,
            picture_width: 64,
            picture_height: 48,
            color: VideoColor::Bt601Limited,
        } => assert_eq!(codec, "avc1.640028"),
        other => panic!("expected the native rung's Config, got {other:?}"),
    }
    assert_eq!(frames(&out), [(Rung::Native, 1, true, false, 8192)]);
    let full = Settings {
        qp_floor: 0,
        bitrate: 1_000_000,
        max_fps: 30.0,
        layers: 1,
        qp: None,
    };
    assert_eq!(
        script.take(),
        [
            Call::Update(Rung::Native, 1),
            Call::Encoder(Rung::Native, full),
            Call::Encode(Rung::Native, false),
        ]
    );

    // Held: a picture is taken but not encoded, until the hold ends.
    stream.hold(Rung::Native, true);
    stream.picture(2, &whole(64, 48)).unwrap();
    assert!(stream.pump(ms(10)).unwrap().is_empty());
    assert_eq!(stream.deadline(), None);
    stream.hold(Rung::Native, false);
    let out = stream.pump(ms(20)).unwrap();
    assert_eq!(frames(&out), [(Rung::Native, 2, false, false, 8192)]);
    assert_eq!(
        script.take(),
        [
            Call::Update(Rung::Native, 1),
            Call::Encode(Rung::Native, false)
        ]
    );

    // A key frame asked for: the next access unit is an IDR from the same encoder, no Config.
    stream.keyframe(Rung::Native);
    let out = stream.pump(ms(30)).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(frames(&out), [(Rung::Native, 3, true, false, 8192)]);
    assert_eq!(script.take(), [Call::Encode(Rung::Native, true)]);

    // Refinement: the unchanged picture again, 100 ms after the last content, until three small
    // ones in a row.
    assert_eq!(stream.deadline(), Some(ms(30) + REFINE_AFTER));
    assert!(stream.pump(ms(60)).unwrap().is_empty());
    script.0.borrow_mut().small = true;
    let mut refined = 0;
    let mut now = ms(130);
    while let Some(due) = stream.deadline() {
        now = now.max(due);
        let out = stream.pump(now).unwrap();
        assert!(frames(&out).iter().all(|f| f.3 && !f.2), "{out:?}");
        refined += frames(&out).len();
    }
    assert_eq!(refined, 3, "three small refinements end it");
    assert_eq!(
        script.take(),
        [
            Call::Encode(Rung::Native, false),
            Call::Encode(Rung::Native, false),
            Call::Encode(Rung::Native, false),
            Call::Settled(Rung::Native),
        ],
        "the picture is told that refinement ended"
    );

    // A picture its access unit already shows as well as a refinement would: none follows, and
    // one under way stops.
    script.0.borrow_mut().sharp = true;
    stream.picture(3, &whole(64, 48)).unwrap();
    assert_eq!(frames(&stream.pump(ms(700)).unwrap()).len(), 1);
    assert_eq!(stream.deadline(), None, "no refinement is due");
    script.0.borrow_mut().sharp = false;
    stream.picture(4, &whole(64, 48)).unwrap();
    assert_eq!(frames(&stream.pump(ms(800)).unwrap()).len(), 1);
    assert_eq!(stream.deadline(), Some(ms(800) + REFINE_AFTER));
    let out = stream.pump(ms(900)).unwrap();
    assert!(frames(&out)[0].3, "a refinement: {out:?}");
    script.0.borrow_mut().sharp = true;
    assert_eq!(frames(&stream.pump(ms(933)).unwrap()).len(), 1);
    assert_eq!(stream.deadline(), None, "sharp now: refinement stopped");
    script.0.borrow_mut().sharp = false;
    script.take();
    script.0.borrow_mut().small = false;

    // The watch rung starts on the current picture: its own picture at its fit, the whole
    // surface's damage, a new encoder with three layers, a Config and an IDR.
    stream.start(Rung::Watch, Level::Full).unwrap();
    let watch = Geometry::fit(64, 48, Rung::Watch.fit_box());
    assert_eq!(
        script.take(),
        [
            Call::Picture(Rung::Watch, watch),
            Call::Update(Rung::Watch, 1)
        ]
    );
    let out = stream.pump(ms(1000)).unwrap();
    assert!(matches!(
        out[0],
        FromEncode::Config {
            rung: Rung::Watch,
            color: VideoColor::Bt601Limited,
            ..
        }
    ));
    let watch_full = Settings { layers: 3, ..full };
    assert_eq!(
        script.take(),
        [
            Call::Encoder(Rung::Watch, watch_full),
            Call::Encode(Rung::Watch, false)
        ]
    );
    // A level change drops its encoder: a new one at half the bitrate and 15 fps, whose first
    // access unit is an IDR, with no Config.
    stream.start(Rung::Watch, Level::HalfRate).unwrap();
    assert_eq!(script.take(), [Call::Drop(Rung::Watch)]);
    let out = stream.pump(ms(1100)).unwrap();
    assert_eq!(out.len(), 1, "no Config at a level change: {out:?}");
    assert!(frames(&out)[0].2, "an IDR");
    assert_eq!(
        script.take(),
        [
            Call::Encoder(
                Rung::Watch,
                Settings {
                    bitrate: 500_000,
                    max_fps: 15.0,
                    ..watch_full
                }
            ),
            Call::Encode(Rung::Watch, false)
        ]
    );
    stream.stop(Rung::Watch);

    // Over the cap: never sent. The encoder is rebuilt with the QP floor 8 higher, and the
    // picture encoded again as an IDR.
    script.0.borrow_mut().oversize_below = 8;
    stream.picture(9, &whole(64, 48)).unwrap();
    let out = stream.pump(ms(2000)).unwrap();
    let made = frames(&out);
    assert_eq!(made.len(), 1);
    assert!(made[0].2 && made[0].4 <= MAX_ACCESS_UNIT, "{made:?}");
    assert_eq!(
        script.take(),
        [
            Call::Update(Rung::Native, 1),
            Call::Encode(Rung::Native, false),
            Call::Drop(Rung::Native),
            Call::Encoder(
                Rung::Native,
                Settings {
                    qp_floor: 8,
                    ..full
                }
            ),
            Call::Encode(Rung::Native, true),
        ]
    );
    assert_eq!(stream.rung(Rung::Native).unwrap().qp_floor(), 8);
    // Each picture's updates are counted for the broker's upload_us.
    assert!(stream.uploads().len() >= 3);
    // A new Geometry: a new picture (the old one dropped first) and a new stream with a Config,
    // whose QP floor is 0 again.
    script.0.borrow_mut().oversize_below = 0;
    stream.geometry(memfd(32, 32), 32, 32).unwrap();
    assert_eq!(
        script.take(),
        [Call::Picture(
            Rung::Native,
            Geometry::fit(32, 32, Rung::Native.fit_box())
        )]
    );
    stream.picture(10, &whole(32, 32)).unwrap();
    let out = stream.pump(ms(3000)).unwrap();
    assert!(matches!(out[0], FromEncode::Config { width: 32, .. }));
    assert_eq!(stream.rung(Rung::Native).unwrap().qp_floor(), 0);
}

/// The native rung's text nobody is typing at goes at
/// most once per `OUTPUT_PACE` (the newest picture then), a change after a quiet spell at once,
/// and every picture within `INPUT_WINDOW` of a person's input.
#[test]
fn the_native_rung_paces_output_nobody_is_typing_at() {
    let script = Scripted::default();
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let pace = OUTPUT_PACE.as_millis() as u64;
    let mut stream = Stream::new(script.clone(), t0);
    stream.start(Rung::Native, Level::Full).unwrap();
    stream.geometry(painted(64, 48, text).0, 64, 48).unwrap();
    let sources = |out: &[FromEncode]| -> Vec<u64> {
        out.iter()
            .filter_map(|m| match m {
                FromEncode::Frame { source, .. } => Some(*source),
                _ => None,
            })
            .collect()
    };

    // The first picture at once; the next two within the pace wait for it, and go as one.
    stream.picture(1, &whole(64, 48)).unwrap();
    assert_eq!(sources(&stream.pump(ms(0)).unwrap()), [1]);
    stream.picture(2, &whole(64, 48)).unwrap();
    assert!(stream.pump(ms(10)).unwrap().is_empty(), "paced");
    stream.picture(3, &whole(64, 48)).unwrap();
    assert!(stream.pump(ms(20)).unwrap().is_empty(), "paced");
    assert_eq!(stream.deadline(), Some(ms(pace)));
    assert_eq!(
        sources(&stream.pump(ms(pace)).unwrap()),
        [3],
        "the newest picture"
    );

    // A change after a quiet spell goes at once.
    stream.picture(4, &whole(64, 48)).unwrap();
    assert_eq!(sources(&stream.pump(ms(1000)).unwrap()), [4]);
    stream.picture(5, &whole(64, 48)).unwrap();
    assert!(stream.pump(ms(1010)).unwrap().is_empty(), "paced");

    // Input: the waiting picture, and every one after it while the input is recent, at once.
    stream.input(ms(1020));
    assert_eq!(sources(&stream.pump(ms(1020)).unwrap()), [5]);
    for (source, at) in [(6, 1030), (7, 1040), (8, 1050)] {
        stream.picture(source, &whole(64, 48)).unwrap();
        assert_eq!(
            sources(&stream.pump(ms(at)).unwrap()),
            [source],
            "at {at} ms"
        );
    }

    // Once the input is older than the window when the next would go, paced again.
    let window = INPUT_WINDOW.as_millis() as u64;
    let (last, at) = (1020 + window, 1020 + window + 10);
    stream.picture(9, &whole(64, 48)).unwrap();
    assert_eq!(sources(&stream.pump(ms(last)).unwrap()), [9]);
    stream.picture(10, &whole(64, 48)).unwrap();
    assert!(stream.pump(ms(at)).unwrap().is_empty(), "paced");
    assert_eq!(stream.deadline(), Some(ms(last + pace)));

    // A refinement is never earlier than it was: 100 ms after the last content.
    assert_eq!(sources(&stream.pump(ms(last + pace)).unwrap()), [10]);
    assert_eq!(stream.deadline(), Some(ms(last + pace) + REFINE_AFTER));

    // A new geometry's first picture goes at once.
    stream.geometry(painted(32, 32, text).0, 32, 32).unwrap();
    stream.picture(11, &whole(32, 32)).unwrap();
    assert_eq!(sources(&stream.pump(ms(last + pace + 1)).unwrap()), [11]);
}

/// A viewer that shows its pictures late (`Pace`): a video's frames then go at least the
/// interval apart, each the newest picture; the interval narrows back as time passes, and at a
/// 30 a second stream's it is gone. A rung stopped and started again has none.
#[test]
fn the_native_rung_makes_fewer_pictures_for_a_late_viewer() {
    let script = Scripted::default();
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let mut stream = Stream::new(script.clone(), t0);
    stream.start(Rung::Native, Level::Full).unwrap();
    stream.geometry(painted(64, 48, film).0, 64, 48).unwrap();
    let mut source = 0;
    // A picture at `at`: the source of the access unit that went then, if one did.
    let mut send = |stream: &mut Stream<Scripted>, at: u64| -> Option<u64> {
        source += 1;
        stream.picture(source, &whole(64, 48)).unwrap();
        let out = stream.pump(ms(at)).unwrap();
        let sent = out.iter().find_map(|m| match m {
            FromEncode::Frame {
                source,
                refine: false,
                ..
            } => Some(*source),
            _ => None,
        });
        assert!(sent.is_none_or(|s| s == source), "the newest picture");
        sent
    };
    let late = |stream: &Stream<Scripted>, at: u64| {
        let pace = stream.rung(Rung::Native).unwrap().late_pace(ms(at));
        pace.map(|d| d.as_millis() as u64)
    };

    // A video at 100 pictures a second: every one goes.
    for at in (0..100).step_by(10) {
        assert!(
            send(&mut stream, at).is_some(),
            "a video's frame at {at} ms"
        );
    }
    // Its viewer is late: 50 ms between access units from now. The last went at 90 ms, so the
    // next goes at 140, with the newest picture, and the stream wakes for it.
    stream.pace(Rung::Native, 50, ms(100));
    assert_eq!(late(&stream, 100), Some(50));
    for at in [100, 110, 120, 130] {
        assert_eq!(send(&mut stream, at), None, "paced at {at} ms");
    }
    assert_eq!(stream.deadline(), Some(ms(140)));
    assert!(send(&mut stream, 140).is_some());
    // Over the next second the interval narrows from 50 ms to 45: 21 access units, where the
    // video drew 100 pictures.
    let sent = (150..=1140)
        .step_by(10)
        .filter(|&at| send(&mut stream, at).is_some())
        .count();
    assert!((20..=22).contains(&sent), "{sent} access units in a second");
    assert_eq!(late(&stream, 1100), Some(45));
    // After 3.9 s it is under a 30 a second stream's interval, and gone: every picture again.
    assert_eq!(late(&stream, 3900), Some(33));
    assert_eq!(late(&stream, 4000), None);
    for at in (5000..5100).step_by(10) {
        assert!(
            send(&mut stream, at).is_some(),
            "a video's frame at {at} ms"
        );
    }
    // A pace set again, and the rung stopped and started: it has none.
    stream.pace(Rung::Native, 100, ms(5100));
    assert_eq!(late(&stream, 5100), Some(100));
    stream.stop(Rung::Native);
    stream.pace(Rung::Native, 100, ms(5100));
    stream.start(Rung::Native, Level::Full).unwrap();
    assert_eq!(late(&stream, 5100), None);
}

/// Only text is paced. A video's frames go as the desktop
/// draws them with nobody at the keys, and so does text for `PICTURES_WINDOW` after one, text
/// that waits when one comes, and a change that is neither (a flat shape, a blank).
#[test]
fn the_native_rung_never_paces_moving_pictures() {
    let script = Scripted::default();
    let t0 = Instant::now();
    let ms = |n: u64| t0 + Duration::from_millis(n);
    let pace = OUTPUT_PACE.as_millis() as u64;
    let window = PICTURES_WINDOW.as_millis() as u64;
    let mut stream = Stream::new(script.clone(), t0);
    stream.start(Rung::Native, Level::Full).unwrap();
    let (fd, file) = painted(64, 48, film);
    stream.geometry(fd, 64, 48).unwrap();
    let mut source = 0;
    let mut send = |stream: &mut Stream<Scripted>, at: u64| -> (u64, bool) {
        source += 1;
        stream.picture(source, &whole(64, 48)).unwrap();
        let sent = stream.pump(ms(at)).unwrap().iter().any(
            |m| matches!(m, FromEncode::Frame { source: s, refine: false, .. } if *s == source),
        );
        (source, sent)
    };

    // A video at 100 pictures a second: every one goes.
    for at in (0..300).step_by(10) {
        assert!(send(&mut stream, at).1, "a video's frame at {at} ms");
    }
    // Text within the window of the video's last frame is one of its frames.
    paint(&file, 64, 48, text);
    assert!(send(&mut stream, 300).1, "text right after a video's frame");
    assert!(send(&mut stream, 310).1);
    // After it text is paced, and the frame that comes while it waits takes it along.
    let t = 290 + window + pace;
    assert!(send(&mut stream, t).1, "after a quiet spell");
    let (waits, sent) = send(&mut stream, t + 10);
    assert!(!sent, "text, paced");
    assert_eq!(stream.deadline(), Some(ms(t + pace)));
    paint(&file, 64, 48, film);
    let (frame, sent) = send(&mut stream, t + 20);
    assert!(sent && frame == waits + 1, "a video's frame, at once");
    // A change that is neither is never paced: a blank, or a flat shape that moves.
    let t = t + 20 + window + pace;
    paint(&file, 64, 48, |_, _| 255);
    for at in [t, t + 10, t + 20] {
        assert!(send(&mut stream, at).1, "a blank at {at} ms");
    }
    paint(&file, 64, 48, |x, _| if x < 32 { 30 } else { 220 });
    assert!(send(&mut stream, t + 30).1, "a flat shape");
    // Beside text that waits, it waits with it.
    paint(&file, 64, 48, text);
    assert!(!send(&mut stream, t + 40).1, "text, paced");
    paint(&file, 64, 48, |_, _| 255);
    assert!(
        !send(&mut stream, t + 50).1,
        "a blank beside text that waits"
    );
    assert_eq!(stream.deadline(), Some(ms(t + 30 + pace)));
    let out = stream.pump(ms(t + 30 + pace)).unwrap();
    assert!(
        matches!(out[..], [FromEncode::Frame { source: s, .. }] if s == source),
        "the newest picture: {out:?}"
    );
}
