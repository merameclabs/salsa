//! `salsa sandbox add|remove`: an agent registers a sandbox target
//! through `salsa serve`'s agent API, as its agent file's principal, the way
//! `salsa exec` finds and authenticates it.
//!
//! - **Values come from stdin only:** one line per `--header`, in their order, then one for
//!   `--password`. Each line's `\n` (and a `\r` before it) is dropped; there must be exactly that
//!   many lines, each 1–1,024 bytes of 0x20–0x7E. Without `--header` and `--password` stdin
//!   isn't read. A coding agent pipes the value from a variable, so its token never enters its
//!   model's context, its argv or its shell history. A terminal as stdin is refused (exit 2)
//!   before anything is read: it would echo a typed value into the scrollback.
//! - **Usage errors** (a value on the command line, as `NAME=VALUE` or curl's `NAME: VALUE`, a
//!   bad or reserved header name, the wrong number of lines, a bad value) exit 2 and register
//!   nothing. No message quotes a value read from stdin, or a `--header` that isn't a name, and
//!   no output prints one.
//! - **Output:** `registered NAME: KIND at URL until EXPIRES_AT` (`replaced …` when the caller's
//!   own sandbox of that name was replaced), and for ssh `principal: P` and `user CA: KEY`;
//!   `--json` prints the API's body. `remove` prints nothing. API errors are `salsa: CODE:
//!   MESSAGE`, exit 125.

use std::io::Read;
use std::path::PathBuf;

use anyhow::Result;
use serde_json::{Map, Value};
use zeroize::Zeroizing;

use crate::cli::{Client, Rendered, Response, ServerArgs, render_error, runtime};

/// The exit status of a usage error, as clap's.
pub const EXIT_USAGE: u8 = 2;

#[derive(clap::Args, Debug)]
#[command(
    after_long_help = "Values come from stdin only, never from the command line: one \
line for each --header, in their order, then one for --password, each 1 to 1024 bytes of \
printable ASCII (0x20-0x7E), with the line's \\n (and a \\r before it) dropped. Exactly that many \
lines, or salsa exits 2 and registers nothing. Without --header and --password, stdin isn't read; with them, a terminal as stdin is refused, since it would echo a typed value.

Pipe a value from a variable, so it never appears in a command line, a process list or a model's \
context: printf '%s\\n' \"$TOKEN\" | salsa sandbox add sbx-desk --kind vnc --url wss://HOST/websockify \
--header e2b-traffic-access-token"
)]
pub struct SandboxArgs {
    #[command(subcommand)]
    op: SandboxOp,
}

#[derive(clap::Subcommand, Debug)]
enum SandboxOp {
    /// Register a sandbox target as the agent file's principal, or replace your own of that name.
    Add(AddArgs),
    /// Remove a sandbox target you registered: its sessions close.
    Remove(RemoveArgs),
}

/// `ServerArgs`, with the server's URL as `--server-url`: `--url` is the sandbox's.
#[derive(clap::Args, Debug)]
struct Server {
    /// Print the API's JSON response.
    #[arg(long)]
    json: bool,
    /// The agent file: JSON with exactly url (https://HOST:PORT, or http://localhost:PORT for a
    /// Salsa on this machine), principal, key_file and an
    /// optional ca_file [default: $SALSA_AGENT_FILE, else dev-agent.json in the state directory,
    /// which salsa serve --dev writes].
    #[arg(long, value_name = "FILE")]
    agent_file: Option<PathBuf>,
    /// salsa serve's URL [default: the agent file's url].
    #[arg(long, value_name = "URL")]
    server_url: Option<String>,
    /// salsa serve --dev's state directory, which holds dev-agent.json, when no agent file is
    /// named [default: $SALSA_STATE_DIR, else salsa serve's default].
    #[arg(long, value_name = "DIR")]
    state_dir: Option<PathBuf>,
}

