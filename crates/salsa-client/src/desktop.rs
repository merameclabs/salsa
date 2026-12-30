//! The screens the client offers itself, with no VNC server on the
//! computer: what [`crate::rfb`] serves.
//!
//! - **`builtin`:** this computer's own screen, keyboard and mouse. Windows alone
//!   ([`crate::windows`]): its primary monitor, read with GDI.
//! - **`test-pattern`:** a picture of its own, on any system, for checks: a gradient, a box where
//!   the pointer is, and a block for each key pressed. It prints what Windows would be sent for
//!   each key and button it gets ([`crate::input`]'s rules), so a check can see the input arrive.

use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::input::{Keyboard, Mouse, Sent, mouse_changes};

/// `--vnc builtin`: this computer's own screen.
pub const BUILTIN: &str = "builtin";
/// `--vnc test-pattern`: the checks' screen.
pub const TEST_PATTERN: &str = "test-pattern";

/// A picture of the screen: `width × height` pixels, row by row, each `0x00RRGGBB`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u32>,
}

impl Frame {
    /// Makes it `width × height`, its pixels kept only when the size is unchanged.
    pub fn resize(&mut self, width: u16, height: u16) {
        if (self.width, self.height) != (width, height) {
            self.width = width;
            self.height = height;
            self.pixels.clear();
        }
        self.pixels
            .resize(usize::from(width) * usize::from(height), 0);
    }
}

/// A screen with its keyboard and pointer.
pub trait Screen: Send {
    /// The screen as it is now, into `frame`, which takes its size.
    fn capture(&mut self, frame: &mut Frame) -> io::Result<()>;
    /// An X keysym pressed or released.
    fn key(&mut self, keysym: u32, down: bool);
    /// The pointer at `x`, `y` with RFB's button mask.
    fn pointer(&mut self, mask: u8, x: u16, y: u16);
}

/// The screen a `--vnc` word names, or why it can't be had here.
pub fn open(name: &str) -> Result<Box<dyn Screen>, String> {
    match name {
        TEST_PATTERN => Ok(Box::new(TestPattern::default())),
        BUILTIN => builtin(),
        other => Err(format!("{other} isn't a screen of the client's own")),
    }
}

#[cfg(windows)]
fn builtin() -> Result<Box<dyn Screen>, String> {
    // The service's client has no screen in its own session: its helper has.
    if let Some(helper) = crate::winservice::helper() {
        return Ok(Box::new(helper.screen()));
    }
    crate::windows::OwnScreen::new()
        .map(|s| Box::new(s) as Box<dyn Screen>)
        .map_err(|e| format!("this computer's screen can't be captured: {e}"))
}

/// Why `builtin` can't be had on this system.
#[cfg(not(windows))]
const NOT_HERE: &str = "the client offers its own screen on Windows alone: here, give --vnc \
                        HOST:PORT, a VNC server on this computer";

#[cfg(not(windows))]
fn builtin() -> Result<Box<dyn Screen>, String> {
    Err(NOT_HERE.to_owned())
}

/// What `--vnc` may be on this system, for a word it can't take.
#[cfg(windows)]
pub const VNC_HINT: &str = "give HOST:PORT, or builtin";
#[cfg(not(windows))]
pub const VNC_HINT: &str = "give HOST:PORT, a VNC server on this computer";

/// Whether `--vnc` names one of the client's own screens rather than a VNC server.
pub fn is_own(vnc: &str) -> bool {
    vnc == BUILTIN || vnc == TEST_PATTERN
}

/// Whether the screen of its own that `vnc` names can be offered on this system (`builtin` on
/// Windows alone), before anything is enrolled or saved: else every session would be a dead end.
pub fn available(vnc: &str) -> Result<(), String> {
    #[cfg(not(windows))]
    if vnc == BUILTIN {
        return Err(NOT_HERE.to_owned());
    }
    if is_own(vnc) {
        Ok(())
    } else {
        Err(format!("{vnc} isn't a screen of the client's own"))
    }
}

