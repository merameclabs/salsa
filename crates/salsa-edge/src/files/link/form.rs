//! A form's files (`multipart/form-data`) as their bytes come: what a browser with no script
//! sends. Nothing is held but what may be the start of a boundary.

use std::time::Duration;

use axum::body::{BodyDataStream, Bytes};
use axum::http::{HeaderMap, header::CONTENT_TYPE};
use futures_util::StreamExt;

/// The longest head of a part.
const MAX_HEAD: usize = 16 * 1024;

pub(super) struct Form {
    body: BodyDataStream,
    idle: Duration,
    /// `CRLF--BOUNDARY`.
    mark: Vec<u8>,
    buffer: Vec<u8>,
}

/// The form broke off, or isn't one.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Broken;

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = data[from..].iter().position(|b| *b == what[0]) {
        let at = from + at;
        if data[at..].starts_with(what) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// The boundary a form's `Content-Type` names.
fn boundary(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    let (kind, rest) = value.split_once(';')?;
    if !kind.trim().eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let boundary = (rest.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .find(|(name, _)| name.eq_ignore_ascii_case("boundary"))
        .map(|(_, v)| v.trim_matches('"').to_owned())?;
    (1..=70).contains(&boundary.len()).then_some(boundary)
}

/// The file's name in a part's head; `None` when the part is no file.
fn file_name(head: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(head);
    let line = (head.split("\r\n")).find(|l| {
        l.get(..20)
            .is_some_and(|l| l.eq_ignore_ascii_case("content-disposition:"))
    })?;
    let at = line.to_ascii_lowercase().find("filename=\"")? + "filename=\"".len();
    let name = line.get(at..)?.split('"').next()?;
    // Some browsers of old send the whole path.
    let name = name.rsplit(['\\', '/']).next().unwrap_or_default();
    // What a browser can't put in quotes, it encodes so.
    let name = name
        .replace("%22", "\"")
        .replace("%0D", "")
        .replace("%0A", "");
    (!name.is_empty()).then_some(name)
}

impl Form {
    /// The form in `body`, if `headers` say it is one. `idle` is how long it may bring nothing.
    pub(super) fn new(headers: &HeaderMap, body: BodyDataStream, idle: Duration) -> Option<Self> {
        Some(Self {
            body,
            idle,
            mark: format!("\r\n--{}", boundary(headers)?).into_bytes(),
            // The first boundary has no line before it.
            buffer: b"\r\n".to_vec(),
        })
    }

    async fn more(&mut self) -> Result<(), Broken> {
        match tokio::time::timeout(self.idle, self.body.next()).await {
            Ok(Some(Ok(chunk))) => {
                self.buffer.extend_from_slice(&chunk);
                Ok(())
            }
            _ => Err(Broken),
        }
    }

    /// The next piece of the part; `None` at its end.
    pub(super) async fn piece(&mut self) -> Result<Option<Bytes>, Broken> {
        loop {
            let sure = match find(&self.buffer, &self.mark) {
                Some(0) => return Ok(None),
                Some(at) => at,
                None => self.buffer.len().saturating_sub(self.mark.len() - 1),
            };
            if sure > 0 {
                let rest = self.buffer.split_off(sure);
                return Ok(Some(std::mem::replace(&mut self.buffer, rest).into()));
            }
            self.more().await?;
        }
    }

    /// The next file's name, once what is left of this part is passed over; `None` at the end.
    pub(super) async fn next_file(&mut self) -> Result<Option<String>, Broken> {
        loop {
            while self.piece().await?.is_some() {}
            let after = self.mark.len();
            while self.buffer.len() < after + 2 {
                self.more().await?;
            }
            if self.buffer[after..].starts_with(b"--") {
                return Ok(None);
            }
            let end = loop {
                if let Some(at) = find(&self.buffer[after..], b"\r\n\r\n") {
                    break after + at;
                }
                if self.buffer.len() > after + MAX_HEAD {
                    return Err(Broken);
                }
                self.more().await?;
            };
            let name = file_name(&self.buffer[after..end]);
            self.buffer.drain(..end + 4);
            if name.is_some() {
                return Ok(name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files of `body`, read as it comes in pieces of `len`.
    async fn files(body: &[u8], len: usize) -> Result<Vec<(String, Vec<u8>)>, Broken> {
        let chunks: Vec<_> = (body.chunks(len))
            .map(|c| Ok::<_, std::io::Error>(Bytes::copy_from_slice(c)))
            .collect();
        let body = axum::body::Body::from_stream(futures_util::stream::iter(chunks));
        let mut headers = HeaderMap::new();
        let kind = "multipart/form-data; boundary=\"--xYz\"";
        headers.insert(CONTENT_TYPE, kind.parse().unwrap());
        let mut form =
            Form::new(&headers, body.into_data_stream(), Duration::from_secs(5)).unwrap();
        let mut out = Vec::new();
        while let Some(name) = form.next_file().await? {
            let mut data = Vec::new();
            while let Some(piece) = form.piece().await? {
                data.extend(piece);
            }
            out.push((name, data));
        }
        Ok(out)
    }

    #[tokio::test]
    async fn a_link_forms_files_are_read_whatever_pieces_they_come_in() {
        // Bytes that begin like a boundary, and ones that end in a line's end.
        let tricky = b"\r\n----xY\r\r\n----x\r\n".to_vec();
        let mut body = Vec::new();
        for (head, data) in [
            ("name=\"note\"", &b"no file"[..]),
            (
                "name=\"file\"; filename=\"C:\\docs\\a %22b%22.txt\"",
                &tricky,
            ),
            ("name=\"file\"; filename=\"\u{fc}.bin\"", b""),
            ("name=\"file\"; filename=\"\"", b""),
        ] {
            body.extend(
                format!("----xYz\r\nContent-Disposition: form-data; {head}\r\n\r\n").bytes(),
            );
            body.extend(data);
            body.extend(b"\r\n");
        }
        let cut = body.clone();
        body.extend(b"----xYz--\r\n");
        let want = vec![
            ("a \"b\".txt".to_owned(), tricky),
            ("\u{fc}.bin".to_owned(), Vec::new()),
        ];
        for len in [1, 2, 3, 7, 11, 64, 4096] {
            assert_eq!(files(&body, len).await.as_ref(), Ok(&want), "{len}");
            assert_eq!(files(&cut, len).await, Err(Broken), "{len}");
        }
    }
}
