//! The controller's input as RDP fast-path events.
//!
//! - **The pointer:** (x, y) clamped to the output; a move when the position differs from the
//!   last one sent; each button whose state changed, at that position (left `PTRFLAGS_BUTTON1`,
//!   right `BUTTON2`, middle `BUTTON3`, with `PTRFLAGS_DOWN` on a press); a wheel notch is 120
//!   units, up and down on `PTRFLAGS_WHEEL`, right and left on `PTRFLAGS_HWHEEL`.
//! - **Keys:** a set-1 scancode's low byte, with `KBDFLAGS_EXTENDED` for 0xE0xx and
//!   `KBDFLAGS_RELEASE` for a release. A repeat is another make code: RDP has no repeat flag.
//! - **Releases:** every held key, newest first, then every held button.
//! - **Pointer lock** (`PointerInput.relative`): for a host that takes relative mouse events, the
//!   motion as one (MS-RDPBCGR 2.2.8.1.2.2.7) and each button whose state changed as one with no
//!   motion; a wheel notch as without the lock. The position isn't sent, and the next one without
//!   the lock is, even if it is the last one sent. Any other host gets the position, as without it.

use ironrdp_pdu::input::fast_path::{FastPathInput, FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::input::mouse::{MousePdu, PointerFlags};
use ironrdp_pdu::input::mouse_rel::{MouseRelPdu, PointerRelFlags};
use salsa_ipc::{PointerInput, WheelStep};
use salsa_proto::input::buttons;

/// One wheel notch.
pub const NOTCH: i16 = 120;

/// The buttons, as SWP's bits and RDP's flags.
const BUTTONS: [(u8, PointerFlags); 3] = [
    (buttons::LEFT, PointerFlags::LEFT_BUTTON),
    (buttons::RIGHT, PointerFlags::RIGHT_BUTTON),
    (buttons::MIDDLE, PointerFlags::MIDDLE_BUTTON_OR_WHEEL),
];

/// The buttons, as SWP's bits and RDP's relative flags.
const REL_BUTTONS: [(u8, PointerRelFlags); 3] = [
    (buttons::LEFT, PointerRelFlags::BUTTON1),
    (buttons::RIGHT, PointerRelFlags::BUTTON2),
    (buttons::MIDDLE, PointerRelFlags::BUTTON3),
];

/// What the controller holds, and where the pointer is.
#[derive(Debug)]
pub struct Input {
    width: u16,
    height: u16,
    /// The last position sent: none before the first, and after relative motion.
    at: Option<(u16, u16)>,
    /// The host takes relative mouse events.
    relative: bool,
    buttons: u8,
    /// Scancodes pressed and not released, oldest first.
    keys: Vec<u16>,
}

impl Input {
    /// Input for an output of `width` × `height`.
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            at: None,
            relative: false,
            buttons: 0,
            keys: Vec::new(),
        }
    }

    /// Input for a host that takes relative mouse events, or doesn't.
    pub fn with_relative(mut self, relative: bool) -> Self {
        self.relative = relative;
        self
    }

    /// Whether the host takes relative mouse events (it may change at a reactivation).
    pub fn set_relative(&mut self, relative: bool) {
        self.relative = relative;
    }

    /// The output's size changed (a `Layout`).
    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width.max(1);
        self.height = height.max(1);
    }

    fn mouse(flags: PointerFlags, units: i16, (x, y): (u16, u16)) -> FastPathInputEvent {
        FastPathInputEvent::MouseEvent(MousePdu {
            flags,
            number_of_wheel_rotation_units: units,
            x_position: x,
            y_position: y,
        })
    }

    /// The events for one `Pointer`.
    pub fn pointer(&mut self, p: PointerInput) -> Vec<FastPathInputEvent> {
        let at = (p.x.min(self.width - 1), p.y.min(self.height - 1));
        if let Some(motion) = p.relative.filter(|_| self.relative) {
            return self.relative(p, motion, at);
        }
        let mut events = Vec::new();
        if self.at != Some(at) {
            events.push(Self::mouse(PointerFlags::MOVE, 0, at));
            self.at = Some(at);
        }
        let held = p.buttons & buttons::ALL;
        for (bit, flag) in BUTTONS {
            if (held ^ self.buttons) & bit != 0 {
                let down = held & bit != 0;
                let flags = if down {
                    flag | PointerFlags::DOWN
                } else {
                    flag
                };
                events.push(Self::mouse(flags, 0, at));
            }
        }
        self.buttons = held;
        events.extend(p.wheel.map(|wheel| Self::wheel(wheel, at)));
        events
    }

    fn wheel(wheel: WheelStep, at: (u16, u16)) -> FastPathInputEvent {
        let (flag, units) = match wheel {
            WheelStep::Up => (PointerFlags::VERTICAL_WHEEL, NOTCH),
            WheelStep::Down => (PointerFlags::VERTICAL_WHEEL, -NOTCH),
            WheelStep::Right => (PointerFlags::HORIZONTAL_WHEEL, NOTCH),
            WheelStep::Left => (PointerFlags::HORIZONTAL_WHEEL, -NOTCH),
        };
        Self::mouse(flag, units, at)
    }

    /// A locked pointer's `Pointer`, for a host that takes relative mouse events: the motion, then
    /// each button whose state changed, then a wheel notch at the page's position.
    fn relative(
        &mut self,
        p: PointerInput,
        (dx, dy): (i16, i16),
        at: (u16, u16),
    ) -> Vec<FastPathInputEvent> {
        let rel = |flags, x_delta, y_delta| {
            FastPathInputEvent::MouseEventRel(MouseRelPdu {
                flags,
                x_delta,
                y_delta,
            })
        };
        let mut events = Vec::new();
        if (dx, dy) != (0, 0) {
            events.push(rel(PointerRelFlags::MOVE, dx, dy));
            // The host's pointer is wherever the motion took it.
            self.at = None;
        }
        let held = p.buttons & buttons::ALL;
        for (bit, flag) in REL_BUTTONS {
            if (held ^ self.buttons) & bit != 0 {
                let down = held & bit != 0;
                events.push(rel(
                    if down {
                        flag | PointerRelFlags::DOWN
                    } else {
                        flag
                    },
                    0,
                    0,
                ));
            }
        }
        self.buttons = held;
        events.extend(p.wheel.map(|wheel| Self::wheel(wheel, at)));
        events
    }

    /// The event for one `Scancode`.
    pub fn scancode(&mut self, code: u16, down: bool) -> FastPathInputEvent {
        if down {
            if !self.keys.contains(&code) {
                self.keys.push(code);
            }
        } else {
            self.keys.retain(|&k| k != code);
        }
        key_event(code, down)
    }

    /// Whether `code` is down at the server: pressed here and not released.
    pub fn holds(&self, code: u16) -> bool {
        self.keys.contains(&code)
    }

    /// Releases every held key, newest first, then every held button at the last position, and
    /// forgets them.
    pub fn release(&mut self) -> Vec<FastPathInputEvent> {
        let mut events: Vec<FastPathInputEvent> = self
            .keys
            .drain(..)
            .rev()
            .map(|code| key_event(code, false))
            .collect();
        let at = self.at.unwrap_or((0, 0));
        for (bit, flag) in BUTTONS {
            if self.buttons & bit != 0 {
                events.push(Self::mouse(flag, 0, at));
            }
        }
        self.buttons = 0;
        events
    }
}

/// A key's fast-path event: its low byte, extended for 0xE0xx.
pub fn key_event(code: u16, down: bool) -> FastPathInputEvent {
    let mut flags = KeyboardFlags::empty();
    if code >> 8 == 0xE0 {
        flags |= KeyboardFlags::EXTENDED;
    }
    if !down {
        flags |= KeyboardFlags::RELEASE;
    }
    FastPathInputEvent::KeyboardEvent(flags, (code & 0xFF) as u8)
}

/// The fast-path input PDUs for `events`, at most `FastPathInput::MAX_EVENTS` in each.
pub fn encode(events: &[FastPathInputEvent]) -> Vec<Vec<u8>> {
    events
        .chunks(FastPathInput::MAX_EVENTS)
        .filter_map(|chunk| {
            let pdu = FastPathInput::new(chunk.to_vec()).ok()?;
            ironrdp_core::encode_vec(&pdu).ok()
        })
        .collect()
}
