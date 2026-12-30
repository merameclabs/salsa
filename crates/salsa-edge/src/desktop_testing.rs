//! A played hub for tests of desktops: what the desk sends it is logged, and observations are
//! answered with a 1920 × 1080 screen at the newest frame and a 4-byte image: a PNG
//! ([`PLAYED_PNG`]), or a JPEG ([`PLAYED_JPEG`]) when `max_bytes` is under [`PLAYED_PNG_BYTES`], as
//! `salsa frame` sends a JPEG for a PNG over it. The test plays
//! `salsa frame`'s `Done`s ([`Played::done`]) and its tile hashes ([`Played::tiles`]).

use std::sync::{Arc, Mutex};

use salsa_ipc::frame::{Image, Observation, TileHashes, grid};
use salsa_ipc::{PointerInput, ToAdapter, WheelStep};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::*;
use crate::hub::{Cmd, Hub};

/// The played screen's PNG, and the size `salsa frame`'s PNG of it is taken to have.
pub(crate) const PLAYED_PNG: &[u8] = b"\x89PNG";
pub(crate) const PLAYED_PNG_BYTES: u32 = 20_000;
/// The played screen's JPEG, for a `max_bytes` under [`PLAYED_PNG_BYTES`].
pub(crate) const PLAYED_JPEG: &[u8] = b"\xFF\xD8\xFF\xE0";

/// What the played hub got: inputs and observations, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Got {
    P(u16, u16, u8, Option<WheelStep>),
    K(u32, bool),
    Observe(
        Option<salsa_ipc::picture::Rect>,
        Option<(u16, u16)>,
        Option<u64>,
    ),
    /// A record for the adapter: its kind and payload.
    Record(u8, Vec<u8>),
    /// A query of the tile hashes.
    Tiles,
    /// The fields an observation blanked, logged just before
    /// its `Observe` when there are any.
    Blank(Vec<salsa_ipc::picture::Rect>),
    /// The inks an observation blanked: each one's box; logged just before its `Observe` when
    /// there are any.
    Inks(Vec<salsa_ipc::picture::Rect>),
    /// A query of the tile hashes with what a `type_secret`'s typing asks.
    Typing(salsa_ipc::frame::Typing),
}

pub(crate) struct Played {
    pub(crate) desk: Arc<Desk>,
    pub(crate) log: Arc<Mutex<Vec<(Got, Instant)>>>,
    /// What the desk showed its watchers, and when.
    pub(crate) acts: Arc<Mutex<Vec<(salsa_proto::cursor::Act, Instant)>>>,
    pub(crate) feed: Feed,
}

/// What the played hub hands the desk: `salsa frame`'s `Done`s and its tile hashes.
#[derive(Clone)]
pub(crate) struct Feed {
    /// The newest frame composed, as the hub keeps it.
    pub(crate) composed: watch::Sender<Option<(u64, Instant)>>,
    pub(crate) screen: Arc<Screen>,
    /// The picture's tile hashes, as `salsa frame` would answer them.
    pub(crate) hashes: Arc<Mutex<Vec<u64>>>,
    /// What a typing drew, as `salsa frame` would answer it for any field asked, and where what
    /// is around the typed fields is.
    pub(crate) drawn: Arc<Mutex<Drawn>>,
}

/// What the played `salsa frame` tells of a `type_secret`'s typing.
#[derive(Debug, Default, Clone)]
pub(crate) struct Drawn {
    /// What the typing drew.
    pub(crate) inks: Vec<salsa_ipc::frame::Ink>,
    /// What is around the field.
    pub(crate) around: Option<salsa_ipc::frame::Ink>,
    /// The places of what is around the fields, by its box: one not listed is in place.
    pub(crate) places: Vec<(salsa_ipc::picture::Rect, Vec<(i32, i32)>)>,
    /// Where an observation finds the inks it is asked to paint: each at its box moved by this;
    /// `None`, nowhere.
    pub(crate) found: Option<(i32, i32)>,
}

/// The played screen's size, and its grid's tiles.
pub(crate) const SCREEN: (u16, u16) = (1920, 1080);

/// A picture's cells, each as light as its tile's hash says: of the hashes 0 to 8, none looks like
/// another.
pub(crate) fn cells_of_tiles(tiles: &[u64], (w, h): (u16, u16)) -> Vec<u16> {
    let side = salsa_ipc::frame::CELL;
    let grid = TileSet::empty((w, h));
    (0..h.div_ceil(side))
        .flat_map(|y| (0..w.div_ceil(side)).map(move |x| (x * side, y * side)))
        .filter_map(|at| tiles.get(grid.tile_at(at)?))
        .map(|&hash| u16::from_be_bytes([(hash as u8).wrapping_mul(85); 2]))
        .collect()
}

