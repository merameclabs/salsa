//! Offering the picture to `salsa encode`: one sealed memfd per geometry,
//! written with `pwrite` (it is never mapped), and one picture in flight at a time. A new
//! geometry's `Geometry` goes as soon as its surface is made, before the target has drawn it, so
//! that `salsa encode` makes its encoder meanwhile;
//! the picture follows at the epoch's first `FrameEnd`, whole.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;

use nix::fcntl::{FcntlArg, SealFlag, fcntl};
use nix::sys::memfd::{MFdFlags, memfd_create};
use salsa_ipc::picture::{FrameToEncode, Rect};
use salsa_ipc::{IpcError, IpcSocket};

use crate::model::{Damage, Model, Ready, Surface};

/// A picture made ready, not offered yet: pictures that become ready meanwhile merge into it.
#[derive(Debug)]
struct Pending {
    source: u64,
    damage: Damage,
    /// The output's size when the damage was made. Rects made for another size mean nothing: a
    /// `Layout` can resize the output, and back, while a picture is in flight.
    size: (u16, u16),
    /// Of the damage, what was sent to the viewer as it is ([`crate::direct`]).
    quiet: Vec<Rect>,
}

/// The offering side of the picture channel.
#[derive(Debug, Default)]
pub struct Offer {
    /// The memfd and its geometry.
    memfd: Option<(File, u16, u16)>,
    /// No picture has been written into the memfd yet: the first goes whole.
    blank: bool,
    /// A picture `salsa encode` hasn't taken yet.
    in_flight: bool,
    pending: Option<Pending>,
    /// The picture socket closed: nothing more is offered.
    closed: bool,
    /// `Picture`s sent, for the stats.
    pub pictures: u64,
}

/// Why the offer failed: the process exits.
#[derive(Debug)]
pub enum OfferError {
    /// Making or writing the memfd.
    Memfd(io::Error),
    Ipc(IpcError),
}

impl std::fmt::Display for OfferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Memfd(e) => write!(f, "the picture memfd: {e}"),
            Self::Ipc(e) => write!(f, "the picture channel: {e}"),
        }
    }
}

impl Offer {
    /// The memfd's size in KiB, for the stats.
    pub fn memfd_kb(&self) -> u64 {
        self.memfd
            .as_ref()
            .map_or(0, |(_, w, h)| u64::from(*w) * u64::from(*h) * 4 / 1024)
    }

    /// Whether nothing waits for `salsa encode` or is with it, and a picture has gone to it.
    pub fn idle(&self) -> bool {
        !self.closed
            && !self.in_flight
            && self.pending.is_none()
            && !self.blank
            && self.memfd.is_some()
    }

    /// A picture is ready whose `damage` the viewer was sent as it is: `salsa encode` is told
    /// so with it. Only of an offer that is [`Offer::idle`].
    pub fn ready_quiet(&mut self, ready: Ready, damage: Vec<Rect>) {
        self.pending = Some(Pending {
            source: ready.frame,
            quiet: damage.clone(),
            damage: Damage(damage),
            size: ready.size,
        });
    }

    /// A picture is ready: `damage` changed since the last one (all of it when `ready.whole`).
    pub fn ready(&mut self, ready: Ready, mut damage: Vec<Rect>) {
        if let Some(p) = &mut self.pending
            && !ready.whole
        {
            if p.size == ready.size {
                p.source = ready.frame;
                p.damage.merge(damage);
                return;
            }
            // A `Layout` resized the output under the pending picture, whose rects are the old
            // size's: all of the new output changed.
            let (width, height) = ready.size;
            damage = vec![Rect {
                x: 0,
                y: 0,
                width,
                height,
            }];
        }
        self.pending = Some(Pending {
            source: ready.frame,
            damage: Damage(damage),
            size: ready.size,
            quiet: Vec::new(),
        });
    }

    /// `salsa encode` took the picture in flight.
    pub fn taken(&mut self) {
        self.in_flight = false;
    }

