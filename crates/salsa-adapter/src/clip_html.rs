//! The rich clipboard's HTML: sanitized here, in the adapter's sandbox, both ways, and
//! Windows' "HTML Format" (CF_HTML) read and made.
//!
//! **The sanitizer** keeps formatting and drops anything that acts or fetches. HTML pasted with a
//! `\\host\share` image or a `file:` link makes the program that shows it open an SMB connection,
//! and with it send the person's NTLM credentials (`design/input-clipboard-files.md` §3): from
//! the target to the person's laptop, or from the laptop to the target. So:
//!
//! - **Its output is rebuilt, never passed through:** a tokenizer reads tags, attributes and
//!   text, and only what an allowlist names is written again, re-escaped, with every attribute
//!   double-quoted. Text keeps its entities; a `<` that starts no tag is written `&lt;`.
//! - **Elements:** those of [`KEPT`] are kept; those of [`DROPPED`] (scripts, styles, frames,
//!   SVG, Word's `<xml>`, the head) go with everything inside them; any other tag goes and its
//!   content stays (`<html>`, `<body>`, Word's `<o:p>`, a form's fields). Comments, doctypes,
//!   CDATA and Word's `<![if …]>` go.
//! - **Attributes:** only [`ATTRIBUTES`]' presentational ones, `href` on `<a>`, and `src` and
//!   `alt` on `<img>`. A URL is read with its entities decoded and its whitespace and control
//!   characters taken out, and kept only if it is `http:`, `https:`, `mailto:` or a `#`
//!   fragment (`href`), or a `data:image/…;base64,` (`src`: an image from anywhere else, a
//!   web server included, could be fetched with the person's credentials, so it goes).
//!   `file:`, UNC paths, `//host` and every other scheme go.
//! - **`style`** keeps only the declarations of [`STYLES`]' properties whose value has only
//!   letters, digits, spaces and `#%.,+-()'"`: no `url(`, no `\`, no `/`, no `:`, no `@`.
//!
//! No content is logged.

/// Elements kept, with their allowed attributes.
pub const KEPT: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];

/// Elements dropped with everything inside them.
/// (`<base>`, `<link>` and `<meta>` have no content: like any other tag, they go alone.)
pub const DROPPED: &[&str] = &[
    "applet", "audio", "embed", "frame", "frameset", "head", "iframe", "math", "noembed",
    "noframes", "noscript", "object", "script", "select", "style", "svg", "template", "textarea",
    "title", "video", "xml",
];

/// Elements with no end tag.
const VOID: &[&str] = &["br", "col", "hr", "img", "wbr"];

/// Presentational attributes, kept on any kept element.
pub const ATTRIBUTES: &[&str] = &[
    "align",
    "bgcolor",
    "border",
    "cellpadding",
    "cellspacing",
    "color",
    "colspan",
    "dir",
    "face",
    "height",
    "lang",
    "rowspan",
    "size",
    "span",
    "start",
    "style",
    "title",
    "type",
    "valign",
    "width",
];

/// CSS properties `style` keeps.
pub const STYLES: &[&str] = &[
    "background-color",
    "border",
    "border-bottom",
    "border-collapse",
    "border-color",
    "border-left",
    "border-right",
    "border-style",
    "border-top",
    "border-width",
    "color",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "height",
    "letter-spacing",
    "line-height",
    "list-style-type",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-transform",
    "vertical-align",
    "white-space",
    "width",
    "word-spacing",
];

/// Image types a `data:` `src` may hold.
const DATA_IMAGES: &[&str] = &[
    "data:image/png;base64,",
    "data:image/jpeg;base64,",
    "data:image/gif;base64,",
    "data:image/webp;base64,",
    "data:image/bmp;base64,",
];

