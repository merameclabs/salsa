//! The committed corpora and regression inputs, replayed through the targets' bodies:
//! every file of `corpus/T` and `regressions/T` through `salsa_fuzz::T`, with at
//! least a floor of corpus files for each target.

use std::path::Path;

fn replay(target: &str, run: fn(&[u8]), max_len: usize, min_corpus: usize) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut corpus = 0;
    for dir in ["corpus", "regressions"] {
        let dir = root.join(dir).join(target);
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.expect("a directory entry").path())
            .filter(|p| p.is_file())
            // A directory's placeholder (`.gitkeep`), which libFuzzer reads as an empty input.
            .filter(|p| {
                !p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .collect();
        files.sort();
        for path in files {
            let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(
                data.len() <= max_len,
                "{}: {} bytes, over {target}'s -max_len {max_len}",
                path.display(),
                data.len()
            );
            eprintln!("{}", path.display());
            run(&data);
            if dir.ends_with(Path::new("corpus").join(target)) {
                corpus += 1;
            }
        }
    }
    assert!(
        corpus >= min_corpus,
        "{target}: {corpus} corpus files, fewer than {min_corpus}"
    );
}

#[test]
fn fuzz_swp_corpus_replays() {
    replay("swp", salsa_fuzz::swp, salsa_fuzz::MAX_LEN_SWP, 50);
}

#[test]
fn fuzz_vt_corpus_replays() {
    replay("vt", salsa_fuzz::vt, salsa_fuzz::MAX_LEN_VT, 5);
}

#[test]
fn fuzz_rfb_corpus_replays() {
    replay("rfb", salsa_fuzz::rfb, salsa_fuzz::MAX_LEN_RFB, 5);
}

#[test]
fn fuzz_gfx_corpus_replays() {
    replay("gfx", salsa_fuzz::gfx, salsa_fuzz::MAX_LEN_GFX, 5);
}

#[test]
fn fuzz_rdpdr_corpus_replays() {
    replay("rdpdr", salsa_fuzz::rdpdr, salsa_fuzz::MAX_LEN_RDPDR, 5);
}