/// What a picture says over itself while the screen can't be read, so that nobody (an agent, or
/// who watches) takes it for the screen: that Windows shows something else, and where to answer it.
/// A bitmap (a PBM, a bit a pixel, 1 for the letters), since the client has no font of its own.
const NOTICE: &[u8] = include_bytes!("unread-notice.pbm");
const NOTICE_WIDTH: usize = 600;
const NOTICE_HEIGHT: usize = 96;

/// How long the screen can't be read before the picture says so: Windows fails a read now and then
/// as it changes desktops.
const NOTICE_AFTER: Duration = Duration::from_secs(1);

/// Draws [`NOTICE`] over the middle of `frame`, or nothing over one too small for it.
fn notice(frame: &mut Frame) {
    let (width, height) = (usize::from(frame.width), usize::from(frame.height));
    if width < NOTICE_WIDTH || height < NOTICE_HEIGHT {
        return;
    }
    let bits = &NOTICE[NOTICE.len() - NOTICE_WIDTH / 8 * NOTICE_HEIGHT..];
    let (left, top) = ((width - NOTICE_WIDTH) / 2, (height - NOTICE_HEIGHT) / 2);
    for y in 0..NOTICE_HEIGHT {
        for x in 0..NOTICE_WIDTH {
            let edge = x < 2 || y < 2 || x >= NOTICE_WIDTH - 2 || y >= NOTICE_HEIGHT - 2;
            let at = y * NOTICE_WIDTH + x;
            let letter = bits[at / 8] >> (7 - at % 8) & 1 == 1;
            frame.pixels[(top + y) * width + left + x] =
                if edge || letter { 0xff_ffff } else { 0x28_2828 };
        }
    }
}

/// The picture that stands while a screen can't be read (Windows' secure desktop, while it is
/// locked), for every session of the process: a session that was open when it stopped leaves its
/// last picture here, and one opened meanwhile starts from it, or from a black screen of the
/// monitor's size when none was open. Nothing is held once the screen is read again.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub struct Held(Mutex<Option<Frame>>);

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl Held {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// The screen was read: what was held is stale.
    pub fn read(&self) {
        if let Ok(mut held) = self.0.lock() {
            held.take();
        }
    }

    /// The screen can't be read, and `last` is a session's last picture of it: kept, unless an
    /// earlier one is (from the same lock, nearer its start).
    pub fn hold(&self, last: &Frame) {
        if let Ok(mut held) = self.0.lock()
            && held.is_none()
            && last.width > 0
        {
            *held = Some(last.clone());
        }
    }

    /// The picture a session opened while the screen can't be read starts from: the one held,
    /// else black at `size`, the monitor's (None when that isn't known either).
    pub fn stand_in(&self, size: Option<(u16, u16)>) -> Option<Frame> {
        if let Some(frame) = self.0.lock().ok().and_then(|held| held.clone()) {
            return Some(frame);
        }
        let (width, height) = size.filter(|(w, h)| *w > 0 && *h > 0)?;
        let mut frame = Frame::default();
        frame.resize(width, height);
        Some(frame)
    }
}

