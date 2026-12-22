//! Display checkpoints (`docs/design/display-and-media.md` §7.5): snapshots of the session's
//! picture, as zstd tiles deduplicated by tile hash, which the session's recording keeps beside
//! its raw display stream (kind `checkpoint`, [`salsa_rec::checkpoint`] gives the layout). The
//! forensic player draws one at once on a seek, and on its seek bar's thumbnails; they aren't
//! decoder restart points.
//!
//! - **On by policy** (`[recording] checkpoints`, on by default): the edge sends
//!   `ToFrame::Checkpoints` once the display processes run, and [`Checkpoints`] starts.
//! - **When:** [`Checkpoints::tick`] runs each [`TICK_MS`]. A checkpoint is taken when the picture
//!   changed since the last one and at least [`EVERY_MS`] passed since it (the first as soon as
//!   there is a picture). A picture that doesn't change takes none.
//! - **What:** a key (every tile) at the first, at a new size, and when [`KEY_MS`] passed since
//!   the last key; otherwise a delta, the tiles whose hash ([`crate::tiles`]) differs
//!   from the last checkpoint's. Within a checkpoint a tile equal to one already stored (the same
//!   hash and the same pixels) names that one's blob: a plain desktop's key is a few blobs.
//! - **Its parts** each fit a record ([`PART_BYTES`]).

use std::collections::HashMap;
use std::time::Instant;

use salsa_rec::checkpoint::{DELTA, KEY, Part, TILE, grid};

use salsa_ipc::picture::Rect;

use crate::model::Model;

/// The grid the checkpoints are looked at on.
pub const TICK_MS: u64 = 1000;
/// A checkpoint at most this often.
pub const EVERY_MS: u64 = 5_000;
/// A key at least this often, when the picture changes: a checkpoint is drawn from at most a
/// minute of them.
pub const KEY_MS: u64 = 60_000;
/// A part's most bytes: within a record (`salsa_rec::MAX_RECORD`), with room.
pub const PART_BYTES: usize = 1024 * 1024;
/// The tiles' zstd level.
const LEVEL: i32 = 3;

/// What the stats report of the checkpoints.
#[derive(Debug, Default, Clone)]
pub struct Counts {
    pub checkpoints: u64,
    pub keys: u64,
    pub parts: u64,
    /// The tiles listed, and the blobs stored for them.
    pub tiles: u64,
    pub blobs: u64,
    pub bytes: u64,
    /// Each checkpoint's making, in µs: the last 1,000.
    pub make_us: std::collections::VecDeque<u64>,
}

/// The session's checkpoints: [`Self::tick`] each [`TICK_MS`]. See the module's docs.
pub struct Checkpoints {
    started: Instant,
    run: u32,
    seq: u32,
    /// The last checkpoint's time and size, and its tiles' hashes.
    last: Option<(u64, u16, u16, Vec<u64>)>,
    last_key_ms: u64,
    /// The picture changed since the last checkpoint.
    changed: bool,
    /// What the last checkpoint had painted over it ([`Self::tick`]'s `greyed`).
    greyed: Vec<Rect>,
    zstd: zstd::bulk::Compressor<'static>,
    pub counts: Counts,
}

impl Checkpoints {
    /// Checkpoints started at `now`, by the run `run` (any number another run of `salsa frame` in
    /// the same session is unlikely to have).
    pub fn new(now: Instant, run: u32) -> Result<Self, String> {
        Ok(Self {
            started: now,
            run,
            seq: 0,
            last: None,
            last_key_ms: 0,
            changed: true,
            greyed: Vec::new(),
            zstd: zstd::bulk::Compressor::new(LEVEL).map_err(|e| e.to_string())?,
            counts: Counts::default(),
        })
    }

