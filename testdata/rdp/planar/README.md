# RDP 6.0 bitmap streams (Planar) for `salsa frame`'s tests

`crates/salsa-frame`'s `frame_decodes_planar_bit_exact` decodes each stream here and compares the
pixels with what they must be (lossless codecs bit-exact).

## IronRDP's reference streams

`32x64_rgb_raw`, `64x24_argb_rle`, `64x35_ycocg_rle_ss`, `64x64_aycocg_rle`, `64x64_ycocg_raw_ss`
and `64x64_ycocg_rle_ss`: each `.bin` is a stream, and the `.bmp` beside it (24-bit, bottom-up)
holds its pixels. They are copied unchanged from ironrdp-graphics 0.11.0
(`src/rdp6/test_assets/`), which IronRDP's own decoder tests use. Licence: MIT or Apache-2.0, as
ironrdp-graphics (the IronRDP project, Devolutions). They cover raw and RLE planes, ARGB with an
alpha plane, and YCoCg with colour loss and chroma subsampling.

## Captured from FreeRDP's shadow server

`shadow_1024x768_idle.bin` and `shadow_800x600_text.bin`: whole-screen `WireToSurface1` Planar
payloads (RLE, no alpha) that FreeRDP 3.32.2's `freerdp-shadow-cli` sent to Salsa's RDP adapter,
taken from session recordings of `salsa-dev testenv rdp` (an Xvfb desktop with its xterm: idle at
1024 × 768; at 800 × 600 after some typing). `expected.json` holds, for each, the size and the
SHA-256 of the X screen's RGB bytes (rows top to bottom) that `xwd -root` read at the time: the
screen was the same before and after the capture. These are Salsa's own test captures.