pub(crate) fn tile_count() -> usize {
    let (c, r) = grid(SCREEN.0, SCREEN.1);
    c * r
}

impl Played {
    pub(crate) fn got(&self) -> Vec<Got> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .map(|(g, _)| g.clone())
            .collect()
    }

    /// Puts the session's pointer at `p`, as an act that moved it would.
    pub(crate) fn put_pointer(&self, p: (u16, u16)) {
        self.desk.state().pointer = Some(p);
    }

    /// [`Feed::done`].
    pub(crate) fn done(&self, tiles: &[usize]) {
        self.feed.done(tiles);
    }

    pub(crate) fn take(&self) -> Vec<Got> {
        std::mem::take(&mut *self.log.lock().unwrap())
            .into_iter()
            .map(|(g, _)| g)
            .collect()
    }
}

impl Feed {
    /// A `Done` that changed `tiles` (each tile's hash changes too), arriving now, as the hub
    /// hands it on: the screen record first, then the newest frame.
    pub(crate) fn done(&self, tiles: &[usize]) {
        self.done_sized(SCREEN, tiles);
    }

    /// [`Feed::done`] of a picture of `size`.
    pub(crate) fn done_sized(&self, size: (u16, u16), tiles: &[usize]) {
        self.send(size, tiles, false, 1);
    }

    /// salsa frame's `Done` for a change outside a frame that left the picture blank (one
    /// colour): every tile changed, under the newest frame.
    pub(crate) fn recomposed_blank(&self) {
        self.send(SCREEN, &(0..tile_count()).collect::<Vec<_>>(), true, 0);
    }

    /// A `Done` of `size` that changed `tiles`, `frames` after the newest.
    fn send(&self, size: (u16, u16), tiles: &[usize], blank: bool, frames: u64) {
        let (c, r) = grid(size.0, size.1);
        let mut changed = vec![0u8; (c * r).div_ceil(8)];
        {
            let mut hashes = self.hashes.lock().unwrap();
            hashes.resize(c * r, 0);
            for &i in tiles {
                changed[i / 8] |= 1 << (i % 8);
                hashes[i] = hashes[i].wrapping_add(1);
            }
        }
        if tiles.is_empty() {
            changed.clear();
        }
        let frame = self.composed.borrow().map_or(0, |(f, _)| f) + frames;
        let now = Instant::now();
        self.screen.done(
            &crate::settle::Done {
                size,
                changed,
                refining: 0,
                blank,
            },
            now,
        );
        self.composed.send_replace(Some((frame, now)));
    }
}

/// A desk whose hub this test plays: a 1920 × 1080 screen at frame 1.
pub(crate) fn played(rdp: bool) -> Played {
    played_as("sh-test", rdp)
}

/// [`played`], for the session with `handle`.
pub(crate) fn played_as(handle: &str, rdp: bool) -> Played {
    played_on(handle, rdp, crate::desktop::Blanks::default())
}

/// [`played_as`], on a desktop whose `blanks` another played session may share.
pub(crate) fn played_on(handle: &str, rdp: bool, blanks: crate::desktop::Blanks) -> Played {
    played_with(
        handle,
        rdp,
        blanks,
        tokio::sync::mpsc::unbounded_channel().0,
    )
}

/// [`played_on`], the desk's own records (where a blank ended) sent to `records`.
pub(crate) fn played_with(
    handle: &str,
    rdp: bool,
    blanks: crate::desktop::Blanks,
    records: tokio::sync::mpsc::UnboundedSender<crate::calls::Rec>,
) -> Played {
    let (hub, rx) = Hub::played("dev", rdp);
    // Frame 1, composed now: the first picture, every tile changed.
    let (composed, composed_rx) = watch::channel(None);
    let screen = Arc::new(Screen::default());
    let desk = Arc::new(Desk::new(
        handle.into(),
        rdp,
        DEFAULT_PROFILE,
        hub,
        composed_rx,
        screen.clone(),
        10,
        blanks,
        records,
    ));
    let log = Arc::new(Mutex::new(Vec::new()));
    let acts = Arc::new(Mutex::new(Vec::new()));
    let hashes = Arc::new(Mutex::new(Vec::new()));
    let drawn = Arc::new(Mutex::new(Drawn::default()));
    tokio::spawn(play(
        rx,
        log.clone(),
        acts.clone(),
        composed.subscribe(),
        screen.clone(),
        hashes.clone(),
        drawn.clone(),
    ));
    desk.state().screen = Some(SCREEN);
    let played = Played {
        desk,
        log,
        acts,
        feed: Feed {
            composed,
            screen,
            hashes,
            drawn,
        },
    };
    played.done(&(0..tile_count()).collect::<Vec<_>>());
    played
}

