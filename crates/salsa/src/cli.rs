//! `salsa exec` and `salsa job`: shell jobs on a target, through `salsa serve`'s agent API,
//! as a service principal.
//!
//! - **Finding the server:** an agent file ([`crate::agent`]): `--agent-file`, else
//!   `$SALSA_AGENT_FILE`, else `--dev`'s `dev-agent.json` in the state directory (`--state-dir`,
//!   else `$SALSA_STATE_DIR`, else `salsa serve`'s default). It gives the URL (`--url` overrides
//!   it), the principal, its key and the CA to trust.
//! - **Auth:** each run POSTs `/oauth/token` with a client assertion and a DPoP proof, then sends
//!   every request with the access token and a fresh proof. A refused token request is
//!   `salsa: ERROR: DESCRIPTION`, exit 125.
//! - **The session:** every run opens (or reuses) the session with `open_key` `cli:TARGET`, so
//!   runs share one warm SSH connection per target.
//! - **Output:** stdout has the job's output (`head`, the omission line, `tail`), a tty job's
//!   screen in a screen view, or the API's JSON with `--json`. stderr has
//!   at most one line, and the exit status is the job's ([`render`]).

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use salsa_control::oauth::client::ClientKey;
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use crate::agent;

/// What HTTP runs over: TLS, or TCP to a server on this machine that serves plain HTTP.
trait Duplex: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Duplex for T {}

/// The exit status of a job that is still running when the wait ends (`EX_TEMPFAIL`).
pub const EXIT_RUNNING: u8 = 75;
/// The exit status of a job its timeout stopped, as `timeout(1)` uses it.
pub const EXIT_TIMED_OUT: u8 = 124;
/// The exit status of a lost job, an API error, or a failure of the CLI's own.
pub const EXIT_FAILED: u8 = 125;

/// How long connecting to the server may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Where to find the server, and who to be.
#[derive(clap::Args, Debug)]
pub struct ServerArgs {
    /// Print the API's JSON response instead of the output. The exit status doesn't change.
    #[arg(long)]
    pub json: bool,
    /// The agent file: JSON with exactly url (https://HOST:PORT, or http://localhost:PORT for a
    /// Salsa on this machine), principal (a service
    /// principal's name), key_file (its PKCS#8 PEM key, mode 0600) and an optional ca_file (PEM
    /// certificates to trust, else the web PKI's); relative paths are relative to the file
    /// [default: $SALSA_AGENT_FILE, else dev-agent.json in the state directory, which salsa
    /// serve --dev writes].
    #[arg(long, value_name = "FILE")]
    pub agent_file: Option<PathBuf>,
    /// The server's URL [default: the agent file's url].
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
    /// salsa serve --dev's state directory, which holds dev-agent.json, when no agent file is
    /// named [default: $SALSA_STATE_DIR, else salsa serve's default].
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
}

#[derive(clap::Args, Debug)]
#[command(
    after_long_help = "The command runs on the target under /bin/sh -l -c (or --shell), in its own \
session, with stdin closed (unless --open-stdin) and a non-interactive environment: \
TERM=dumb NO_COLOR=1 PAGER=cat GIT_PAGER=cat MANPAGER=cat SYSTEMD_PAGER=cat \
GIT_TERMINAL_PROMPT=0 DEBIAN_FRONTEND=noninteractive, then the --env values, then \
SALSA_JOB=<job>. A login shell reads its profile after that, so the profile can override them.

Its output and exit status go to a spool on the target ($HOME/.salsa/jobs/<job>/), so a job \
survives a dropped connection. stdout shows the output; a long one is cut to its head and tail, \
with a line saying how to read the rest. The exit status is the command's; 75 means it is still \
running (stderr says how to continue with salsa job), 124 that --timeout-ms stopped it, and \
125 that it was lost or that salsa itself failed.

With --tty the command runs on a terminal of --cols x --rows (80x24) on the target instead, \
for programs that need one (htop, vim, a REPL). Its environment is only TERM=xterm-256color, then \
the --env values, then SALSA_JOB=<job>. stdout shows the terminal's screen as text, its lines up \
to the last non-empty one, and the continue line says salsa job <ref> --screen. Send keys with \
salsa job --chars: Enter is \\r, Ctrl-C is \\x03, Ctrl-D is \\x04 and Escape is \\e (in bash, \
--chars $'\\x03'). --eof doesn't apply to a terminal: send \\x04 instead.

A session runs at most its target's max_sessions - 1 jobs at once (9 by default). A job beyond \
that is queued: salsa exits 75 and says \"salsa: job <ref> is queued; continue with: salsa job \
<ref> --offset 0\". It starts by itself when a running job ends.

With --sudo the command runs as root, through the target's sudo (the target's sudo_path in \
salsa serve's config, /usr/bin/sudo by default): salsa runs `SUDO -n -- /bin/sh -c …`, so sudo \
fails at once if it needs a password (\"sudo: a password is required\", exit 1). Scoped NOPASSWD \
rules are the preferred setup. With --sudo-secret-ref NAME it runs `SUDO -S -p '[salsa sudo \
NONCE]' -- /bin/sh -c …` instead, with a new random NONCE each time, and when that exact prompt \
appears in the output, salsa writes the secret NAME to sudo's stdin, once: a vault secret bound \
to the target (salsa secret set), read as the job starts. Only Salsa's prompt is answered, and \
only the first time: a wrong secret fails. The output starts with the prompt line, [salsa sudo \
NONCE], and the secret never appears in it: every secret bound to the target is masked with \
*s. Never combine a secret ref with NOPASSWD rules that run arbitrary commands: those can read \
the nonce and print the prompt themselves. The working directory and the environment (with \
SALSA_JOB) are kept, and the command's stdin is closed; --tty and --open-stdin don't apply. \
INT, TERM, HUP, QUIT, USR1 and USR2 reach the command through sudo; KILL and STOP (and so the \
end of --timeout-ms) reach only sudo, since the command runs as root.

