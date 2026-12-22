//! `salsa fs read|write|edit`: files on a target, through `salsa serve`'s agent API,
//! as `salsa exec` finds it and authenticates. The session
//! is `cli:TARGET`, as for `salsa exec`.
//!
//! - **`read`** without `--offset` and `--limit` reads the whole file in 1 MiB windows, each from
//!   the last `next_offset` ([`Pager`]). stdout has the bytes, stderr one line with the size and
//!   sha256.
//! - **`write`** sends stdin as `content`: as text when it is UTF-8, as base64 otherwise.
//! - **`edit`** sends an `edit`.
//! - **Errors** are `salsa: CODE: MESSAGE`, exit 125. `--json` prints the API's response body and
//!   nothing on stderr.

use std::io::Read;
use std::path::PathBuf;

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};

use crate::cli::{Client, EXIT_FAILED, Rendered, Response, ServerArgs, render_error, runtime};

/// The window `salsa fs read` asks for when it reads a whole file.
pub const PAGE: u64 = 1024 * 1024;

const WRITE_HELP: &str = "\
Writes are atomic: the new content goes to a temporary file, .<name>.salsa-<hex>, in the file's \
directory (after symlinks), which is then renamed over the file. Readers see the old content or \
the new, never a mix. So the directory must be writable by the target's account, even when the \
file is.

--if-match is required. It is the sha256 that salsa fs read printed: the write happens only \
while the file still has exactly that content, and otherwise fails with precondition_failed \
(read the file again, then redo the change). --if-match absent creates a new file, mode 0644, \
and fails if anything exists at the path; its directory must exist.

A replaced file keeps its permission bits, and a symlink stays a symlink, with the file it points \
to getting the new content. The owner and group become the target account's, and hard links, \
ACLs and extended attributes are lost. Files over 16 MiB can't be replaced, and one write sends \
at most 3 MiB.

Edits match old exactly, byte for byte: nothing is normalized (line endings, quotes, Unicode \
forms, whitespace). old must occur exactly once, unless --replace-all replaces every occurrence, \
counted without overlap from left to right. new is inserted literally ($& and \\1 mean nothing). \
old can't be empty, and new can't equal it.

Paths are absolute. Files are read and written as the target's account, over SFTP.";

#[derive(clap::Args, Debug)]
#[command(after_long_help = WRITE_HELP)]
pub struct FsArgs {
    #[command(subcommand)]
    pub op: FsOp,
}

#[derive(clap::Subcommand, Debug)]
pub enum FsOp {
    /// Print a file, or a window of it, and its size and sha256 on stderr.
    Read(ReadArgs),
    /// Replace a file with stdin, or create one (--if-match absent).
    #[command(after_long_help = WRITE_HELP)]
    Write(WriteArgs),
    /// Replace an exact string in a file.
    #[command(after_long_help = WRITE_HELP)]
    Edit(EditArgs),
}

#[derive(clap::Args, Debug)]
pub struct ReadArgs {
    /// Start at this byte offset. With --offset or --limit, one window is read.
    #[arg(long, value_name = "N")]
    pub offset: Option<u64>,
    /// Read at most this many bytes, 0 to 1048576 [default: 262144 with --offset, else the whole
    /// file].
    #[arg(long, value_name = "N")]
    pub limit: Option<u64>,
    #[command(flatten)]
    pub server: ServerArgs,
    /// The file: TARGET:/absolute/path.
    #[arg(value_name = "TARGET:PATH")]
    pub file: String,
}

#[derive(clap::Args, Debug)]
pub struct WriteArgs {
    /// The sha256 the file has now, as salsa fs read printed it, or "absent" to create it.
    #[arg(long, value_name = "SHA256|absent", required = true)]
    pub if_match: String,
    #[command(flatten)]
    pub server: ServerArgs,
    /// The file: TARGET:/absolute/path.
    #[arg(value_name = "TARGET:PATH")]
    pub file: String,
}

