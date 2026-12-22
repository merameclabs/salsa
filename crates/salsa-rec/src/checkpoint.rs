//! Display checkpoints (`docs/design/display-and-media.md` §7.5): zstd-compressed snapshots of a
//! desktop's picture that `salsa frame` sends while the session runs, which its recording keeps as
//! `checkpoint` records ([`crate::kind::CHECKPOINT`]) beside the raw display stream. They give the
//! forensic player an instant visual seek and its seek bar's thumbnails. They are **not** decoder
//! restart points: only an `Epoch` is.
//!
//! - **A checkpoint** is the picture on a grid of 64 × 64 tiles (the last column and row narrower
//!   or shorter), each tile its RGBA rows, top to bottom, as one zstd frame that states its content
//!   size. A **key** lists every tile; a **delta** only those whose tile hash changed
//!   since the checkpoint before it in the same run, which it is drawn over.
//! - **Deduplicated by tile hash:** a checkpoint stores each distinct tile once (its blobs), and
//!   names a blob for each tile it lists. A blob is numbered over the checkpoint's parts, in order.
//! - **Parts:** a checkpoint larger than a record is split into parts, numbered from 0; the last
//!   has `last` set. A checkpoint counts only when every part came, in order, and a delta only
//!   when the checkpoint before it in its run (`seq` − 1, same `run`) counted.
//!
//! A part's payload, big-endian:
//!
//! | Bytes | Field |
//! |---|---|
//! | 1 | `form`: [`KEY`] or [`DELTA`] |
//! | 4 | `run`: the `salsa frame` run that sent it; another run's checkpoints start with a key |
//! | 4 | `seq`: the checkpoint's number in its run, from 0 |
//! | 2 | `part`, from 0 |
//! | 1 | `last`: 1 on the checkpoint's last part, else 0 |
//! | 2, 2 | the picture's `width` and `height`, at least 1 |
//! | 2 | `n`, then `n` blobs: each 4 bytes `len` (at least 1), then `len` bytes |
//! | 2 | `m`, then `m` tiles: each 2 bytes `tile` (`ty · cols + tx`), then 2 bytes `blob` |

/// A key checkpoint: every tile.
pub const KEY: u8 = 1;
/// A delta checkpoint: the tiles changed since the run's previous checkpoint.
pub const DELTA: u8 = 2;
/// The fixed head of a part, before its blobs.
pub const HEAD: usize = 16;
/// The tile's side, as the frame grid's (`salsa_ipc::frame::TILE`).
pub const TILE: u16 = 64;

/// One part of a checkpoint, parsed: its blobs and tiles borrowed from the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part<'a> {
    pub form: u8,
    pub run: u32,
    pub seq: u32,
    pub part: u16,
    pub last: bool,
    pub width: u16,
    pub height: u16,
    pub blobs: Vec<&'a [u8]>,
    /// (tile, blob), as listed.
    pub tiles: Vec<(u16, u16)>,
}

/// The grid of a `width` × `height` picture: (cols, rows).
pub fn grid(width: u16, height: u16) -> (usize, usize) {
    (
        usize::from(width).div_ceil(usize::from(TILE)),
        usize::from(height).div_ceil(usize::from(TILE)),
    )
}

/// The head of a part, without its blobs and tiles: (form, run, seq, part, last). `None` when the
/// payload is too short for one; [`Part::parse`] checks the rest.
pub fn head(payload: &[u8]) -> Option<(u8, u32, u32, u16, bool)> {
    let h = payload.get(..HEAD)?;
    let u32_at = |i: usize| u32::from_be_bytes(h[i..i + 4].try_into().expect("4 bytes"));
    Some((
        h[0],
        u32_at(1),
        u32_at(5),
        u16::from_be_bytes([h[9], h[10]]),
        h[11] == 1,
    ))
}

