//! `salsa-dev gfx replay`: a recorded graphics stream (`.sgfx`, as `salsa
//! rdp probe --record` writes it) through the code a session runs: the adapter's
//! `gfx::decode_message` with one ZGFX history, its `Translator`, and `salsa frame`'s `Model`.
//!
//! - `--json` prints `{"ended", "detail", "messages", "gfx", "desktop", "picture", "decode_ms"}`,
//!   as the probe's report has them. `ended` is `end` when the whole file replayed, and otherwise
//!   `unsupported`, `protocol` or `display`.
//! - `--png` and `--rgb` write the picture.
//! - `--ops DIR` writes the replay's drawing operations for the oracle
//!   (`checks/27-rdp-windows-codecs/freerdp_oracle.c`), from the display messages the
//!   translator emitted and the model took: `DIR/ops.txt`, each codec payload in a file beside
//!   it, and each surface's pixels when the replay stopped.
//! - `--swp OUT` writes the display stream the translator emitted as a
//!   `.swpd` file: [`SWPD_HEADER`], then each channel-16 message as a 4-byte little-endian length
//!   and its bytes. The page's `replayDisplay` and the e2e tests read it.
//! - `--frames`, with `--json`, adds `"frames": [{"frame", "sha256"}, …]`: the model's picture
//!   after each `FrameEnd`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use ironrdp_graphics::zgfx;
use salsa_adapter::rdp::gfx::{self, Out, Translator};
use salsa_adapter::rdp::sgfx;
use salsa_frame::model::{Model, Surface};
use salsa_ipc::FailCode;
use salsa_proto::display::{DisplayMessage, Joiner, codec_name};
use serde_json::json;

/// What `salsa-dev gfx replay` takes.
#[derive(Debug, Clone, Default)]
pub struct Replay {
    pub file: PathBuf,
    pub json: bool,
    pub png: Option<PathBuf>,
    pub rgb: Option<PathBuf>,
    pub ops: Option<PathBuf>,
    /// `--swp OUT`.
    pub swp: Option<PathBuf>,
    /// `--frames`.
    pub frames: bool,
    /// `--profile`: the translator's profile, the recorded session's.
    pub profile: salsa_adapter::rdp::gfx::GfxProfile,
}

/// A `.swpd` file's first line: 16 bytes.
pub const SWPD_HEADER: &[u8; 16] = b"salsa-display 1\n";

/// A display stream as a `.swpd` file.
pub fn write_swpd(messages: &[Vec<u8>]) -> Vec<u8> {
    let mut out = SWPD_HEADER.to_vec();
    for m in messages {
        let len = u32::try_from(m.len()).expect("a display message is far under 4 GiB");
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(m);
    }
    out
}

/// A `.swpd` file's messages; a wrong first line or a cut record is refused.
pub fn read_swpd(file: &[u8]) -> Result<Vec<&[u8]>, String> {
    let Some(mut rest) = file.strip_prefix(SWPD_HEADER) else {
        return Err("not a .swpd file: its first line isn't \"salsa-display 1\"".into());
    };
    let mut messages = Vec::new();
    while !rest.is_empty() {
        let Some((len, tail)) = rest.split_first_chunk::<4>() else {
            return Err(format!("record {} is cut short", messages.len() + 1));
        };
        let len = u32::from_le_bytes(*len) as usize;
        if tail.len() < len {
            return Err(format!("record {} is cut short", messages.len() + 1));
        }
        messages.push(&tail[..len]);
        rest = &tail[len..];
    }
    Ok(messages)
}

/// The oracle's operations, as they are written.
struct Ops {
    dir: PathBuf,
    text: String,
    payloads: u32,
    /// The oracle takes each `Codec` whole: its parts joined.
    joiner: Joiner,
}

