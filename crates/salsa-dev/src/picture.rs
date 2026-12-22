//! `salsa-dev rec picture`: the picture a desktop recording holds at a
//! time, drawn by `salsa frame`'s model, the oracle for the desktop player's seek.
//!
//! **The picture at T** is the one the display stream shows after its newest
//! `FrameEnd` with `t_us` ≤ T × 1000; until that frame there is none. The `display` records from
//! a `lost` record to the next `Epoch` are skipped, and their `FrameEnd`s don't count: the records
//! before them are gone, so they may break the display rules. Records after the newest counted
//! `FrameEnd` wait, so a frame the recording never showed whole is never drawn: after an `Epoch`
//! the last picture stays until the new epoch's first `FrameEnd`.
//!
//! `salsa-dev rec frames` lists every counted `FrameEnd` with the picture after it: when the
//! frames reached the recording, and what each showed. A check reads from it whether a
//! desktop's frames paused (the 43.desk.rdp burst's settle, on a loaded machine).

use std::io::Seek as _;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use salsa_frame::model::Model;
use salsa_proto::display::DisplayMessage;
use salsa_rec::kind;
use serde_json::{Value, json};

/// A picture: its width, height and RGB bytes, rows top to bottom.
pub type Rgb = (u16, u16, Vec<u8>);

/// Applies a recording's records to `salsa frame`'s model, up to a time.
pub struct Painter {
    at_us: u64,
    model: Model,
    /// The display messages since the last counted `FrameEnd`, at or before the time.
    pending: Vec<DisplayMessage>,
    /// Inside a lost stretch: from a `lost` record to the next `Epoch`.
    lost: bool,
    /// The newest counted `FrameEnd`'s time.
    frame_us: Option<u64>,
    /// With [`Painter::listing`], each counted `FrameEnd`'s time and the picture after it.
    frames: Option<Vec<Value>>,
}

impl Painter {
    /// A painter of the picture at `at_ms`.
    pub fn new(at_ms: u64) -> Self {
        Self {
            at_us: at_ms.saturating_mul(1000),
            model: Model::default(),
            pending: Vec::new(),
            lost: false,
            frame_us: None,
            frames: None,
        }
    }

    /// A painter of every frame: [`Painter::frames`] lists each counted `FrameEnd`.
    pub fn listing() -> Self {
        Self {
            frames: Some(Vec::new()),
            ..Self::new(u64::MAX / 1000)
        }
    }

    /// With [`Painter::listing`], each counted `FrameEnd` in order: `{"ms", "width", "height",
    /// "sha256"}`, the picture after it (the last three null while none is drawn whole).
    pub fn frames(&self) -> &[Value] {
        self.frames.as_deref().unwrap_or_default()
    }