    /// The picture socket closed: `salsa frame` offers nothing more, and waits for the edge.
    pub fn close(&mut self) {
        self.closed = true;
        self.pending = None;
    }

    /// Offers what may go while no picture is in flight: a new geometry's memfd with its
    /// `Geometry`, as soon as the picture's surface exists; then the pending picture, once the
    /// output isn't half-drawn (between an `Epoch` and its first `FrameEnd`, or inside a frame:
    /// the picture is written from the output as it is now, and a frame whose drawing has begun
    /// would be in it by halves, one side of a moving picture a frame ahead of the other).
    pub async fn offer(&mut self, model: &Model, socket: &IpcSocket) -> Result<(), OfferError> {
        if self.closed || self.in_flight {
            return Ok(());
        }
        let Some(surface) = model.picture() else {
            return Ok(());
        };
        let size = (surface.width, surface.height);
        if !matches!(&self.memfd, Some((_, w, h)) if (*w, *h) == size) {
            let file = new_memfd(surface).map_err(OfferError::Memfd)?;
            let geometry = FrameToEncode::Geometry {
                width: surface.width,
                height: surface.height,
            };
            let sent = socket.send_fds(&geometry, &[file.as_fd()]).await;
            self.memfd = Some((file, surface.width, surface.height));
            self.blank = true;
            if let Err(e) = sent {
                return self.lost(e);
            }
        }
        if model.half_drawn() || model.frame_open() {
            return Ok(());
        }
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        // The damage's rects count only in the output's size they were made for: a `Layout`
        // since the pending picture's `FrameEnd` leaves another size's, which could reach past
        // this output. Then the picture goes whole, as into a new memfd.
        let (damage, quiet) = if !self.blank && pending.size == size {
            (pending.damage.0, pending.quiet)
        } else {
            (vec![surface.rect()], Vec::new())
        };
        self.blank = false;
        let (file, ..) = self.memfd.as_ref().expect("made above");
        write_damage(file, surface, &damage).map_err(OfferError::Memfd)?;
        if !quiet.is_empty()
            && let Err(e) = socket.send(&FrameToEncode::Quiet { rects: quiet }).await
        {
            return self.lost(e);
        }
        let picture = FrameToEncode::Picture {
            source: pending.source,
            damage,
        };
        if let Err(e) = socket.send(&picture).await {
            return self.lost(e);
        }
        self.in_flight = true;
        self.pictures += 1;
        Ok(())
    }

    /// A send failed: a closed socket ends the offering, anything else is fatal.
    fn lost(&mut self, e: IpcError) -> Result<(), OfferError> {
        match e {
            IpcError::Closed => {
                self.close();
                Ok(())
            }
            e => Err(OfferError::Ipc(e)),
        }
    }
}

/// `memfd_create("salsa-picture", MFD_CLOEXEC | MFD_ALLOW_SEALING)`, sized for the surface, then
/// sealed against shrinking, growing and further seals.
fn new_memfd(surface: &Surface) -> io::Result<File> {
    let fd: OwnedFd = memfd_create(
        "salsa-picture",
        MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING,
    )?;
    let file = File::from(fd);
    file.set_len(surface.pixels.len() as u64)?;
    fcntl(
        &file,
        FcntlArg::F_ADD_SEALS(
            SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL,
        ),
    )?;
    Ok(file)
}

/// A surface no wider than this many bytes a row is written whole rows at a time: a write costs
/// about what copying 8 kB does, so a row of 1280 pixels written whole (5 kB) costs less than
/// the write of a part of it. A dragged window's damage was 880 writes a picture.
const WHOLE_ROWS: usize = 8192;

/// Writes the damaged rects of the surface into the memfd. On a narrow surface
/// ([`WHOLE_ROWS`]) the rows they touch are written whole, each run of rows in one write: what
/// lies beside a rect in its rows is the surface's too, and `salsa encode` reads only what a
/// `Picture` names. Otherwise each rect by itself ([`write_rect`]).
fn write_damage(file: &File, surface: &Surface, damage: &[Rect]) -> io::Result<()> {
    let stride = usize::from(surface.width) * 4;
    if stride > WHOLE_ROWS {
        for rect in damage {
            write_rect(file, surface, *rect)?;
        }
        return Ok(());
    }
    for (y0, y1) in row_runs(damage, surface.height) {
        let (at, end) = (usize::from(y0) * stride, usize::from(y1) * stride);
        file.write_all_at(&surface.pixels[at..end], at as u64)?;
    }
    Ok(())
}