impl Ops {
    fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        Ok(Self {
            dir: dir.to_owned(),
            text: String::new(),
            payloads: 0,
            joiner: Joiner::default(),
        })
    }

    /// The lines for one display message the model took.
    fn message(&mut self, m: &DisplayMessage) -> Result<()> {
        // The model took it, so its parts join.
        let Some(m) = self.joiner.join(m).map_err(|e| anyhow!(e.0))? else {
            return Ok(());
        };
        let out = &mut self.text;
        match m.as_ref() {
            DisplayMessage::CreateSurface {
                surface,
                width,
                height,
            } => writeln!(out, "surface {surface} {width} {height}")?,
            DisplayMessage::DeleteSurface { surface } => writeln!(out, "delete {surface}")?,
            DisplayMessage::Codec(c) => {
                let name = codec_name(c.codec).ok_or_else(|| anyhow!("codec {}", c.codec))?;
                self.payloads += 1;
                let file = format!("{:06}.bin", self.payloads);
                let path = self.dir.join(&file);
                std::fs::write(&path, &c.payload)
                    .with_context(|| format!("writing {}", path.display()))?;
                writeln!(
                    out,
                    "codec {name} {} {} {} {} {} {file}",
                    c.surface, c.x, c.y, c.width, c.height
                )?;
            }
            DisplayMessage::SolidFill {
                surface,
                color: [r, g, b],
                rects,
            } => {
                for [x, y, w, h] in rects.as_chunks::<4>().0 {
                    writeln!(out, "fill {surface} {r} {g} {b} {x} {y} {w} {h}")?;
                }
            }
            DisplayMessage::SurfaceToSurface {
                source,
                rect: [x, y, w, h],
                destination,
                points,
            } => {
                for [dx, dy] in points.as_chunks::<2>().0 {
                    writeln!(out, "copy {source} {x} {y} {w} {h} {destination} {dx} {dy}")?;
                }
            }
            DisplayMessage::SurfaceToCache {
                surface,
                slot,
                rect: [x, y, w, h],
            } => writeln!(out, "cache {slot} {surface} {x} {y} {w} {h}")?,
            DisplayMessage::CacheToSurface {
                slot,
                surface,
                points,
            } => {
                for [x, y] in points.as_chunks::<2>().0 {
                    writeln!(out, "paste {slot} {surface} {x} {y}")?;
                }
            }
            DisplayMessage::EvictCache { slot } => writeln!(out, "evict {slot}")?,
            // A translated stream is never packed: packing is a viewer's, at the edge.
            DisplayMessage::Packed { data, .. } => writeln!(out, "packed {}", data.len())?,
            // The epoch, the layout, the places and the frames draw nothing on a surface, and a
            // part was joined into its `Codec` above.
            DisplayMessage::CodecPart(_)
            | DisplayMessage::Epoch { .. }
            | DisplayMessage::Layout { .. }
            | DisplayMessage::MapSurfaceToOutput { .. }
            | DisplayMessage::FrameBegin { .. }
            | DisplayMessage::FrameEnd { .. } => {}
        }
        Ok(())
    }

    /// The `end` lines: each surface that still exists, in order of id, with its pixels.
    fn finish(mut self, model: &Model) -> Result<()> {
        for s in model.surfaces() {
            let file = format!("end-{}.rgb", s.id);
            let path = self.dir.join(&file);
            std::fs::write(&path, s.rgb())
                .with_context(|| format!("writing {}", path.display()))?;
            writeln!(self.text, "end {} {} {} {file}", s.id, s.width, s.height)?;
        }
        let path = self.dir.join("ops.txt");
        std::fs::write(&path, self.text).with_context(|| format!("writing {}", path.display()))
    }
}

/// The picture as an 8-bit RGB PNG.
fn write_png(path: &Path, picture: &Surface) -> Result<()> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        picture.width.into(),
        picture.height.into(),
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&picture.rgb())?;
    writer.finish()?;
    Ok(())
}

/// Replays the recording, prints its report or summary, and writes what was asked for. `Ok(true)`
/// when the whole file replayed (`ended` is `end`).
pub fn replay(args: &Replay) -> Result<bool> {
    let report = run(args)?;
    if args.json {
        println!("{report}");
    } else {
        let what = args.file.display().to_string();
        print!("{}", salsa_adapter::rdp::watch::summary(&what, &report));
    }
    Ok(report["ended"] == "end")
}