    /// Takes the next record, in stored order. A display message that can't be decoded, or that
    /// breaks a display rule, is an error.
    pub fn push(&mut self, t_us: u64, k: u8, payload: &[u8]) -> Result<()> {
        match k {
            kind::LOST => {
                self.lost = true;
                self.pending.clear();
            }
            // In a lost stretch only an Epoch (type 1, one byte) counts; the rest isn't read.
            kind::DISPLAY if self.lost && payload.first() != Some(&1) => {}
            kind::DISPLAY if t_us <= self.at_us => {
                let m = DisplayMessage::decode(payload)
                    .map_err(|e| anyhow!("a display record at {t_us} µs doesn't decode: {e}"))?;
                if matches!(m, DisplayMessage::Epoch { .. }) {
                    self.lost = false;
                }
                let end = matches!(m, DisplayMessage::FrameEnd { .. });
                self.pending.push(m);
                if end {
                    for m in self.pending.drain(..) {
                        self.model
                            .apply(&m)
                            .map_err(|e| anyhow!("at {t_us} µs: {e}"))?;
                    }
                    self.frame_us = Some(t_us);
                    if self.frames.is_some() {
                        let (picture, _) = picture_json("", t_us / 1000, self);
                        let frame = json!({
                            "ms": t_us / 1000,
                            "width": picture["width"],
                            "height": picture["height"],
                            "sha256": picture["sha256"],
                        });
                        if let Some(frames) = &mut self.frames {
                            frames.push(frame);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The newest counted `FrameEnd`'s time in µs, and the picture after it: its width, height
    /// and RGB bytes, rows top to bottom. `None` before the first frame.
    pub fn picture(&self) -> Option<(u64, Option<Rgb>)> {
        let frame = self.frame_us?;
        let picture = self
            .model
            .picture()
            .filter(|_| !self.model.half_drawn())
            .map(|p| (p.width, p.height, p.rgb()));
        Some((frame, picture))
    }
}

/// `rec picture`'s JSON for `id` at `at_ms`, and the RGB bytes.
pub fn picture_json(id: &str, at_ms: u64, painter: &Painter) -> (Value, Option<Vec<u8>>) {
    let (frame_ms, picture) = match painter.picture() {
        Some((frame_us, picture)) => (Some(frame_us / 1000), picture),
        None => (None, None),
    };
    let (width, height, sha256, rgb) = match picture {
        Some((w, h, rgb)) => (
            Some(w),
            Some(h),
            Some(salsa_ipc::hex(&salsa_rec::sha256(&rgb))),
            Some(rgb),
        ),
        None => (None, None, None, None),
    };
    (
        json!({
            "recording": id,
            "at_ms": at_ms,
            "frame_ms": frame_ms,
            "width": width,
            "height": height,
            "sha256": sha256,
        }),
        rgb,
    )
}

/// Reads the recording `id` from `state`'s spool, verified by the format's checks with the state's
/// recording key (not its anchors), a segment at a time, handing each record to `each` (its time,
/// kind and payload). Fails on an invalid recording.
pub(crate) fn read_records(
    state: &Path,
    id: &str,
    mut each: impl FnMut(u64, u8, &[u8]),
) -> Result<()> {
    if !salsa_rec::valid_id(id) {
        bail!("the recording id must match ^s-[0-9a-f]{{24}}$");
    }
    let path = salsa_rec::recording_path(&state.join("spool"), id);
    let mut file =
        std::fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?;
    let header = salsa_rec::read_header(&mut file, id)?
        .map_err(|e| anyhow!("{id} doesn't verify: the header: {e}"))?;
    let key = crate::rec::data_key(state, id, &header)?;
    file.rewind()
        .with_context(|| format!("reading {}", path.display()))?;
    let reader = std::io::BufReader::with_capacity(256 * 1024, file);
    salsa_rec::verify_reader(reader, id, |_| Ok(key), |r| each(r.t_us, r.kind, r.payload))
        .map_err(|e| anyhow!("{id} doesn't verify: {e}"))?;
    Ok(())
}

/// Reads the recording `id` ([`read_records`]) into `painter`. Fails on an invalid recording or a
/// broken display rule.
fn paint(state: &Path, id: &str, painter: &mut Painter) -> Result<()> {
    let mut broken = None;
    read_records(state, id, |t_us, kind, payload| {
        if broken.is_none()
            && let Err(e) = painter.push(t_us, kind, payload)
        {
            broken = Some(e);
        }
    })?;
    if let Some(e) = broken {
        bail!("{id} breaks a display rule: {e:#}");
    }
    Ok(())
}

/// Paints the recording `id`'s picture at `at_ms` ([`paint`]). Writes the RGB bytes to `rgb`
/// when given.
pub fn picture(state: &Path, id: &str, at_ms: u64, rgb: Option<&Path>) -> Result<Value> {
    let mut painter = Painter::new(at_ms);
    paint(state, id, &mut painter)?;
    let (out, bytes) = picture_json(id, at_ms, &painter);
    if let Some(file) = rgb {
        std::fs::write(file, bytes.unwrap_or_default())
            .with_context(|| format!("writing {}", file.display()))?;
    }
    Ok(out)
}

/// `rec frames`: every counted `FrameEnd` of the recording `id` ([`paint`]), as
/// `{"recording", "frames": [{"ms", "width", "height", "sha256"}…]}`.
pub fn frames(state: &Path, id: &str) -> Result<Value> {
    let mut painter = Painter::listing();
    paint(state, id, &mut painter)?;
    Ok(json!({"recording": id, "frames": painter.frames()}))
}

#[cfg(test)]
mod tests {
    use salsa_proto::display::EpochReason;

    use super::*;

    fn display(m: DisplayMessage) -> Vec<u8> {
        m.encode()
    }

    /// A layout epoch: a 4 × 2 output, with a surface of its size placed at its top left.
    fn epoch(n: u64) -> Vec<Vec<u8>> {
        vec![
            display(DisplayMessage::Epoch {
                epoch: n,
                reason: EpochReason::Start,
            }),
            display(DisplayMessage::Layout {
                width: 4,
                height: 2,
            }),
            display(DisplayMessage::CreateSurface {
                surface: 1,
                width: 4,
                height: 2,
            }),
            display(DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            }),
        ]
    }

    fn fill(color: [u8; 3], rect: [u16; 4]) -> Vec<u8> {
        display(DisplayMessage::SolidFill {
            surface: 1,
            color,
            rects: rect.to_vec(),
        })
    }

    fn begin(frame: u64) -> Vec<u8> {
        display(DisplayMessage::FrameBegin { frame })
    }

    fn end(frame: u64) -> Vec<u8> {
        display(DisplayMessage::FrameEnd { frame })
    }

    /// The picture of `records` at `at_ms`: the frame's ms, and the RGB.
    fn at(records: &[(u64, u8, Vec<u8>)], at_ms: u64) -> (Value, Option<Vec<u8>>) {
        let mut p = Painter::new(at_ms);
        for (t, k, payload) in records {
            p.push(*t, *k, payload).unwrap();
        }
        picture_json("s-0123456789abcdef01234567", at_ms, &p)
    }

    fn solid(color: [u8; 3]) -> Vec<u8> {
        color.repeat(8)
    }

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const GREEN: [u8; 3] = [0, 255, 0];

    #[test]
    fn rec_picture_is_the_composite_after_the_last_frame_end() {
        let d = |t: u64, payload: Vec<u8>| (t, kind::DISPLAY, payload);
        let mut records = vec![(0, kind::EVENT, br#"{"event":"opened"}"#.to_vec())];
        records.extend(epoch(1).into_iter().map(|p| d(100_000, p)));
        records.extend([
            d(500_000, begin(1)),
            d(500_100, fill(RED, [0, 0, 4, 2])),
            d(1_000_000, end(1)),
            d(1_500_000, begin(2)),
            d(1_500_100, fill(BLUE, [0, 0, 4, 2])),
            d(2_000_000, end(2)),
            // A frame whose end comes after 3 s: it waits.
            d(2_500_000, begin(3)),
            d(2_500_100, fill(GREEN, [0, 0, 2, 2])),
            (2_600_000, kind::CURSOR, vec![1, 1, 1, 1]),
            d(3_500_000, end(3)),
            // A new epoch: the last picture stays until its first FrameEnd.
        ]);
        records.extend(epoch(2).into_iter().map(|p| d(4_000_000, p)));
        records.extend([
            d(4_500_000, begin(4)),
            d(4_500_100, fill(GREEN, [0, 0, 4, 2])),
            d(5_000_000, end(4)),
        ]);
        // Before the first frame: nothing.
        for t in [0, 500, 999] {
            let (v, rgb) = at(&records, t);
            assert_eq!(
                v,
                json!({"recording": "s-0123456789abcdef01234567", "at_ms": t, "frame_ms": null,
                    "width": null, "height": null, "sha256": null})
            );
            assert!(rgb.is_none());
        }
        // `t_us` ≤ T × 1000: the FrameEnd at 1,000,000 µs counts at T = 1000.
        let picture = |t| {
            let (v, rgb) = at(&records, t);
            assert_eq!(
                (v["width"].clone(), v["height"].clone()),
                (json!(4), json!(2))
            );
            let rgb = rgb.unwrap();
            assert_eq!(v["sha256"], salsa_ipc::hex(&salsa_rec::sha256(&rgb)));
            (v["frame_ms"].as_u64().unwrap(), rgb)
        };
        assert_eq!(picture(1000), (1000, solid(RED)));
        assert_eq!(picture(1999), (1000, solid(RED)));
        assert_eq!(picture(2000), (2000, solid(BLUE)));
        // The partial frame at 3 s isn't drawn.
        assert_eq!(picture(3000), (2000, solid(BLUE)));
        let mut half = solid(BLUE);
        for row in 0..2 {
            for col in 0..2 {
                let i = (row * 4 + col) * 3;
                half[i..i + 3].copy_from_slice(&GREEN);
            }
        }
        assert_eq!(picture(3500), (3500, half.clone()));
        // Between the new Epoch and its first FrameEnd, the old picture.
        assert_eq!(picture(4700), (3500, half));
        assert_eq!(picture(5000), (5000, solid(GREEN)));
        assert_eq!(picture(1 << 40), (5000, solid(GREEN)));

        // `rec frames`: each counted FrameEnd, and the picture after it.
        let mut p = Painter::listing();
        for (t, k, payload) in &records {
            p.push(*t, *k, payload).unwrap();
        }
        let sha = |rgb: &[u8]| salsa_ipc::hex(&salsa_rec::sha256(rgb));
        let listed: Vec<(u64, Value)> = p
            .frames()
            .iter()
            .map(|f| {
                assert_eq!(
                    (f["width"].clone(), f["height"].clone()),
                    (json!(4), json!(2))
                );
                (f["ms"].as_u64().unwrap(), f["sha256"].clone())
            })
            .collect();
        assert_eq!(
            listed,
            [
                (1000, json!(sha(&solid(RED)))),
                (2000, json!(sha(&solid(BLUE)))),
                (3500, json!(sha(&picture(3500).1))),
                (5000, json!(sha(&solid(GREEN)))),
            ]
        );
        // A painter of one time lists nothing.
        assert!(Painter::new(5000).frames().is_empty());

        // A message that breaks a display rule is an error.
        let mut p = Painter::new(10_000);
        p.push(1, kind::DISPLAY, &begin(1)).unwrap();
        assert!(p.push(2, kind::DISPLAY, &end(1)).is_err());
    }

    #[test]
    fn rec_picture_skips_display_records_after_a_lost_record() {
        let d = |t: u64, payload: Vec<u8>| (t, kind::DISPLAY, payload);
        let mut records: Vec<(u64, u8, Vec<u8>)> = Vec::new();
        records.extend(epoch(1).into_iter().map(|p| d(100_000, p)));
        records.extend([
            d(500_000, begin(1)),
            d(500_100, fill(RED, [0, 0, 4, 2])),
            d(1_000_000, end(1)),
            d(1_200_000, begin(2)),
            d(1_200_100, fill(GREEN, [0, 0, 4, 2])),
            // Lost: the frame open is gone, and what follows until the Epoch breaks the rules
            // (a fill of a surface that doesn't exist, an end of a frame not begun).
            (
                1_500_000,
                kind::LOST,
                br#"{"records":2,"bytes":40}"#.to_vec(),
            ),
            d(
                1_600_000,
                display(DisplayMessage::SolidFill {
                    surface: 9,
                    color: BLUE,
                    rects: vec![0, 0, 1, 1],
                }),
            ),
            d(2_000_000, end(7)),
            d(2_100_000, vec![0xFF, 0xFF]),
        ]);
        records.extend(epoch(2).into_iter().map(|p| d(3_000_000, p)));
        records.extend([
            d(3_500_000, begin(3)),
            d(3_500_100, fill(BLUE, [0, 0, 4, 2])),
            d(4_000_000, end(3)),
        ]);
        let frame = |t| {
            let (v, rgb) = at(&records, t);
            (v["frame_ms"].as_u64(), rgb)
        };
        assert_eq!(frame(1100), (Some(1000), Some(solid(RED))));
        // The lost stretch's FrameEnd doesn't count, and the open frame's fill isn't drawn.
        assert_eq!(frame(2500), (Some(1000), Some(solid(RED))));
        assert_eq!(frame(3200), (Some(1000), Some(solid(RED))));
        assert_eq!(frame(4000), (Some(4000), Some(solid(BLUE))));
        // `rec frames` leaves the lost stretch's FrameEnd out too.
        let mut p = Painter::listing();
        for (t, k, payload) in &records {
            p.push(*t, *k, payload).unwrap();
        }
        let ms: Vec<_> = p.frames().iter().map(|f| f["ms"].as_u64()).collect();
        assert_eq!(ms, [Some(1000), Some(4000)]);
    }
}