impl<'a> Part<'a> {
    /// Parses a part, checking its layout: a known form, `last` 0 or 1, a picture of at least
    /// 1 × 1, blobs of at least a byte, tiles on the picture's grid, and nothing after them. A
    /// blob a tile names is checked against the checkpoint's blobs by its reader, which counts them
    /// over the parts.
    pub fn parse(payload: &'a [u8]) -> Result<Self, String> {
        let short = || format!("a checkpoint record of {} bytes ends early", payload.len());
        let (form, run, seq, part, _) = head(payload).ok_or_else(short)?;
        if form != KEY && form != DELTA {
            return Err(format!("a checkpoint record of form {form}"));
        }
        let last = match payload[11] {
            0 => false,
            1 => true,
            b => return Err(format!("a checkpoint record whose last is {b}")),
        };
        let width = u16::from_be_bytes([payload[12], payload[13]]);
        let height = u16::from_be_bytes([payload[14], payload[15]]);
        if width == 0 || height == 0 {
            return Err(format!("a checkpoint of {width} × {height}"));
        }
        let mut at = HEAD;
        let mut take = |n: usize| -> Result<&'a [u8], String> {
            let s = payload.get(at..at + n).ok_or_else(short)?;
            at += n;
            Ok(s)
        };
        let u16_of = |s: &[u8]| u16::from_be_bytes([s[0], s[1]]);
        let n = u16_of(take(2)?);
        let mut blobs = Vec::with_capacity(usize::from(n));
        for _ in 0..n {
            let len = u32::from_be_bytes(take(4)?.try_into().expect("4 bytes")) as usize;
            if len == 0 {
                return Err("a checkpoint's empty blob".into());
            }
            blobs.push(take(len)?);
        }
        let m = u16_of(take(2)?);
        let (cols, rows) = grid(width, height);
        let mut tiles = Vec::with_capacity(usize::from(m));
        for _ in 0..m {
            let t = take(4)?;
            let (tile, blob) = (u16_of(&t[..2]), u16_of(&t[2..]));
            if usize::from(tile) >= cols * rows {
                return Err(format!(
                    "a checkpoint's tile {tile} is off its {cols} × {rows} grid"
                ));
            }
            tiles.push((tile, blob));
        }
        if at != payload.len() {
            return Err(format!(
                "a checkpoint record has {} stray bytes",
                payload.len() - at
            ));
        }
        Ok(Self {
            form,
            run,
            seq,
            part,
            last,
            width,
            height,
            blobs,
            tiles,
        })
    }

    /// The payload's bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.push(self.form);
        out.extend(self.run.to_be_bytes());
        out.extend(self.seq.to_be_bytes());
        out.extend(self.part.to_be_bytes());
        out.push(u8::from(self.last));
        out.extend(self.width.to_be_bytes());
        out.extend(self.height.to_be_bytes());
        out.extend((self.blobs.len() as u16).to_be_bytes());
        for b in &self.blobs {
            out.extend((b.len() as u32).to_be_bytes());
            out.extend_from_slice(b);
        }
        out.extend((self.tiles.len() as u16).to_be_bytes());
        for (tile, blob) in &self.tiles {
            out.extend(tile.to_be_bytes());
            out.extend(blob.to_be_bytes());
        }
        out
    }

    /// The payload's length.
    pub fn encoded_len(&self) -> usize {
        HEAD + 2 + self.blobs.iter().map(|b| 4 + b.len()).sum::<usize>() + 2 + 4 * self.tiles.len()
    }
}

/// Follows a recording's `checkpoint` records in stored order and says which checkpoints count
/// (see the module's docs): the edge's index, and readers that draw them.
#[derive(Clone, Debug, Default)]
pub struct Chain {
    /// The checkpoint whose parts are coming: (form, run, seq, next part, its parts so far).
    open: Option<(u8, u32, u32, u16, Vec<u64>)>,
    /// The run and seq of the newest checkpoint that counted, and its size.
    counted: Option<(u32, u32, u16, u16)>,
}

/// A checkpoint that counted: its parts (the caller's positions of their records), and its form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counted {
    pub form: u8,
    pub width: u16,
    pub height: u16,
    pub parts: Vec<u64>,
}

