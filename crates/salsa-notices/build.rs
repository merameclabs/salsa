//! Deflates the repository's LICENSE, NOTICE and THIRD-PARTY-NOTICES into `OUT_DIR/NAME.gz`, which
//! the library includes: the programs carry the texts they must be passed on with, at about a
//! fifth of their size.

use std::io::Write;
use std::path::PathBuf;

use flate2::{Compression, GzBuilder};

/// The files, at the repository's root. `src/lib.rs` names the same three.
const FILES: [&str; 3] = ["LICENSE", "NOTICE", "THIRD-PARTY-NOTICES"];

fn main() {
    let manifest =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-changed=build.rs");
    for name in FILES {
        let path = manifest.join("../..").join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("salsa-notices: reading {}: {e}", path.display()));
        // No name and no time in the header: the same text gives the same bytes.
        let mut gz = GzBuilder::new().write(Vec::new(), Compression::best());
        gz.write_all(&text).expect("deflating into memory");
        let bytes = gz.finish().expect("deflating into memory");
        let to = out.join(format!("{name}.gz"));
        std::fs::write(&to, bytes)
            .unwrap_or_else(|e| panic!("salsa-notices: writing {}: {e}", to.display()));
    }
}
