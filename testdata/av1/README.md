# AV1 test streams

- `watch-l1t3.bin`: `salsa encode`'s watch rung (libaom, three temporal layers: L1T3) on 32
  pictures of a moving 320 × 240 scene (a gradient, a ball and a band of squares), one temporal
  unit each, as `the_watch_rung_has_three_temporal_layers` (`crates/salsa-encode/tests/encode.rs`)
  makes them. Each is its temporal layer (one byte: 0, 2, 1, 2 from the key frame), its key flag
  (one byte), its length (four bytes, big-endian), then its OBUs, each with its size.
  `web/tests/e2e/desktop-watch-layers.spec.ts` has the browsers' WebCodecs decode it with the
  middle layer missed. The test writes it again when asked (in a build without the crate's
  `h264` feature, whose own run of the test would write H.264 over it):

  ```sh
  SALSA_WATCH_L1T3_OUT=$PWD/testdata/av1/watch-l1t3.bin \
    cargo nextest run -p salsa-encode the_watch_rung_has_three_temporal_layers
  ```
