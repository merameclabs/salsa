# Real hosts' graphics streams

Each `.sgfx` here is one probe's whole recording (`salsa rdp probe … --record`) of a real RDP host
in an AWS lab, made by its interop matrix, named `CELL-PROBE.sgfx`;
a cell's second recording is named `CELL-WHAT-PROBE.sgfx` (WHAT: lowercase letters, digits and
hyphens), such as `server2025-drag-text.sgfx`.
`manifest.json` lists each with its cell, probe, profile (the one it replays in), the host's build,
the GFX version it confirmed, its codecs, its size and SHA-256, the SHA-256 of `salsa frame`'s
picture at its end, and the commit the probe ran at. The record of the run is
`docs/reports/m2-interop.json`.

The gate replays every one:
- Rust's `host_fixtures_replay_to_their_recorded_pictures` (`crates/salsa-devkit/src/gfx.rs`), through
  the adapter's ZGFX and translator and `salsa frame`'s model, to its end and its picture;
- `42.s1.fixtures` runs FreeRDP's oracle (`differential.sh`) on every Text
  one, and checks the manifest against the files and the record;
- the e2e test `desktop-interop.spec.ts`: the page's compositor equals `salsa frame` frame by frame
  on the Text ones, and draws the H.264 ones within 33 dB of `salsa frame`'s last picture.

## What each holds

Every one but `server2025-gpo-video.sgfx` (1254 × 300) and `server2025-drag-text.sgfx` (1254 × 352),
both below, is a 1024 × 768 Windows Server desktop, logged on as the `salsa` account, with the
matrix's workload maximized over it: a text box with numbered lines
of "The quick brown fox jumps over the lazy dog while Salsa relays the pixels." and more typed at 8
characters a second, scrolled 20 lines every 5 s; a 480 × 270 gradient panel with a white box that
bounces, redrawn 30 times a second; and the taskbar. The workload hides the wallpaper, where EC2's
launch agent writes the instance's addresses: no address, instance id or account but `salsa` is on
screen.

| File | Cell (host) | Build | GFX | Profile | Codecs | What it shows |
|---|---|---|---|---|---|---|
| `server2016-gpo-video.sgfx` | `server2016-gpo` (Windows Server 2016, AVC GPO) | 10.0.14393.9688 | 10.2 | video | avc444 | the workload with the AVC GPO, the whole screen as H.264 main views (4:2:0) |
| `server2016-text.sgfx` | `server2016` (Windows Server 2016) | 10.0.14393.9688 | 10.2 | text | clearcodec, progressive, uncompressed | the workload, its text and gradient decoded from ClearCodec and Progressive |
| `server2019-text.sgfx` | `server2019` (Windows Server 2019) | 10.0.17763.9487 | 10.6 | text | clearcodec, progressive | the workload, its text and gradient decoded from ClearCodec and Progressive |
| `server2022-gpo-video.sgfx` | `server2022-gpo` (Windows Server 2022, AVC GPO) | 10.0.20348.5870 | 10.6 | video | avc444v2 | the workload with the AVC GPO, the whole screen as H.264 main views (4:2:0) |
| `server2022-text.sgfx` | `server2022` (Windows Server 2022) | 10.0.20348.5870 | 10.6 | text | clearcodec, progressive | the workload, its text and gradient decoded from ClearCodec and Progressive |
| `server2025-drag-text.sgfx` | `server2025` (Windows Server 2025) | 10.0.26100.33822 | 10.7 | text | clearcodec, progressive, uncompressed | a drag at 1254 × 352: the workload's window restored at the left after its title bar was dragged right and back, the desktop's icons, the taskbar and the wallpaper (EC2's Availability Zone and Architecture lines). Its Progressive REGIONs hold one-pixel-high rectangles, which the vendored decoder's fix draws (`vendor/ironrdp-graphics/SALSA.md`): row 292 right of the window is wallpaper. Row 293 at x 512–924 keeps a faint one-pixel line, the shadow of the window's old bottom edge, which Windows never redrew after the window moved (its last commands there paste tiles it cached before); FreeRDP draws it too |
| `server2025-gpo-video.sgfx` | `server2025-gpo` (Windows Server 2025, AVC GPO) | 10.0.26100.33822 | 10.7 | video | avc444v2 | the workload's top at 1254 × 300 (its Pause button, typed lines, the gradient's left part and the taskbar), as H.264 main views whose SPS pads the width to 32 |
| `server2025-text.sgfx` | `server2025` (Windows Server 2025) | 10.0.26100.33822 | 10.7 | text | clearcodec, progressive | the workload, its text and gradient decoded from ClearCodec and Progressive |

The Text ones (`*-text.sgfx`) are the Text profile (`AVC_DISABLED`): Windows sends ClearCodec for
text and UI, Progressive for the gradient and photos (whole-quality tiles for the workload's
gradient; in passes, a first pass at a reduced quality and then upgrades, for photo-like content
such as the wallpaper in `server2025-drag-text.sgfx`), and a few Uncompressed rects (Server 2016). The Video ones are the Video
profile on a host with the AVC GPO (`AVC444ModePreferred` = 1): Windows sends the whole screen as
AVC444 (Server 2016) or AVC444v2 (2019 and later), main views only (LC 1). The recording that showed a Progressive defect
(Server 2019, an earlier run, the first logon's flyout on screen) is kept as its three payloads,
`testdata/rdp/gfx/server2019-progressive/`, with a test of its own; these were recorded after the
fix. `server2025-gpo-video.sgfx` isn't the matrix's Video probe: it was recorded after the matrix, at
the page's default size in the harness, `salsa rdp probe server2025-gpo --size 1254x300 --seconds 8
--record --profile video`, at the commit that fixed what it showed. Windows pads an AVC444v2 SPS's
width to a multiple of 32 (80 macroblocks for 1254), which Salsa once refused as `target_protocol`;
the matrix's 1024 never meets it. `server2025-drag-text.sgfx` isn't the matrix's either: it was recorded
with `salsa rdp probe server2025 --seconds 45 --record --size 1254x352` during
a scripted drag of the workload's title bar. Its wallpaper shows EC2's Availability Zone
and Architecture lines, and no address, instance id or account but `salsa`.

## Making one again

1. Record a probe of a real host with the release build: `salsa rdp probe CELL --seconds 6
   --record --out DIR/CELL/text --state-dir DIR/state`, the host a target of that state directory,
   with the workload maximized on its desktop.
2. Copy its `gfx.sgfx` here as `CELL-PROBE.sgfx`, and add its entry to `manifest.json` (the fields
   the other entries have, from a replay and from the run's record).
3. Look at its picture: `target/release/salsa-dev gfx replay testdata/rdp/gfx/hosts/FILE --png
   /tmp/FILE.png` (`--profile video` for a Video one): the workload and the taskbar, no instance
   details.
4. Each file is at most 3 MiB and all of them at most 12 MiB. A larger one is recorded again with
   fewer `--seconds`.
5. Commit the record's cell with it: `s1.fixtures` checks that each fixture's cell is `pass` in
   `docs/reports/m2-interop.json` and that its commit is one HEAD contains.