#[derive(clap::Args, Debug)]
pub struct EditArgs {
    /// The sha256 the file has now, as salsa fs read printed it.
    #[arg(long, value_name = "SHA256", required = true)]
    pub if_match: String,
    /// The exact text to replace.
    #[arg(long, value_name = "TEXT", required = true, allow_hyphen_values = true)]
    pub old: String,
    /// The text to put in its place.
    #[arg(long, value_name = "TEXT", required = true, allow_hyphen_values = true)]
    pub new: String,
    /// Replace every occurrence, not exactly one.
    #[arg(long)]
    pub replace_all: bool,
    #[command(flatten)]
    pub server: ServerArgs,
    /// The file: TARGET:/absolute/path.
    #[arg(value_name = "TARGET:PATH")]
    pub file: String,
}

/// `TARGET:PATH`, split at the first `:`.
pub fn split_ref(file: &str) -> Result<(&str, &str), Rendered> {
    file.split_once(':')
        .filter(|(t, p)| !t.is_empty() && !p.is_empty())
        .ok_or_else(|| {
            Rendered::failed(&format!(
                "{file:?} isn't a file reference: use TARGET:/absolute/path"
            ))
        })
}

/// `salsa fs`.
pub fn fs(args: &FsArgs, default_state: impl FnOnce() -> Result<PathBuf>) -> Rendered {
    match &args.op {
        FsOp::Read(a) => read(a, default_state),
        FsOp::Write(a) => {
            let mut input = Vec::new();
            if let Err(e) = std::io::stdin().read_to_end(&mut input) {
                return Rendered::failed(&format!("reading stdin: {e}"));
            }
            write(&a.server, &a.file, default_state, |path| {
                write_body(path, &a.if_match, input)
            })
        }
        FsOp::Edit(a) => write(&a.server, &a.file, default_state, |path| edit_body(path, a)),
    }
}

/// `salsa fs write` and `salsa fs edit`: sends the `fs_write` body `body` makes from the path.
fn write(
    server: &ServerArgs,
    file: &str,
    default_state: impl FnOnce() -> Result<PathBuf>,
    body: impl FnOnce(&str) -> Value,
) -> Rendered {
    let (target, path) = match split_ref(file) {
        Ok(split) => split,
        Err(failed) => return failed,
    };
    send(server, target, default_state, "write", &body(path), |r| {
        render_written(file, r)
    })
}

/// The `fs_write` body for new content: text when it is UTF-8, base64 otherwise.
pub fn write_body(path: &str, if_match: &str, content: Vec<u8>) -> Value {
    match String::from_utf8(content) {
        Ok(text) => json!({"path": path, "if_match": if_match, "content": text}),
        Err(e) => json!({"path": path, "if_match": if_match,
            "content": BASE64.encode(e.as_bytes()), "encoding": "base64"}),
    }
}

/// The `fs_write` body for an edit.
pub fn edit_body(path: &str, a: &EditArgs) -> Value {
    let mut edit = Map::new();
    edit.insert("old_string".into(), json!(a.old));
    edit.insert("new_string".into(), json!(a.new));
    if a.replace_all {
        edit.insert("replace_all".into(), json!(true));
    }
    json!({"path": path, "if_match": a.if_match, "edit": edit})
}

/// Sends one fs request, `fs/{op}`, and renders its answer with `render`, or as JSON with
/// `--json`: `write` and `edit`, and a single window's `read`.
fn send(
    server: &ServerArgs,
    target: &str,
    default_state: impl FnOnce() -> Result<PathBuf>,
    op: &str,
    body: &Value,
    render: impl FnOnce(&Response) -> Rendered,
) -> Rendered {
    let (runtime, mut client, handle) = match connect(server, target, default_state) {
        Ok(connected) => connected,
        Err(failed) => return failed,
    };
    let url = format!("/api/v1/sessions/{handle}/fs/{op}");
    let response = match runtime.block_on(client.post(&url, body)) {
        Ok(response) => response,
        Err(e) => return Rendered::failed(&format!("{e:#}")),
    };
    if server.json {
        render_json(&response)
    } else {
        render(&response)
    }
}

