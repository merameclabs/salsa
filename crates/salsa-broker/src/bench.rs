//! `salsa gpu bench`: how many streams a backend carries, for `[gpu]
//! sessions`. It runs N rung encoders at once for S seconds, each on a thread of its own, each fed
//! from 30 frames prepared once and held where the backend's surfaces are (on the GPU for NVENC),
//! copied into the stream's surface before each encode: the whole frame for `motion` (a moving
//! gradient with a box), and for `office` (text-like glyph rows) the typed line that changes each
//! frame, and the whole frame at a scroll every 75th.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cudarc::driver::CudaSlice;
use salsa_encode::backend::{Backend, Picture, Settings};
use salsa_encode::picture::{Geometry, Memfd};
use salsa_ipc::encode::Rung;
use salsa_ipc::picture::Rect;
use serde_json::json;

use crate::check::{Tool, memfd};
use crate::nvenc::{Nvenc, NvencPicture};
use crate::pool::class_of;
use crate::software::Software;
use crate::{Device, shared_for};

/// The frames prepared once and fed round.
pub const FRAMES: usize = 30;

/// What the frames show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Motion,
    Office,
}

impl Content {
    pub fn name(self) -> &'static str {
        match self {
            Self::Motion => "motion",
            Self::Office => "office",
        }
    }
}

/// The bench's parameters.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub streams: u32,
    pub size: (u16, u16),
    pub fps: u32,
    pub seconds: u32,
    pub content: Content,
    /// An IDR every this many frames; 0 for none but the first.
    pub idr_every: u32,
}

/// A backend the bench can feed: its frames, prepared once where its surfaces are.
pub trait Bench: Tool {
    type Frames: Send + Sync + 'static;
    /// The 30 frames, RGBA `w` × `h`.
    fn prepare(&self, frames: &[Vec<u8>], geometry: &Geometry) -> Result<Self::Frames, String>;
    /// Copies rows `y0..y1` of frame `k` into `picture`'s surface.
    fn load(
        frames: &Self::Frames,
        k: usize,
        rows: (u16, u16),
        width: u16,
        picture: &mut <<Self as Device>::Session as Backend>::Picture,
    ) -> Result<(), String>;
}

impl Bench for Software {
    type Frames = Vec<Memfd>;

    fn prepare(&self, frames: &[Vec<u8>], g: &Geometry) -> Result<Vec<Memfd>, String> {
        frames.iter().map(|f| memfd(f, g.width, g.height)).collect()
    }

    fn load(
        frames: &Vec<Memfd>,
        k: usize,
        (y0, y1): (u16, u16),
        width: u16,
        picture: &mut crate::software::SoftwarePicture,
    ) -> Result<(), String> {
        let rect = Rect {
            x: 0,
            y: y0,
            width,
            height: y1 - y0,
        };
        picture
            .update(&frames[k], &[rect])
            .map_err(|e| format!("{e:?}"))
    }
}

impl Bench for Nvenc {
    type Frames = Vec<CudaSlice<u8>>;

    /// On the GPU, each laid out as the picture's surface class is (class width × 4 bytes a row).
    fn prepare(&self, frames: &[Vec<u8>], g: &Geometry) -> Result<Vec<CudaSlice<u8>>, String> {
        let class = class_of(g, self.caps.min).ok_or("no surface class holds the picture")?;
        let stream = self.ctx.default_stream();
        let row = usize::from(g.width) * 4;
        frames
            .iter()
            .map(|f| {
                let mut host = vec![0u8; class.bytes()];
                for (y, src) in f.chunks_exact(row).enumerate() {
                    host[y * class.pitch()..y * class.pitch() + row].copy_from_slice(src);
                }
                stream.clone_htod(&host).map_err(|e| format!("{e:?}"))
            })
            .collect()
    }

