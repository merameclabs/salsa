# salsa-aom: libaom's real-time AV1 encoder behind a safe encoder

This crate is Salsa's own. It is in `vendor/`, outside the workspace, for one reason: it calls C
(libaom, through `libaom-sys`'s bindings), and the workspace forbids `unsafe`. Every `unsafe`
block of Salsa's AV1 encoding is in `src/lib.rs` here, each one a call into libaom with what makes
it sound written beside it; the workspace's crates see a safe `Encoder`.

What it gives `salsa encode` (`crates/salsa-encode/src/av1.rs`):

- `Encoder`: libaom in real-time usage, one picture in and one temporal unit out, CBR with no
  lookahead and no dropped frames, key frames only when asked, the screen-content tools (palette),
  and the cuts of coding tools that libwebrtc's real-time AV1 encoder makes. One to three temporal
  layers (L1T1, L1T2, L1T3: `AV1E_SET_SVC_*`), a bitrate retargeted as it goes
  (`aom_codec_enc_config_set`), a quantizer for each picture (`AV1E_SET_QUANTIZER_ONE_PASS`), the
  blocks a picture codes (`AOME_SET_ACTIVEMAP`), and what each temporal unit decodes to, from the
  encoder's own reconstruction (`AV1_GET_NEW_FRAME_IMAGE`).
- libaom's `cpu-used` by the picture's kind: the configuration's (10) for a key frame, and 9
  for every other picture (`Encoder::speed`, which says why: at speed 10 a block of a moving
  picture could show what the picture before it did).
- The threads a picture is coded on, from one picture to the next (`Encoder::set_threads`,
  `aom_codec_enc_config_set`): `salsa encode` codes a picture that codes little on one, since
  libaom readies every thread it has for every picture.
- `Decoder`: libaom's decoder, for checking a stream. Salsa's tests, its development tools
  (`salsa-dev`) and `salsa gpu check` (`crates/salsa-broker/src/check.rs`) decode with it what
  an encoder made. No session's process calls it: `salsa encode` and the GPU broker only encode.
- `step`, `QUANTIZERS` and `level_index`: AV1's quantizer steps, libaom's 64 quantizers, and the
  level a picture's size takes, for the QP scale and the codec string.

libaom is built from the source that `libaom-sys` carries (3.15.3), with CMake; its x86_64
assembly needs nasm (2.14 or newer), which the dev shell has, and its aarch64 code needs nothing
more than the C compiler. `libaom-sys` has no setting for libaom's `CONFIG_REALTIME_ONLY`, which
would leave out the encoder's other modes: a build with it (a CMake initial cache, tried by hand)
made the linked encoder 2.9 MB smaller and the build 16 s shorter, but the only way to pass it
through `libaom-sys` is a `CMAKE_TOOLCHAIN_FILE` in the environment of every crate's build, which
other crates that build with CMake read too. It is left for a setting upstream.

`LICENSE-libaom` is libaom's licence (BSD 2-Clause) and `PATENTS-libaom` the Alliance for Open
Media Patent License 1.0, both as libaom 3.15.3 carries them.

The tests are the crate's own (`cargo test --release` here); the workspace's tests of
`salsa-encode` run the same encoder through `salsa encode`'s streams.