The target needs /bin/sh, setsid, tail, mkfifo, kill, a writable $HOME, and the usual POSIX \
utilities (cat, head, wc, date, sleep, mkdir, mv, rm, grep). Any Linux distribution has them. \
--tty also needs util-linux script (with -q, -e, -f and -c) and stty."
)]
pub struct ExecArgs {
    /// The working directory, relative to the account's home [default: the home].
    #[arg(long, value_name = "DIR")]
    pub workdir: Option<String>,
    /// An environment variable for the command. Repeatable.
    #[arg(long, value_name = "NAME=VALUE")]
    pub env: Vec<String>,
    /// Run the shell without -l, so it reads no profile.
    #[arg(long)]
    pub no_login: bool,
    /// The shell that runs the command, an absolute path [default: /bin/sh].
    #[arg(long, value_name = "PATH")]
    pub shell: Option<String>,
    /// Keep the command's stdin open for `salsa job --chars`.
    #[arg(long)]
    pub open_stdin: bool,
    /// Run the command on a terminal on the target, and show its screen (see below).
    #[arg(long)]
    pub tty: bool,
    /// The terminal's width, 20 to 500 [default: 80]. Only with --tty.
    #[arg(long, value_name = "N")]
    pub cols: Option<u64>,
    /// The terminal's height, 5 to 200 [default: 24]. Only with --tty.
    #[arg(long, value_name = "N")]
    pub rows: Option<u64>,
    /// How long to wait for the command to end, in milliseconds [default: 10000].
    #[arg(long, value_name = "MS")]
    pub yield_ms: Option<u64>,
    /// Stop the command after this many milliseconds: TERM, then KILL 2 s later.
    #[arg(long, value_name = "MS")]
    pub timeout_ms: Option<u64>,
    /// Cut the output shown to about 4 bytes per token [default: 5000].
    #[arg(long, value_name = "N")]
    pub max_output_tokens: Option<u64>,
    /// Run the command as root, through the target's sudo (see below).
    #[arg(long)]
    pub sudo: bool,
    /// Answer sudo's password prompt with this vault secret, by name (with --sudo): a vault
    /// secret bound to the target (salsa secret set). It is read when the job starts.
    #[arg(long, value_name = "NAME")]
    pub sudo_secret_ref: Option<String>,
    #[command(flatten)]
    pub server: ServerArgs,
    /// The target's name, as salsa target list and the app show it.
    pub target: String,
    /// The command. Its words are joined with spaces, as ssh does.
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "COMMAND"
    )]
    pub command: Vec<String>,
}

#[derive(clap::Args, Debug)]
pub struct JobArgs {
    /// Show the output from this byte offset [default: 0].
    #[arg(long, value_name = "N")]
    pub offset: Option<u64>,
    /// Write TEXT to the job's stdin (it needs --open-stdin), or type it on a --tty job's
    /// terminal (Enter is \r, Ctrl-C \x03).
    #[arg(long, value_name = "TEXT")]
    pub chars: Option<String>,
    /// Show a --tty job's screen instead of its output.
    #[arg(long)]
    pub screen: bool,
    /// Close the job's stdin, after --chars.
    #[arg(long)]
    pub eof: bool,
    /// Send a signal to the job's process group: INT, TERM, KILL, HUP, QUIT, USR1, USR2, STOP or
    /// CONT (SIGINT and int work too).
    #[arg(long, value_name = "SIG")]
    pub signal: Option<String>,
    /// How long to wait for the job to end, in milliseconds [default: 10000].
    #[arg(long, value_name = "MS")]
    pub yield_ms: Option<u64>,
    /// Cut the output shown to about 4 bytes per token [default: 5000].
    #[arg(long, value_name = "N")]
    pub max_output_tokens: Option<u64>,
    #[command(flatten)]
    pub server: ServerArgs,
    /// The job, as salsa exec printed it: TARGET:JOB.
    #[arg(value_name = "TARGET:JOB")]
    pub job: String,
}

#[derive(clap::Args, Debug)]
#[command(
    after_long_help = "One request of the API with curl, SALSA being the server's URL and \
RUN.json the request's body:

  salsa headers POST \"$SALSA/api/v1/runs\" | curl -sS -H @- --json @RUN.json \"$SALSA/api/v1/runs\"

The headers are good for one request, sent within a minute: ask for them again for each. With a \
start_key in RUN.json, a start sent again after no answer is the same run, not a second one. \
docs/guides/agents.md (\"From another language, or curl\") has a whole task."
)]
pub struct HeadersArgs {
    /// The agent file: JSON with exactly url, principal, key_file and an optional ca_file
    /// [default: $SALSA_AGENT_FILE, else dev-agent.json in the state directory, which salsa
    /// serve --dev writes].
    #[arg(long, value_name = "FILE")]
    pub agent_file: Option<PathBuf>,
    /// salsa serve --dev's state directory, which holds dev-agent.json, when no agent file is
    /// named [default: $SALSA_STATE_DIR, else salsa serve's default].
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
    /// The request's method: GET, POST, PUT, PATCH or DELETE.
    #[arg(value_name = "METHOD")]
    pub method: String,
    /// The request's URL, at the agent file's server, or its path alone (/api/v1/runs).
    #[arg(value_name = "URL")]
    pub url: String,
}

/// What a run printed and how it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub stdout: Vec<u8>,
    pub stderr: Option<String>,
    pub code: u8,
}

impl Rendered {
    /// A failure of the CLI's own.
    pub fn failed(message: &str) -> Self {
        Self {
            stdout: Vec::new(),
            stderr: Some(format!("salsa: {}", one_line(message))),
            code: EXIT_FAILED,
        }
    }

    pub fn emit(&self) -> ExitCode {
        // A closed stdout (`| head`) is the reader's choice, not an error.
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&self.stdout).and_then(|()| out.flush());
        if let Some(line) = &self.stderr {
            eprintln!("{line}");
        }
        ExitCode::from(self.code)
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// An API response: its status and its JSON body.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
}