/// `html` sanitized: see the module's doc. The result may be empty.
pub fn sanitize(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(1 << 20));
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(lt) = memchr::memchr(b'<', &bytes[i..]).map(|n| i + n) else {
            out.push_str(&html[i..]);
            break;
        };
        out.push_str(&html[i..lt]);
        i = lt;
        let next = bytes.get(i + 1).copied();
        match next {
            Some(b'!') => {
                i = if html[i..].starts_with("<!--") {
                    find(html, i + 4, "-->").map_or(bytes.len(), |end| end + 3)
                } else {
                    find(html, i, ">").map_or(bytes.len(), |end| end + 1)
                };
            }
            Some(b'?') => i = find(html, i, ">").map_or(bytes.len(), |end| end + 1),
            Some(b'/') if bytes.get(i + 2).is_some_and(u8::is_ascii_alphabetic) => {
                let (name, end) = tag_name(html, i + 2);
                i = find(html, end, ">").map_or(bytes.len(), |end| end + 1);
                if KEPT.contains(&name.as_str()) && !VOID.contains(&name.as_str()) {
                    out.push_str("</");
                    out.push_str(&name);
                    out.push('>');
                }
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let (name, end) = tag_name(html, i + 1);
                let (attributes, end) = attributes(html, end);
                i = end;
                if DROPPED.contains(&name.as_str()) {
                    i = skip_element(html, i, &name);
                } else if KEPT.contains(&name.as_str()) {
                    out.push('<');
                    out.push_str(&name);
                    for (attribute, value) in attributes {
                        if let Some(value) = keep_attribute(&name, &attribute, &value) {
                            out.push(' ');
                            out.push_str(&attribute);
                            out.push_str("=\"");
                            escape_into(&value, &mut out);
                            out.push('"');
                        }
                    }
                    out.push('>');
                }
            }
            _ => {
                out.push_str("&lt;");
                i += 1;
            }
        }
    }
    out
}

/// Where `needle` is in `s` from `from`, ASCII case aside.
fn find(s: &str, from: usize, needle: &str) -> Option<usize> {
    let hay = s.as_bytes().get(from..)?;
    let needle = needle.as_bytes();
    if needle.len() == 1 {
        return memchr::memchr(needle[0], hay).map(|n| from + n);
    }
    hay.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map(|n| from + n)
}

/// A tag's name from `at`, lowercased, and where it ends.
fn tag_name(s: &str, at: usize) -> (String, usize) {
    let bytes = s.as_bytes();
    let mut end = at;
    while end < bytes.len()
        && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b':' | b'-' | b'_'))
    {
        end += 1;
    }
    (s[at..end].to_ascii_lowercase(), end)
}

/// A start tag's attributes from `at` (names lowercased, values with their entities decoded),
/// and where the tag ends, after its `>`.
fn attributes(s: &str, mut at: usize) -> (Vec<(String, String)>, usize) {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    loop {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b'/') {
            at += 1;
        }
        if at >= bytes.len() {
            return (out, at);
        }
        if bytes[at] == b'>' {
            return (out, at + 1);
        }
        let start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && !matches!(bytes[at], b'=' | b'>' | b'/')
        {
            at += 1;
        }
        // A lone `=` or `/` where a name should start: skip it, or the loop would stand still.
        if at == start {
            at += 1;
            continue;
        }
        let name = s[start..at].to_ascii_lowercase();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let mut value = String::new();
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            let (raw, end) = match bytes.get(at) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end =
                        memchr::memchr(q, &bytes[at + 1..]).map_or(bytes.len(), |n| at + 1 + n);
                    (&s[(at + 1).min(end)..end], (end + 1).min(bytes.len()))
                }
                _ => {
                    let mut end = at;
                    while end < bytes.len()
                        && !bytes[end].is_ascii_whitespace()
                        && bytes[end] != b'>'
                    {
                        end += 1;
                    }
                    (&s[at..end], end)
                }
            };
            value = decode_entities(raw);
            at = end;
        }
        out.push((name, value));
    }
}

/// Skips a dropped element's content: to after its end tag, or to the end.
fn skip_element(s: &str, from: usize, name: &str) -> usize {
    let mut at = from;
    let close = format!("</{name}");
    while let Some(found) = find(s, at, &close) {
        let after = found + close.len();
        // `</scripts>` isn't `</script>`'s end.
        let ends = s
            .as_bytes()
            .get(after)
            .is_none_or(|b| !b.is_ascii_alphanumeric());
        if ends {
            return find(s, after, ">").map_or(s.len(), |end| end + 1);
        }
        at = after;
    }
    s.len()
}