/// The replay: its report, with the files it writes written.
pub fn run(args: &Replay) -> Result<serde_json::Value> {
    let bytes =
        std::fs::read(&args.file).with_context(|| format!("reading {}", args.file.display()))?;
    let messages = sgfx::read(&bytes).map_err(|e| anyhow!("{}: {e}", args.file.display()))?;
    let mut ops = args.ops.as_deref().map(Ops::new).transpose()?;
    let mut zgfx = zgfx::Decompressor::new();
    let mut scratch = Vec::new();
    let mut translator = Translator::with_profile(args.profile);
    let mut model = Model::default();
    let mut desktop = None;
    // Why the replay stopped before the file's end, if it did.
    let mut stopped: Option<(&'static str, String)> = None;
    // `--swp`'s display stream, and `--frames`' pictures.
    let mut stream: Vec<Vec<u8>> = Vec::new();
    let mut frames = Vec::new();
    'messages: for message in &messages {
        let mut outs = Vec::new();
        translator.counts.wire_bytes += message.len() as u64;
        // What was translated before a PDU that breaks is still applied, as a session emits it.
        let translated = gfx::decode_message(&mut zgfx, message, &mut scratch).and_then(|pdus| {
            pdus.into_iter()
                .try_for_each(|pdu| translator.translate(pdu, &mut outs))
        });
        for out in outs {
            let Out::Display(m) = out else { continue };
            if let DisplayMessage::Layout { width, height } = m {
                desktop = Some(json!({"width": width, "height": height}));
            }
            if args.swp.is_some() {
                stream.push(m.encode());
            }
            if let Err(e) = model.apply(&m) {
                stopped = Some(("display", e.to_string()));
                break 'messages;
            }
            if let (true, DisplayMessage::FrameEnd { frame }) = (args.frames, &m) {
                let sha256 = salsa_frame::picture_json(&model)["sha256"].clone();
                frames.push(json!({"frame": frame, "sha256": sha256}));
            }
            if let Some(ops) = &mut ops {
                ops.message(&m)?;
            }
        }
        if let Err(broken) = translated {
            let ended = match broken.code {
                FailCode::TargetUnsupported => "unsupported",
                _ => "protocol",
            };
            stopped = Some((ended, broken.detail));
            break;
        }
    }
    let (ended, detail) = match stopped {
        Some((ended, detail)) => (ended, Some(detail)),
        None => ("end", None),
    };
    if let Some(path) = &args.swp {
        std::fs::write(path, write_swpd(&stream))
            .with_context(|| format!("writing {}", path.display()))?;
    }
    let mut report = json!({
        "ended": ended,
        "detail": detail,
        "messages": messages.len(),
        "gfx": translator.counts.json(),
        "desktop": desktop,
        "picture": salsa_frame::picture_json(&model),
        "decode_ms": model.decode_json(),
    });
    if args.frames {
        report["frames"] = json!(frames);
    }
    if let Some(ops) = ops {
        ops.finish(&model)?;
    }
    let picture = model.picture().filter(|_| !report["picture"].is_null());
    for (path, png) in [(&args.png, true), (&args.rgb, false)] {
        let Some(path) = path else { continue };
        let picture = picture
            .ok_or_else(|| anyhow!("no frame ended: there is no picture for {}", path.display()))?;
        if png {
            write_png(path, picture)
        } else {
            std::fs::write(path, picture.rgb()).map_err(Into::into)
        }
        .with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../testdata/rdp/gfx/{name}"))
    }

    /// The display messages the adapter's translator emits for a recording.
    fn translated(file: &Path) -> Vec<Vec<u8>> {
        let bytes = std::fs::read(file).unwrap();
        let mut zgfx = zgfx::Decompressor::new();
        let mut scratch = Vec::new();
        let mut translator = Translator::new();
        let mut out = Vec::new();
        for message in sgfx::read(&bytes).unwrap() {
            let mut outs = Vec::new();
            for pdu in gfx::decode_message(&mut zgfx, message, &mut scratch).unwrap() {
                translator.translate(pdu, &mut outs).unwrap();
            }
            out.extend(outs.into_iter().filter_map(|o| match o {
                Out::Display(m) => Some(m.encode()),
                _ => None,
            }));
        }
        out
    }

    /// Windows sends Progressive in passes (a `TILE_FIRST` at a reduced
    /// quality, then a `TILE_UPGRADE` to full quality). Replayed through `salsa frame`'s model,
    /// some `FrameEnd` leaves tiles refining, both kinds of pass are counted, and each tile's last
    /// pass is final: nothing is still refining once the recording ends.
    ///
    /// Every Progressive tile of the hosts' Text fixtures but one is a whole-quality
    /// `TILE_FIRST`: the passes are in `server2025-drag-text.sgfx` (Server 2025, a window drag),
    /// which this replays; Server 2022's fixture is replayed too, all of its passes final.
    #[test]
    fn windows_progressive_passes_are_seen_refining() {
        let mut model = Model::default();
        for bytes in translated(&fixture("hosts/server2022-text.sgfx")) {
            model
                .apply(&DisplayMessage::decode(&bytes).unwrap())
                .unwrap();
        }
        assert_eq!(model.refining.passes_partial, 0);
        assert!(model.refining.passes_final > 0);
        let file = fixture("hosts/server2025-drag-text.sgfx");
        let mut model = Model::default();
        let (mut frame_ends, mut refining_ends, mut most) = (0, 0, 0);
        for bytes in translated(&file) {
            let m = DisplayMessage::decode(&bytes).unwrap();
            model.apply(&m).unwrap();
            if matches!(m, DisplayMessage::FrameEnd { .. }) {
                frame_ends += 1;
                // The replay takes milliseconds: no tile's pass is 2 s old.
                let n = model.refining.count(std::time::Instant::now());
                if n > 0 {
                    refining_ends += 1;
                    most = most.max(n);
                }
            }
        }
        let (partial, fin) = (model.refining.passes_partial, model.refining.passes_final);
        eprintln!(
            "{frame_ends} FrameEnds, {refining_ends} left tiles refining (at most {most}); passes: \
             {partial} partial, {fin} final"
        );
        assert!(refining_ends > 0, "no FrameEnd left a tile refining");
        assert!(
            partial > 0 && fin > 0,
            "passes: {partial} partial, {fin} final"
        );
        // Every tile Windows upgraded ended on a final pass (its last pass is
        // final by the rule). Two tiles' reduced first pass (payload 270, tiles (12, 1) and
        // (13, 1)) was overdrawn by ClearCodec and never upgraded: they stop counting 2 s later.
        let now = std::time::Instant::now();
        assert_eq!(
            model.refining.count(now),
            2,
            "the two tiles Windows never upgraded"
        );
        assert_eq!(
            model.refining.count(now + salsa_frame::tiles::REFINE_FOR),
            0
        );
    }

    /// T5f: Windows' passes, replayed through `salsa frame`'s model. After each `FrameEnd`, the
    /// tiles that hold Progressive state are exactly those still refining (a tile frees its
    /// coefficients and signs at its final pass), while each tile that took data keeps its sub-band
    /// reference. Server 2022's whole-quality tiles leave no state at all.
    #[test]
    fn windows_progressive_tiles_free_their_state_at_their_final_pass() {
        let mut model = Model::default();
        for bytes in translated(&fixture("hosts/server2022-text.sgfx")) {
            model
                .apply(&DisplayMessage::decode(&bytes).unwrap())
                .unwrap();
        }
        let (states, references) = model.progressive_state();
        assert_eq!(states, 0);
        assert!(references > 0);

        let mut model = Model::default();
        let (mut most_states, mut most_references) = (0, 0);
        for bytes in translated(&fixture("hosts/server2025-drag-text.sgfx")) {
            let m = DisplayMessage::decode(&bytes).unwrap();
            model.apply(&m).unwrap();
            if matches!(m, DisplayMessage::FrameEnd { .. }) {
                // The replay takes milliseconds: no tile's pass is 2 s old.
                let refining = model.refining.count(std::time::Instant::now()) as usize;
                let (states, references) = model.progressive_state();
                assert_eq!(states, refining, "{m:?}");
                most_states = most_states.max(states);
                most_references = most_references.max(references);
            }
        }
        let (states, references) = model.progressive_state();
        eprintln!(
            "at most {most_states} tile states and {most_references} references; at the end \
             {states} and {references}"
        );
        assert!(most_states > 0);
        // The two tiles Windows never upgraded (`windows_progressive_passes_are_seen_refining`).
        assert_eq!(states, 2);
        assert!(references > states);
    }

    /// A window's drag and its shadow, on `server2025-drag-text.sgfx`. After its first 25 records
    /// the restored window's bottom border is row 292 at x 512–924, with its one-pixel shadow on
    /// row 293 (a lossless Progressive pass, payload 42). The window then moves away: Windows
    /// redraws rows 20–292 (payloads 70 and 71, whose one-pixel REGION rectangle the vendored
    /// decoder's fix draws), but never row 293. Its only later commands there are cache pastes of
    /// tiles it cached right after payload 42. So row 292 ends as wallpaper, while row 293 keeps
    /// the shadow's faint line, byte for byte as the host left it, which FreeRDP draws too.
    #[test]
    fn drag_fixture_row_292_is_redrawn_and_row_293_is_the_hosts() {
        let bytes = std::fs::read(fixture("hosts/server2025-drag-text.sgfx")).unwrap();
        let mut zgfx = zgfx::Decompressor::new();
        let mut scratch = Vec::new();
        let mut translator = Translator::new();
        let mut model = Model::default();
        let mut at_25 = None;
        for (n, message) in sgfx::read(&bytes).unwrap().into_iter().enumerate() {
            let mut outs = Vec::new();
            for pdu in gfx::decode_message(&mut zgfx, message, &mut scratch).unwrap() {
                translator.translate(pdu, &mut outs).unwrap();
            }
            for o in outs {
                if let Out::Display(m) = o {
                    model.apply(&m).unwrap();
                }
            }
            if n + 1 == 25 {
                at_25 = Some(model.picture().unwrap().rgb());
            }
        }
        let (early, end) = (at_25.unwrap(), model.picture().unwrap().rgb());
        const W: usize = 1254;
        let px = |rgb: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = 3 * (y * W + x);
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        // How far a row stands out of its neighbours at x 512-924: the mean, over x, of the
        // largest channel's distance from the average of the rows above and below.
        let line = |rgb: &[u8], y: usize| -> f64 {
            let total: f64 = (512..=924)
                .map(|x| {
                    let (a, r, b) = (px(rgb, x, y - 1), px(rgb, x, y), px(rgb, x, y + 1));
                    (0..3)
                        .map(|c| {
                            (f64::from(r[c]) - (f64::from(a[c]) + f64::from(b[c])) / 2.0).abs()
                        })
                        .fold(0.0, f64::max)
                })
                .sum();
            total / 413.0
        };
        assert!(
            line(&early, 292) > 40.0,
            "the border: {}",
            line(&early, 292)
        );
        assert!(
            (512..=924).all(|x| px(&end, x, 292) != px(&early, x, 292)),
            "row 292 is redrawn after the drag"
        );
        assert!(
            line(&end, 292) < 8.0,
            "no line on row 292: {}",
            line(&end, 292)
        );
        for x in 512..=924 {
            assert_eq!(px(&end, x, 293), px(&early, x, 293), "row 293 at x {x}");
        }
        assert!(
            line(&end, 293) > 5.0,
            "the shadow's faint line: {}",
            line(&end, 293)
        );
    }

    /// Every real host's recording (`testdata/rdp/gfx/hosts/`) replays, in its
    /// manifest's profile, to its end, with its manifest's codecs and its recorded picture.
    #[test]
    fn host_fixtures_replay_to_their_recorded_pictures() {
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture("hosts/manifest.json")).unwrap())
                .unwrap();
        let fixtures = manifest["fixtures"].as_array().unwrap();
        assert!(fixtures.len() >= 4, "{manifest}");
        for f in fixtures {
            let name = f["file"].as_str().unwrap();
            let profile = f["profile"].as_str().unwrap();
            let profile = salsa_adapter::rdp::gfx::GfxProfile::parse(profile)
                .unwrap_or_else(|| panic!("{name}: profile {profile}"));
            let replayed = run(&Replay {
                file: fixture(&format!("hosts/{name}")),
                json: true,
                profile,
                ..Replay::default()
            });
            // A host's AVC is drawn by salsa frame's H.264 decoder, which is a cargo feature: a
            // build without it stops at the first view, saying why.
            let avc = (f["codecs"].as_array().unwrap().iter())
                .any(|c| c.as_str().unwrap().starts_with("avc"));
            if avc && !salsa_frame::h264::DECODES {
                let said = match replayed {
                    Ok(report) => {
                        assert_ne!(report["ended"], "end", "{name}");
                        report["detail"].to_string()
                    }
                    Err(e) => format!("{e:#}"),
                };
                assert!(said.contains("no H.264 decoder"), "{name}: {said}");
                continue;
            }
            let report = replayed.unwrap();
            assert_eq!(report["ended"], "end", "{name}: {}", report["detail"]);
            assert_eq!(
                report["picture"]["sha256"], f["picture_sha256"],
                "{name}: its picture"
            );
            let mut codecs: Vec<&str> = report["gfx"]["codecs"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            codecs.sort_unstable();
            let mut want: Vec<&str> = f["codecs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap())
                .collect();
            want.sort_unstable();
            assert_eq!(codecs, want, "{name}: its codecs");
        }
    }

    /// `--swp` writes the display stream the translator emitted, which reads
    /// back message for message; `--frames` gives one SHA-256 for each `FrameEnd`, the last equal
    /// to `picture`'s. A wrong first line and a cut record are refused.
    #[test]
    fn gfx_replay_writes_the_display_stream() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["shadow-progressive.sgfx", "windows-clearcodec.sgfx"] {
            let out = dir.path().join(format!("{name}.swpd"));
            let report = run(&Replay {
                file: fixture(name),
                json: true,
                swp: Some(out.clone()),
                frames: true,
                ..Replay::default()
            })
            .unwrap();
            assert_eq!(report["ended"], "end", "{name}: {report}");
            let file = std::fs::read(&out).unwrap();
            assert!(file.starts_with(b"salsa-display 1\n"));
            let read = read_swpd(&file).unwrap();
            let want = translated(&fixture(name));
            assert_eq!(read.len(), want.len(), "{name}");
            assert!(read.iter().zip(&want).all(|(a, b)| *a == &b[..]), "{name}");
            // One SHA-256 a FrameEnd, in order, the last the picture's.
            let ends: Vec<u64> = want
                .iter()
                .filter_map(|m| match DisplayMessage::decode(m) {
                    Ok(DisplayMessage::FrameEnd { frame }) => Some(frame),
                    _ => None,
                })
                .collect();
            let frames = report["frames"].as_array().unwrap();
            assert_eq!(frames.len(), ends.len(), "{name}");
            for (f, n) in frames.iter().zip(&ends) {
                assert_eq!(f["frame"], *n);
                assert_eq!(f["sha256"].as_str().unwrap().len(), 64);
            }
            assert_eq!(
                frames.last().unwrap()["sha256"],
                report["picture"]["sha256"],
                "{name}"
            );
            // Without --frames, no "frames".
            let plain = run(&Replay {
                file: fixture(name),
                json: true,
                ..Replay::default()
            })
            .unwrap();
            assert!(plain.get("frames").is_none());
        }
        // Refusals: a wrong first line, and a record cut short (its length, or its bytes).
        let good = write_swpd(&[vec![1, 2, 3], vec![4]]);
        assert_eq!(read_swpd(&good).unwrap(), [&[1u8, 2, 3][..], &[4][..]]);
        assert_eq!(read_swpd(SWPD_HEADER).unwrap().len(), 0);
        let mut wrong = good.clone();
        wrong[14] = b'2';
        assert!(read_swpd(&wrong).unwrap_err().contains("first line"));
        assert!(read_swpd(b"salsa-gfx 1\n").is_err());
        for cut in [good.len() - 1, good.len() - 2, 16 + 2, 16 + 4 + 1] {
            assert!(
                read_swpd(&good[..cut]).unwrap_err().contains("cut short"),
                "{cut}"
            );
        }
    }
}