/// Renders a job request's response: the job result's output and exit status, or
/// the API error. `target` makes the job's reference, `TARGET:JOB`.
pub fn render(target: &str, response: &Response, json: bool) -> Rendered {
    if !(200..300).contains(&response.status) {
        return render_error(response, json);
    }
    let Some(result) = response.body.as_object() else {
        return Rendered::failed("the server's answer isn't a job result");
    };
    let text = |key: &str| result.get(key).and_then(Value::as_str).unwrap_or_default();
    let number = |key: &str| result.get(key).and_then(Value::as_u64);
    let reference = format!("{target}:{}", text("job"));
    let screen = result.get("screen").and_then(Value::as_object);
    let stdout = if json {
        let mut with_ref = result.clone();
        with_ref.insert("ref".into(), Value::String(reference.clone()));
        let mut bytes = Value::Object(with_ref).to_string().into_bytes();
        bytes.push(b'\n');
        bytes
    } else if let Some(screen) = screen {
        screen_text(screen)
    } else {
        let (head, tail) = (text("head"), text("tail"));
        let mut out = head.as_bytes().to_vec();
        if let Some(omitted) = result.get("omitted").and_then(Value::as_object) {
            let from = omitted.get("from").and_then(Value::as_u64).unwrap_or(0);
            let to = omitted.get("to").and_then(Value::as_u64).unwrap_or(from);
            if !head.is_empty() && !head.ends_with('\n') {
                out.push(b'\n');
            }
            out.extend_from_slice(
                format!(
                    "[salsa: {} bytes omitted, offsets {from} to {to}; read them with: salsa job {reference} --offset {from}]\n",
                    to.saturating_sub(from)
                )
                .as_bytes(),
            );
        }
        out.extend_from_slice(tail.as_bytes());
        out
    };
    let (stderr, code) = match text("status") {
        "exited" => {
            let exit = result
                .get("exit_code")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            if result.get("timed_out") == Some(&Value::Bool(true)) {
                (
                    Some(format!(
                        "salsa: job {reference} timed out and was stopped (exit {exit})"
                    )),
                    EXIT_TIMED_OUT,
                )
            } else {
                (None, u8::try_from(exit).unwrap_or(EXIT_FAILED))
            }
        }
        status @ ("running" | "queued") => {
            let queued = status == "queued";
            let state = if queued {
                "is queued"
            } else {
                "is still running"
            };
            let next = match screen {
                Some(_) => "--screen".to_owned(),
                None if queued => "--offset 0".to_owned(),
                None => format!("--offset {}", number("next_offset").unwrap_or(0)),
            };
            (
                Some(format!(
                    "salsa: job {reference} {state}; continue with: salsa job {reference} {next}"
                )),
                EXIT_RUNNING,
            )
        }
        "lost" => (
            Some(format!(
                "salsa: job {reference} was lost: it isn't running and left no exit status"
            )),
            EXIT_FAILED,
        ),
        other => {
            return Rendered::failed(&format!("the server reported a job status {other:?}"));
        }
    };
    Rendered {
        stdout,
        stderr,
        code,
    }
}

/// A screen's `lines` up to the last non-empty one, each followed by a newline.
fn screen_text(screen: &Map<String, Value>) -> Vec<u8> {
    let lines: Vec<&str> = screen
        .get("lines")
        .and_then(Value::as_array)
        .map(|l| l.iter().map(|v| v.as_str().unwrap_or_default()).collect())
        .unwrap_or_default();
    let used = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |i| i + 1);
    let mut out = Vec::new();
    for line in &lines[..used] {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    out
}

/// An API error: `salsa: CODE: MESSAGE`, and the envelope on stdout with `--json`.
pub(crate) fn render_error(response: &Response, json: bool) -> Rendered {
    let error = response.body.get("error");
    let field = |key: &str| {
        error
            .and_then(|e| e.get(key))
            .and_then(Value::as_str)
            .map(one_line)
    };
    let (Some(code), Some(message)) = (field("code"), field("message")) else {
        return Rendered::failed(&format!(
            "the server answered HTTP {} without an error",
            response.status
        ));
    };
    let mut stdout = Vec::new();
    if json {
        stdout = response.body.to_string().into_bytes();
        stdout.push(b'\n');
    }
    Rendered {
        stdout,
        stderr: Some(format!("salsa: {code}: {message}")),
        code: EXIT_FAILED,
    }
}

/// `SIGINT`, `int` and `INT` are `INT`; anything else passes through for the API to judge.
pub fn signal_name(s: &str) -> String {
    let upper = s.to_ascii_uppercase();
    upper.strip_prefix("SIG").unwrap_or(&upper).to_owned()
}

/// The `shell_run` body: the options that were given, and the command.
pub fn run_body(args: &ExecArgs) -> Result<Value> {
    let mut body = Map::new();
    body.insert("cmd".into(), Value::String(args.command.join(" ")));
    if let Some(dir) = &args.workdir {
        body.insert("workdir".into(), json!(dir));
    }
    if !args.env.is_empty() {
        let mut env = Map::new();
        for pair in &args.env {
            let (name, value) = pair
                .split_once('=')
                .ok_or_else(|| anyhow!("--env {pair:?} must be NAME=VALUE"))?;
            env.insert(name.to_owned(), json!(value));
        }
        body.insert("env".into(), Value::Object(env));
    }
    if args.no_login {
        body.insert("login".into(), json!(false));
    }
    if let Some(shell) = &args.shell {
        body.insert("shell".into(), json!(shell));
    }
    if args.open_stdin {
        body.insert("stdin".into(), json!(true));
    }
    if args.tty {
        body.insert("tty".into(), json!(true));
        body.insert("view".into(), json!("screen"));
    }
    if args.sudo {
        body.insert("sudo".into(), json!(true));
    }
    if let Some(name) = &args.sudo_secret_ref {
        body.insert("sudo_secret_ref".into(), json!(name));
    }
    for (key, value) in [
        ("cols", args.cols),
        ("rows", args.rows),
        ("yield_ms", args.yield_ms),
        ("timeout_ms", args.timeout_ms),
        ("max_output_tokens", args.max_output_tokens),
    ] {
        if let Some(v) = value {
            body.insert(key.into(), json!(v));
        }
    }
    Ok(Value::Object(body))
}

