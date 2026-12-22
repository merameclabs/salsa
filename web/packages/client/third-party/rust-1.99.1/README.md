# The Rust standard library's licences, as rustc 1.99.1 links it into wasm32-unknown-unknown

`web/scripts/pack-packages.mjs` (`RUST_STD`) writes these into @salsa/client's
THIRD-PARTY-NOTICES.md for dist/salsa_codecs_bg.wasm, which links Rust's standard library. The pack
stops when the dev shell's rustc isn't 1.99.1 (rust-toolchain.toml), or when its
wasm32-unknown-unknown sysroot holds a crate `RUST_STD` doesn't name.

On a new toolchain, make `rust-X.Y.Z/` beside this one and point `RUST_STD` at it:

- **The crates.** std's dependencies for the target are in rust-lang/rust's `library/Cargo.lock`
  and `library/std/Cargo.toml` at the tag `X.Y.Z`. The sysroot's own list is
  `ls $(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown/lib/*.rlib`; an out-of-tree
  crate's rlib names its version (`strings libdlmalloc-*.rlib | grep /rust/deps/`).
- **std/** (std, core, alloc, panic_abort, panic_unwind, unwind, std_detect and the
  rustc-std-workspace shims, all in-tree): `LICENSE-MIT` and `LICENSES/Unicode-3.0.txt` (as
  `LICENSE-UNICODE`, for core's Unicode tables) from the tag, and `NOTICE` from the library paths
  its `REUSE.toml` annotates.
- **compiler_builtins-V/**: `library/compiler-builtins/LICENSE.txt` from the tag.
- **NAME-V/** for each crate from crates.io: the licence file that the pack takes (MIT of
  `MIT OR Apache-2.0`), from the `.crate` that `library/Cargo.lock`'s checksum names.

rustc 1.99.1's own `share/doc/rust/COPYRIGHT-library.html` isn't used: it lacks addr2line,
adler2, miniz_oxide and object, which the target's sysroot has.
