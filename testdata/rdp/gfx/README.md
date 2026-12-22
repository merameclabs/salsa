# RDP graphics fixtures

Recorded and captured graphics-pipeline (MS-RDPEGFX) data, for the tests of the adapter's relay
and of `salsa frame`, and for `checks/27-rdp-windows-codecs/differential.sh`.

## `haven/`: Windows' own PDUs

Five files from IronRDP's repository, unchanged:

- **Source:** <https://github.com/Devolutions/IronRDP> at commit
  `d5e70f02b670dbe79ad7ef47203bfa82d32c16f4`, `crates/ironrdp-testsuite-core/test_data/egfx/haven/`.
- **Licence:** MIT OR Apache-2.0, as that crate's.
- **What they are:** captures from live Windows Server 2025 and Windows 11 24H2 sessions, made
  with [Haven](https://github.com/GlassHaven/Haven)'s `rdp-cli`. Each file is one GFX PDU, as it
  was after ZGFX decompression.

| File | PDU | SHA-256 |
|---|---|---|
| `create_surface_1280x800_context.bin` | `CreateSurface`: surface 0, 1280 × 800, ARGB | `35277d088bdc8dd25b1067e30ad31411271463bf8f09aa68d76e3f57812f7c27` |
| `wts1_64x32_taskbar_strip.bin` | `WireToSurface1`, ClearCodec, 64 × 32 at (0, 768) | `e55b9dcf82769c295a35c3a6f3366d8d05a2873fd5cfabcde9163ef760e1d81c` |
| `wts1_64x64_clearcodec_tile.bin` | `WireToSurface1`, ClearCodec, 64 × 64 at (128, 192) | `5b72854bf5c3b3ddcfb7b94e5d9aa2c45afe405ff5a80d56007b1c0e03871d41` |
| `wts1_576x128_nscodec_subregion.bin` | `WireToSurface1`, ClearCodec with an NSCodec subcodec, 576 × 128 at (64, 64) | `7f955f264847d911db1781cf6e3edf32ad1c6077b04afe4de9f35f8eca7894ca` |
| `wts1_8x4_micro_tile.bin` | `WireToSurface1`, ClearCodec, 8 × 4 at (374, 521) | `f9af8056a9d51094e8725c358967e22673ec4824332a1050b599cc176703cf80` |

A `WireToSurface1` file's codec payload is the file from byte 25 on. The 8 × 4 payload needs
V-bar cache entries that earlier payloads of its session made, so it fails alone: it is the
negative test (`frame_clearcodec_keeps_its_caches`), and isn't in the fixture below.

## `windows-clearcodec.sgfx`: a stream around them

A recording (`.sgfx`: the line `salsa-gfx 1`, then each message of the graphics channel as a
4-byte little-endian length and its bytes) of five messages, each wrapped with ZGFX's
uncompressed framing:

1. `CapabilitiesConfirm`: V10.7 with `AVC_DISABLED | SCALEDMAP_DISABLE`;
2. `ResetGraphics`: 1280 × 800, one primary monitor;
3. `create_surface_1280x800_context.bin`;
4. `MapSurfaceToOutput`: surface 0 at (0, 0);
5. `StartFrame` 1, the three `wts1` files above the 8 × 4 one in the table's order, `EndFrame` 1.

Its picture is 1280 × 800, black but for the three rects: the top of an SConfig window ("SConfig:
Windows Server 2025 Standard Evaluation", then the instance's default computer name) at (64, 64). The SHA-256 of its RGB
bytes is `03ab3e3927b9610e2b3586f4795479af616d1305fc6fdf3741d1704d5dbc3090`, on which IronRDP's
and FreeRDP's decoders agree.

**How it was made:** by test code. `gfx_fixture_windows_clearcodec_is_current` (salsa-adapter)
builds the stream from `haven/` and compares it with this file. To write it again:

```sh
SALSA_WRITE_FIXTURES=1 cargo nextest run -p salsa-adapter gfx_fixture_windows_clearcodec_is_current
```

To look at it: `target/debug/salsa-dev gfx replay testdata/rdp/gfx/windows-clearcodec.sgfx --png
/tmp/windows.png`.

## `server2025-epoch.sgfx`: a confirm with no reset

8 s of `salsa rdp probe server2025 --seconds 8 --epoch --record` on the AWS lab's Windows Server
2025 (build 10.0.26100.34034, GFX 10.7, the Text profile), with the interop matrix's workload
maximized, made at the commit that follows such a confirm. At 4 s
the probe re-advertised; Windows confirmed in 87 ms and sent no `ResetGraphics`,
then drew on with a ClearCodec stream whose V-bar storage starts again, though no payload says
so. 127 frames: ClearCodec 91 payloads, Progressive 236; the largest payload 66,135 bytes.

`gfx_server2025_confirm_without_a_reset_replays` (salsa-adapter) replays it: the first ClearCodec
payload after the confirm is given `FLAG_CACHE_RESET`, and the picture's SHA-256 is
`e5dd8adf7476bfbe5f58987c19b686083307ed4b952c3164e03e8cde0433499c`, the one the probe drew live
(the workload and the taskbar, no instance details). Without the flag, `salsa frame` refuses a
ClearCodec payload after the confirm. It isn't among `hosts/`: FreeRDP's oracle, which
`42.s1.fixtures` runs on those, keeps its V-bar storage and so draws this stream wrongly.

## `shadow-progressive.*`: FreeRDP's shadow server sending Progressive

- `shadow-progressive.sgfx`: about a second (31 frames) of `salsa rdp probe --record` on a
  `salsa-dev testenv rdp --size 320x200 --codec progressive`: an xterm that shows `echo salsa`
  and its output. Every frame is one `WireToSurface2` for the whole screen.
- `shadow-progressive.rgb`: the X screen the server showed, 320 × 200 × 3 bytes (R, G, B, rows
  top to bottom), from `xwd` through
  `checks/27-rdp-windows-codecs/xwd_to_rgb.py`. The recording replays to within 45 dB
  of it (`gfx_shadow_progressive_recording_replays`): Progressive is lossy.
- `shadow-progressive-first.bin`: the recording's first Progressive payload (`salsa-dev gfx
  replay --ops`'s `000001.bin`), for `salsa frame`'s own tests. It is the blank screen the server
  starts with, before its first capture: 20 tiles, near black. The screen itself comes with the
  second frame.

**How they were made:** `nix develop -c bash testdata/rdp/gfx/make-shadow-progressive.sh`, after
`cargo build --release`. A new run gives other bytes (the certificate, the timing), so the three
files are committed together.

A recording holds what was on the screen while it was made. These hold a test xterm and nothing
else.

## `compositor.sgfx`: everything the browser's compositor does

A recording, in the same form, of GFX PDUs built by test code, for the e2e test that compares the
page's WebGL2 compositor with `salsa frame` frame by frame (`salsa-dev gfx replay --swp`, then the
page's `replayDisplay`):

- a `ResetGraphics` to 400 × 300, and three surfaces placed so that they overlap; surface 0 is
  placed again later, which brings it to the top;
- every codec: Uncompressed, Planar (IronRDP's `BitmapStreamEncoder`), ClearCodec
  (`ClearCodecEncoder`), Alpha, and Progressive (`shadow-progressive-first.bin` on a 320 × 200
  surface);
- `SolidFill`s, `SurfaceToSurface` between surfaces and within one with overlap, `SurfaceToCache`,
  a store into a filled slot, `CacheToSurface` at several points, and `EvictCacheEntry`;
- a fill outside any frame, which the adapter wraps in a frame of its own;
- a `DeleteSurface`, the surface created again at another size, and a second `ResetGraphics` to
  352 × 240.

**How it was made:** by test code. `gfx_fixture_compositor_is_current` (salsa-adapter) builds the
stream and compares it with this file. To write it again:

```sh
SALSA_WRITE_FIXTURES=1 cargo nextest run -p salsa-adapter gfx_fixture_compositor_is_current
```

## `server2019-progressive/`: a frame that redrew stale tiles

Three Progressive payloads (`1.bin` to `3.bin`, each a `WireToSurface2`'s bitmap data) from a
Windows Server 2019 recording of the interop matrix (the cell `server2019`, its Text probe, build
10.0.17763.9487), on a 1024 × 768 surface with the first logon's "Networks" flyout at x 678 to 1023:

- `1.bin` (its own frame): `TILE_FIRST`s over the desktop, column 10 (x 640 to 703) among them;
- `2.bin` and `3.bin` (one frame): column 10's rows 0 to 9 again, as difference-mode
  `TILE_FIRST`s whose REGION rect is x 678 to 703 only; then other tiles, with a rect that covers
  x 0 to 677 of those rows.

FreeRDP draws a payload's own tiles only, so `3.bin` draws nothing of column 10's rows 0 to 9. The
stock ironrdp-graphics redrew every tile of the frame in each REGION, so it painted `2.bin`'s
tiles at x 640 to 677, up to 69 a channel from FreeRDP (`vendor/ironrdp-graphics/SALSA.md`).
`salsa-frame`'s `server2019_progressive_payload_draws_only_its_own_tiles` holds the fix. The
screen held the desktop's wallpaper, its icons and the flyout's edge: no instance details.

## `hosts/`: real Windows hosts' recordings

Whole probe recordings of the AWS lab's Windows Servers, with a `manifest.json`:
[`hosts/README.md`](hosts/README.md).
