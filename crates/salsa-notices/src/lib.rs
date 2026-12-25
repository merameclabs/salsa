//! Salsa's licence and its notices of the works of others, inside the programs: `salsa licences`
//! and `salsa-client licences` print them, and the server serves them at `/licences/NAME`, so
//! that a copy of a program is never without them.
//!
//! They are the repository's `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES` as they were when the
//! program was built, byte for byte, kept deflated (`build.rs`).

use std::io::Read;

/// One of the files: its name, and its text deflated.
struct File {
    name: &'static str,
    gz: &'static [u8],
}

const FILES: [File; 3] = [
    File {
        name: "LICENSE",
        gz: include_bytes!(concat!(env!("OUT_DIR"), "/LICENSE.gz")),
    },
    File {
        name: "NOTICE",
        gz: include_bytes!(concat!(env!("OUT_DIR"), "/NOTICE.gz")),
    },
    File {
        name: "THIRD-PARTY-NOTICES",
        gz: include_bytes!(concat!(env!("OUT_DIR"), "/THIRD-PARTY-NOTICES.gz")),
    },
];

/// The files' names, in the order they are printed: Salsa's licence, whose work Salsa carries,
/// and the notices and licence texts of every work its programs are built from.
pub const NAMES: [&str; 3] = ["LICENSE", "NOTICE", "THIRD-PARTY-NOTICES"];

/// The text of the file `name`, or `None` when it is none of [`NAMES`].
pub fn text(name: &str) -> Option<String> {
    let file = FILES.iter().find(|file| file.name == name)?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(file.gz)
        .read_to_string(&mut text)
        .expect("the build deflated this text");
    Some(text)
}

/// Every file, each under a line that names it.
pub fn all() -> String {
    let mut out = String::new();
    for name in NAMES {
        let text = text(name).expect("one of NAMES");
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("{0}\n{name}\n{0}\n\n{text}", "#".repeat(96)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each file is the repository's, byte for byte, and no other name has a text.
    #[test]
    fn the_texts_are_the_repositorys() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_eq!(
            NAMES.map(|name| name),
            FILES.each_ref().map(|file| file.name)
        );
        for name in NAMES {
            let want = std::fs::read_to_string(root.join(name)).unwrap();
            assert!(
                text(name).as_deref() == Some(want.as_str()),
                "{name} differs"
            );
        }
        for name in ["", "licence", "LICENSE.gz", "../LICENSE", "notice"] {
            assert!(text(name).is_none(), "{name:?} has a text");
        }
    }

    /// They are kept at well under their size, and printed whole, in order.
    #[test]
    fn they_are_kept_deflated_and_printed_in_order() {
        let (kept, whole) = FILES.iter().fold((0, 0), |(kept, whole), file| {
            (kept + file.gz.len(), whole + text(file.name).unwrap().len())
        });
        assert!(kept * 3 < whole, "{kept} bytes kept of {whole}");
        let all = all();
        let at = NAMES.map(|name| all.find(&text(name).unwrap()).expect(name));
        assert!(at[0] < at[1] && at[1] < at[2]);
        assert!(all.contains("Alliance for Open Media Patent License 1.0"));
    }
}