    /// A run number for this process: its clock's nanoseconds and its pid.
    pub fn run_number() -> u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
            .unwrap_or(0);
        nanos ^ std::process::id().rotate_left(16)
    }

    /// A `FrameEnd` changed the picture.
    pub fn changed(&mut self) {
        self.changed = true;
    }

    /// The grid's time `now`: a checkpoint's parts, when one is due. `greyed` is painted over its
    /// picture: what the agent's screens greyed, in picture pixels
    /// ([`crate::greying::Greying::rects`]), so that a seek bar's thumbnail never shows a typed
    /// secret. An encoder that fails is an error: the
    /// caller stops the checkpoints.
    pub fn tick(
        &mut self,
        now: Instant,
        model: &Model,
        greyed: &[Rect],
    ) -> Result<Vec<Vec<u8>>, String> {
        let t = now.saturating_duration_since(self.started).as_millis() as u64;
        if greyed != self.greyed {
            greyed.clone_into(&mut self.greyed);
            self.changed = true;
        }
        if !self.changed || self.last.as_ref().is_some_and(|l| t < l.0 + EVERY_MS) {
            return Ok(Vec::new());
        }
        let Some(p) = model.picture().filter(|_| !model.half_drawn()) else {
            return Ok(Vec::new());
        };
        let made = Instant::now();
        let (w, h) = (p.width, p.height);
        let (cols, rows) = grid(w, h);
        // The tiles' hashes, kept from the damage; made here if the grid isn't the picture's.
        let own: Vec<u64>;
        let hashes: &[u64] =
            if model.tiles.size() == (w, h) && model.tiles.hashes().len() == cols * rows {
                model.tiles.hashes()
            } else {
                own = (0..cols * rows)
                    .map(|i| {
                        crate::tiles::hash_tile(
                            &p.pixels,
                            usize::from(w),
                            i % cols,
                            i / cols,
                            usize::from(h),
                        )
                    })
                    .collect();
                &own
            };
        // The tiles under what is greyed are hashed as painted, so that a change of it alone
        // lists them.
        let (mut painted, mut repainted) = (Vec::new(), Vec::new());
        let (drawn, hashes): (&[u8], &[u64]) = if greyed.is_empty() {
            (&p.pixels, hashes)
        } else {
            crate::observe::grey(&mut painted, p, greyed.iter().copied());
            repainted.extend_from_slice(hashes);
            for &r in greyed {
                for i in salsa_ipc::frame::tiles_of(r, w, h) {
                    let (tx, ty) = (i % cols, i / cols);
                    let hash =
                        crate::tiles::hash_tile(&painted, usize::from(w), tx, ty, usize::from(h));
                    repainted[i] = hash;
                }
            }
            (&painted, &repainted)
        };
        let key = match &self.last {
            None => true,
            Some((_, lw, lh, _)) => (*lw, *lh) != (w, h) || t >= self.last_key_ms + KEY_MS,
        };
        let listed: Vec<usize> = match (&self.last, key) {
            (Some((_, _, _, before)), false) => (0..cols * rows)
                .filter(|&i| before[i] != hashes[i])
                .collect(),
            _ => (0..cols * rows).collect(),
        };
        self.changed = false;
        if listed.is_empty() {
            return Ok(Vec::new());
        }
        // The blobs, each a distinct tile, and the parts they go in.
        let mut groups = vec![Group::default()];
        let mut stored: HashMap<u64, Vec<(u16, usize)>> = HashMap::new();
        let mut blobs: u16 = 0;
        let (mut pixels, mut other) = (Vec::new(), Vec::new());
        for &i in &listed {
            tile_pixels(drawn, w, h, i % cols, i / cols, &mut pixels);
            let same = stored.get(&hashes[i]).and_then(|seen| {
                seen.iter().find_map(|&(blob, at)| {
                    tile_pixels(drawn, w, h, at % cols, at / cols, &mut other);
                    (other == pixels).then_some(blob)
                })
            });
            let blob = match same {
                Some(blob) => blob,
                None => {
                    let data = self.zstd.compress(&pixels).map_err(|e| e.to_string())?;
                    let group = Group::room(&mut groups, 4 + data.len() + 4);
                    group.bytes += 4 + data.len();
                    group.blobs.push(data);
                    let blob = blobs;
                    blobs += 1;
                    stored.entry(hashes[i]).or_default().push((blob, i));
                    blob
                }
            };
            let group = Group::room(&mut groups, 4);
            group.bytes += 4;
            group.tiles.push((i as u16, blob));
        }
        let n = groups.len();
        let form = if key { KEY } else { DELTA };
        let out: Vec<Vec<u8>> = groups
            .iter()
            .enumerate()
            .map(|(k, g)| {
                Part {
                    form,
                    run: self.run,
                    seq: self.seq,
                    part: k as u16,
                    last: k + 1 == n,
                    width: w,
                    height: h,
                    blobs: g.blobs.iter().map(Vec::as_slice).collect(),
                    tiles: g.tiles.clone(),
                }
                .encode()
            })
            .collect();
        self.seq = self.seq.wrapping_add(1);
        if key {
            self.last_key_ms = t;
        }
        self.last = Some((t, w, h, hashes.to_vec()));
        let c = &mut self.counts;
        c.checkpoints += 1;
        c.keys += u64::from(key);
        c.parts += n as u64;
        c.tiles += listed.len() as u64;
        c.blobs += u64::from(blobs);
        c.bytes += out.iter().map(|p| p.len() as u64).sum::<u64>();
        if c.make_us.len() == 1000 {
            c.make_us.pop_front();
        }
        c.make_us.push_back(made.elapsed().as_micros() as u64);
        Ok(out)
    }

    /// The stats' `checkpoints`: `{"checkpoints", "keys", "parts", "tiles", "blobs", "bytes",
    /// "make_us": {"n", "p50", "p95"}}`.
    pub fn json(&self) -> serde_json::Value {
        let c = &self.counts;
        let mut us: Vec<u64> = c.make_us.iter().copied().collect();
        us.sort_unstable();
        let pct = |p: usize| (!us.is_empty()).then(|| us[(us.len() - 1) * p / 100]);
        serde_json::json!({
            "checkpoints": c.checkpoints,
            "keys": c.keys,
            "parts": c.parts,
            "tiles": c.tiles,
            "blobs": c.blobs,
            "bytes": c.bytes,
            "make_us": {"n": us.len(), "p50": pct(50), "p95": pct(95)},
        })
    }
}