impl Server {
    fn args(&self) -> ServerArgs {
        ServerArgs {
            json: self.json,
            agent_file: self.agent_file.clone(),
            url: self.server_url.clone(),
            state_dir: self.state_dir.clone(),
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ssh,
    Vnc,
}

#[derive(clap::Args, Debug)]
struct AddArgs {
    /// The sandbox target's name: sbx- and 1 to 59 more of a-z, 0-9 and -.
    name: String,
    /// What it serves: SSH or a VNC desktop.
    #[arg(long, value_enum)]
    kind: Kind,
    /// The sandbox: wss://HOST[:PORT]/PATH (SSH or RFB in binary WebSocket messages, as E2B's
    /// fronts serve them) or tcp://HOST:PORT.
    #[arg(long, value_name = "URL")]
    url: String,
    /// ssh: the account to log in as.
    #[arg(long, value_name = "USER")]
    user: Option<String>,
    /// ssh: the host key's pin, as ssh-keygen -lf prints it.
    #[arg(long, value_name = "SHA256:…")]
    host_key_sha256: Option<String>,
    /// wss: the SHA-256 of the WebSocket server's certificate (64 hex digits, colons allowed),
    /// when no public CA signs it.
    #[arg(long, value_name = "HEX")]
    cert_sha256: Option<String>,
    /// wss: a header the WebSocket upgrade sends, such as e2b-traffic-access-token: its name
    /// alone; its value is a line of stdin. Repeat it for more (at most 8).
    #[arg(long = "header", value_name = "NAME")]
    headers: Vec<String>,
    /// vnc: the VNC password, read from stdin after the headers' values.
    #[arg(long)]
    password: bool,
    /// How long it lasts, in milliseconds: 10000 to the server's max_ttl_s [default: 3600000,
    /// or that maximum when it is lower].
    #[arg(long, value_name = "MS")]
    ttl_ms: Option<u64>,
    #[command(flatten)]
    server: Server,
}

#[derive(clap::Args, Debug)]
struct RemoveArgs {
    /// The sandbox target's name.
    name: String,
    #[command(flatten)]
    server: Server,
}

/// A usage error: `salsa: MESSAGE`, exit 2.
fn usage(message: &str) -> Rendered {
    let mut rendered = Rendered::failed(message);
    rendered.code = EXIT_USAGE;
    rendered
}

/// `salsa sandbox`. `stdin` is read only when `add` has `--header` or `--password`, and only
/// when it isn't a terminal (`stdin_tty`).
pub fn sandbox(
    args: &SandboxArgs,
    stdin: impl Read,
    stdin_tty: bool,
    default_state: impl FnOnce() -> Result<PathBuf>,
) -> Rendered {
    match &args.op {
        SandboxOp::Add(add) => {
            let body = match add_body(add, stdin, stdin_tty) {
                Ok(body) => body,
                Err(message) => return usage(&message),
            };
            send(&add.server, default_state, |client| {
                Box::pin(async move { client.post("/api/v1/targets", &body).await })
            })
            .map_or_else(|r| r, |r| render_added(&r, add.server.json))
        }
        SandboxOp::Remove(remove) => {
            let path = format!("/api/v1/targets/{}", segment(&remove.name));
            send(&remove.server, default_state, |client| {
                Box::pin(async move { client.delete(&path).await })
            })
            .map_or_else(|r| r, |r| render_removed(&r, remove.server.json))
        }
    }
}

type Call<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Response>> + 'a>>;

/// Connects as the agent file's principal and makes one request: its response, or what to print.
fn send(
    server: &Server,
    default_state: impl FnOnce() -> Result<PathBuf>,
    call: impl for<'a> FnOnce(&'a mut Client) -> Call<'a>,
) -> Result<Response, Rendered> {
    let args = server.args();
    let runtime = runtime().map_err(|e| Rendered::failed(&format!("{e:#}")))?;
    runtime
        .block_on(async {
            let mut client = Client::connect(&args, default_state).await?;
            call(&mut client).await
        })
        .map_err(|e| crate::cli::failed(&e, server.json))
}

/// A path segment, percent-encoded.
fn segment(name: &str) -> String {
    name.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Checks the header names and that stdin isn't a terminal (exit 2 before stdin is read), then
/// reads the values: the `target_register` body.
fn add_body(add: &AddArgs, stdin: impl Read, stdin_tty: bool) -> Result<Value, String> {
    for name in &add.headers {
        // `NAME=VALUE`, or curl's `NAME: VALUE`: a value on the command line, never quoted back.
        if name.contains(['=', ':']) {
            return Err(
                "--header takes a header's name; its value comes from stdin, one line per --header"
                    .into(),
            );
        }
    }
    salsa_ipc::ws::check_header_names("--header", add.headers.iter().map(String::as_str))?;
    if add.password && add.kind != Kind::Vnc {
        return Err("--password is a vnc sandbox's VNC password".into());
    }
    let wanted = add.headers.len() + usize::from(add.password);
    if wanted > 0 && stdin_tty {
        return Err(format!(
            "stdin is a terminal, which would echo a typed value: pipe the {wanted} {} from a \
             variable, as printf '%s\\n' \"$TOKEN\" | salsa sandbox add …",
            if wanted == 1 { "value" } else { "values" }
        ));
    }
    let values = if wanted == 0 {
        Vec::new()
    } else {
        read_values(stdin, wanted)?
    };
    let mut body = Map::new();
    body.insert("name".into(), add.name.clone().into());
    let kind = match add.kind {
        Kind::Ssh => "ssh",
        Kind::Vnc => "vnc",
    };
    body.insert("kind".into(), kind.into());
    body.insert("url".into(), add.url.clone().into());
    if let Some(user) = &add.user {
        body.insert("user".into(), user.clone().into());
    }
    if let Some(pin) = &add.host_key_sha256 {
        body.insert("host_key_sha256".into(), pin.clone().into());
    }
    if let Some(cert) = &add.cert_sha256 {
        body.insert("cert_sha256".into(), cert_hex(cert).into());
    }
    let mut values = values.into_iter();
    if !add.headers.is_empty() {
        let headers: Map<String, Value> = add
            .headers
            .iter()
            .zip(values.by_ref())
            .map(|(name, value)| (name.clone(), Value::String(value.to_string())))
            .collect();
        body.insert("headers".into(), headers.into());
    }
    if add.password
        && let Some(password) = values.next()
    {
        body.insert("password".into(), password.to_string().into());
    }
    if let Some(ttl) = add.ttl_ms {
        body.insert("ttl_ms".into(), ttl.into());
    }
    Ok(Value::Object(body))
}

/// 64 hex digits, colons dropped and lowercased; anything else as given, for the API to judge.
fn cert_hex(cert: &str) -> String {
    let hex: String = cert.chars().filter(|c| *c != ':').collect();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex.to_ascii_lowercase()
    } else {
        cert.to_owned()
    }
}

/// Reads stdin to its end: exactly `wanted` lines, each 1–1,024 bytes of 0x20–0x7E once its
/// `\n` (and a `\r` before it) is dropped. A last line without `\n` counts. Messages count lines
/// and never quote one.
fn read_values(mut stdin: impl Read, wanted: usize) -> Result<Vec<Zeroizing<String>>, String> {
    let mut input = Zeroizing::new(Vec::new());
    stdin
        .read_to_end(&mut input)
        .map_err(|e| format!("reading stdin: {e}"))?;
    let mut lines: Vec<&[u8]> = input.split(|b| *b == b'\n').collect();
    if input.last() == Some(&b'\n') || input.is_empty() {
        lines.pop();
    }
    let plural = |n: usize| if n == 1 { "line" } else { "lines" };
    if lines.len() != wanted {
        return Err(format!(
            "stdin has {} {}, want {wanted}: one value per --header, in their order, then one for \
             --password",
            lines.len(),
            plural(lines.len())
        ));
    }
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !salsa_ipc::ws::valid_header_value(line) {
                return Err(format!(
                    "stdin's line {} must be 1 to {} bytes of printable ASCII (0x20-0x7E); it has \
                     {} bytes",
                    i + 1,
                    salsa_ipc::ws::MAX_HEADER_VALUE,
                    line.len()
                ));
            }
            // Printable ASCII is UTF-8.
            Ok(Zeroizing::new(String::from_utf8_lossy(line).into_owned()))
        })
        .collect()
}

