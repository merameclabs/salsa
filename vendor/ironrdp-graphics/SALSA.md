# ironrdp-graphics 0.11.0, with Progressive reconstructed in FreeRDP's precision

This is ironrdp-graphics 0.11.0 from crates.io (MIT OR Apache-2.0, Devolutions), vendored
and used through `[patch.crates-io]` in the workspace's `Cargo.toml`. `salsa frame`
(`crates/salsa-frame`) and the page's WASM codecs (`crates/salsa-codecs`) both decode
Progressive with it, so the two still agree pixel for pixel. Most of its changes are in
`src/progressive.rs`: how a tile's coefficients become pixels, and which tiles a payload draws.
The others are in `src/rfx.rs`, `src/pointer.rs` and `src/zgfx/mod.rs`, described further down.
Every other file is as published, but for `Cargo.lock`, `Cargo.toml.orig` and
`.cargo_vcs_info.json`, which are left out.

- `TileState::reconstruct_to_rgba` dequantizes with `dequantize_component_fixed`: each band
  shifted left by its quant value less 1, which is 11.5 fixed point, as FreeRDP's
  `progressive_rfx_decode_block` does. The stock crate dequantized to whole pixels
  (`2^(quant - 6)`, with rounding), so the inverse DWT's halvings lost five bits.
