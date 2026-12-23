# openh264 0.9.9, with the temporal-layer count settable

This is openh264 0.9.9 from crates.io (BSD-2-Clause, Ralf Biedert), vendored and used
through `[patch.crates-io]` in the workspace's `Cargo.toml`.

It is compiled only into a build with the cargo feature `h264` (`cargo build -p salsa --features
h264`) and into tests. The builds Salsa ships have no H.264 encoder or decoder of Salsa's: their
video is AV1, from libaom (`vendor/salsa-aom/SALSA.md`). What follows is about a build with the
feature.

Its only changes are in `src/encoder.rs`:

- `EncoderConfig` gains a `temporal_layers` field (default 1) and the builder
  `EncoderConfig::temporal_layers(n: u8)`, 1–4 (it panics outside that range).
- `Encoder::reinit` writes it to `params.iTemporalLayerNum`, where the stock crate writes 1. A
  config made by the derived `Default` (0) still gets 1.
- `Encoder::set_bitrate(bps: BitRate)` retargets an encoder in use with no new
  keyframe: `ENCODER_OPTION_MAX_BITRATE` for all spatial layers and for layer 0, and
  `ENCODER_OPTION_BITRATE` for all (the max first when it rises, last when it falls). Before the
  first encode it changes the config alone. Layer 0's own max:
  `reinit` sets it to the bitrate the encoder is made with, and OpenH264 refused any target over
  it, so an encoder made on a slow link (a resize, a key frame coded again) failed once the link
  grew.
- `EncoderConfig::fixed_qp(Option<u8>)` and
  `Encoder::set_fixed_qp(Option<u8>)`: `Some(qp)` runs OpenH264's rate control off
  (`RC_OFF_MODE`) at `qp`, written to `sSpatialLayers[0].iDLayerQp`; `None` runs the configured
  mode. On an encoder in use it changes as it goes, with no keyframe: the QP through
  `ENCODER_OPTION_SVC_ENCODE_PARAM_EXT` (the encoder's own parameters read back, the QP changed,
  which OpenH264 takes without a reset), the mode through `ENCODER_OPTION_RC_MODE`. And
  `Encoder::average_qp()`: the last frame's average QP, from `ENCODER_OPTION_GET_STATISTICS`.

Why: `salsa encode`'s `watch` rung encodes with temporal layers (L1T2 at first, L1T3 since).
OpenH264 writes the top layer's slices with `nal_ref_idc` 0, so the edge can drop them for a
congested watcher and leave a stream that still decodes. The stock crate fixes the count at 1
and offers no setting, and the workspace forbids `unsafe`, so its `raw_api()` is out. And V's
rate control retargets the native rung's bitrate to the viewer's link as it goes, which
a new encoder would do only with an IDR. OpenH264's own rate control can't hold an access unit
to a slow link's few frame intervals (its key frames stop at QP 40, and a frame's QP moves at most
4 from the last one's), so `salsa encode` sets each frame's QP itself there.

Every other file is as published, `.cargo_vcs_info.json` included, but for two: `Cargo.toml.orig`
is left out, and `LICENSE` is added. The crate is published without a licence file, and its
repository has none at the published commit: `LICENSE` is the BSD-2-Clause text that
`Cargo.toml`'s `license` names, with the holder that `Cargo.toml`'s `authors` and README.md's
"License" name (no year: upstream gives none). Drop this directory, and the
patch entry, once a released openh264 crate lets the temporal-layer count, a running encoder's
bitrate and its QP be set.