/// A screen that can stop being readable for a while (Windows' secure desktop): what a session of
/// it is offered meanwhile. A session that has a picture keeps it, and leaves it in the [`Held`];
/// a session with none yet (its first capture, whatever the screen's earlier sessions had) starts
/// from the held picture, or black at the monitor's size. Either says over itself that it isn't the
/// screen ([`notice`]).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
#[derive(Debug, Default)]
pub struct Steady {
    size: (u16, u16),
    warned: bool,
    /// Since when it can't be read, and whether the picture says so yet.
    unread: Option<(Instant, bool)>,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl Steady {
    /// The size of the picture last offered: (0, 0) before the first.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Into `frame`, a session's own (empty before its first capture): the screen as `read` writes
    /// it there, else the picture that stands. `read` leaves `frame` as it was when it fails;
    /// `monitor` is the monitor's size, when the system says.
    pub fn capture(
        &mut self,
        held: &Held,
        frame: &mut Frame,
        read: impl FnOnce(&mut Frame) -> io::Result<()>,
        monitor: impl FnOnce() -> Option<(u16, u16)>,
    ) -> io::Result<()> {
        let e = match read(frame) {
            Ok(()) if frame.width > 0 && frame.height > 0 => {
                held.read();
                self.warned = false;
                self.unread = None;
                self.size = (frame.width, frame.height);
                return Ok(());
            }
            Ok(()) => io::Error::other(format!("a screen of {} × {}", frame.width, frame.height)),
            Err(e) => e,
        };
        if frame.width > 0 && frame.height > 0 {
            // This session's last picture stands, for the sessions opened meanwhile too.
            held.hold(frame);
            let (since, said) = self.unread.get_or_insert((Instant::now(), false));
            if !*said && since.elapsed() >= NOTICE_AFTER {
                *said = true;
                notice(frame);
            }
            if !self.warned {
                eprintln!(
                    "salsa-client: the screen can't be read now ({e}); the last picture stands"
                );
                self.warned = true;
            }
            return Ok(());
        }
        // A session opened while it can't be read: the picture a session left, or black.
        let known = Some(self.size).filter(|(w, h)| *w > 0 && *h > 0);
        let Some(mut stand_in) = held.stand_in(monitor().or(known)) else {
            return Err(e);
        };
        if !self.warned {
            eprintln!(
                "salsa-client: the screen can't be read now ({e}); offering {}",
                if stand_in.pixels.iter().all(|p| *p == 0) {
                    "a black picture until it can"
                } else {
                    "the last picture until it can"
                }
            );
            self.warned = true;
        }
        notice(&mut stand_in);
        self.unread = Some((Instant::now(), true));
        self.size = (stand_in.width, stand_in.height);
        *frame = stand_in;
        Ok(())
    }
}

/// The checks' screen.
#[derive(Debug, Default)]
pub struct TestPattern {
    pointer: (u16, u16),
    buttons: u8,
    typed: Vec<u32>,
    keyboard: Keyboard,
}

impl TestPattern {
    pub const WIDTH: u16 = 640;
    pub const HEIGHT: u16 = 480;
    const BLOCK: usize = 8;
}

impl Screen for TestPattern {
    fn capture(&mut self, frame: &mut Frame) -> io::Result<()> {
        let (w, h) = (usize::from(Self::WIDTH), usize::from(Self::HEIGHT));
        frame.resize(Self::WIDTH, Self::HEIGHT);
        for y in 0..h {
            for x in 0..w {
                let (r, g) = ((x * 255 / w) as u32, (y * 255 / h) as u32);
                frame.pixels[y * w + x] = r << 16 | g << 8 | 0x40;
            }
        }
        // A block for each key pressed, along the bottom, coloured by its keysym.
        let per_row = w / Self::BLOCK;
        for (i, keysym) in self.typed.iter().enumerate() {
            let (bx, by) = (
                i % per_row * Self::BLOCK,
                h - (1 + i / per_row % 8) * Self::BLOCK,
            );
            let colour = keysym.wrapping_mul(0x9e37_79b9) & 0x00ff_ffff | 0x80_8080;
            for y in by..by + Self::BLOCK - 1 {
                frame.pixels[y * w + bx..y * w + bx + Self::BLOCK - 1].fill(colour);
            }
        }
        // The pointer: a box, black while a button is held.
        let (px, py) = (usize::from(self.pointer.0), usize::from(self.pointer.1));
        let colour = if self.buttons & 7 == 0 {
            0x00ff_ffff
        } else {
            0
        };
        for y in py..(py + 12).min(h) {
            for x in px..(px + 12).min(w) {
                frame.pixels[y * w + x] = colour;
            }
        }
        Ok(())
    }