- `ycbcr_to_rgb` converts from 11.5 fixed point as FreeRDP's `yCbCrToRGB_16s8u_P3AC4R` does:
  RemoteFX's coefficients (1.402525, 0.714401, 0.343730, 1.769905) in 16-bit fixed point, `Y +
  4096`, and a shift right by 21. The stock crate used BT.601's (1.402, 0.714136, 0.344136, 1.772)
  with rounding.

- `ProgressiveDecoder::decode_bitmap` draws the tiles the payload decoded, each clipped to its
  REGION's rectangles, as FreeRDP's `progressive_decompress` does. The stock crate clipped every
  tile the surface had received in the RDPGFX frame (`frame_tiles`) to each REGION's rectangles,
  so a later payload of the frame redrew earlier payloads' tiles. Windows Server 2019 sent a
  column of difference-mode tiles with a rectangle over their right 26 pixels, then, in the same
  frame, a payload whose rectangle covered those tiles' left 38 pixels with tiles elsewhere: the
  stock crate painted the stale tiles there, up to 69 a channel from FreeRDP over 36,283 pixels
  (the real hosts' matrix, `testdata/rdp/gfx/hosts/server2019-text.sgfx`). `begin_frame` and
  `end_frame` still track the frame's tiles, which nothing draws from now: they stay to keep this
  patch small. So the crate's clipping-budget test that seeds `frame_tiles` with 11,000 tiles no
  longer reaches the budget through them.

- `ProgressiveDecoder::decode_bitmap` gives `Region::union_rectangle` the
  REGION's rectangles with exclusive right and bottom edges, and intersects each tile with the
  region's bands in exclusive coordinates, as FreeRDP's `progressive_decompress` does with
  `region16_union_rect` and `region16_intersect_rect`. `rectangle_processing::Region` is FreeRDP's
  `region16` ported, whose band arithmetic is exclusive (`band.bottom <= rect.top` means "below the
  band"), but the stock crate fed it inclusive edges. A one-pixel-high rectangle whose top was an
  earlier one-pixel band's (inclusive) bottom read as below that band, and was dropped: Windows
  Server 2025 sent `(207, 292, 67, 1)` then `(490, 292, 435, 1)` after a window drag, so row 292 of
  x 490–924 kept the window's old edge, 54 a channel from FreeRDP
  (`testdata/rdp/gfx/hosts/server2025-drag-text.sgfx`). `Region` itself is unchanged; nothing else
  in this crate or in Salsa uses it. Row 293 under it keeps a fainter line, the window's old
  shadow, which Windows never redrew (its last commands there are cache pastes), and FreeRDP
  draws too: `salsa-devkit`'s `drag_fixture_row_292_is_redrawn_and_row_293_is_the_hosts` holds both.

- `DecodedTile::final_pass` and `TileState::final_pass`: whether a tile's
  newest pass is final, its progressive quantization `ComponentCodecQuant::LOSSLESS` for Y, Cb
  and Cr (a `TILE_SIMPLE`, a pass of quality 0xFF, or one whose `quantProgVals` BitPos are all
  0). `salsa frame` counts the tiles still refining from it, which an agent's settle waits out.

- A tile keeps a `TileState` (its coefficients and signs, about 36 KB) only while its newest pass
  isn't final (T5f: Salsa's memory per desktop). The stock crate allocated one for every tile that
  took data and kept it for the surface's life: with its sub-band reference, about 62 KB a tile,
  31 MB at 1080p. A final pass leaves no bit to refine, and the next pass a server
  sends such a tile is a first one, which sets every field; a difference tile reads the sub-band
  reference (`references`, 24 KB a tile), which stays.
  - `decode_first_tile` (the `TILE_SIMPLE` and `TILE_FIRST` arms of `decode_tile_block`, made one)
    decodes a final pass in the decoder's one scratch `TileState` and frees any state the tile
    held. Freeing after the fact wasn't enough: FreeRDP's shadow server repaints every tile in each
    payload, so 510 states were allocated at once and the heap kept them resident.
  - A later REGION of the payload draws such a tile again from its reference, with the base
    quantization its pass used (`FinalTile`, kept for the payload).
  - `decode_bitmap` frees, at the payload's end, the state of a tile an upgrade made final.
  - A `TILE_UPGRADE` of a tile with no state (none yet, or freed) is skipped without allocating
    one, where the stock crate allocated an empty tile to skip it.
  - `SurfaceTiles::get_mut` and `held`, and `ProgressiveDecoder::tile_states` and
    `tile_references`, are new, for Salsa's tests.

Why the reconstruction: Windows sends Progressive in passes (a `TILE_FIRST` at a reduced quality,
then `TILE_UPGRADE`s) for some content, photo-like content above all: the Server 2019
recording of a first logon's flyout (`testdata/rdp/gfx/server2019-progressive/`) and the
Server 2025 window drag over the wallpaper (`server2025-drag-text.sgfx`, 574 partial passes). The
workload's text and gradient came as whole-quality tiles in the hosts' 2016, 2019 and 2022 Text
fixtures, and so did an agent's session on Server 2022 in a lab run. The
stock crate decoded a Server 2022 desktop 46.9 dB from FreeRDP (max 7 a channel, 91% of pixels),
under the FreeRDP oracle's bar of 50 dB. With this change it is 70.4 dB (max 1), and the first pass
alone 81.6 dB. Server 2025's Text fixture and FreeRDP's shadow server, which sends whole-quality
tiles, differed less (85 dB), which is why the gate hadn't seen it.

The crate's own unit tests weren't run here: their dev-dependencies (`bmp`, `expect-test`,
`bytemuck`) weren't in the build machine's cargo cache, and crates.io wasn't reachable. Some of
`progressive.rs`'s tests compare exact pixels from the old arithmetic. Salsa's tests and the FreeRDP
oracle (`checks/27-rdp-windows-codecs/differential.sh`) are what hold it.

- `rfx::TileDecoder::decode` (RemoteFX and NSCodec: `salsa frame` decodes a legacy host's
  RemoteFX surface bits and GFX's CAVIDEO with it) converts each pixel with Progressive's
  `ycbcr_to_rgb`, FreeRDP's arithmetic in i64 and clamped, made `pub(crate)` for it. The stock
  crate converted with the yuv crate's `rdp_yuv444_to_rgba`, which adds 4096 to an i16 luma: a
  tile whose coefficients a host made large overflowed it, a panic in the debug builds `just
  dev-ssh` runs (`salsa-frame`'s `remotefx_extreme_coefficients_clamp`). `RfxDecodeError::
  ColorConversion` is left in place, unused, to keep this patch small.

- `DecodedPointer`'s accelerated target (`PointerBitmapTarget::Accelerated`, which Salsa's RDP
  sessions decode pointers with) marks an XOR cursor's inverted pixel transparent white,
  `[0xFF, 0xFF, 0xFF, 0x00]`, as the software target does, and gives every other pixel with alpha
  0 as `[0, 0, 0, 0]`, so that the marker means nothing else. That is SWP's inverting pixel
  (`crates/salsa-proto/README.md`, "Cursor"), which the page inverts the desktop under. The stock
  crate drew inverted pixels as a black and white check pattern, and passed a 32-bpp pointer's
  clear pixels through with their colour. The software target, which Salsa doesn't use, is
  unchanged. `salsa-adapter`'s `rdp_xor_pointers_carry_their_inverted_pixels` holds it: the
  vendored crate's own tests don't run in the workspace.

Drop this directory, and the patch entry, once an ironrdp-graphics release reconstructs
Progressive in FreeRDP's precision and marks inverted pointer pixels unambiguously.

And one in `src/zgfx/mod.rs`, which changes no byte it decodes:

- `Decompressor::decompress_segment` finds each token by the stream's next bits as a number
  (`PREFIX_LOOKUP`, made from `TOKEN_TABLE`: for every value of as many bits as the longest
  prefix has, the first token whose prefix they begin with), and searches the table, as the
  stock crate does for every token, only where fewer bits than that are left. The search
  compared up to forty bit slices a literal: the RDP adapter spent about a twentieth of a core
  on it for xrdp's megabyte a second of tiles while a window was dragged.
  `crates/salsa-adapter`'s `zgfx_decompresses_what_its_compressor_made` holds it to the
  crate's own compressor.