/// The value to write for `attribute` on a kept `element`, if it is kept.
fn keep_attribute(element: &str, attribute: &str, value: &str) -> Option<String> {
    match (element, attribute) {
        ("a", "href") => {
            let url = clean_url(value);
            let lower = url.to_ascii_lowercase();
            (["http:", "https:", "mailto:"]
                .iter()
                .any(|s| lower.starts_with(s))
                || url.starts_with('#'))
            .then_some(url)
        }
        ("img", "src") => {
            let url = clean_url(value);
            let lower = url.to_ascii_lowercase();
            DATA_IMAGES
                .iter()
                .any(|p| lower.starts_with(p))
                .then_some(url)
        }
        ("img", "alt") => Some(value.to_owned()),
        (_, "style") => {
            let style = clean_style(value);
            (!style.is_empty()).then_some(style)
        }
        (_, a) if ATTRIBUTES.contains(&a) => Some(value.to_owned()),
        _ => None,
    }
}

/// A URL as a browser reads it: no ASCII whitespace or control characters anywhere.
fn clean_url(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && !c.is_control())
        .collect()
}

/// A `style` with only [`STYLES`]' declarations, and only plain values.
fn clean_style(value: &str) -> String {
    let mut out = Vec::new();
    for declaration in value.split(';') {
        let Some((property, v)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let v = v.trim();
        let plain = v.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    ' ' | '#' | '%' | '.' | ',' | '+' | '-' | '(' | ')' | '\'' | '"' | '!'
                )
        });
        let lower = v.to_ascii_lowercase();
        if STYLES.contains(&property.as_str())
            && plain
            && !v.is_empty()
            && !lower.contains("url")
            && !lower.contains("expression")
            && !lower.contains("image")
        {
            out.push(format!("{property}: {v}"));
        }
    }
    out.join("; ")
}