/// One part's blobs and tiles, as they are made, and its bytes after the head and counts.
#[derive(Default)]
struct Group {
    blobs: Vec<Vec<u8>>,
    tiles: Vec<(u16, u16)>,
    bytes: usize,
}

impl Group {
    /// The part that has room for `more` bytes: the last, or a new one.
    fn room(groups: &mut Vec<Group>, more: usize) -> &mut Group {
        let full = groups
            .last()
            .is_some_and(|g| salsa_rec::checkpoint::HEAD + 4 + g.bytes + more > PART_BYTES);
        if full {
            groups.push(Group::default());
        }
        groups.last_mut().expect("one at least")
    }
}

/// Tile (tx, ty)'s RGBA rows of a `w` × `h` RGBA picture, into `out`.
pub fn tile_pixels(pixels: &[u8], w: u16, h: u16, tx: usize, ty: usize, out: &mut Vec<u8>) {
    let side = usize::from(TILE);
    let (w, h) = (usize::from(w), usize::from(h));
    let (x0, y0) = (tx * side, ty * side);
    let (tw, th) = (side.min(w - x0), side.min(h - y0));
    out.clear();
    for y in y0..y0 + th {
        let row = (y * w + x0) * 4;
        out.extend_from_slice(&pixels[row..row + tw * 4]);
    }
}

/// Draws a recording's checkpoint parts, as a reader does: the picture they make, RGBA, or why
/// they make none. Each part's blobs are numbered after the parts before it in the same
/// checkpoint; a delta is drawn over the checkpoint before it.
pub fn draw(parts: &[&[u8]]) -> Result<(u16, u16, Vec<u8>), String> {
    let mut picture: Option<(u16, u16, Vec<u8>)> = None;
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    for payload in parts {
        let p = Part::parse(payload)?;
        if p.part == 0 {
            blobs.clear();
            if p.form == KEY {
                picture = Some((
                    p.width,
                    p.height,
                    vec![0; usize::from(p.width) * usize::from(p.height) * 4],
                ));
            }
        }
        let Some((w, h, pixels)) = picture.as_mut() else {
            return Err("a delta with no key before it".into());
        };
        if (*w, *h) != (p.width, p.height) {
            return Err("a delta of another size".into());
        }
        for b in &p.blobs {
            blobs.push(zstd::bulk::decompress(b, 64 * 64 * 4).map_err(|e| e.to_string())?);
        }
        let (cols, _) = grid(*w, *h);
        let side = usize::from(TILE);
        for (tile, blob) in p.tiles {
            let data = blobs.get(usize::from(blob)).ok_or("a tile names no blob")?;
            let (tx, ty) = (usize::from(tile) % cols, usize::from(tile) / cols);
            let (x0, y0) = (tx * side, ty * side);
            let tw = side.min(usize::from(*w) - x0);
            let th = side.min(usize::from(*h) - y0);
            if data.len() != tw * th * 4 {
                return Err(format!("tile {tile}'s blob has {} bytes", data.len()));
            }
            for y in 0..th {
                let row = ((y0 + y) * usize::from(*w) + x0) * 4;
                pixels[row..row + tw * 4].copy_from_slice(&data[y * tw * 4..(y + 1) * tw * 4]);
            }
        }
    }
    picture.ok_or_else(|| "no checkpoint".into())
}

#[cfg(test)]
mod tests {
    use salsa_proto::display::{DisplayMessage, EpochReason};

    use super::*;

    fn apply(model: &mut Model, ms: Vec<DisplayMessage>) {
        for m in ms {
            model.apply(&m).unwrap();
        }
    }