impl Chain {
    /// Takes the next `checkpoint` record's payload, at the caller's position `at`: the
    /// checkpoint it completes, when it counts.
    pub fn push(&mut self, at: u64, payload: &[u8]) -> Option<Counted> {
        let Ok(p) = Part::parse(payload) else {
            self.open = None;
            return None;
        };
        let continues = matches!(&self.open, Some((form, run, seq, next, _))
            if (*form, *run, *seq, *next) == (p.form, p.run, p.seq, p.part));
        if !continues {
            self.open = None;
            if p.part != 0 {
                return None;
            }
            self.open = Some((p.form, p.run, p.seq, 0, Vec::new()));
        }
        let open = self.open.as_mut().expect("opened above");
        open.3 += 1;
        open.4.push(at);
        if !p.last {
            return None;
        }
        let (form, run, seq, _, parts) = self.open.take().expect("opened above");
        let follows = matches!(self.counted, Some((r, s, w, h))
            if r == run && s.checked_add(1) == Some(seq) && (w, h) == (p.width, p.height));
        if form == DELTA && !follows {
            // Its base is gone: no delta counts until the next key.
            self.counted = None;
            return None;
        }
        self.counted = Some((run, seq, p.width, p.height));
        Some(Counted {
            form,
            width: p.width,
            height: p.height,
            parts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(form: u8, run: u32, seq: u32, n: u16, last: bool) -> Vec<u8> {
        Part {
            form,
            run,
            seq,
            part: n,
            last,
            width: 100,
            height: 70,
            blobs: vec![b"one", b"two"],
            tiles: vec![(0, 0), (1, 1), (3, 0)],
        }
        .encode()
    }

    #[test]
    fn a_part_round_trips_and_a_broken_one_is_refused() {
        let bytes = part(KEY, 7, 3, 0, true);
        let p = Part::parse(&bytes).unwrap();
        assert_eq!((p.form, p.run, p.seq, p.part, p.last), (KEY, 7, 3, 0, true));
        assert_eq!((p.width, p.height), (100, 70));
        assert_eq!(p.blobs, [&b"one"[..], b"two"]);
        assert_eq!(p.tiles, [(0, 0), (1, 1), (3, 0)]);
        assert_eq!(p.encode(), bytes);
        assert_eq!(p.encoded_len(), bytes.len());
        assert_eq!(head(&bytes), Some((KEY, 7, 3, 0, true)));

        let mut bad = bytes.clone();
        bad[0] = 3;
        assert!(Part::parse(&bad).unwrap_err().contains("form 3"));
        let mut bad = bytes.clone();
        bad[11] = 2;
        assert!(Part::parse(&bad).is_err());
        assert!(Part::parse(&bytes[..bytes.len() - 1]).is_err());
        let mut long = bytes.clone();
        long.push(0);
        assert!(Part::parse(&long).unwrap_err().contains("stray"));
        // A 100 × 70 picture has a 2 × 2 grid: tile 4 is off it.
        let off = Part {
            tiles: vec![(4, 0)],
            ..Part::parse(&bytes).unwrap()
        }
        .encode();
        assert!(
            Part::parse(&off)
                .unwrap_err()
                .contains("off its 2 × 2 grid")
        );
        assert!(Part::parse(&[KEY]).is_err());
    }

    #[test]
    fn a_chain_counts_whole_checkpoints_and_deltas_on_their_base() {
        let mut c = Chain::default();
        // A key in two parts, then a delta on it.
        assert_eq!(c.push(1, &part(KEY, 1, 0, 0, false)), None);
        let key = c.push(2, &part(KEY, 1, 0, 1, true)).unwrap();
        assert_eq!((key.form, key.parts.clone()), (KEY, vec![1, 2]));
        assert_eq!(c.push(3, &part(DELTA, 1, 1, 0, true)).unwrap().parts, [3]);
        // A delta whose base (seq 2) never came doesn't count, nor do those after it.
        assert_eq!(c.push(4, &part(DELTA, 1, 3, 0, true)), None);
        assert_eq!(c.push(5, &part(DELTA, 1, 4, 0, true)), None);
        // Another run starts with a key.
        assert!(c.push(6, &part(KEY, 2, 0, 0, true)).is_some());
        // A delta of another run doesn't follow it.
        assert_eq!(c.push(7, &part(DELTA, 1, 1, 0, true)), None);
        // A part out of order breaks its checkpoint.
        assert!(c.push(8, &part(KEY, 2, 9, 0, true)).is_some());
        assert_eq!(c.push(9, &part(KEY, 2, 10, 1, true)), None);
        // A checkpoint whose last part never came, and then another: the first is dropped.
        assert_eq!(c.push(10, &part(KEY, 2, 11, 0, false)), None);
        assert_eq!(c.push(11, &part(KEY, 2, 12, 0, true)).unwrap().parts, [11]);
        // A broken record breaks what was open.
        assert_eq!(c.push(12, &part(KEY, 2, 13, 0, false)), None);
        assert_eq!(c.push(13, b"junk"), None);
        assert_eq!(c.push(14, &part(KEY, 2, 13, 1, true)), None);
    }
}
