//! A vnc desktop's first picture, as its target sent it.
//!
//! A session's first frame reaches the hub as the adapter translated it: the whole surface in
//! zstd-raw tiles. Its opener's own first picture is a key frame of that, which `salsa frame`
//! composes and `salsa encode` encodes first, and the page's decoder decodes: about 30 ms of the
//! gateway's and the browser's processors on a fast machine, and several times that on a slow one,
//! between the target's picture and the person seeing it.
//!
//! So the hub keeps that frame's tiles as they pass ([`FirstScreen`]), and sends them to the
//! opener as one `Screen` (README §6c) the moment the frame is whole: ahead of the stream's key
//! frame, which follows and draws over it as it would have drawn first, and ahead of the
//! stream's `VideoConfig` too where the encoder hasn't said it yet (it makes its encoder while
//! the target draws, and its `Config` came 10 to 18 ms after the first frame was whole): a
//! `Screen` has its surface's size, and the page needs no decoder for it.
//!
//! - **To whom:** the opener of a person's vnc session, over V, whose page takes `Screen`
//!   (`Hello.screen`) and whose link was a LAN's at its `Open` ([`Link::screen`]): the tiles are
//!   several times the key frame's bytes (67 kB against 16 kB for a 1280 × 800 desktop), which
//!   on a LAN cost nothing and on a far link would cost more than the encoder's time. Never
//!   once the key frame went, and not while a sign-in is undecided (a page takes no picture of a
//!   session it hasn't heard opened).
//! - **What:** the session's first epoch's first frame, when it is zstd-raw tiles alone, on its
//!   one surface, their areas the surface's, in at most [`MAX_SCREEN_BYTES`]. Anything else (a
//!   second `Epoch` first, a copy, a JPEG, a part of a payload, a frame that doesn't cover the
//!   surface) and nothing is sent: the key frame is the first picture, as before.
//! - **The edge reads the tiles' places and never their pixels,** as it reads every display
//!   message it relays ([`display_decodes`]).

use salsa_proto::display::CODEC_ZSTD_RAW;
use salsa_proto::video::{MAX_SCREEN_TILES, Screen, ScreenTile};

use super::*;

/// The most bytes of tiles a `Screen` carries: a few times a viewer's backpressure mark
/// ([`VIEWER_BACKPRESSURE_BYTES`]), which a LAN's connection takes at once. A larger desktop's
/// first frame (a 4K one's) would stand in the opener's queue when its key frame came, and
/// the key frame would wait for the next; its first picture is the key frame, as before.
pub(crate) const MAX_SCREEN_BYTES: usize = 256 * 1024;

/// The session's first frame, kept for its opener.
#[derive(Default)]
pub(super) enum FirstScreen {
    /// Nothing of the display stream has come.
    #[default]
    Before,
    /// The first epoch's messages come: its surface (id, width, height) once made, and the
    /// first frame's tiles so far.
    Collecting {
        surface: Option<(u16, u16, u16)>,
        tiles: Vec<ScreenTile>,
        data: Vec<u8>,
    },
    /// The frame is whole: its `Screen`, encoded, until it goes or the key frame does.
    Ready(Vec<u8>),
    /// Sent, or never to be.
    Over,
}

