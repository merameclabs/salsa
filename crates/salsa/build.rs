//! The salsa binary's link.
//!
//! On Linux with glibc, its relative relocations are packed (`DT_RELR`, glibc 2.36 and later).
//! A position-independent binary of this size has about 87,000 of them; as
//! `.rela.dyn` they were 2 MB that the loader reads at every start, and every process salsa serve
//! runs (the edge, the dialer, the keys process…) kept those pages mapped: about 1.5 MB of the
//! idle server's PSS (`00.perf`'s `idle_pss`), and 2 MB of the keys process's resident memory.
//! Packed, they are a few kB. The flake's linker (lld) and GNU ld 2.38 or later take the flag; the
//! binary then needs glibc's `GLIBC_ABI_DT_RELR`, which the nixpkgs glibc it runs with (here, and
//! on the deployed server, its closure) has.
//!
//! In a release build linked with lld (the flake's `-fuse-ld=lld`), the functions the idle server
//! runs come first in its text, in the order `link/idle-order.txt` gives.
//! On arm64 the kernel reads an executable's pages in
//! 64 kB folios and maps each one whole, so a process pays 64 kB for every stretch of the binary
//! its code runs in: laid out as the compiler leaves them, the functions the idle server ran were
//! spread over most of the text, and the edge alone held 13.4 MB of the binary's pages. Ordered,
//! it holds 8.5 MB, and the idle server (`00.perf`'s `idle_pss`, as 00.build.perf builds it) reads
//! 30.4 to 30.7 MB instead of 39.8 to 40.1. `link/ld.py` applies the order (its docstring says
//! how); the C compiler driver runs it as its `ld.mold` (so it is executable: the driver looks for
//! it with X_OK, and finding none, fails every release link with "cannot find 'ld'"): the flake's `-B` names lld's own directory first, where the driver would find
//! `ld.lld`, and no `-B` given here can come before it, but nothing there is called `ld.mold`, so
//! the driver goes on to the directory given here. Each link of the binary is two (about 5 s
//! more). Debug builds, the tests and a build without lld link as before.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=link/ld.py");
    println!("cargo:rerun-if-changed=link/idle-order.txt");
    println!("cargo:rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "linux" || env != "gnu" {
        return;
    }
    println!("cargo:rustc-link-arg-bin=salsa=-Wl,-z,pack-relative-relocs");
    let release = std::env::var("PROFILE").is_ok_and(|p| p == "release");
    let lld = std::env::var("CARGO_ENCODED_RUSTFLAGS").is_ok_and(|flags| {
        flags
            .split('\x1f')
            .any(|f| f == "link-arg=-fuse-ld=lld" || f == "-Clink-arg=-fuse-ld=lld")
    });
    if release && lld {
        idle_order();
    }
}

/// The linker that lays the idle server's functions out together, and the arguments that make the
/// driver run it.
#[cfg(unix)]
fn idle_order() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let dir = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it")).join("ld");
    std::fs::create_dir_all(&dir).expect("making OUT_DIR/ld");
    let linker = dir.join("ld.mold");
    let _ = std::fs::remove_file(&linker);
    std::os::unix::fs::symlink(manifest.join("link/ld.py"), &linker)
        .expect("linking OUT_DIR/ld/ld.mold");
    println!("cargo:rustc-link-arg-bin=salsa=-B{}", dir.display());
    println!("cargo:rustc-link-arg-bin=salsa=-fuse-ld=mold");
}

#[cfg(not(unix))]
fn idle_order() {}
