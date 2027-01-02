# salsa-fuzz: coverage-guided fuzz targets

Five libFuzzer targets for the parsers that read what Salsa doesn't control: a browser's SWP, a
target's terminal output, a VNC server's RFB and an RDP host's graphics and drive channels. Each target's body
is a function in `src/lib.rs` (`salsa_fuzz::swp`, `vt`, `rfb`, `gfx`, `rdpdr`), which the five
`fuzz_targets/*.rs` binaries hand to libFuzzer and the replay tests (`tests/replay.rs`) call on
every committed input. A body panics only on a finding: a panic in the code under test, or its
oracle's `assert!`.

This crate is in no binary Salsa ships (`salsa`, `salsa-dev`): the gate's `51.fuzz.isolated` checks
it, and `deny.toml`'s one NCSA exception is for `libfuzzer-sys` alone.

## The targets

| Target | Input | What it runs | Oracle | `-max_len` |
|---|---|---|---|---|
| `swp` | One WebSocket message from a browser | `decode_frames`, each frame on a client channel (CONTROL, TERMINAL, INPUT, CLIPBOARD, FEEDBACK) through that channel's `Reassembler` (the edge's limits), each whole message through `decode_message`; the same bytes as a WebTransport stream (`StreamDecoder`, pieces of 1, 7, 64 and 4,096 bytes in turn); and as a datagram (`decode_datagram`) | No panic; every frame and message that decodes, encoded again, decodes to an equal value | 131,072 |
| `vt` | Bytes 0–2 a header: cols = 2 + b0 % 199, rows = 1 + b1 % 60, chunk = 1 + b2; the rest the target's output | A `differential::Session` of cols × rows (scrollback 1,000) with `check_subset` on: the bytes fed in chunks, each followed by `sync()` | No panic or abort; `feed` and `sync` return `Ok`; no diff outside the restricted subset | 65,536 |
| `rfb` | Byte 0's low bit: agent mode. The rest: everything a VNC server sends, from the connection's first byte | Served over a socket pair to `rfb::handshake` (user and password `fuzz`, so ARD too, and VeNCrypt's negotiation up to its TLS handshake), then to the update loop a VNC session runs (`vnc::fuzzing::serve`), until the stream ends | No panic; the run returns; every rect handed on lies inside the framebuffer ServerInit or the last DesktopSize announced | 262,144 |
| `gfx` | Records, each a u32 little-endian length and one graphics-channel message, ZGFX-framed: a `.sgfx` recording without its first line | One ZGFX history and one translator under the Video profile across the records (`rdp::gfx::fuzzing::Channel`), as the relay runs them; every display message emitted into one `salsa_frame::model::Model`, AVC payloads skipped | No panic; the model takes every message of each PDU that translated, but for rule 6 on a ClearCodec, Progressive or Alpha payload, which only its decoder can check | 524,288 |
| `rdpdr` | Records: a u16 little-endian length and that many bytes, an RDPDR message of the host's; or length 0 and two bytes, a step of the page's (offers, reads, a declined file) or of the clock | A drive whose host has taken it (`rdp::drive::fuzzing::Session`), the steps in turn | No panic; no message fails the session; every answer encodes; the opens, the waiting requests and the bytes held stay within their bounds | 65,536 |

The fuzz build has no sanitizer (`--sanitizer none`, on the stable toolchain): Salsa's crates
forbid `unsafe`, so what the fuzzer finds is panics (overflow checks and debug assertions are on),
aborts, hangs (`-timeout`), runaway memory (`-rss_limit_mb`) and the oracles' failures. Ghostty's
engine (libghostty-vt) is built `ReleaseSafe` there, so Zig's safety checks abort on a defect
rather than letting it pass silently, as `ReleaseFast` (the dev shell's) would. AVC payloads are
skipped in `gfx`: OpenH264 is C++, which fuzzing without a sanitizer serves poorly.

## Running a target

In the dev shell:

```sh
just fuzz rfb          # an hour of rfb
just fuzz swp 600      # ten minutes of swp
```

`just fuzz TARGET [SECONDS]` (`fuzz.sh run`) builds the five binaries (`cargo fuzz build --fuzz-dir
crates/salsa-fuzz --sanitizer none --target-dir target/fuzz`, two jobs, `ReleaseSafe`), then runs
TARGET with `-timeout=10 -rss_limit_mb=2048 -max_len=<its own>` and `-print_final_stats=1`. It
reads `corpus/TARGET` and `regressions/TARGET`, writes new inputs to `target/fuzz/corpus/TARGET`
(given first, so the committed corpus never changes under a run), and writes a finding to
`artifacts/TARGET/` (git-ignored) as `crash-*`, `timeout-*`, `oom-*` or `slow-unit-*`. The binaries
are `target/fuzz/<host triple>/release/{swp,vt,rfb,gfx,rdpdr}` (`fuzz.sh bin TARGET` prints the path).
Its own target directory keeps the build from waiting on, or rebuilding, `target/release`.
`fuzz.sh check` type-checks the five targets with the build's flags (`--cfg fuzzing` among them),
target directory and build scripts, without optimizing or linking: a few seconds where the build
takes about a minute. It's the gate's `51.fuzz.check`, which a change to the parsers runs. The build itself
(`51.fuzz.build`) is a setup step of the deep fuzz checks.

Run at most two targets at once on a shared machine, one libFuzzer process each.

`just fuzz-cmin TARGET` (`fuzz.sh cmin`) merges `target/fuzz/corpus/TARGET` and the committed
corpus into a fresh directory, which then replaces `corpus/TARGET`. It keeps every edge either
reached, in a small set of inputs that are cheap to run: first `-set_cover_merge=1
-use_counters=0` over the inputs of at most a quarter of the target's `-max_len` (16 KiB for vt),
then `-merge=1 -use_counters=0`, which adds each larger input that reaches an edge those don't.
(With hit counts, swp's hour kept 3,785 files and 4.7 MB. One set cover of every input kept vt's
25 KiB inputs that sync after every 2 bytes, and libFuzzer, which mutates each input in turn, ran
vt at 60 inputs a second; the two steps cover the same edges at about 100.) The campaign's whole corpus stays in `target/fuzz/corpus/TARGET` for the next run. Commit the merge
after a campaign. The corpus and the regressions together stay under 10 MiB (`51.fuzz.corpus`).

`seeds.py` wrote the first corpus (`seed-*` files): the SWP vectors, the terminal recordings, hand-
built RFB streams with one real opening tapped from `salsa-dev testenv vnc`, and the graphics
recordings, and requests built by hand for the drive. The campaign's minimized corpus grew from them.

## A finding

1. **Reproduce it:** `target/fuzz/<triple>/release/TARGET crates/salsa-fuzz/artifacts/TARGET/crash-…`
   runs the one input and prints the panic or the abort.
2. **Minimize it:** `cargo fuzz tmin --fuzz-dir crates/salsa-fuzz --sanitizer none --target-dir
   target/fuzz TARGET crates/salsa-fuzz/artifacts/TARGET/crash-…` writes `minimized-from-…`.
3. **Keep it:** copy the minimized input to `regressions/TARGET/NNN-what` (the next number, and a
   few words for what failed: `001-cursor-mask-overflow`). Never commit it under libFuzzer's own
   name (`crash-*` and the rest): `51.fuzz.corpus` refuses those. The replay test
   (`fuzz_TARGET_corpus_replays`) and the gate's 30 s smoke run then feed it every time.
4. **Fix it** in the product's code: the parser refuses the input as the protocol's violation
   already does (`target_protocol` for RFB and GFX; a `DecodeError` for SWP), and never hides the
   fault: no `catch_unwind`, no swallowed error. A defect in libghostty-vt is fixed with a patch
   under `nix/`, applied to the flake's Ghostty source as the dev shell's other patches are, or a
   guard in `salsa-term`'s scanner that keeps the sequence from the engine.
5. Run the target again from the start: a campaign ends with a run of an hour that found nothing.