/// The `shell_write` body: the options that were given.
pub fn write_body(args: &JobArgs) -> Value {
    let mut body = Map::new();
    if let Some(chars) = &args.chars {
        body.insert("chars".into(), json!(chars));
    }
    if args.eof {
        body.insert("eof".into(), json!(true));
    }
    if let Some(signal) = &args.signal {
        body.insert("signal".into(), json!(signal_name(signal)));
    }
    if args.screen {
        body.insert("view".into(), json!("screen"));
    }
    for (key, value) in [
        ("offset", args.offset),
        ("yield_ms", args.yield_ms),
        ("max_output_tokens", args.max_output_tokens),
    ] {
        if let Some(v) = value {
            body.insert(key.into(), json!(v));
        }
    }
    Value::Object(body)
}

/// `salsa exec`.
pub fn exec(args: &ExecArgs, default_state: impl FnOnce() -> Result<PathBuf>) -> Rendered {
    let body = match run_body(args) {
        Ok(body) => body,
        Err(e) => return Rendered::failed(&format!("{e:#}")),
    };
    call(&args.server, &args.target, default_state, |session| {
        (format!("/api/v1/sessions/{session}/jobs"), body)
    })
}

/// `salsa headers`: the `Authorization` and `DPoP` headers of one request, a line each, for curl's
/// `-H @-` or another program's HTTP client.
pub fn headers(args: &HeadersArgs, default_state: impl FnOnce() -> Result<PathBuf>) -> Rendered {
    let server = ServerArgs {
        json: false,
        agent_file: args.agent_file.clone(),
        url: None,
        state_dir: args.state_dir.clone(),
    };
    let made = || -> Result<Vec<u8>> {
        let method = args.method.to_ascii_uppercase();
        if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method.as_str()) {
            bail!(
                "{:?} isn't a method: use GET, POST, PUT, PATCH or DELETE",
                args.method
            );
        }
        runtime()?.block_on(async {
            let client = Client::connect(&server, default_state).await?;
            let origin = client.server.origin();
            let path = match args.url.strip_prefix(origin.as_str()) {
                Some(path) => path,
                None => args.url.as_str(),
            };
            if !path.starts_with('/') {
                bail!(
                    "{:?} isn't a URL of the agent file's server: give {origin}/api/v1/…, or its \
                     path alone",
                    args.url
                );
            }
            let mut out = Vec::new();
            for (name, value) in client.auth_headers(&method, path) {
                if name != "host" {
                    writeln!(out, "{name}: {}", value.as_str())?;
                }
            }
            Ok(out)
        })
    };
    match made() {
        Ok(stdout) => Rendered {
            stdout,
            stderr: None,
            code: 0,
        },
        Err(e) => Rendered::failed(&format!("{e:#}")),
    }
}

/// `salsa job`.
pub fn job(args: &JobArgs, default_state: impl FnOnce() -> Result<PathBuf>) -> Rendered {
    let Some((target, job)) = args
        .job
        .split_once(':')
        .filter(|(t, j)| !t.is_empty() && !j.is_empty())
    else {
        return Rendered::failed(&format!(
            "{:?} isn't a job reference: use TARGET:JOB, as salsa exec printed it",
            args.job
        ));
    };
    let body = write_body(args);
    call(&args.server, target, default_state, |session| {
        (format!("/api/v1/sessions/{session}/jobs/{job}"), body)
    })
}

/// Opens (or reuses) the CLI's session on `target`, then sends the job request `request` makes
/// from its handle, and renders the answer.
fn call(
    server: &ServerArgs,
    target: &str,
    default_state: impl FnOnce() -> Result<PathBuf>,
    request: impl FnOnce(&str) -> (String, Value),
) -> Rendered {
    let runtime = match runtime() {
        Ok(runtime) => runtime,
        Err(e) => return Rendered::failed(&format!("{e:#}")),
    };
    let result: Result<Rendered> = runtime.block_on(async {
        let mut client = Client::connect(server, default_state).await?;
        Ok(match job_call(&mut client, target, request).await? {
            Ok(response) => render(target, &response, server.json),
            Err(failed) => render_error(&failed, server.json),
        })
    });
    result.unwrap_or_else(|e| failed(&e, server.json))
}

/// What a job run asks of the API: a trait, so that a test can play the server.
pub(crate) trait Api {
    /// Opens (or reuses) the `cli:TARGET` session: its handle and whether this open created it,
    /// or the API's error response.
    async fn open(&mut self, target: &str) -> Result<Result<(String, bool), Response>>;
    async fn post(&mut self, path: &str, body: &Value) -> Result<Response>;
    async fn delete(&mut self, path: &str) -> Result<Response>;
}

impl Api for Client {
    async fn open(&mut self, target: &str) -> Result<Result<(String, bool), Response>> {
        self.open_session(target).await
    }

    async fn post(&mut self, path: &str, body: &Value) -> Result<Response> {
        Client::post(self, path, body).await
    }

    async fn delete(&mut self, path: &str) -> Result<Response> {
        Client::delete(self, path).await
    }
}

/// Opens (or reuses) the CLI's session on `target`, then sends the job request `request` makes
/// from its handle: the answer, or the open's refusal. A session this run created on a desktop
/// target, whose answer is that a desktop runs no jobs, is closed: the run
/// leaves no session behind.
async fn job_call(
    api: &mut impl Api,
    target: &str,
    request: impl FnOnce(&str) -> (String, Value),
) -> Result<Result<Response, Response>> {
    let (handle, created) = match api.open(target).await? {
        Ok(opened) => opened,
        Err(failed) => return Ok(Err(failed)),
    };
    let (path, body) = request(&handle);
    let response = api.post(&path, &body).await?;
    if created && desktop_refusal(&response) {
        // Best effort: the answer is the refusal either way.
        let _ = api.delete(&format!("/api/v1/sessions/{handle}")).await;
    }
    Ok(Ok(response))
}