/// Connects and opens the `cli:TARGET` session: the runtime, the client and the handle, or what
/// to print instead.
fn connect(
    server: &ServerArgs,
    target: &str,
    default_state: impl FnOnce() -> Result<PathBuf>,
) -> Result<(tokio::runtime::Runtime, Client, String), Rendered> {
    let runtime = runtime().map_err(|e| Rendered::failed(&format!("{e:#}")))?;
    let opened = runtime.block_on(async {
        let mut client = Client::connect(server, default_state).await?;
        let handle = client.session(target).await?;
        anyhow::Ok(handle.map(|h| (client, h)))
    });
    match opened {
        Ok(Ok((client, handle))) => Ok((runtime, client, handle)),
        Ok(Err(failed)) => Err(render_fs_error(&failed, server.json)),
        Err(e) => Err(crate::cli::failed(&e, server.json)),
    }
}

/// `salsa fs read`.
fn read(a: &ReadArgs, default_state: impl FnOnce() -> Result<PathBuf>) -> Rendered {
    let (target, path) = match split_ref(&a.file) {
        Ok(split) => split,
        Err(failed) => return failed,
    };
    let window = |offset: Option<u64>, limit: Option<u64>| {
        let mut body = Map::new();
        body.insert("path".into(), json!(path));
        if let Some(o) = offset {
            body.insert("offset".into(), json!(o));
        }
        if let Some(l) = limit {
            body.insert("limit".into(), json!(l));
        }
        Value::Object(body)
    };
    if a.server.json || a.offset.is_some() || a.limit.is_some() {
        let body = window(a.offset, a.limit);
        return send(&a.server, target, default_state, "read", &body, |r| {
            Pager::one(&a.file, r)
        });
    }
    let (runtime, mut client, handle) = match connect(&a.server, target, default_state) {
        Ok(connected) => connected,
        Err(failed) => return failed,
    };
    let url = format!("/api/v1/sessions/{handle}/fs/read");
    let mut pager = Pager::new(&a.file, true);
    let mut offset = 0;
    loop {
        let response = match runtime.block_on(client.post(&url, &window(Some(offset), Some(PAGE))))
        {
            Ok(response) => response,
            Err(e) => return Rendered::failed(&format!("{e:#}")),
        };
        match pager.next(&response) {
            Step::Fetch(next) => offset = next,
            Step::Done(rendered) => return rendered,
        }
    }
}

/// What [`Pager::next`] wants.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The window at this offset.
    Fetch(u64),
    Done(Rendered),
}

/// Turns `fs_read` windows into `salsa fs read`'s output. With `follow` it reads on, from each
/// window's `next_offset`, until the file's end; without it, it renders a single window.
pub struct Pager {
    reference: String,
    follow: bool,
    out: Vec<u8>,
    /// The first window's size and sha256.
    first: Option<(u64, Value)>,
}

impl Pager {
    pub fn new(reference: &str, follow: bool) -> Self {
        Self {
            reference: reference.to_owned(),
            follow,
            out: Vec::new(),
            first: None,
        }
    }

    /// Renders a single window's response.
    pub fn one(reference: &str, response: &Response) -> Rendered {
        match Self::new(reference, false).next(response) {
            Step::Done(rendered) => rendered,
            Step::Fetch(_) => unreachable!("a single window's pager never fetches"),
        }
    }

