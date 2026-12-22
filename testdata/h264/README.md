# H.264 test streams

- `watch-l1t3.bin`: `salsa encode`'s watch rung (OpenH264, three temporal layers: L1T3)
  on 32 pictures of a moving 640 × 360 scene (a
  gradient, a ball and a band of squares), one access unit each, as `the_watch_rung_has_three_temporal_layers`
  (`crates/salsa-encode/tests/encode.rs`) makes them. Each access unit is its temporal layer (one
  byte: 0, 2, 1, 2 from the IDR), its key flag (one byte), its length (four bytes, big-endian),
  then its Annex B bytes. `web/tests/e2e/desktop-watch-layers.spec.ts` has the browsers' WebCodecs
  decode it with the middle layer missed.