/// Whether the API refused a job or file request because the session is a desktop's.
fn desktop_refusal(response: &Response) -> bool {
    let error = &response.body["error"];
    response.status == 400
        && error["code"] == "invalid_request"
        && error["message"]
            .as_str()
            .is_some_and(|m| m.ends_with(": jobs and files need an ssh target"))
}

/// A current-thread runtime for one CLI run.
pub(crate) fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the runtime")
}

/// A refused token request: the token endpoint's OAuth error.
#[derive(Debug)]
pub(crate) struct TokenRefused {
    /// The endpoint's JSON body, `{"error", "error_description"}`.
    pub(crate) body: Value,
    pub(crate) error: String,
    pub(crate) description: String,
}

impl std::fmt::Display for TokenRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.error, self.description)
    }
}

impl std::error::Error for TokenRefused {}

/// A run's failure: a refused token request as `salsa: ERROR: DESCRIPTION` (with the endpoint's
/// body on stdout with `--json`), anything else as `salsa: MESSAGE`.
pub(crate) fn failed(e: &anyhow::Error, json: bool) -> Rendered {
    let Some(refused) = e.downcast_ref::<TokenRefused>() else {
        return Rendered::failed(&format!("{e:#}"));
    };
    let mut rendered = Rendered::failed(&refused.to_string());
    if json {
        rendered.stdout = format!("{}\n", refused.body).into_bytes();
    }
    rendered
}

/// An HTTP/1.1 connection to the server, as a service principal: its access token for this run,
/// and its key, which signs a DPoP proof for every request.
pub(crate) struct Client {
    sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    /// From `--url` or the agent file.
    pub(crate) server: agent::Server,
    /// The agent file's service principal.
    pub(crate) principal: String,
    key: ClientKey,
    token: Zeroizing<String>,
}