    /// Takes the next window's response.
    pub fn next(&mut self, response: &Response) -> Step {
        if !(200..300).contains(&response.status) {
            return Step::Done(render_error(response, false));
        }
        let body = &response.body;
        let number = |key: &str| body.get(key).and_then(Value::as_u64);
        let (Some(size), Some(offset), Some(next), Some(content)) = (
            number("size"),
            number("offset"),
            number("next_offset"),
            body.get("content").and_then(Value::as_str),
        ) else {
            return Step::Done(Rendered::failed("the server's answer isn't a file window"));
        };
        let sha256 = body.get("sha256").cloned().unwrap_or(Value::Null);
        let bytes = match body.get("encoding").and_then(Value::as_str) {
            Some("utf-8") => content.as_bytes().to_vec(),
            Some("base64") => match BASE64.decode(content) {
                Ok(bytes) => bytes,
                Err(_) => return Step::Done(Rendered::failed("the server sent invalid base64")),
            },
            _ => return Step::Done(Rendered::failed("the server sent an unknown encoding")),
        };
        match &self.first {
            None => self.first = Some((size, sha256.clone())),
            Some(first) if *first != (size, sha256.clone()) => {
                return Step::Done(Rendered::failed(&format!(
                    "{} changed while it was read",
                    self.reference
                )));
            }
            Some(_) => {}
        }
        self.out.extend_from_slice(&bytes);
        if self.follow && next < size {
            if next <= offset {
                return Step::Done(Rendered::failed(&format!(
                    "the server's window of {} at offset {offset} was empty",
                    self.reference
                )));
            }
            return Step::Fetch(next);
        }
        let sha = match sha256.as_str() {
            Some(sha) => format!("sha256 {sha}"),
            None => "no sha256 (over 16 MiB)".to_owned(),
        };
        let mut line = format!("salsa: {}: {size} bytes, {sha}", self.reference);
        if next < size {
            line.push_str(&format!(
                "; read on with: salsa fs read --offset {next} {}",
                self.reference
            ));
        }
        Step::Done(Rendered {
            stdout: std::mem::take(&mut self.out),
            stderr: Some(line),
            code: 0,
        })
    }
}

/// `fs_write`'s answer: `wrote`, `created` or `edited`, with the new size and sha256.
pub fn render_written(reference: &str, response: &Response) -> Rendered {
    if !(200..300).contains(&response.status) {
        return render_error(response, false);
    }
    let body = &response.body;
    let (Some(size), Some(sha), Some(created)) = (
        body.get("size").and_then(Value::as_u64),
        body.get("sha256").and_then(Value::as_str),
        body.get("created").and_then(Value::as_bool),
    ) else {
        return Rendered::failed("the server's answer isn't a write result");
    };
    let line = match body.get("replacements").and_then(Value::as_u64) {
        Some(n) => format!("salsa: edited {reference}: {n} replaced; {size} bytes, sha256 {sha}"),
        None if created => format!("salsa: created {reference}: {size} bytes, sha256 {sha}"),
        None => format!("salsa: wrote {reference}: {size} bytes, sha256 {sha}"),
    };
    Rendered {
        stdout: Vec::new(),
        stderr: Some(line),
        code: 0,
    }
}

/// `--json`: the response body on stdout, nothing on stderr; 0 or 125.
pub fn render_json(response: &Response) -> Rendered {
    let mut stdout = response.body.to_string().into_bytes();
    stdout.push(b'\n');
    Rendered {
        stdout,
        stderr: None,
        code: if (200..300).contains(&response.status) {
            0
        } else {
            EXIT_FAILED
        },
    }
}