async fn play(
    mut rx: mpsc::Receiver<Cmd>,
    log: Arc<Mutex<Vec<(Got, Instant)>>>,
    acts: Arc<Mutex<Vec<(salsa_proto::cursor::Act, Instant)>>>,
    composed: watch::Receiver<Option<(u64, Instant)>>,
    screen: Arc<Screen>,
    hashes: Arc<Mutex<Vec<u64>>>,
    drawn: Arc<Mutex<Drawn>>,
) {
    while let Some(cmd) = rx.recv().await {
        let got = match cmd {
            Cmd::Input(m) => match *m {
                ToAdapter::Pointer(PointerInput {
                    x,
                    y,
                    buttons,
                    wheel,
                    ..
                }) => Got::P(x, y, buttons, wheel),
                ToAdapter::KeySym { keysym, down, .. } => Got::K(keysym, down),
                other => panic!("unexpected input {other:?}"),
            },
            Cmd::Observe { request, reply } => {
                if !request.blank.is_empty() {
                    log.lock()
                        .unwrap()
                        .push((Got::Blank(request.blank.clone()), Instant::now()));
                }
                if !request.inks.is_empty() {
                    let inks = request.inks.iter().map(|i| i.at);
                    log.lock()
                        .unwrap()
                        .push((Got::Inks(inks.collect()), Instant::now()));
                }
                let frame = composed.borrow().map_or(0, |(f, _)| f);
                let unchanged = request.unless_frame == Some(frame);
                let size = screen.size();
                let (w, h) = request.region.map_or((size.0.into(), size.1.into()), |r| {
                    (u32::from(r.width), u32::from(r.height))
                });
                let (iw, ih) = salsa_ipc::frame::fit(
                    w,
                    h,
                    request.box_width.into(),
                    request.box_height.into(),
                );
                let tiles = hashes.lock().unwrap().clone();
                let _ = reply.send(Observation {
                    id: request.id,
                    frame,
                    width: size.0,
                    height: size.1,
                    region: request.region,
                    age_ms: 0,
                    image: (!unchanged).then(|| {
                        let (format, data) = if request.max_bytes < PLAYED_PNG_BYTES {
                            (salsa_ipc::frame::ImageFormat::Jpeg, PLAYED_JPEG)
                        } else {
                            (salsa_ipc::frame::ImageFormat::Png, PLAYED_PNG)
                        };
                        Image {
                            width: iw as u16,
                            height: ih as u16,
                            format,
                            data: data.to_vec(),
                        }
                    }),
                    omitted: unchanged.then_some(salsa_ipc::frame::Omitted::Unchanged),
                    cells: cells_of_tiles(&tiles, size),
                    tiles,
                    inks: if unchanged {
                        Vec::new()
                    } else {
                        let found = drawn.lock().unwrap().found;
                        found.map_or_else(Vec::new, |(dx, dy)| {
                            let moved = |v: u16, d: i32| (i32::from(v) + d) as u16;
                            request
                                .inks
                                .iter()
                                .map(|i| salsa_ipc::picture::Rect {
                                    x: moved(i.at.x, dx),
                                    y: moved(i.at.y, dy),
                                    ..i.at
                                })
                                .collect()
                        })
                    },
                });
                Got::Observe(request.region, request.cursor, request.unless_frame)
            }
            Cmd::Record { kind, payload } => Got::Record(kind, payload),
            // What its watchers are shown: kept apart from the inputs.
            Cmd::Act(act) => {
                acts.lock().unwrap().push((*act, Instant::now()));
                continue;
            }
            Cmd::Tiles {
                typing,
                find,
                reply,
            } => {
                let frame = composed.borrow().map_or(0, |(f, _)| f);
                let size = screen.size();
                let drawn = drawn.lock().unwrap().clone();
                let drew = matches!(typing, Some(salsa_ipc::frame::Typing::Drew(_)));
                let places = find
                    .iter()
                    .map(|around| {
                        drawn
                            .places
                            .iter()
                            .find(|(at, _)| *at == around.at)
                            .map_or_else(|| vec![(0, 0)], |(_, p)| p.clone())
                    })
                    .collect();
                let _ = reply.send(TileHashes {
                    id: 0,
                    frame,
                    width: size.0,
                    height: size.1,
                    hashes: hashes.lock().unwrap().clone(),
                    inks: if drew { drawn.inks } else { Vec::new() },
                    around: if drew { drawn.around } else { None },
                    places,
                });
                typing.map_or(Got::Tiles, Got::Typing)
            }
            // A thumbnail: a still of the composed frame, current.
            Cmd::Thumbnail { reply } => {
                let _ = reply.send(Some(crate::hub::Thumbnail {
                    jpeg: Arc::new(vec![0xFF, 0xD8, 9, 0xFF, 0xD9]),
                    age: std::time::Duration::ZERO,
                }));
                continue;
            }
            _ => continue,
        };
        log.lock().unwrap().push((got, Instant::now()));
    }
}