/// Never shows the token or the key.
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Opens (or reuses) the CLI's session on `target`, `open_key` `cli:TARGET`: its handle, or
    /// the API's error response.
    pub(crate) async fn session(&mut self, target: &str) -> Result<Result<String, Response>> {
        Ok(self.open_session(target).await?.map(|(handle, _)| handle))
    }

    /// [`Client::session`], and whether the open created the session (201) or reused it.
    async fn open_session(&mut self, target: &str) -> Result<Result<(String, bool), Response>> {
        let open = json!({"target": target, "open_key": format!("cli:{target}")});
        let session = Client::post(self, "/api/v1/sessions", &open).await?;
        if !(200..300).contains(&session.status) {
            return Ok(Err(session));
        }
        let handle = session
            .body
            .get("handle")
            .and_then(Value::as_str)
            .context("the server opened a session without a handle")?;
        Ok(Ok((handle.to_owned(), session.status == 201)))
    }

    /// DELETEs `path`, with the token and a fresh proof.
    pub(crate) async fn delete(&mut self, path: &str) -> Result<Response> {
        let mut request = hyper::Request::delete(path);
        for (name, value) in self.auth_headers("DELETE", path) {
            request = request.header(name, value.as_str());
        }
        let response = self
            .exchange(request.body(Full::new(Bytes::new()))?)
            .await?;
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await?.to_bytes();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Ok(Response { status, body })
    }

    /// `method` on `path`, with the token, a fresh proof and `headers`, and `body` as JSON when
    /// there is one: the status and the JSON answer (null when empty).
    pub(crate) async fn request(
        &mut self,
        method: hyper::Method,
        path: &str,
        headers: &[(&'static str, &str)],
        body: Option<Bytes>,
    ) -> Result<Response> {
        let mut request = hyper::Request::builder().method(method.clone()).uri(path);
        if body.is_some() {
            request = request.header(hyper::header::CONTENT_TYPE, "application/json");
        }
        for (name, value) in self.auth_headers(method.as_str(), path) {
            request = request.header(name, value.as_str());
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .exchange(request.body(Full::new(body.unwrap_or_default()))?)
            .await?;
        read_json(response).await
    }

    pub(crate) async fn connect(
        server: &ServerArgs,
        default_state: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<Self> {
        let (client, connection) = Self::open(server, default_state).await?;
        tokio::spawn(connection);
        Ok(client)
    }

    /// Connects as the agent file's principal, and gets an access token: the client, and the
    /// connection's future, which must be polled for the client to work. Dropping it closes the
    /// connection.
    pub(crate) async fn open(
        server: &ServerArgs,
        default_state: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<(
        Self,
        impl Future<Output = hyper::Result<()>> + Send + 'static,
    )> {
        let (file, dev) = agent::locate(
            server.agent_file.as_deref(),
            std::env::var_os(agent::AGENT_FILE_ENV),
            || state_dir(server.state_dir.as_ref(), default_state),
        )?;
        let agent = agent::load(&file, dev, server.url.as_deref())?;
        let url = agent.server.url.clone();
        let host = agent.server.host.clone();
        let tls = if agent.server.tls {
            let name = ServerName::try_from(host.clone())
                .map_err(|e| anyhow!("the server URL's host {host:?}: {e}"))?;
            let config = agent.trust.client_config()?;
            Some((tokio_rustls::TlsConnector::from(Arc::new(config)), name))
        } else {
            None
        };
        let trust = agent.trust.describe();
        let connect = async {
            let tcp = tokio::net::TcpStream::connect((host.as_str(), agent.server.port))
                .await
                .with_context(|| format!("can't reach salsa serve at {url}"))?;
            let _ = tcp.set_nodelay(true);
            let Some((connector, name)) = tls else {
                return Ok(Box::new(tcp) as Box<dyn Duplex>);
            };
            connector
                .connect(name, tcp)
                .await
                .map(|tls| Box::new(tls) as Box<dyn Duplex>)
                .map_err(|e| anyhow!("TLS with {url} failed ({e}): {trust}"))
        };
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| anyhow!("connecting to {url} timed out"))??;
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .context("starting HTTP")?;
        let mut client = Self {
            sender,
            server: agent.server,
            principal: agent.principal,
            key: agent.key,
            token: Zeroizing::new(String::new()),
        };
        // The connection must run for the token request to be answered.
        let (connection, token) = {
            let mut connection = Box::pin(connection);
            let principal = client.principal.clone();
            let request = client.fetch_token(&principal);
            tokio::pin!(request);
            let token = tokio::select! {
                biased;
                token = &mut request => token,
                result = &mut connection => {
                    result.context("the connection to salsa serve broke")?;
                    bail!("salsa serve closed the connection before answering the token request");
                }
            };
            (connection, token?)
        };
        client.token = token;
        Ok((client, connection))
    }

    /// POSTs `/oauth/token`: the client credentials grant, with an assertion and a proof.
    async fn fetch_token(&mut self, principal: &str) -> Result<Zeroizing<String>> {
        let endpoint = format!("{}/oauth/token", self.server.url);
        let now = salsa_control::store::now();
        let assertion = self.key.assertion(principal, &endpoint, now);
        let proof = self.key.proof("POST", &endpoint, None, now);
        let form = Zeroizing::new(
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("grant_type", "client_credentials")
                .append_pair(
                    "client_assertion_type",
                    salsa_control::oauth::ASSERTION_TYPE,
                )
                .append_pair("client_assertion", &assertion)
                .finish(),
        );
        let request = hyper::Request::post(format!("{}/oauth/token", self.server.base_path))
            .header(hyper::header::HOST, &self.server.authority)
            .header(
                hyper::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header("dpop", proof.as_str())
            .body(Full::new(Bytes::from(form.as_bytes().to_vec())))?;
        let response = self.exchange(request).await?;
        let status = response.status().as_u16();
        let bytes = Zeroizing::new(response.into_body().collect().await?.to_bytes().to_vec());
        let body: Option<Value> = serde_json::from_slice(&bytes).ok();
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        match body {
            Some(body) if status == 200 => {
                let token = text(&body, "access_token")
                    .filter(|_| body.get("token_type").and_then(Value::as_str) == Some("DPoP"))
                    .context("the token endpoint's answer has no DPoP access_token")?;
                Ok(Zeroizing::new(token))
            }
            Some(body) if text(&body, "error").is_some() => {
                let error = text(&body, "error").unwrap_or_default();
                let description = text(&body, "error_description").unwrap_or_default();
                Err(TokenRefused {
                    body,
                    error: one_line(&error),
                    description: one_line(&description),
                }
                .into())
            }
            _ => {
                let start: String = String::from_utf8_lossy(&bytes).chars().take(200).collect();
                bail!(
                    "the token request failed: HTTP {status}: {}",
                    one_line(&start)
                )
            }
        }
    }

    async fn exchange(
        &mut self,
        request: hyper::Request<Full<Bytes>>,
    ) -> Result<hyper::Response<hyper::body::Incoming>> {
        self.sender
            .ready()
            .await
            .context("the server closed the connection")?;
        self.sender
            .send_request(request)
            .await
            .context("the server closed the connection before answering")
    }

    /// POSTs `body` as JSON to `path`, with the token, a fresh proof and `headers`: the
    /// response, its body unread.
    pub(crate) async fn send(
        &mut self,
        path: &str,
        headers: Vec<(&'static str, String)>,
        body: Bytes,
    ) -> Result<hyper::Response<hyper::body::Incoming>> {
        let mut request =
            hyper::Request::post(path).header(hyper::header::CONTENT_TYPE, "application/json");
        for (name, value) in self.auth_headers("POST", path) {
            request = request.header(name, value.as_str());
        }
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let request = request.body(Full::new(body))?;
        self.exchange(request).await
    }

    /// A request's `Host`, `Authorization` and `DPoP` headers ([`auth_headers`]).
    pub(crate) fn auth_headers(
        &self,
        method: &str,
        path: &str,
    ) -> Vec<(&'static str, Zeroizing<String>)> {
        auth_headers(
            &self.key,
            &self.token,
            &self.server.origin(),
            method,
            path,
            salsa_control::store::now(),
        )
    }

    pub(crate) async fn post(&mut self, path: &str, body: &Value) -> Result<Response> {
        let response = self
            .send(path, Vec::new(), Bytes::from(body.to_string()))
            .await?;
        read_json(response).await
    }
}

/// A response's status and its JSON body, null when empty.
async fn read_json(response: hyper::Response<hyper::body::Incoming>) -> Result<Response> {
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await?.to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .with_context(|| format!("the server's answer (HTTP {status}) isn't JSON"))?
    };
    Ok(Response { status, body })
}

/// A request's `Host`, `Authorization` and `DPoP` headers: the access token, and a proof by
/// `key` over the method, the URL (`origin` + `path`, without a query) and the token, made at
/// `now`.
pub(crate) fn auth_headers(
    key: &ClientKey,
    token: &str,
    origin: &str,
    method: &str,
    path: &str,
    now: i64,
) -> Vec<(&'static str, Zeroizing<String>)> {
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let url = format!("{origin}{path}");
    let authority = origin.split_once("://").map_or(origin, |(_, a)| a);
    vec![
        ("host", Zeroizing::new(authority.to_owned())),
        ("authorization", Zeroizing::new(format!("DPoP {token}"))),
        ("dpop", key.proof(method, &url, Some(token), now)),
    ]
}

/// The state directory: `--state-dir`, else a non-empty `$SALSA_STATE_DIR`, else `default`.
pub(crate) fn state_dir(
    flag: Option<&PathBuf>,
    default: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    match flag {
        Some(dir) => Ok(dir.clone()),
        None => match std::env::var_os("SALSA_STATE_DIR").filter(|v| !v.is_empty()) {
            Some(dir) => Ok(PathBuf::from(dir)),
            None => default(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A played server: its answers to the open and the job request, and the requests it got.
    struct Played {
        created: bool,
        answer: Response,
        log: Vec<String>,
    }

    impl Api for Played {
        async fn open(&mut self, target: &str) -> Result<Result<(String, bool), Response>> {
            self.log.push(format!("POST /api/v1/sessions cli:{target}"));
            Ok(Ok(("sh-1".into(), self.created)))
        }

        async fn post(&mut self, path: &str, _: &Value) -> Result<Response> {
            self.log.push(format!("POST {path}"));
            Ok(Response {
                status: self.answer.status,
                body: self.answer.body.clone(),
            })
        }

        async fn delete(&mut self, path: &str) -> Result<Response> {
            self.log.push(format!("DELETE {path}"));
            Ok(Response {
                status: 204,
                body: Value::Null,
            })
        }
    }

    #[test]
    fn exec_closes_a_desktop_session_it_opened() {
        let refusal = |message: &str| Response {
            status: 400,
            body: json!({"error": {"code": "invalid_request", "message": message,
                "retryable": false}}),
        };
        let desktop = "dev-vnc is a vnc target: jobs and files need an ssh target";
        let run = |created: bool, answer: Response| {
            let mut played = Played {
                created,
                answer,
                log: Vec::new(),
            };
            let got = runtime()
                .unwrap()
                .block_on(job_call(&mut played, "dev-vnc", |h| {
                    (format!("/api/v1/sessions/{h}/jobs"), json!({"cmd": "true"}))
                }));
            let response = got.unwrap().unwrap();
            (response.status, played.log)
        };
        // A refused run on a session it created: the CLI's DELETE follows.
        let (status, log) = run(true, refusal(desktop));
        assert_eq!(status, 400);
        assert_eq!(
            log,
            [
                "POST /api/v1/sessions cli:dev-vnc",
                "POST /api/v1/sessions/sh-1/jobs",
                "DELETE /api/v1/sessions/sh-1",
            ]
        );
        // None after one it reused, or after another refusal, or an answer.
        let (_, log) = run(false, refusal(desktop));
        assert!(!log.iter().any(|l| l.starts_with("DELETE")), "{log:?}");
        let (_, log) = run(true, refusal("cmd must be 1 to 65536 bytes"));
        assert!(!log.iter().any(|l| l.starts_with("DELETE")), "{log:?}");
        let (_, log) = run(true, result("exited", json!({})));
        assert!(!log.iter().any(|l| l.starts_with("DELETE")), "{log:?}");
        // The refusal prints as every API error does, and exits 125.
        let rendered = render_error(&refusal(desktop), false);
        assert_eq!(
            rendered.stderr.as_deref(),
            Some(format!("salsa: invalid_request: {desktop}").as_str())
        );
        assert_eq!(rendered.code, EXIT_FAILED);
    }

    fn result(status: &str, extra: Value) -> Response {
        let mut body = json!({
            "job": "j-0123456789abcdef01234567", "status": status, "exit_code": null,
            "timed_out": false, "offset": 0, "next_offset": 10, "head": "", "tail": "",
            "omitted": null, "screen": null,
        });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        Response { status: 200, body }
    }

    const REF: &str = "dev-ssh:j-0123456789abcdef01234567";

    #[test]
    fn cli_output_and_exit_codes() {
        // exited: the output, nothing on stderr, the exit code.
        let r = render(
            "dev-ssh",
            &result("exited", json!({"exit_code": 3, "head": "out\nerr\n"})),
            false,
        );
        assert_eq!(
            r,
            Rendered {
                stdout: b"out\nerr\n".to_vec(),
                stderr: None,
                code: 3
            }
        );
        let r = render("dev-ssh", &result("exited", json!({"exit_code": 0})), false);
        assert_eq!((r.stdout.as_slice(), r.stderr, r.code), (&b""[..], None, 0));

        // Truncated, head without a newline at its end: one is added before the omission line.
        let omitted = json!({"exit_code": 0, "head": "1\n2\n3", "tail": "9\n10\n",
            "omitted": {"from": 5, "to": 15}});
        let r = render("dev-ssh", &result("exited", omitted), false);
        assert_eq!(
            String::from_utf8(r.stdout).unwrap(),
            format!(
                "1\n2\n3\n[salsa: 10 bytes omitted, offsets 5 to 15; read them with: salsa job {REF} --offset 5]\n9\n10\n"
            )
        );
        assert_eq!((r.stderr, r.code), (None, 0));
        // …with one: none is added. And an empty head gets none either.
        for head in ["1\n2\n", ""] {
            let omitted = json!({"exit_code": 0, "head": head, "tail": "x",
                "omitted": {"from": 4, "to": 9}});
            let r = render("dev-ssh", &result("exited", omitted), false);
            assert_eq!(
                String::from_utf8(r.stdout).unwrap(),
                format!(
                    "{head}[salsa: 5 bytes omitted, offsets 4 to 9; read them with: salsa job {REF} --offset 4]\nx"
                )
            );
        }

        // exited, timed out: 124.
        let r = render(
            "dev-ssh",
            &result(
                "exited",
                json!({"exit_code": 143, "timed_out": true, "head": "a\n"}),
            ),
            false,
        );
        assert_eq!(r.stdout, b"a\n");
        assert_eq!(
            r.stderr.as_deref(),
            Some(&*format!(
                "salsa: job {REF} timed out and was stopped (exit 143)"
            ))
        );
        assert_eq!(r.code, 124);

        // running: 75, and how to continue.
        let r = render(
            "dev-ssh",
            &result("running", json!({"head": "start\n", "next_offset": 6})),
            false,
        );
        assert_eq!(r.stdout, b"start\n");
        assert_eq!(
            r.stderr.as_deref(),
            Some(&*format!(
                "salsa: job {REF} is still running; continue with: salsa job {REF} --offset 6"
            ))
        );
        assert_eq!(r.code, 75);

        // lost: 125.
        let r = render("dev-ssh", &result("lost", json!({})), false);
        assert_eq!(
            r.stderr.as_deref(),
            Some(&*format!(
                "salsa: job {REF} was lost: it isn't running and left no exit status"
            ))
        );
        assert_eq!(r.code, 125);

        // An API error: 125, its code and message; the envelope on stdout with --json.
        let error = Response {
            status: 404,
            body: json!({"error": {"code": "not_found", "message": "no target\nnamed x",
                "retryable": false}}),
        };
        let r = render("dev-ssh", &error, false);
        assert_eq!(
            (r.stdout.as_slice(), r.stderr.as_deref(), r.code),
            (&b""[..], Some("salsa: not_found: no target named x"), 125)
        );
        let r = render("dev-ssh", &error, true);
        let printed: Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(printed, error.body);
        assert_eq!(r.code, 125);

        // A failure of the CLI's own: 125.
        let r = Rendered::failed("can't reach\nthe server");
        assert_eq!(
            (r.stdout.as_slice(), r.stderr.as_deref(), r.code),
            (&b""[..], Some("salsa: can't reach the server"), 125)
        );

        // --json: the result with its ref, and the same exit statuses.
        let response = result("exited", json!({"exit_code": 9, "head": "abc"}));
        let r = render("dev-ssh", &response, true);
        let printed: Value = serde_json::from_slice(&r.stdout).unwrap();
        let mut want = response.body.clone();
        want["ref"] = json!(REF);
        assert_eq!(printed, want);
        assert_eq!((r.stderr, r.code), (None, 9));
        let r = render("dev-ssh", &result("running", json!({})), true);
        assert_eq!(r.code, 75);
    }

    #[test]
    fn cli_screen_and_queued_output() {
        let screen = |lines: &[&str]| {
            json!({"screen": {"cols": 20, "rows": lines.len(),
                "cursor": {"row": 0, "col": 0, "visible": true}, "alt_screen": false,
                "lines": lines}})
        };
        // The screen's lines up to the last non-empty one, inner empty lines kept; head and tail
        // aren't shown.
        let mut running = screen(&["top", "", "  mid", "", ""]);
        running["head"] = json!("raw\u{1b}[H");
        let r = render("dev-ssh", &result("running", running), false);
        assert_eq!(String::from_utf8(r.stdout).unwrap(), "top\n\n  mid\n");
        assert_eq!(
            r.stderr.as_deref(),
            Some(&*format!(
                "salsa: job {REF} is still running; continue with: salsa job {REF} --screen"
            ))
        );
        assert_eq!(r.code, 75);
        // Nothing at all when every line is empty.
        let r = render("dev-ssh", &result("running", screen(&["", "", ""])), false);
        assert_eq!(r.stdout, b"");
        assert_eq!(r.code, 75);

        // Queued: the --offset 0 line, or the --screen line in a screen view. 75 either way.
        let r = render(
            "dev-ssh",
            &result("queued", json!({"next_offset": 0})),
            false,
        );
        assert_eq!(
            (r.stdout.as_slice(), r.stderr.as_deref(), r.code),
            (
                &b""[..],
                Some(&*format!(
                    "salsa: job {REF} is queued; continue with: salsa job {REF} --offset 0"
                )),
                75
            )
        );
        let r = render("dev-ssh", &result("queued", screen(&["", ""])), false);
        assert_eq!(
            (r.stdout.as_slice(), r.stderr.as_deref(), r.code),
            (
                &b""[..],
                Some(&*format!(
                    "salsa: job {REF} is queued; continue with: salsa job {REF} --screen"
                )),
                75
            )
        );
        let r = render("dev-ssh", &result("queued", json!({})), true);
        assert_eq!(r.code, 75);

        // Exited, timed out and lost: their lines and statuses, with the screen.
        let mut exited = screen(&["bye", ""]);
        exited["exit_code"] = json!(3);
        let r = render("dev-ssh", &result("exited", exited), false);
        assert_eq!(
            (r.stdout.as_slice(), r.stderr, r.code),
            (&b"bye\n"[..], None, 3)
        );
        let mut timed_out = screen(&["x"]);
        timed_out["exit_code"] = json!(143);
        timed_out["timed_out"] = json!(true);
        let r = render("dev-ssh", &result("exited", timed_out), false);
        assert_eq!(r.stdout, b"x\n");
        assert_eq!(
            r.stderr.as_deref(),
            Some(&*format!(
                "salsa: job {REF} timed out and was stopped (exit 143)"
            ))
        );
        assert_eq!(r.code, 124);
        let r = render("dev-ssh", &result("lost", screen(&[""])), false);
        assert_eq!(r.code, 125);

        // --json: the result as it came, with its ref.
        let response = result("running", screen(&["a"]));
        let r = render("dev-ssh", &response, true);
        let printed: Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(printed["screen"], response.body["screen"]);
        assert_eq!(printed["ref"], json!(REF));
    }

    #[test]
    fn signals_and_authorities() {
        for s in ["INT", "SIGINT", "int", "sigint"] {
            assert_eq!(signal_name(s), "INT");
        }
        assert_eq!(signal_name("BOGUS"), "BOGUS");
        assert_eq!(
            agent::split_authority("127.0.0.1:8443", 443).unwrap(),
            ("127.0.0.1".into(), 8443)
        );
        assert_eq!(
            agent::split_authority("[::1]:9", 443).unwrap(),
            ("::1".into(), 9)
        );
        assert_eq!(
            agent::split_authority("localhost", 443).unwrap(),
            ("localhost".to_owned(), 443)
        );
        assert!(agent::split_authority(":9", 443).is_err());
    }
}