    fn load(
        frames: &Vec<CudaSlice<u8>>,
        k: usize,
        (y0, y1): (u16, u16),
        _width: u16,
        picture: &mut NvencPicture,
    ) -> Result<(), String> {
        picture
            .copy_rows(&frames[k], u32::from(y0), u32::from(y1))
            .map_err(|e| format!("{e:?}"))
    }
}

/// The frames, RGBA.
pub fn frames(content: Content, (w, h): (u16, u16)) -> Vec<Vec<u8>> {
    let (wu, hu) = (usize::from(w), usize::from(h));
    (0..FRAMES)
        .map(|k| {
            let mut f = vec![0u8; wu * hu * 4];
            match content {
                Content::Motion => {
                    let (bx, by) = ((k * wu / 40) % wu.max(1), (k * hu / 50) % hu.max(1));
                    for y in 0..hu {
                        for x in 0..wu {
                            let px = &mut f[(y * wu + x) * 4..][..4];
                            let inside = x >= bx && x < bx + wu / 5 && y >= by && y < by + hu / 5;
                            px.copy_from_slice(&if inside {
                                [250, 240, 20, 255]
                            } else {
                                [
                                    ((x + 8 * k) % 256) as u8,
                                    ((y + 4 * k) % 256) as u8,
                                    ((x + y + 12 * k) % 256) as u8,
                                    255,
                                ]
                            });
                        }
                    }
                }
                Content::Office => {
                    // Glyph rows on a light ground, shifted a line at each of the frames' two
                    // scrolls, and a typed line of k + 1 glyphs.
                    let shift = k / 15;
                    for y in 0..hu {
                        let line = y / 16 + shift;
                        for x in 0..wu {
                            let glyph = x / 8;
                            let seed = (line * 131 + glyph * 31) % 97;
                            let ink = y % 16 >= 3
                                && y % 16 < 13
                                && x % 8 >= 1
                                && x % 8 < 7
                                && seed % 5 != 0
                                && (seed + x % 8 + y % 16) % 3 == 0;
                            let typed = y / 16 == 2 && glyph <= k;
                            let v = if ink || (typed && (x + y) % 3 == 0) {
                                30
                            } else {
                                235
                            };
                            f[(y * wu + x) * 4..][..4].copy_from_slice(&[v, v, v, 255]);
                        }
                    }
                }
            }
            f
        })
        .collect()
}

/// One stream's outcome.
#[derive(Debug, Default)]
struct Outcome {
    frames: u64,
    bytes: u64,
    encode_ms: Vec<f64>,
    idr: Vec<(usize, f64)>,
    error: Option<String>,
}