/// `&`, `<`, `>` and `"` escaped, for a double-quoted attribute.
fn escape_into(value: &str, out: &mut String) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// An attribute's value with its character references decoded: numeric ones, with or without
/// their `;`, and the few named ones a URL's scheme could hide behind. Another stays as written.
fn decode_entities(raw: &str) -> String {
    const NAMED: &[(&str, char)] = &[
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", '\u{a0}'),
        ("colon", ':'),
        ("sol", '/'),
        ("bsol", '\\'),
        ("tab", '\t'),
        ("newline", '\n'),
        ("period", '.'),
    ];
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(num) = rest.strip_prefix('#') {
            let (hex, digits) = match num.strip_prefix(['x', 'X']) {
                Some(h) => (true, h),
                None => (false, num),
            };
            let len = digits
                .find(|c: char| {
                    !(if hex {
                        c.is_ascii_hexdigit()
                    } else {
                        c.is_ascii_digit()
                    })
                })
                .unwrap_or(digits.len());
            let value = u32::from_str_radix(&digits[..len], if hex { 16 } else { 10 }).ok();
            if len > 0 {
                out.push(value.and_then(char::from_u32).unwrap_or('\u{fffd}'));
                let used = (num.len() - digits.len()) + len;
                rest = &num[used..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
                continue;
            }
            out.push('&');
            continue;
        }
        let named = NAMED.iter().find(|(name, _)| {
            rest.get(..name.len())
                .is_some_and(|r| r.eq_ignore_ascii_case(name))
        });
        match named {
            Some((name, c)) => {
                out.push(*c);
                rest = &rest[name.len()..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

/// The HTML of Windows' "HTML Format" data: its fragment (`StartFragment` to `EndFragment`),
/// else its whole HTML (`StartHTML` to `EndHTML`), each a byte offset into the data. `None` when
/// neither is there and within the data. Invalid UTF-8 becomes U+FFFD.
pub fn from_cf_html(data: &[u8]) -> Option<String> {
    // The data may end at a NUL.
    let data = &data[..memchr::memchr(0, data).unwrap_or(data.len())];
    let header_end = memchr::memchr(b'<', data).unwrap_or(data.len());
    let header = String::from_utf8_lossy(&data[..header_end]);
    let offset = |key: &str| -> Option<usize> {
        header
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                (k.trim() == key).then(|| v.trim().parse::<i64>().ok())?
            })
            .and_then(|n| usize::try_from(n).ok())
    };
    let range = |start: &str, end: &str| {
        let (s, e) = (offset(start)?, offset(end)?);
        (s <= e && e <= data.len()).then_some(s..e)
    };
    let range = range("StartFragment", "EndFragment").or_else(|| range("StartHTML", "EndHTML"))?;
    Some(String::from_utf8_lossy(&data[range]).into_owned())
}

/// `fragment` as Windows' "HTML Format" data: its header, with ten-digit offsets, and the
/// fragment in a document between its markers.
pub fn to_cf_html(fragment: &str) -> Vec<u8> {
    const HEADER: usize = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n".len();
    const BEFORE: &str = "<html><body>\r\n<!--StartFragment-->";
    const AFTER: &str = "<!--EndFragment-->\r\n</body></html>";
    let start_fragment = HEADER + BEFORE.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + AFTER.len();
    let mut out = Vec::with_capacity(end_html);
    out.extend_from_slice(
        format!(
            "Version:0.9\r\nStartHTML:{HEADER:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(BEFORE.as_bytes());
    out.extend_from_slice(fragment.as_bytes());
    out.extend_from_slice(AFTER.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_stays() {
        let html = r#"<p style="color: red; font-weight: bold">Hello <b>bold</b> <i class="x">and</i> <a href="https://example.com/a?b=1&amp;c=2" target="_blank">a link</a></p><table border="1"><tr><td colspan=2>cell</td></tr></table><ul><li>one<li>two</ul><br/>"#;
        assert_eq!(
            sanitize(html),
            r#"<p style="color: red; font-weight: bold">Hello <b>bold</b> <i>and</i> <a href="https://example.com/a?b=1&amp;c=2">a link</a></p><table border="1"><tr><td colspan="2">cell</td></tr></table><ul><li>one<li>two</ul><br>"#
        );
        // Text keeps its entities, and a `<` that starts no tag is escaped.
        assert_eq!(sanitize("a &lt; b &amp; 1 < 2"), "a &lt; b &amp; 1 &lt; 2");
        assert_eq!(sanitize("日本 😀"), "日本 😀");
    }

    /// The card's reason: no UNC path, no `file:`, nothing that fetches or acts.
    #[test]
    fn nothing_that_fetches_or_acts_stays() {
        for (html, want) in [
            (r#"<img src="\\evil\share\x.png">"#, "<img>"),
            (
                r#"<img src="file://evil/share/x.png" alt="x">"#,
                r#"<img alt="x">"#,
            ),
            (r#"<img src="file:///C:/Users/a/x.png">"#, "<img>"),
            (r#"<img src="//evil/share">"#, "<img>"),
            (r#"<img src="http://evil/x.png">"#, "<img>"),
            (r#"<img SRC=" &#102;ile://evil/x">"#, "<img>"),
            (r#"<a href="file://evil/share">x</a>"#, "<a>x</a>"),
            (r#"<a href="\\evil\share">x</a>"#, "<a>x</a>"),
            (r#"<a href="javascript:alert(1)">x</a>"#, "<a>x</a>"),
            (r#"<a href="java&#x09;script:alert(1)">x</a>"#, "<a>x</a>"),
            (r#"<a href="javascript&colon;alert(1)">x</a>"#, "<a>x</a>"),
            (
                r#"<a href="  https://ok/">x</a>"#,
                r#"<a href="https://ok/">x</a>"#,
            ),
            (
                r#"<a href="h&#116;tps://ok">x</a>"#,
                r#"<a href="https://ok">x</a>"#,
            ),
            // Zeros before a number don't change it, however many.
            (
                r#"<a href="h&#0000000116;tps://ok">x</a>"#,
                r#"<a href="https://ok">x</a>"#,
            ),
            (r#"<img src="&#x000000066;ile://evil/x">"#, "<img>"),
            (r#"<a href=#top>x</a>"#, r##"<a href="#top">x</a>"##),
            (
                r#"<a href="mailto:a@b">x</a>"#,
                r#"<a href="mailto:a@b">x</a>"#,
            ),
            (r#"<b onclick="x()" onmouseover=y>b</b>"#, "<b>b</b>"),
            (
                r#"<div style="background: url(\\evil\x)">d</div>"#,
                "<div>d</div>",
            ),
            (
                r#"<div style="background-image: url('file://evil/x')">d</div>"#,
                "<div>d</div>",
            ),
            (
                r#"<div style="color: red; background-color: u&#114;l(x)">d</div>"#,
                r#"<div style="color: red">d</div>"#,
            ),
            (
                r#"<div style="width: expression(alert(1))">d</div>"#,
                "<div>d</div>",
            ),
            (
                r#"<div style="font-family: a\72 l">d</div>"#,
                "<div>d</div>",
            ),
            (r#"<link rel="stylesheet" href="\\evil\x.css">t"#, "t"),
            (r#"<style>@import url(\\evil\x);</style>t"#, "t"),
            (r#"<script>alert("</b>")</script>t"#, "t"),
            (r#"<SCRIPT>x</SCRIPT >t"#, "t"),
            (r#"<scripts>s</scripts>"#, "s"),
            (r#"<iframe src="file://evil"></iframe>t"#, "t"),
            (r#"<svg><image href="\\evil\x"/></svg>t"#, "t"),
            (r#"<object data="\\evil\x"></object>t"#, "t"),
            (r#"<base href="file://evil/">t"#, "t"),
            (r#"<v:imagedata src="file:///C:/x.png"/>t"#, "t"),
            (
                r#"<!--[if gte vml 1]><v:shape><v:imagedata src="file:///x"/></v:shape><![endif]-->t"#,
                "t",
            ),
            (
                r#"<![if !vml]><img src="file:///C:/x.png"><![endif]>"#,
                "<img>",
            ),
            (r#"<?xml version="1.0"?><o:p>t</o:p>"#, "t"),
            (r#"<form action="\\evil"><input value=x>t</form>"#, "t"),
            (
                r#"<img src="data:image/png;base64,iVBOR=" alt=p>"#,
                r#"<img src="data:image/png;base64,iVBOR=" alt="p">"#,
            ),
            (r#"<img src="data:text/html;base64,PHNjcmlwdD4=">"#, "<img>"),
            (
                r#"<b title='a"b<c>'>t</b>"#,
                r#"<b title="a&quot;b&lt;c&gt;">t</b>"#,
            ),
            ("<b", "<b>"),
            ("<a href=\"", "<a>"),
            ("<b =x / = >t", "<b>t"),
            ("<script>never closed", ""),
            ("<!-- never closed", ""),
        ] {
            assert_eq!(sanitize(html), want, "{html}");
        }
    }

    /// Whatever goes in, no kept attribute holds a scheme but the allowed ones, and the output
    /// is stable: sanitized again, it is the same.
    #[test]
    fn sanitizing_is_stable() {
        for html in [
            r#"<p style="color: red">a <a href="https://x">b</a> &amp; <img src="data:image/png;base64,AA" alt="&quot;">"#,
            r#"<b title='&#x26;lt;script&#x26;gt;'>t</b>"#,
            "a < b > c",
        ] {
            let once = sanitize(html);
            assert_eq!(sanitize(&once), once, "{html}");
        }
    }

    #[test]
    fn cf_html_both_ways() {
        let data = to_cf_html("<b>hi</b> 日本");
        let text = String::from_utf8(data.clone()).unwrap();
        assert!(
            text.starts_with("Version:0.9\r\nStartHTML:0000000105\r\n"),
            "{text}"
        );
        assert_eq!(from_cf_html(&data).as_deref(), Some("<b>hi</b> 日本"));
        // Chrome's, with its source URL and a NUL at the end.
        let html = "<html>\r\n<body>\r\n<!--StartFragment--><i>x</i><!--EndFragment-->\r\n</body>\r\n</html>";
        let header = |sh: usize, eh: usize, sf: usize, ef: usize| {
            format!(
                "Version:0.9\r\nStartHTML:{sh:08}\r\nEndHTML:{eh:08}\r\nStartFragment:{sf:08}\r\nEndFragment:{ef:08}\r\nSourceURL:https://example.com/\r\n"
            )
        };
        let len = header(100, 1000, 100, 1000).len();
        let sf = len + html.find("<i>").unwrap();
        let ef = len + html.find("<!--End").unwrap();
        let mut data = header(len, len + html.len(), sf, ef).into_bytes();
        assert_eq!(data.len(), len);
        data.extend_from_slice(html.as_bytes());
        data.push(0);
        assert_eq!(from_cf_html(&data).as_deref(), Some("<i>x</i>"));
        // Offsets past the data, or -1, or missing: the other pair, or none.
        assert_eq!(
            from_cf_html(b"Version:0.9\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:40\r\nEndFragment:9999\r\n<b>"),
            None
        );
        assert_eq!(from_cf_html(b"<b>no header</b>"), None);
        assert_eq!(from_cf_html(b""), None);
    }
}