/// The runs of rows `rects` touch, each (first, one past the last), in order and apart; none
/// past `height`.
fn row_runs(rects: &[Rect], height: u16) -> Vec<(u16, u16)> {
    let mut spans: Vec<(u16, u16)> = (rects.iter())
        .map(|r| (r.y.min(height), r.y.saturating_add(r.height).min(height)))
        .filter(|(y0, y1)| y0 < y1)
        .collect();
    spans.sort_unstable();
    let mut runs: Vec<(u16, u16)> = Vec::new();
    for (y0, y1) in spans {
        match runs.last_mut() {
            Some(last) if y0 <= last.1 => last.1 = last.1.max(y1),
            _ => runs.push((y0, y1)),
        }
    }
    runs
}

/// Writes `rect` of the surface into the memfd at the same place, row by row (whole rows at once).
fn write_rect(file: &File, surface: &Surface, rect: Rect) -> io::Result<()> {
    let stride = usize::from(surface.width) * 4;
    let row = usize::from(rect.width) * 4;
    let x = usize::from(rect.x) * 4;
    if row == stride {
        let at = usize::from(rect.y) * stride;
        let end = at + usize::from(rect.height) * stride;
        return file.write_all_at(&surface.pixels[at..end], at as u64);
    }
    for r in usize::from(rect.y)..usize::from(rect.y) + usize::from(rect.height) {
        let at = r * stride + x;
        file.write_all_at(&surface.pixels[at..at + row], at as u64)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::FileExt;

    use super::*;

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// The rows rects touch come as runs in order, those that meet or overlap as one, and none
    /// past the surface.
    #[test]
    fn rects_rows_are_runs_in_order_and_apart() {
        let rects = [
            rect(10, 40, 5, 10),
            rect(0, 0, 4, 8),
            rect(30, 8, 4, 4),
            rect(0, 45, 100, 30),
            rect(0, 90, 10, 50),
            rect(0, 200, 10, 5),
        ];
        assert_eq!(row_runs(&rects, 100), [(0, 12), (40, 75), (90, 100)]);
        assert!(row_runs(&[], 100).is_empty());
    }

    /// What the damage names is in the memfd as the surface has it, whichever way it is
    /// written: whole rows on a narrow surface, each rect by itself on a wide one.
    #[test]
    fn the_damage_is_in_the_memfd_as_the_surface_has_it() {
        for width in [64u16, 2100] {
            let height = 40u16;
            let stride = usize::from(width) * 4;
            let mut pixels = vec![0u8; stride * usize::from(height)];
            for (i, b) in pixels.iter_mut().enumerate() {
                *b = (i * 31 % 251) as u8;
            }
            let surface = Surface {
                id: 1,
                width,
                height,
                pixels,
            };
            let file = new_memfd(&surface).unwrap();
            let damage = [rect(3, 2, 20, 5), rect(40, 4, 10, 10), rect(0, 30, 64, 10)];
            write_damage(&file, &surface, &damage).unwrap();
            let mut got = vec![0u8; surface.pixels.len()];
            file.read_exact_at(&mut got, 0).unwrap();
            for r in damage {
                for y in usize::from(r.y)..usize::from(r.y + r.height) {
                    let row = y * stride + usize::from(r.x) * 4
                        ..y * stride + usize::from(r.x + r.width) * 4;
                    assert_eq!(
                        got[row.clone()],
                        surface.pixels[row],
                        "width {width}, row {y}"
                    );
                }
            }
            // Rows no rect touches are as they were.
            assert!(got[20 * stride..30 * stride].iter().all(|b| *b == 0));
        }
    }
}