impl FirstScreen {
    /// Takes one display message of the session's stream, in order.
    fn message(&mut self, m: &DisplayMessage) {
        let next = match (std::mem::replace(self, Self::Over), m) {
            (Self::Before, DisplayMessage::Epoch { .. }) => Self::Collecting {
                surface: None,
                tiles: Vec::new(),
                data: Vec::new(),
            },
            (
                Self::Collecting {
                    surface: None,
                    tiles,
                    data,
                },
                DisplayMessage::CreateSurface {
                    surface,
                    width,
                    height,
                },
            ) => Self::Collecting {
                surface: Some((*surface, *width, *height)),
                tiles,
                data,
            },
            (collecting @ Self::Collecting { .. }, DisplayMessage::FrameBegin { .. }) => collecting,
            (
                Self::Collecting {
                    surface: Some(surface),
                    mut tiles,
                    mut data,
                },
                DisplayMessage::Codec(c),
            ) if c.codec == CODEC_ZSTD_RAW
                && c.surface == surface.0
                && tiles.len() < MAX_SCREEN_TILES
                && data.len() + c.payload.len() <= MAX_SCREEN_BYTES =>
            {
                tiles.push(ScreenTile {
                    x: c.x,
                    y: c.y,
                    width: c.width,
                    height: c.height,
                    bytes: c.payload.len() as u32,
                });
                data.extend_from_slice(&c.payload);
                Self::Collecting {
                    surface: Some(surface),
                    tiles,
                    data,
                }
            }
            (
                Self::Collecting {
                    surface: Some((_, width, height)),
                    tiles,
                    data,
                },
                DisplayMessage::FrameEnd { .. },
            ) => {
                let area = |w: u16, h: u16| u64::from(w) * u64::from(h);
                let covered: u64 = tiles.iter().map(|t| area(t.width, t.height)).sum();
                let screen = Screen {
                    width,
                    height,
                    tiles,
                    data,
                };
                if covered == area(width, height) && screen.valid() {
                    Self::Ready(VideoMessage::Screen(screen).encode())
                } else {
                    Self::Over
                }
            }
            (ready @ Self::Ready(_), _) => ready,
            _ => Self::Over,
        };
        *self = next;
    }

    /// Whether the frame is still to come, or its tiles do.
    fn collecting(&self) -> bool {
        matches!(self, Self::Before | Self::Collecting { .. })
    }
}

impl HubTask {
    /// Whether `slot` may be sent the first picture as it is, now: the opener's, over V on the
    /// native rung, whose page takes it on a LAN and has heard the session opened, before any
    /// key frame went to it.
    fn takes_screen(&self, slot: &Slot) -> bool {
        (slot.conn.as_ref()).is_some_and(|(_, link)| link.screen)
            && self.signin.is_none()
            && !slot.held
            && slot.awaits_key
            && !slot.keyed
            && slot.owes_still.is_none()
            && self.rung_of(slot) == Some(Rung::Native)
    }

    /// A batch of the display stream, before it is routed: the first frame's tiles are kept
    /// while a slot may yet take them, and the `Screen` goes once the frame is whole.
    pub(super) async fn first_screen(&mut self, batch: &[DisplayOut]) {
        if !self.first.collecting() {
            return;
        }
        // A person's vnc desktop, whose opener's page takes a `Screen` on its link.
        let wanted = self.desktop
            && !self.hub.rdp
            && self.agent.is_none()
            && (self.slots.values()).any(|s| s.conn.as_ref().is_some_and(|(_, l)| l.screen));
        if !wanted {
            self.first = FirstScreen::Over;
            return;
        }
        for m in batch.iter().filter(|m| m.channel == DISPLAY) {
            match DisplayMessage::decode(&m.message) {
                Ok(m) => self.first.message(&m),
                Err(_) => self.first = FirstScreen::Over,
            }
        }
        self.send_first_screen().await;
    }

    /// Sends the first picture to the slot that may take it, if it is whole: at the frame's
    /// end, and at the stream's `Config` if no slot could take it before.
    pub(super) async fn send_first_screen(&mut self) {
        let FirstScreen::Ready(screen) = &self.first else {
            return;
        };
        let Some(id) = (self.slots.iter())
            .find(|(_, s)| self.takes_screen(s))
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        let screen = screen.clone();
        self.first = FirstScreen::Over;
        tracing::debug!(viewer = %id, bytes = screen.len(), "the first picture goes as it is");
        self.send_desktop(&id, vec![(VIDEO, screen)]).await;
    }

    /// The native rung's key frame went, or its stream began again: the first picture is its.
    pub(super) fn first_screen_over(&mut self) {
        self.first = FirstScreen::Over;
    }
}