/// An API error: `salsa: CODE: MESSAGE`, or the envelope alone with `--json`.
fn render_fs_error(response: &Response, json: bool) -> Rendered {
    if json {
        return render_json(response);
    }
    render_error(response, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = "dev-ssh:/tmp/x";
    const SHA: &str = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03";

    fn window(
        size: u64,
        sha: Value,
        offset: u64,
        next: u64,
        encoding: &str,
        content: &str,
    ) -> Response {
        Response {
            status: 200,
            body: json!({"path": "/tmp/x", "size": size, "sha256": sha, "offset": offset,
                "next_offset": next, "encoding": encoding, "content": content}),
        }
    }

    fn error(status: u16, code: &str, message: &str) -> Response {
        Response {
            status,
            body: json!({"error": {"code": code, "message": message, "retryable": false}}),
        }
    }

    fn done(step: Step) -> Rendered {
        match step {
            Step::Done(r) => r,
            Step::Fetch(n) => panic!("fetches {n}"),
        }
    }

    #[test]
    fn cli_fs_output_and_exit_codes() {
        // One window that reaches the end: the bytes, and the size and sha256.
        let r = done(Pager::new(REF, false).next(&window(6, json!(SHA), 0, 6, "utf-8", "hello\n")));
        assert_eq!(
            r,
            Rendered {
                stdout: b"hello\n".to_vec(),
                stderr: Some(format!("salsa: {REF}: 6 bytes, sha256 {SHA}")),
                code: 0
            }
        );
        // A window that stops short: how to read on.
        let r = done(Pager::new(REF, false).next(&window(13, json!(SHA), 6, 9, "utf-8", "wö")));
        assert_eq!(r.stdout, "wö".as_bytes());
        assert_eq!(
            r.stderr.unwrap(),
            format!(
                "salsa: {REF}: 13 bytes, sha256 {SHA}; read on with: salsa fs read --offset 9 {REF}"
            )
        );
        // Over 16 MiB: no sha256, base64 decoded.
        let r = done(Pager::new(REF, false).next(&window(
            20_000_000,
            Value::Null,
            19_999_998,
            20_000_000,
            "base64",
            "/wA=",
        )));
        assert_eq!((r.stdout.as_slice(), r.code), (&b"\xff\x00"[..], 0));
        assert_eq!(
            r.stderr.unwrap(),
            format!("salsa: {REF}: 20000000 bytes, no sha256 (over 16 MiB)")
        );
        let r = done(Pager::new(REF, false).next(&window(
            20_000_000,
            Value::Null,
            0,
            2,
            "base64",
            "/wA=",
        )));
        assert_eq!(
            r.stderr.unwrap(),
            format!(
                "salsa: {REF}: 20000000 bytes, no sha256 (over 16 MiB); read on with: salsa fs read --offset 2 {REF}"
            )
        );

        // Paging: each window from the last next_offset, including one cut short
        // (a character left out at its end), until the end.
        let text = "aé€😀z";
        let bytes = text.as_bytes();
        assert_eq!(bytes.len(), 11);
        let size = bytes.len() as u64;
        let mut pager = Pager::new(REF, true);
        // [0, 4) would cut € (bytes 3 to 5): the window stops at 3.
        assert_eq!(
            pager.next(&window(size, json!(SHA), 0, 3, "utf-8", "aé")),
            Step::Fetch(3)
        );
        assert_eq!(
            pager.next(&window(size, json!(SHA), 3, 6, "utf-8", "€")),
            Step::Fetch(6)
        );
        // A window in base64 (a cut character with nothing valid before it).
        let b64 = BASE64.encode(&bytes[6..8]);
        assert_eq!(
            pager.next(&window(size, json!(SHA), 6, 8, "base64", &b64)),
            Step::Fetch(8)
        );
        let r = done(pager.next(&window(
            size,
            json!(SHA),
            8,
            11,
            "base64",
            &BASE64.encode(&bytes[8..]),
        )));
        assert_eq!(r.stdout, bytes);
        assert_eq!(
            r.stderr.unwrap(),
            format!("salsa: {REF}: 11 bytes, sha256 {SHA}")
        );
        assert_eq!(r.code, 0);

        // The file changed while it was read: another sha256, or another size.
        let other = "0".repeat(64);
        for changed in [
            window(size, json!(other), 3, 6, "utf-8", "€"),
            window(size + 1, json!(SHA), 3, 6, "utf-8", "€"),
            window(size, Value::Null, 3, 6, "utf-8", "€"),
        ] {
            let mut pager = Pager::new(REF, true);
            assert_eq!(
                pager.next(&window(size, json!(SHA), 0, 3, "utf-8", "aé")),
                Step::Fetch(3)
            );
            let r = done(pager.next(&changed));
            assert_eq!(
                r.stderr.unwrap(),
                format!("salsa: {REF} changed while it was read")
            );
            assert_eq!((r.stdout.len(), r.code), (0, 125));
        }
        // An error part way: the error, exit 125, no bytes.
        let mut pager = Pager::new(REF, true);
        assert_eq!(
            pager.next(&window(size, json!(SHA), 0, 3, "utf-8", "aé")),
            Step::Fetch(3)
        );
        let r = done(pager.next(&error(503, "target_unavailable", "the channel broke")));
        assert_eq!(
            r.stderr.unwrap(),
            "salsa: target_unavailable: the channel broke"
        );
        assert_eq!((r.stdout.len(), r.code), (0, 125));
        // Errors.
        let r = done(Pager::new(REF, false).next(&error(404, "not_found", "/tmp/x doesn't exist")));
        assert_eq!(r.stderr.unwrap(), "salsa: not_found: /tmp/x doesn't exist");
        assert_eq!(r.code, 125);
        let r = render_written(
            REF,
            &error(409, "precondition_failed", "it changed:\nread it again"),
        );
        assert_eq!(
            r.stderr.unwrap(),
            "salsa: precondition_failed: it changed: read it again"
        );
        assert_eq!((r.stdout.len(), r.code), (0, 125));

        // Writes, creates and edits.
        let written = |created: bool, replacements: Value| Response {
            status: 200,
            body: json!({"path": "/tmp/x", "size": 4, "sha256": SHA, "created": created,
                "replacements": replacements}),
        };
        let line = |r: Rendered| {
            assert_eq!((r.stdout.len(), r.code), (0, 0));
            r.stderr.unwrap()
        };
        assert_eq!(
            line(render_written(REF, &written(false, Value::Null))),
            format!("salsa: wrote {REF}: 4 bytes, sha256 {SHA}")
        );
        assert_eq!(
            line(render_written(REF, &written(true, Value::Null))),
            format!("salsa: created {REF}: 4 bytes, sha256 {SHA}")
        );
        assert_eq!(
            line(render_written(REF, &written(false, json!(3)))),
            format!("salsa: edited {REF}: 3 replaced; 4 bytes, sha256 {SHA}")
        );

        // --json: the body, nothing on stderr; 0 or 125.
        let w = window(6, json!(SHA), 0, 6, "utf-8", "hello\n");
        let r = render_json(&w);
        assert_eq!(serde_json::from_slice::<Value>(&r.stdout).unwrap(), w.body);
        assert_eq!((r.stderr, r.code), (None, 0));
        let e = error(410, "session_expired", "gone");
        let r = render_json(&e);
        assert_eq!(serde_json::from_slice::<Value>(&r.stdout).unwrap(), e.body);
        assert_eq!((r.stderr, r.code), (None, 125));

        // The body from stdin: UTF-8 as text, anything else as base64.
        assert_eq!(
            write_body("/tmp/x", "absent", "héllo\0\n".as_bytes().to_vec()),
            json!({"path": "/tmp/x", "if_match": "absent", "content": "héllo\0\n"})
        );
        assert_eq!(
            write_body("/tmp/x", SHA, b"ab\xff\xc3".to_vec()),
            json!({"path": "/tmp/x", "if_match": SHA, "content": "YWL/ww==", "encoding": "base64"})
        );
        assert_eq!(
            write_body("/tmp/x", SHA, Vec::new()),
            json!({"path": "/tmp/x", "if_match": SHA, "content": ""})
        );
        let edit = |replace_all| EditArgs {
            if_match: SHA.into(),
            old: "-a".into(),
            new: String::new(),
            replace_all,
            server: ServerArgs {
                json: false,
                url: None,
                state_dir: None,
                agent_file: None,
            },
            file: REF.into(),
        };
        assert_eq!(
            edit_body("/tmp/x", &edit(false)),
            json!({"path": "/tmp/x", "if_match": SHA, "edit": {"old_string": "-a", "new_string": ""}})
        );
        assert_eq!(
            edit_body("/tmp/x", &edit(true))["edit"]["replace_all"],
            json!(true)
        );

        // References split at the first ':'; without one it is a usage error (125).
        assert_eq!(split_ref("dev-ssh:/a:b").unwrap(), ("dev-ssh", "/a:b"));
        for bad in ["dev-ssh", ":/x", "dev-ssh:"] {
            let r = split_ref(bad).unwrap_err();
            assert_eq!(r.code, 125, "{bad}");
            assert!(r.stderr.unwrap().starts_with("salsa: "));
        }
    }
}