fn percentile(v: &mut [f64], p: usize) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[(v.len() - 1) * p / 100]
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Runs the bench: its JSON (without the device's keys, which the caller adds), or an error.
pub fn run<D: Bench>(device: Arc<D>, p: Params) -> Result<serde_json::Value, String> {
    let geometry = Geometry::fit(p.size.0, p.size.1, Rung::Native.fit_box());
    let frames = Arc::new(device.prepare(&frames(p.content, p.size), &geometry)?);
    let settings = Settings {
        qp_floor: 0,
        bitrate: salsa_encode::backend::bitrate(&geometry),
        max_fps: p.fps as f32,
        layers: 1,
        qp: None,
    };
    let start = Instant::now() + Duration::from_millis(200);
    let threads: Vec<_> = (0..p.streams)
        .map(|_| {
            let (device, frames) = (device.clone(), frames.clone());
            std::thread::spawn(move || stream::<D>(device, frames, geometry, settings, p, start))
        })
        .collect();
    let outcomes: Vec<Outcome> = threads
        .into_iter()
        .map(|t| {
            t.join().unwrap_or_else(|_| Outcome {
                error: Some("a stream panicked".into()),
                ..Default::default()
            })
        })
        .collect();
    if let Some(e) = outcomes.iter().find_map(|o| o.error.clone()) {
        return Err(e);
    }
    let secs = f64::from(p.seconds);
    let mut fps: Vec<f64> = outcomes.iter().map(|o| o.frames as f64 / secs).collect();
    let mut kbps: Vec<f64> = outcomes
        .iter()
        .map(|o| o.bytes as f64 * 8.0 / secs / 1000.0)
        .collect();
    let mut all: Vec<f64> = outcomes
        .iter()
        .flat_map(|o| o.encode_ms.iter().copied())
        .collect();
    let mut idr_bytes: Vec<f64> = outcomes
        .iter()
        .flat_map(|o| o.idr.iter().map(|i| i.0 as f64))
        .collect();
    let mut idr_ms: Vec<f64> = outcomes
        .iter()
        .flat_map(|o| o.idr.iter().map(|i| i.1))
        .collect();
    let budget_ms = 1000.0 / f64::from(p.fps);
    let kept_up = outcomes.iter().all(|o| {
        let mut ms = o.encode_ms.clone();
        o.frames as f64 / secs >= 0.98 * f64::from(p.fps) && percentile(&mut ms, 95) <= budget_ms
    });
    let fps_min = fps.iter().copied().fold(f64::INFINITY, f64::min);
    Ok(json!({
        "streams": p.streams,
        "size": [p.size.0, p.size.1],
        "fps": p.fps,
        "seconds": p.seconds,
        "content": p.content.name(),
        "fps_achieved": {"min": round(fps_min), "p50": round(percentile(&mut fps, 50))},
        "encode_ms": {"p50": round(percentile(&mut all, 50)), "p95": round(percentile(&mut all, 95))},
        "kbps": {"p50": round(percentile(&mut kbps, 50))},
        "idr": {
            "n": idr_bytes.len(),
            "bytes_p50": percentile(&mut idr_bytes, 50) as u64,
            "encode_ms_p50": round(percentile(&mut idr_ms, 50)),
        },
        "kept_up": kept_up,
        "units": salsa_ipc::encode::cost(p.size.0, p.size.1, p.fps) * p.streams,
    }))
}

/// One stream: its own session and picture, paced at `fps` from `start` for `seconds`.
fn stream<D: Bench>(
    device: Arc<D>,
    frames: Arc<D::Frames>,
    geometry: Geometry,
    settings: Settings,
    p: Params,
    start: Instant,
) -> Outcome {
    let mut out = Outcome::default();
    let mut backend = device.session(shared_for(&device));
    let mut picture = match backend.picture(Rung::Native, geometry) {
        Ok(picture) => picture,
        Err(e) => {
            out.error = Some(format!("{e:?}"));
            return out;
        }
    };
    let (w, h) = p.size;
    let period = Duration::from_secs(1) / p.fps;
    let end = start + Duration::from_secs(u64::from(p.seconds));
    let typed = (32.min(h), 48.min(h));
    for i in 0u64.. {
        let due = start + period * i as u32;
        let now = Instant::now();
        if due >= end || now >= end {
            break;
        }
        if due > now {
            std::thread::sleep(due - now);
        }
        let k = i as usize % FRAMES;
        let rows = match p.content {
            Content::Motion => (0, h),
            Content::Office if i % 75 == 0 => (0, h),
            Content::Office => typed,
        };
        let key = i == 0 || (p.idr_every > 0 && i % u64::from(p.idr_every) == 0);
        let t = Instant::now();
        let made = D::load(&frames, k, rows, w, &mut picture).and_then(|()| {
            picture
                .encode(&settings, i * 1000 / u64::from(p.fps), key)
                .map_err(|e| format!("{e:?}"))
        });
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        match made {
            Ok(Some(au)) => {
                out.frames += 1;
                out.bytes += au.data.len() as u64;
                out.encode_ms.push(ms);
                // The first is the stream's start, not --idr-every's.
                if au.key && i > 0 {
                    out.idr.push((au.data.len(), ms));
                }
            }
            Ok(None) => out.encode_ms.push(ms),
            Err(e) => {
                out.error = Some(e);
                return out;
            }
        }
    }
    out
}