    fn key(&mut self, keysym: u32, down: bool) {
        // What Windows would be sent, by the same rules.
        let what = if down { "down" } else { "up" };
        match self.keyboard.event(keysym, down) {
            Some(Sent::Unicode(units)) if down => {
                println!(
                    "salsa-client: test pattern: typed {:?}",
                    String::from_utf16_lossy(&units)
                );
            }
            Some(Sent::Vk(vk)) => {
                println!("salsa-client: test pattern: key {vk:#04x} {what}");
            }
            Some(Sent::Unicode(_)) => {}
            None => println!("salsa-client: test pattern: keysym {keysym:#x} {what}: no key"),
        }
        if down {
            self.typed.push(keysym);
        }
    }

    fn pointer(&mut self, mask: u8, x: u16, y: u16) {
        for change in mouse_changes(self.buttons, mask) {
            match change {
                Mouse::Button { button, down } => println!(
                    "salsa-client: test pattern: {button:?} {} at {x},{y}",
                    if down { "down" } else { "up" }
                ),
                Mouse::Wheel { horizontal, delta } => println!(
                    "salsa-client: test pattern: wheel {} {delta} at {x},{y}",
                    if horizontal {
                        "across"
                    } else {
                        "down the page"
                    }
                ),
            }
        }
        self.buttons = mask;
        self.pointer = (x.min(Self::WIDTH - 1), y.min(Self::HEIGHT - 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_opened_while_the_screen_cant_be_read_gets_a_picture() {
        let held = Held::new();
        // No session was open: black, at the monitor's size; nothing when that isn't known.
        assert_eq!(
            held.stand_in(Some((2, 1))),
            Some(Frame {
                width: 2,
                height: 1,
                pixels: vec![0, 0]
            })
        );
        assert_eq!(held.stand_in(None), None);
        assert_eq!(held.stand_in(Some((0, 0))), None);
        // A session's last picture stands for the next, whichever sessions hold theirs after it.
        let first = Frame {
            width: 1,
            height: 1,
            pixels: vec![0x12_3456],
        };
        held.hold(&first);
        held.hold(&Frame {
            width: 1,
            height: 1,
            pixels: vec![0xff_ffff],
        });
        assert_eq!(held.stand_in(Some((2, 1))), Some(first.clone()));
        // Read again: nothing held.
        held.read();
        assert_eq!(held.stand_in(None), None);
        held.hold(&Frame::default());
        assert_eq!(held.stand_in(None), None);
    }

    #[test]
    fn a_picture_says_that_it_isnt_the_screen() {
        assert_eq!(
            &NOTICE[..NOTICE.len() - NOTICE_WIDTH / 8 * NOTICE_HEIGHT],
            format!("P4\n{NOTICE_WIDTH} {NOTICE_HEIGHT}\n").as_bytes()
        );
        let held = Held::new();
        let screen = |colour| Frame {
            width: 800,
            height: 600,
            pixels: vec![colour; 800 * 600],
        };
        let read = |frame: &mut Frame| {
            *frame = screen(0x12_3456);
            Ok(())
        };
        let fail = |_: &mut Frame| Err(io::Error::other("the secure desktop"));
        let middle = |frame: &Frame| frame.pixels[300 * 800 + 105];
        let (mut steady, mut frame) = (Steady::default(), Frame::default());
        steady.capture(&held, &mut frame, read, || None).unwrap();
        // A read that fails once changes nothing.
        steady.capture(&held, &mut frame, fail, || None).unwrap();
        assert_eq!(frame, screen(0x12_3456));
        // One that goes on does, once it has for a while; the rest of the picture stays.
        steady.unread = Some((Instant::now() - NOTICE_AFTER, false));
        steady.capture(&held, &mut frame, fail, || None).unwrap();
        assert_eq!(middle(&frame), 0x28_2828);
        assert_eq!(
            (frame.pixels[0], frame.pixels[300 * 800]),
            (0x12_3456, 0x12_3456)
        );
        // A session opened meanwhile says so from its first picture.
        let mut late = Frame::default();
        let mut second = Steady::default();
        second.capture(&held, &mut late, fail, || None).unwrap();
        assert_eq!(late, frame);
        // Read again, the screen is as it is.
        steady.capture(&held, &mut frame, read, || None).unwrap();
        assert_eq!(frame, screen(0x12_3456));
    }
}
