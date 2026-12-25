//! The built-in web client's files, compressed: a browser that takes `zstd` gets each of the
//! app's scripts, styles, pages and WebAssembly as zstd, about a third of its bytes.
//!
//! The files went as they are: a first open with nothing cached fetched about 1.15 MB of them
//! before its first picture, which is that open's whole wait on a slow link (5 Mbit/s: about
//! two seconds of it).
//!
//! - **Once, as the edge starts:** each file is compressed on a thread of its own making, at
//!   [`LEVEL`], and kept if that is smaller by more than [`WORTH`]. Until a file's turn has come
//!   it goes as it is, as it does to a browser that doesn't take zstd, and from `--web-root`
//!   (a directory being worked on).
//! - **Which files:** by extension, the ones that are text or WebAssembly ([`compressible`]).
//!   An icon or a font is compressed already.
//! - **The answer** says `Content-Encoding: zstd` and `Vary: Accept-Encoding`; the file's name
//!   is still what makes it `immutable`, compressed or not.
//!
//! zstd alone: every browser the app's desktop mode runs in takes it, and it is the edge's
//! compressor already ([`crate::pack`]).

use std::sync::OnceLock;

use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::http::header::ACCEPT_ENCODING;

use crate::WebFiles;

/// zstd's level: its highest without the long window. The files are compressed once, about a
/// second of one thread for the whole client, and read by every first open.
const LEVEL: i32 = 19;
/// A file is kept compressed when that is smaller than this share of it.
const WORTH: f64 = 0.9;

/// Whether a file of this name is compressed: text and WebAssembly, by extension.
pub(crate) fn compressible(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        name.rsplit_once('.').map_or("", |(_, ext)| ext),
        "html" | "js" | "mjs" | "css" | "wasm" | "json" | "map" | "webmanifest" | "svg" | "txt"
    )
}

/// Whether the request's `Accept-Encoding` takes zstd: the token, with no `q=0`.
pub(crate) fn takes_zstd(headers: &HeaderMap) -> bool {
    headers
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|coding| {
            let mut parts = coding.split(';').map(str::trim);
            let zstd = parts
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("zstd"));
            let refused = parts.any(|p| {
                p.strip_prefix("q=")
                    .or_else(|| p.strip_prefix("Q="))
                    .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0))
            });
            zstd && !refused
        })
}

/// The table's files, each compressed once.
pub(crate) struct Packed {
    files: WebFiles,
    /// By the file's place in the table: unset until its turn came, `None` for a file that
    /// isn't compressed (by its name, or because it wasn't worth it).
    zstd: Vec<OnceLock<Option<Bytes>>>,
}

impl Packed {
    /// Nothing compressed yet.
    pub(crate) fn new(files: WebFiles) -> Self {
        Self {
            files,
            zstd: (0..files.0.len()).map(|_| OnceLock::new()).collect(),
        }
    }

    /// Compresses every file, in the table's order.
    pub(crate) fn fill(&self) {
        for (i, (path, bytes)) in self.files.0.iter().enumerate() {
            self.zstd[i].get_or_init(|| pack(path, bytes));
        }
    }

    /// [`Self::fill`] on a thread of its own, when there is anything to compress.
    pub(crate) fn fill_in_background(self: &std::sync::Arc<Self>) {
        if self.files.is_empty() {
            return;
        }
        let packed = self.clone();
        let spawned = std::thread::Builder::new()
            .name("web-pack".into())
            .spawn(move || packed.fill());
        if let Err(error) = spawned {
            tracing::warn!(%error, "the web client's files go uncompressed: no thread for it");
        }
    }

    /// The file at `path` as zstd, once it is compressed and if that was worth it.
    pub(crate) fn zstd(&self, path: &str) -> Option<Bytes> {
        let i = self
            .files
            .0
            .binary_search_by(|(p, _)| (*p).cmp(path))
            .ok()?;
        self.zstd[i].get()?.clone()
    }
}

/// `bytes` as zstd, if `path` is a kind that is compressed and it is worth it.
fn pack(path: &str, bytes: &[u8]) -> Option<Bytes> {
    if !compressible(path) {
        return None;
    }
    let packed = zstd::bulk::compress(bytes, LEVEL).ok()?;
    ((packed.len() as f64) < bytes.len() as f64 * WORTH).then(|| Bytes::from(packed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(values: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append(ACCEPT_ENCODING, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn zstd_is_taken_when_the_browser_lists_it_and_does_not_refuse_it() {
        assert!(takes_zstd(&headers(&["gzip, deflate, br, zstd"])));
        assert!(takes_zstd(&headers(&["ZSTD"])));
        assert!(takes_zstd(&headers(&["gzip;q=1.0, zstd;q=0.5"])));
        assert!(takes_zstd(&headers(&["gzip", "br , zstd"])));
        assert!(!takes_zstd(&headers(&[])));
        assert!(!takes_zstd(&headers(&["gzip, deflate, br"])));
        assert!(!takes_zstd(&headers(&["zstd;q=0"])));
        assert!(!takes_zstd(&headers(&["gzip, zstd; q=0.0"])));
        // `*` isn't zstd: the answer names a coding only to a browser that named it.
        assert!(!takes_zstd(&headers(&["*"])));
        assert!(!takes_zstd(&headers(&["zstdx, xzstd"])));
    }

    #[test]
    fn text_and_webassembly_are_compressed_and_nothing_else() {
        for path in [
            "app/index.html",
            "app/assets/ds-1.js",
            "app/assets/ds-1.css",
            "app/assets/client-0123/salsa_codecs_bg.wasm",
            "app/manifest.webmanifest",
            "app/icons/mark.svg",
            "licenses.txt",
        ] {
            assert!(compressible(path), "{path}");
        }
        for path in [
            "app/icons/icon-192.png",
            "app/assets/font.woff2",
            "app/favicon.ico",
            "app/assets/js",
            "app/assets/noextension",
        ] {
            assert!(!compressible(path), "{path}");
        }
    }

    #[test]
    fn each_file_is_compressed_once_and_decodes_to_itself() {
        static SCRIPT: [u8; 40_000] = [b'a'; 40_000];
        // Sorted by path, as the build's table is.
        static FILES: &[(&str, &[u8])] = &[
            ("app/assets/app.js", &SCRIPT),
            // Too small to gain a tenth: kept as it is.
            ("app/assets/tiny.js", b"1"),
            // An image, compressible or not: never.
            ("app/icons/icon.png", &SCRIPT),
            (
                "app/index.html",
                b"<!doctype html><title>Salsa</title><div id=app></div><div></div><div></div>",
            ),
        ];
        let packed = Packed::new(WebFiles(FILES));
        // Before its turn, a file goes as it is.
        assert!(packed.zstd("app/assets/app.js").is_none());
        packed.fill();
        let script = packed.zstd("app/assets/app.js").expect("compressed");
        assert!(script.len() < SCRIPT.len() / 10, "{}", script.len());
        assert_eq!(
            zstd::bulk::decompress(&script, SCRIPT.len()).unwrap(),
            SCRIPT
        );
        assert!(packed.zstd("app/assets/tiny.js").is_none());
        assert!(packed.zstd("app/icons/icon.png").is_none());
        assert!(packed.zstd("app/assets/none.js").is_none());
        // Filled again, nothing changes: each file's turn comes once.
        packed.fill();
        assert_eq!(packed.zstd("app/assets/app.js").unwrap(), script);
        // An empty table has nothing to do.
        let none = std::sync::Arc::new(Packed::new(WebFiles::default()));
        none.fill_in_background();
        assert!(none.zstd("app/index.html").is_none());
    }
}
