//! What a code shows: a small page of plain HTML for a browser, and lines of text for a command.
//! It has the files' names and sizes, and nothing of the person, the target or the app. Without
//! its script the links and the form work alone.

use std::sync::LazyLock;

use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use sha2::{Digest, Sha256};

use super::read::Offered;

const SCRIPT: &str = include_str!("page.js");
const STYLE: &str = include_str!("page.css");

/// The page's own policy: this script and this style by their hashes, requests and the form to
/// Salsa alone.
static CSP: LazyLock<HeaderValue> = LazyLock::new(|| {
    let hash = |text: &str| {
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(text.as_bytes()))
    };
    HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'sha256-{}'; style-src 'sha256-{}'; connect-src 'self'; \
         form-action 'self'; base-uri 'none'; frame-ancestors 'none'; \
         require-trusted-types-for 'script'",
        hash(SCRIPT),
        hash(STYLE)
    ))
    .expect("a header's value")
});

/// What an address gives and takes now.
pub(super) struct Shown<'a> {
    /// `/f/CODE`, and the same with the server before it.
    pub(super) base: &'a str,
    pub(super) url: &'a str,
    /// The files offered, when the person may give any; and the count of the changes before.
    pub(super) files: Option<(&'a [Offered], u64)>,
    pub(super) takes: bool,
    pub(super) self_signed: bool,
    /// The caller says it runs on Windows, as PowerShell does and curl doesn't.
    pub(super) windows: bool,
}

/// `text` as HTML has it.
fn html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A name as it is shown: nothing that moves a terminal's cursor or turns the text around.
pub(super) fn plain(name: &str) -> String {
    (name.chars())
        .map(|c| match c {
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let (mut n, mut unit) = (bytes as f64, 0);
    while n >= 1000.0 && unit < UNITS.len() - 1 {
        n /= 1000.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && n < 100.0);
    format!("{n:.digits$} {}", UNITS[unit])
}

/// An answer of this way, with its own policy, kept nowhere.
pub(super) fn answer(status: StatusCode, kind: &'static str, body: String) -> Response {
    let mut response = (status, body).into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    dress(&mut response);
    response
}

/// The headers of every answer.
pub(super) fn dress(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(CONTENT_SECURITY_POLICY, CSP.clone());
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex"),
    );
}

fn document(base: &str, title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-base=\"{base}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n{body}\n</body>\n</html>\n"
    )
}

/// One thing to say, to a browser or a command.
pub(super) fn say(status: StatusCode, browser: bool, title: &str, text: &str) -> Response {
    if browser {
        let body = format!("<h1>{}</h1>\n<p>{}</p>", html(title), html(text));
        return answer(
            status,
            "text/html; charset=utf-8",
            document("", &html(title), &body),
        );
    }
    answer(
        status,
        "text/plain; charset=utf-8",
        format!("{title}. {text}\n"),
    )
}

pub(super) fn page(s: &Shown<'_>) -> Response {
    let base = s.base;
    let mut body = String::from(
        "<h1>Move files</h1>\n<p id=\"over\" tabindex=\"-1\" role=\"alert\">This address has \
         ended. Ask in Salsa for a new one.</p>\n<main>\n",
    );
    if let Some((files, seen)) = s.files {
        body.push_str(&format!(
            "<h2>To this computer</h2>\n<div id=\"files\" data-seen=\"{seen}\">\n"
        ));
        if files.is_empty() {
            body.push_str("<p>Nothing yet. Load this page again once files are offered.</p>\n");
        } else {
            body.push_str("<ul>\n");
            for f in files {
                body.push_str(&format!(
                    "<li><a href=\"{base}/get/{}\">{}</a> <span>{}</span></li>\n",
                    f.id(),
                    html(&plain(&f.file.path)),
                    size(f.file.size)
                ));
            }
            body.push_str("</ul>\n");
            if files.len() > 1 {
                body.push_str(&format!(
                    "<p><a href=\"{base}/get/all\">Download all as one ZIP file</a></p>\n"
                ));
            }
        }
        body.push_str("</div>\n");
    }
    if s.takes {
        body.push_str(&format!(
            "<h2>From this computer</h2>\n<form id=\"send\" method=\"post\" action=\"{base}\" \
             enctype=\"multipart/form-data\">\n<label>Files to send: <input id=\"picker\" \
             type=\"file\" name=\"file\" multiple></label>\n<button id=\"go\">Send</button>\n\
             </form>\n<ul id=\"sent\"></ul>\n"
        ));
    }
    body.push_str(
        "</main>\n<p class=\"small\">Someone who uses this computer through Salsa opened this \
         page to move files. It works in this browser alone, and ends when they are done.</p>\n",
    );
    body.push_str(&format!("<script>{SCRIPT}</script>"));
    answer(
        StatusCode::OK,
        "text/html; charset=utf-8",
        document(base, "Move files", &body),
    )
}

/// The same for curl, wget and PowerShell. A file's name isn't part of a command: it may be
/// anything. Windows PowerShell 5 has another command by the name `curl`; `curl.exe` is curl in
/// every shell there.
pub(super) fn text(s: &Shown<'_>) -> Response {
    let (url, k) = (s.url, if s.self_signed { " -k" } else { "" });
    let curl = if s.windows { "curl.exe" } else { "curl" };
    let mut out = String::new();
    if let Some((files, _)) = s.files {
        if files.is_empty() {
            out.push_str("No files are offered yet.\n");
        } else {
            out.push_str("Files to this computer:\n\n");
            for f in files {
                out.push_str(&format!(
                    "  {}  ({})\n    {curl}{k} -fOJ {url}/get/{}\n",
                    plain(&f.file.path),
                    size(f.file.size),
                    f.id()
                ));
            }
            if files.len() > 1 {
                out.push_str(&format!(
                    "\nAll as one ZIP file:\n\n  {curl}{k} -f -o files.zip {url}/get\n"
                ));
            }
            out.push_str(
                "\nA big one that broke off goes on with: -C - -o NAME in place of -OJ.\n",
            );
        }
        out.push('\n');
    }
    if s.takes {
        out.push_str(&format!(
            "Files from this computer, each in one request:\n\n  {curl}{k} -fT FILE {url}/\n\n\
             The slash at the end gives it its name. It waits until the person takes the file.\n"
        ));
    }
    if !s.windows && (s.takes || s.files.is_some_and(|(files, _)| !files.is_empty())) {
        out.push_str("\nOn Windows, write curl.exe in place of curl.\n");
    }
    answer(StatusCode::OK, "text/plain; charset=utf-8", out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_page_shows_a_hostile_name_as_text() {
        let offered = Offered {
            offer: 1,
            index: 0,
            file: salsa_ipc::OfferedFile {
                path: "<img src=x onerror=alert(1)>\u{202e}\x1b[2J'\".txt".into(),
                folder: false,
                size: 1_500_000,
                modified_at: None,
            },
        };
        let files = [offered];
        assert_eq!(
            html(&plain(&files[0].file.path)),
            "&lt;img src=x onerror=alert(1)&gt;__[2J&#39;&quot;.txt"
        );
        assert_eq!(
            [size(0), size(999), size(1_500_000), size(2_000_000_000_000)],
            ["0 bytes", "999 bytes", "1.5 MB", "2.0 TB"]
        );
        // The page's script and style are in it as its policy's hashes have them.
        let policy = CSP.to_str().unwrap();
        assert!(!policy.contains("unsafe"), "{policy}");
        assert!(!SCRIPT.contains("</script") && !SCRIPT.contains("innerHTML"));
    }
}