fn text<'a>(body: &'a Value, key: &str) -> &'a str {
    body.get(key).and_then(Value::as_str).unwrap_or("")
}

fn render_added(response: &Response, json: bool) -> Rendered {
    if !(200..300).contains(&response.status) {
        return render_error(response, json);
    }
    let body = &response.body;
    let out = if json {
        format!("{body}\n")
    } else {
        let verb = if response.status == 200 {
            "replaced"
        } else {
            "registered"
        };
        let mut out = format!(
            "{verb} {}: {} at {} until {}\n",
            text(body, "name"),
            text(body, "kind"),
            text(body, "url"),
            text(body, "expires_at")
        );
        if let Some(principal) = body.get("principal").and_then(Value::as_str) {
            out.push_str(&format!("principal: {principal}\n"));
        }
        if let Some(ca) = body.get("user_ca").and_then(Value::as_str) {
            out.push_str(&format!("user CA: {ca}\n"));
        }
        out
    };
    Rendered {
        stdout: out.into_bytes(),
        stderr: None,
        code: 0,
    }
}

fn render_removed(response: &Response, json: bool) -> Rendered {
    if (200..300).contains(&response.status) {
        return Rendered {
            stdout: Vec::new(),
            stderr: None,
            code: 0,
        };
    }
    render_error(response, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::EXIT_FAILED;
    use clap::Parser;
    use serde_json::json;

    #[derive(clap::Parser, Debug)]
    struct Cli {
        #[command(subcommand)]
        command: Top,
    }

    #[derive(clap::Subcommand, Debug)]
    enum Top {
        Sandbox(SandboxArgs),
    }

    fn parse(args: &[&str]) -> SandboxArgs {
        let mut argv = vec!["salsa", "sandbox"];
        argv.extend_from_slice(args);
        match Cli::try_parse_from(argv).unwrap().command {
            Top::Sandbox(a) => a,
        }
    }

    /// A stdin that must not be read.
    struct Untouched;

    impl Read for Untouched {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("stdin was read");
        }
    }

    fn no_state() -> Result<PathBuf> {
        panic!("the server was reached");
    }

    fn add(args: &[&str]) -> AddArgs {
        match parse(
            &[
                &["add", "sbx-a", "--kind", "vnc", "--url", "wss://h/x"],
                args,
            ]
            .concat(),
        )
        .op
        {
            SandboxOp::Add(a) => a,
            SandboxOp::Remove(_) => unreachable!(),
        }
    }

    const SECRET: &str = "s3cr3t-Value_that-must-stay-hidden";

    #[test]
    fn sandbox_values_come_from_stdin_lines() {
        let two = add(&["--header", "x-a", "--header", "X-B", "--password"]);
        // Headers in their order, then the password; \r\n and a last line without \n.
        let body = add_body(
            &two,
            format!("{SECRET}\r\nb b\n{SECRET}-pw").as_bytes(),
            false,
        )
        .unwrap();
        assert_eq!(body["headers"], json!({"x-a": SECRET, "X-B": "b b"}));
        assert_eq!(body["password"], format!("{SECRET}-pw"));
        assert_eq!(body["name"], "sbx-a");
        assert_eq!(body["kind"], "vnc");
        let body = add_body(&two, "a\nb\nc\n".as_bytes(), false).unwrap();
        assert_eq!(
            (&body["headers"]["x-a"], &body["headers"]["X-B"]),
            (&json!("a"), &json!("b"))
        );
        assert_eq!(body["password"], "c");

        // The count: too few, too many, none; messages count lines and quote none.
        for (input, have) in [
            (format!("{SECRET}\n{SECRET}\n"), "2 lines"),
            (
                format!("{SECRET}\n{SECRET}\n{SECRET}\n{SECRET}\n"),
                "4 lines",
            ),
            (String::new(), "0 lines"),
            (SECRET.to_string(), "1 line,"),
        ] {
            let e = add_body(&two, input.as_bytes(), false).unwrap_err();
            assert!(e.contains(have) && e.contains("want 3"), "{e}");
            assert!(!e.contains(SECRET), "{e}");
        }
        // The bytes: empty, too long, a tab, non-ASCII, a lone \r.
        let one = add(&["--header", "x-a"]);
        for input in [
            "\n".to_owned(),
            format!("{}\n", "a".repeat(1025)),
            format!("{SECRET}\t{SECRET}\n"),
            format!("{SECRET}é\n"),
            format!("{SECRET}\r\r\n"),
        ] {
            let e = add_body(&one, input.as_bytes(), false).unwrap_err();
            assert!(e.contains("line 1") && e.contains("printable ASCII"), "{e}");
            assert!(!e.contains(SECRET) && !e.contains('é'), "{e}");
        }
        assert!(add_body(&one, format!("{}\n", "a".repeat(1024)).as_bytes(), false).is_ok());

        // No --header and no --password: stdin isn't read.
        let pin = format!("{}AB", "AB:".repeat(31));
        let none = add(&["--ttl-ms", "60000", "--cert-sha256", &pin]);
        let body = add_body(&none, Untouched, false).unwrap();
        assert!(body.get("headers").is_none() && body.get("password").is_none());
        // A terminal as stdin: refused before it is read when values are wanted (it would echo
        // a typed value), and no matter without them.
        assert!(add_body(&none, Untouched, true).is_ok());
        let e = add_body(&one, Untouched, true).unwrap_err();
        assert!(
            e.starts_with("stdin is a terminal") && e.contains("pipe the 1 value"),
            "{e}"
        );
        assert_eq!(body["ttl_ms"], 60000);
        assert_eq!(body["cert_sha256"], "ab".repeat(32));
        // The whole command: a refused value is exit 2, before any server is reached.
        let args = parse(&[
            "add",
            "sbx-a",
            "--kind",
            "vnc",
            "--url",
            "wss://h/x",
            "--password",
        ]);
        let r = sandbox(
            &args,
            format!("{SECRET}\n{SECRET}\n").as_bytes(),
            false,
            no_state,
        );
        assert_eq!(r.code, EXIT_USAGE);
        assert!(r.stdout.is_empty());
        let err = r.stderr.unwrap();
        assert!(err.starts_with("salsa: stdin has 2 lines, want 1") && !err.contains(SECRET));
        // --password is vnc's.
        let ssh = parse(&[
            "add",
            "sbx-a",
            "--kind",
            "ssh",
            "--url",
            "tcp://h:22",
            "--password",
        ]);
        assert_eq!(sandbox(&ssh, Untouched, false, no_state).code, EXIT_USAGE);
    }

    #[test]
    fn sandbox_header_flags_take_names_alone() {
        let cases: [(&[&str], &str); 8] = [
            (
                &["--header", &format!("x-token={SECRET}")],
                "--header takes a header's name; its value comes from stdin, one line per --header",
            ),
            (&["--header", "Host"], "the WebSocket upgrade's own"),
            (
                &["--header", "sec-websocket-protocol"],
                "the WebSocket upgrade's own",
            ),
            (
                &["--header", &format!("x-token: {SECRET}")],
                "--header takes a header's name; its value comes from stdin, one line per --header",
            ),
            (
                &["--header", &format!("x-token:{SECRET}")],
                "--header takes a header's name; its value comes from stdin, one line per --header",
            ),
            (&["--header", "bad name"], "must be an HTTP token"),
            (
                &["--header", &format!("x token {SECRET}")],
                "must be an HTTP token",
            ),
            (&["--header", "x-a", "--header", "X-A"], "given twice"),
        ];
        for (flags, want) in cases {
            let mut argv = vec!["add", "sbx-a", "--kind", "vnc", "--url", "wss://h/x"];
            argv.extend_from_slice(flags);
            let r = sandbox(&parse(&argv), Untouched, false, no_state);
            assert_eq!(r.code, EXIT_USAGE, "{flags:?}");
            let err = r.stderr.unwrap();
            assert!(err.contains(want), "{flags:?}: {err}");
            assert!(!err.contains(SECRET), "{err}");
            assert!(r.stdout.is_empty());
        }
        let nine: Vec<String> = (0..9).map(|i| format!("x-{i}")).collect();
        let mut argv = vec!["add", "sbx-a", "--kind", "vnc", "--url", "wss://h/x"];
        for name in &nine {
            argv.extend_from_slice(&["--header", name]);
        }
        let r = sandbox(&parse(&argv), Untouched, false, no_state);
        assert_eq!(r.code, EXIT_USAGE);
        assert!(r.stderr.unwrap().contains("at most 8"));
        // The server's URL is --server-url: --url is the sandbox's.
        let a = parse(&["remove", "sbx-a", "--server-url", "https://127.0.0.1:1"]);
        let SandboxOp::Remove(r) = a.op else {
            unreachable!()
        };
        assert_eq!(r.server.args().url.as_deref(), Some("https://127.0.0.1:1"));
        assert_eq!(segment("sbx-a/../x y"), "sbx-a%2F..%2Fx%20y");
    }

    #[test]
    fn added_and_removed_lines() {
        let body = json!({"name": "sbx-s", "kind": "ssh", "url": "tcp://h:22",
            "expires_at": "2026-11-20T10:00:00Z", "principal": "sbx-s/u", "user_ca": "ssh-ed25519 AAA"});
        let r = render_added(
            &Response {
                status: 201,
                body: body.clone(),
            },
            false,
        );
        assert_eq!(
            String::from_utf8(r.stdout).unwrap(),
            "registered sbx-s: ssh at tcp://h:22 until 2026-11-20T10:00:00Z\nprincipal: sbx-s/u\n\
             user CA: ssh-ed25519 AAA\n"
        );
        let mut vnc = body.clone();
        vnc["principal"] = Value::Null;
        vnc["user_ca"] = Value::Null;
        vnc["kind"] = "vnc".into();
        let r = render_added(
            &Response {
                status: 200,
                body: vnc,
            },
            false,
        );
        assert_eq!(
            String::from_utf8(r.stdout).unwrap(),
            "replaced sbx-s: vnc at tcp://h:22 until 2026-11-20T10:00:00Z\n"
        );
        let r = render_added(
            &Response {
                status: 201,
                body: body.clone(),
            },
            true,
        );
        assert_eq!(String::from_utf8(r.stdout).unwrap(), format!("{body}\n"));
        let gone = Response {
            status: 404,
            body: json!({"error": {"code": "not_found", "message": "no sandbox sbx-s", "retryable": false}}),
        };
        let r = render_removed(&gone, false);
        assert_eq!(r.code, EXIT_FAILED);
        assert_eq!(r.stderr.unwrap(), "salsa: not_found: no sandbox sbx-s");
        let r = render_removed(
            &Response {
                status: 204,
                body: Value::Null,
            },
            false,
        );
        assert_eq!((r.code, r.stdout.is_empty(), r.stderr), (0, true, None));
    }
}
