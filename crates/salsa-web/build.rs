//! Embeds the workspace's `web/dist`: every regular file under it, as
//! `include_bytes!` of its absolute path, in `OUT_DIR/files.rs`. With no `web/dist/app/index.html`,
//! nothing is embedded and cargo prints a warning: a build without the web client is allowed, so
//! that clippy and the tests run on a fresh checkout.

#[path = "src/collect.rs"]
mod collect;

use std::path::PathBuf;

fn main() {
    let manifest =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist = manifest.join("../../web/dist");
    // Never `web/`: its node_modules holds tens of thousands of files. While web/dist doesn't
    // exist, cargo reruns this script on every build, which is cheap.
    println!("cargo:rerun-if-changed={}", dist.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/collect.rs");
    let files = match collect::collect(&dist) {
        Ok(collect::Dist::Files(files)) => files,
        Ok(collect::Dist::NoIndex) => {
            println!("cargo:warning={}", collect::NO_INDEX_WARNING);
            Vec::new()
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("files.rs");
    std::fs::write(&out, collect::generate(&files))
        .unwrap_or_else(|e| panic!("salsa-web: writing {}: {e}", out.display()));
}