    fn epoch(n: u64, w: u16, h: u16) -> Vec<DisplayMessage> {
        vec![
            DisplayMessage::Epoch {
                epoch: n,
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
        ]
    }

    fn fill(color: [u8; 3], rect: [u16; 4], frame: u64) -> Vec<DisplayMessage> {
        vec![
            DisplayMessage::FrameBegin { frame },
            DisplayMessage::SolidFill {
                surface: 1,
                color,
                rects: rect.to_vec(),
            },
            DisplayMessage::FrameEnd { frame },
        ]
    }

    fn rgba(model: &Model) -> Vec<u8> {
        model.picture().unwrap().pixels.clone()
    }

    #[test]
    fn checkpoints_are_keys_and_deltas_of_the_changed_tiles_deduplicated_by_hash() {
        let start = Instant::now();
        let at = |ms: u64| start + std::time::Duration::from_millis(ms);
        let mut model = Model::default();
        let mut c = Checkpoints::new(start, 9).unwrap();
        // No picture yet: nothing.
        assert!(c.tick(at(0), &model, &[]).unwrap().is_empty());
        // 200 × 100: a 4 × 2 grid, the last column 8 wide and the last row 36 high, all one colour.
        apply(&mut model, epoch(1, 200, 100));
        apply(&mut model, fill([200, 10, 10], [0, 0, 200, 100], 1));
        c.changed();
        let key = c.tick(at(1000), &model, &[]).unwrap();
        assert_eq!(key.len(), 1);
        let p = Part::parse(&key[0]).unwrap();
        assert_eq!((p.form, p.run, p.seq, p.part, p.last), (KEY, 9, 0, 0, true));
        assert_eq!(p.tiles.len(), 8);
        // Equal tiles share a blob: the whole tiles one, the last column's, the last row's and the
        // corner's.
        assert_eq!(p.blobs.len(), 4);
        assert_eq!(draw(&[&key[0]]).unwrap(), (200, 100, rgba(&model)));

        // A change within 5 s waits; then a delta with the one tile changed.
        apply(&mut model, fill([0, 0, 255], [70, 10, 20, 20], 2));
        c.changed();
        assert!(c.tick(at(2000), &model, &[]).unwrap().is_empty());
        let delta = c.tick(at(6000), &model, &[]).unwrap();
        let d = Part::parse(&delta[0]).unwrap();
        assert_eq!((d.form, d.seq), (DELTA, 1));
        assert_eq!(d.tiles, [(1, 0)]);
        assert_eq!(
            draw(&[&key[0], &delta[0]]).unwrap(),
            (200, 100, rgba(&model))
        );
        // Nothing changed: no checkpoint, however long.
        assert!(c.tick(at(20_000), &model, &[]).unwrap().is_empty());
        // A minute after the key, a change makes a key.
        apply(&mut model, fill([1, 2, 3], [0, 0, 10, 10], 3));
        c.changed();
        let again = c.tick(at(61_000), &model, &[]).unwrap();
        let k = Part::parse(&again[0]).unwrap();
        assert_eq!((k.form, k.seq, k.tiles.len()), (KEY, 2, 8));
        assert_eq!(draw(&[&again[0]]).unwrap().2, rgba(&model));
        // A new size makes a key.
        apply(&mut model, epoch(2, 64, 64));
        apply(&mut model, fill([5, 5, 5], [0, 0, 64, 64], 4));
        c.changed();
        let resized = c.tick(at(67_000), &model, &[]).unwrap();
        let r = Part::parse(&resized[0]).unwrap();
        assert_eq!((r.form, r.width, r.height, r.tiles.len()), (KEY, 64, 64, 1));
        assert_eq!(
            (c.counts.checkpoints, c.counts.keys),
            (4, 3),
            "{}",
            c.json()
        );
    }

    #[test]
    fn a_large_checkpoint_is_split_into_parts_that_draw_it_whole() {
        // 1920 × 1080 of noise: every tile its own blob, about 8 MB of it, in parts.
        let (w, h) = (1920u16, 1080u16);
        let mut model = Model::default();
        apply(&mut model, epoch(1, w, h));
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut noise = vec![0u8; usize::from(w) * usize::from(h) * 4];
        for b in noise.iter_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *b = seed as u8;
        }
        apply(
            &mut model,
            vec![
                DisplayMessage::FrameBegin { frame: 1 },
                DisplayMessage::Codec(salsa_proto::display::Codec {
                    surface: 1,
                    codec: salsa_proto::display::CODEC_UNCOMPRESSED,
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                    payload: noise,
                }),
                DisplayMessage::FrameEnd { frame: 1 },
            ],
        );
        let start = Instant::now();
        let mut c = Checkpoints::new(start, 1).unwrap();
        let parts = c.tick(start, &model, &[]).unwrap();
        assert!(parts.len() > 1, "{}", parts.len());
        for (k, p) in parts.iter().enumerate() {
            assert!(p.len() <= PART_BYTES, "{}", p.len());
            let part = Part::parse(p).unwrap();
            assert_eq!((part.part as usize, part.last), (k, k + 1 == parts.len()));
        }
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        assert_eq!(draw(&refs).unwrap().2, rgba(&model));
    }
}
