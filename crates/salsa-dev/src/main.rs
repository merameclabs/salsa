//! `salsa-dev`: developer probes, benches and test environments. Never shipped.

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "salsa-dev",
    version,
    about = "Salsa developer tools (never shipped)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

// The command line is parsed once: a boxed variant would buy nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Probe a running server.
    #[command(subcommand)]
    Probe(Probe),
    /// Benchmark a release salsa serve, started with its own test environment.
    #[command(subcommand)]
    Bench(Bench),
    /// Run a throwaway test environment until SIGTERM or SIGINT.
    #[command(subcommand)]
    Testenv(Testenv),
    /// The ticket hand-off and handshake, step by step: each prints one JSON line.
    #[command(subcommand)]
    Ticket(Ticket),
    /// A service principal's side of the agent API: token requests and DPoP headers, each part
    /// changeable, from an agent file.
    #[command(subcommand)]
    Agent(Agent),
    /// MCP from the shell, as the e2e helpers call it: one tools/call as the --dev agent, an
    /// agent file's principal or a connector token; and a connector token of a dev-login user's.
    #[command(subcommand)]
    Mcp(Mcp),
    /// Recordings: an attacker who holds the node's keys.
    #[command(subcommand)]
    Rec(Rec),
    /// A node of a cluster, by hand.
    #[command(subcommand)]
    Node(Node),
    /// Differential fuzzing: write seeded cases for a client harness (see `salsa_dev::fuzz`).
    #[command(subcommand)]
    Fuzz(Fuzz),
    /// Recorded RDP graphics streams (`.sgfx`, from `salsa rdp probe --record`).
    #[command(subcommand)]
    Gfx(Gfx),
    /// Write a test sound: signed 16-bit stereo PCM at 44,100 Hz into PATH (a FIFO
    /// waits for its reader), in 20 ms pieces each when it is due in real time, then close it.
    Tone {
        /// Where to write: `testenv rdp --audio`'s audio_fifo.
        #[arg(long, value_name = "PATH")]
        out: std::path::PathBuf,
        /// The sine's frequency.
        #[arg(long, value_name = "N", default_value_t = 1000.0)]
        hz: f64,
        /// How long, in ms.
        #[arg(long, value_name = "N", default_value_t = 4000)]
        ms: u64,
        /// The sine's amplitude, a fraction of full scale.
        #[arg(long, value_name = "A", default_value_t = 0.25)]
        amplitude: f64,
        /// With --every-ms: the tone for the first N ms of each --every-ms, and exact silence
        /// otherwise; the first burst comes after one --every-ms of silence.
        #[arg(long, value_name = "N", requires = "every_ms")]
        burst_ms: Option<u64>,
        /// With --burst-ms: the bursts' period, in ms.
        #[arg(long, value_name = "N", requires = "burst_ms")]
        every_ms: Option<u64>,
    },
    /// Inside a terminal session: send every query the gateway answers, with a sentinel after
    /// each, and record the replies and round trips.
    QueryProbe {
        /// Where to write the JSON result.
        #[arg(long, value_name = "FILE")]
        out: std::path::PathBuf,
        /// How many times to send the list.
        #[arg(long, value_name = "N", default_value_t = 1)]
        repeat: usize,
    },
    /// Make an instance of thousands: targets, roles and people in a state
    /// directory's store, a new one or a running dev server's, most targets unreachable and a few
    /// copies of its real ones among them. Prints one JSON line: what it wrote. Seeding again
    /// replaces what it wrote before.
    Seed(salsa_dev::seed::Sizes),
    /// Apply a Salsa process's sandbox to this process, then try one thing, and print one JSON
    /// line: {"process","profile","op","arg","ok","errno","status"}. An op the profile's seccomp
    /// kills ends this process with SIGSYS (status 159). With --describe, apply nothing and print
    /// {"process","profile","description"}.
    Sandbox(SandboxArgs),
    /// Many simulated computers behind the Salsa client: each enrols with
    /// an enrolment key, holds the real link, answers an open with a stub desktop (and a shell
    /// relayed to --ssh), and dials again as the real client does. A JSON line every --every
    /// seconds (links up, opens answered, reconnects, errors), and a last one at SIGTERM.
    Fleet(salsa_dev::fleet::Args),
    /// Connections that never authenticate, from one address (--from): TCP that never starts
    /// TLS, and WebTransport sessions that never send Hello. Holds what the server takes until it
    /// closes them, then prints one JSON line: how many of each it took and refused.
    Flood(salsa_dev::flood::Args),
    #[command(name = salsa_dev::testenv::USERNS_HELPER, hide = true)]
    UsernsHelper(UsernsHelper),
}

#[derive(Subcommand)]
enum Node {
    /// Send a node's hello, made by hand from its state directory's key, to another node's POST
    /// /cluster/hello, and print one JSON line: {"status","answer","answer_checked"}. Each part
    /// can be made wrong, to see the node's refusal and its reason.
    Hello(salsa_dev::node::HelloArgs),
}

#[derive(clap::Args)]
struct SandboxArgs {
    #[command(flatten)]
    inputs: salsa_dev::sandbox::Inputs,
    /// Print the profile's description and digest; apply nothing.
    #[arg(long)]
    describe: bool,
    /// read, append, create, list, exec, connect, bind, socket, mkfifo, symlink, ptrace, signal
    /// or resolve (NAME, then again for each line on stdin).
    #[arg(required_unless_present = "describe")]
    op: Option<String>,
    /// The op's PATH, DIR, HOST:PORT, KIND, PID or NAME.
    #[arg(required_unless_present = "describe")]
    arg: Option<String>,
}

#[derive(Subcommand)]
enum Gfx {
    /// Run a recording through the code a session runs (the adapter's ZGFX and translator, and
    /// salsa frame's model), and print a summary. Exits 0 when the whole file replayed, and 1
    /// when the translator or the model refused something.
    Replay {
        /// The recording.
        #[arg(value_name = "FILE")]
        file: std::path::PathBuf,
        /// Print one JSON line instead: {"ended","detail","messages","gfx","desktop","picture",
        /// "decode_ms"}, as salsa rdp probe's report has them; ended is end, unsupported,
        /// protocol or display.
        #[arg(long)]
        json: bool,
        /// Write the picture as a PNG.
        #[arg(long, value_name = "FILE")]
        png: Option<std::path::PathBuf>,
        /// Write the picture as width x height x 3 bytes: R, G, B, rows top to bottom.
        #[arg(long, value_name = "FILE")]
        rgb: Option<std::path::PathBuf>,
        /// Write the replay's drawing operations for the FreeRDP oracle: DIR/ops.txt, each codec
        /// payload, and each surface's pixels at the end.
        #[arg(long, value_name = "DIR")]
        ops: Option<std::path::PathBuf>,
        /// Write the display stream the translator emitted as a .swpd file: the line
        /// "salsa-display 1", then each channel-16 message as a 4-byte little-endian length and
        /// its bytes.
        #[arg(long, value_name = "OUT")]
        swp: Option<std::path::PathBuf>,
        /// With --json, add "frames": [{"frame","sha256"}, …], the picture after each FrameEnd.
        #[arg(long, requires = "json")]
        frames: bool,
        /// The translator's profile: text, or video for a recording of `salsa rdp probe
        /// --profile video`, whose AVC the Text profile refuses.
        #[arg(
            long,
            value_name = "PROFILE",
            default_value = "text",
            value_parser = salsa_adapter::rdp::gfx::GfxProfile::parse_arg
        )]
        profile: salsa_adapter::rdp::gfx::GfxProfile,
    },
}

#[derive(Subcommand)]
enum Rec {
    /// Rewrite a recording with the node's own keys: replace every FROM in its output with TO
    /// (the same length), re-sealing every segment under its data key and chaining it from the
    /// same header, so that the format's checks alone accept it. Prints {"recording","segments",
    /// "replaced"}; exits 1 if the recording doesn't verify or FROM isn't in it.
    Rewrite {
        /// salsa serve's state directory: the spool and keys/recording.key.
        #[arg(long, value_name = "DIR")]
        state_dir: std::path::PathBuf,
        /// The recording's id.
        #[arg(long, value_name = "ID")]
        recording: String,
        /// What to replace, and with what: 1–256 bytes each, of the same length.
        #[arg(long, num_args = 2, value_names = ["FROM", "TO"], allow_hyphen_values = true)]
        replace: Vec<String>,
    },
    /// The picture a desktop recording holds at a time, drawn by salsa
    /// frame's model: the display stream after its newest FrameEnd at or before the time,
    /// skipping lost stretches. Verifies the recording by the format's checks with the state
    /// directory's recording key. Prints {"recording","at_ms","frame_ms","width","height",
    /// "sha256"} (the last four null before the first frame); exits 1 on an invalid recording or
    /// a broken display rule.
    Picture {
        /// salsa serve's state directory: the spool and keys/recording.key.
        #[arg(long, value_name = "DIR")]
        state_dir: std::path::PathBuf,
        /// The recording's id.
        #[arg(long, value_name = "ID")]
        recording: String,
        /// The time, in ms from the recording's start.
        #[arg(long, value_name = "T")]
        at_ms: u64,
        /// Write the picture's RGB bytes, rows top to bottom, here.
        #[arg(long, value_name = "FILE")]
        rgb: Option<std::path::PathBuf>,
    },
    /// Every frame of a desktop recording, as `rec picture` draws them: each counted FrameEnd's
    /// time and the picture after it. Verifies the recording as `rec picture` does. Prints
    /// {"recording","frames":[{"ms","width","height","sha256"}…]} (a frame's last three null
    /// while no picture is drawn whole); exits 1 on an invalid recording or a broken display
    /// rule.
    Frames {
        /// salsa serve's state directory: the spool and keys/recording.key.
        #[arg(long, value_name = "DIR")]
        state_dir: std::path::PathBuf,
        /// The recording's id.
        #[arg(long, value_name = "ID")]
        recording: String,
    },
    /// Where a desktop recording's sound starts: its audio records decoded in order with libopus,
    /// and each onset (a sample of 1/64 or more after 100 ms or more below it, the start counting
    /// as quiet), at its record's time plus its place in the frame. Verifies the recording as
    /// `rec picture` does. Prints {"recording","frames","onsets_ms":[…]}; exits 1 on an invalid
    /// recording.
    Sound {
        /// salsa serve's state directory: the spool and keys/recording.key.
        #[arg(long, value_name = "DIR")]
        state_dir: std::path::PathBuf,
        /// The recording's id.
        #[arg(long, value_name = "ID")]
        recording: String,
    },
}

/// What every `salsa-dev ticket` subcommand takes.
#[derive(clap::Args)]
struct TicketArgs {
    /// https://HOST:PORT, or the SWP endpoint wss://HOST:PORT/swp; the HTTP calls use its host
    /// and port.
    #[arg(long)]
    url: String,
    /// Accept any server certificate (the dev certificate is self-signed).
    #[arg(long)]
    insecure: bool,
    /// Connect to ADDR when the URL's host and port are HOST:PORT, as curl's --resolve does.
    #[arg(long, value_name = "HOST:PORT:ADDR")]
    resolve: Option<String>,
    /// A header for every request and the WebSocket upgrade, such as 'Cookie: …' or
    /// 'Origin: …'; repeat it for more.
    #[arg(long = "header", value_name = "NAME: VALUE")]
    headers: Vec<String>,
    /// What carries the SWP connection of `connect` and `bench`. With webtransport, the client
    /// connects to https://HOST:PORT of --url, with the URL's path and query, or /swp when it
    /// has none; --header values go on the session request.
    #[arg(long, value_enum, default_value = "wss")]
    transport: salsa_dev::client::Transport,
}

#[derive(Subcommand)]
enum Ticket {
    /// POST /api/v1/launches (the contract's launch_create): prints {"status", "body"}.
    #[command(group(clap::ArgGroup::new("what").required(true).args(["target", "join", "resume"])))]
    Launch {
        #[command(flatten)]
        args: TicketArgs,
        /// Open this target.
        #[arg(long, value_name = "NAME")]
        target: Option<String>,
        /// Join this session.
        #[arg(long, value_name = "SESSION")]
        join: Option<String>,
        /// Resume a viewer slot of this session (with --viewer).
        #[arg(long, value_name = "SESSION", requires = "viewer")]
        resume: Option<String>,
        /// The viewer slot to resume.
        #[arg(long, value_name = "VIEWER", requires = "resume")]
        viewer: Option<String>,
    },
    /// POST /api/ticket with a launch code and FILE's public key: prints {"status", "body",
    /// "jwk"}.
    Redeem {
        #[command(flatten)]
        args: TicketArgs,
        /// The launch code; base64url, so it may start with `-`.
        #[arg(long, allow_hyphen_values = true)]
        code: String,
        /// A P-256 private key in PKCS#8 PEM, created (mode 0600) if it doesn't exist.
        #[arg(long, value_name = "FILE")]
        key: std::path::PathBuf,
    },
    /// Connect with a ticket, answer the Challenge, then make each --attach in order: prints
    /// {"welcome", "error", "close", "elapsed_ms", "attach"}.
    Connect {
        #[command(flatten)]
        args: TicketArgs,
        /// The ticket for Hello; empty sends Hello without one.
        #[arg(long, allow_hyphen_values = true)]
        ticket: String,
        /// The edge id that redeeming answered, for the PoP input.
        #[arg(long)]
        edge: String,
        /// A P-256 private key in PKCS#8 PEM, created (mode 0600) if it doesn't exist.
        #[arg(long, value_name = "FILE")]
        key: std::path::PathBuf,
        /// What to send on Challenge.
        #[arg(long, value_enum, default_value = "valid")]
        proof: salsa_dev::ticket_cmd::ProofMode,
        /// After Welcome: open:TARGET, join:SESSION, resume:SESSION:VIEWER, close, or hold:MS
        /// (stay connected for MS milliseconds, answering pings). Repeatable.
        #[arg(long = "attach", value_name = "SPEC")]
        attach: Vec<salsa_dev::ticket_cmd::Step>,
        /// With --transport webtransport: the SHA-256 (hex) of a certificate to accept, as a
        /// ticket response offers it. Repeatable. With none, --insecure accepts any certificate.
        #[arg(long = "cert-sha256", value_name = "HEX")]
        cert_sha256: Vec<String>,
        /// Also append each attachment's result to FILE as it comes, one JSON object a line: a
        /// check that acts while the connection holds reads it.
        #[arg(long, value_name = "FILE")]
        each: Option<std::path::PathBuf>,
    },
    /// Launch, redeem, connect and handshake N times, one after another: prints {"count",
    /// "connect_ms": {"p50", "p95", "max"}}, from each launch request to Welcome.
    Bench {
        #[command(flatten)]
        args: TicketArgs,
        #[arg(long, value_name = "NAME")]
        target: String,
        #[arg(long, value_name = "N", default_value_t = 50)]
        count: usize,
    },
}

impl Ticket {
    fn args(&self) -> &TicketArgs {
        match self {
            Ticket::Launch { args, .. }
            | Ticket::Redeem { args, .. }
            | Ticket::Connect { args, .. }
            | Ticket::Bench { args, .. } => args,
        }
    }
}

/// What every `salsa-dev agent` subcommand takes.
#[derive(clap::Args)]
struct AgentArgs {
    /// The agent file: {"url", "principal", "key_file", "ca_file"}, relative paths against its
    /// directory.
    #[arg(long, value_name = "FILE")]
    agent_file: std::path::PathBuf,
    /// Accept any server certificate, instead of the file's ca_file (or the web PKI's roots).
    #[arg(long)]
    insecure: bool,
}

#[derive(Subcommand)]
enum Agent {
    /// POST URL/oauth/token: prints {"status", "headers", "body", "jkt", "assertion", "proof"}.
    /// Exits 0 whatever the server answered, 1 when the connection or TLS fails.
    Token {
        #[command(flatten)]
        args: AgentArgs,
        #[command(flatten)]
        options: salsa_dev::agent::TokenOptions,
    },
    /// One request's headers, for curl's -H @FILE: `Authorization: SCHEME TOKEN`, then `DPoP:
    /// PROOF`. Without --token it gets one as `agent token` does by default, and exits 1 when
    /// that isn't 200.
    Headers {
        #[command(flatten)]
        args: AgentArgs,
        #[command(flatten)]
        options: salsa_dev::agent::HeaderOptions,
    },
    /// N samples, one after another, each on a fresh TLS connection: POST /oauth/token, then GET
    /// /api/v1/sessions with a proof, until its 200. Prints {"count", "auth_ms": {"p50", "p95",
    /// "max"}}.
    Bench {
        #[command(flatten)]
        args: AgentArgs,
        #[arg(long, value_name = "N", default_value_t = 50)]
        count: usize,
    },
}

/// Who `salsa-dev mcp call` acts as: exactly one of the three.
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
struct McpAuth {
    /// As salsa serve --dev's dev agent: dev-agent.json in --state-dir, else $SALSA_STATE_DIR,
    /// else the state directory just dev-ssh uses (salsa-slotN in a parallel checkout). Its held calls
    /// are the dev user's to confirm, in the app.
    #[arg(long)]
    dev: bool,
    /// As an agent file's principal ({"url", "principal", "key_file", "ca_file"}): a service
    /// principal's, made with salsa principal keygen and add.
    #[arg(long, value_name = "FILE")]
    agent_file: Option<std::path::PathBuf>,
    /// As a person's connector token (salsa_ct_…), as a bearer: one from the app's Your agents, or
    /// from salsa-dev mcp token. Its held calls are that person's to confirm. Needs --url.
    #[arg(long, value_name = "TOKEN", allow_hyphen_values = true)]
    token: Option<String>,
}

#[derive(Subcommand)]
enum Mcp {
    /// server/discover, then one tools/call at URL/mcp (MCP 2026-07-28), and print the call's
    /// result as JSON: content, structuredContent, isError. The client declares no elicitation,
    /// so a call the policy holds answers isError with structuredContent.code
    /// "approval_required" and its approval (id, url): confirm it in the app, then make the
    /// same call again. Exits 0 with any result, isError too; 1 when a request, the token or
    /// JSON-RPC fails, or --open's session_open answers isError (its result is printed).
    #[command(after_help = "Examples:
  salsa-dev mcp call --dev --open dev-ssh shell_run '{\"cmd\": \"date\"}'
  salsa-dev mcp call --agent-file agent.json --open dev-ssh fs_read '{\"path\": \"/etc/hostname\"}'
  salsa-dev mcp call --token \"$TOKEN\" --url https://localhost:8544 --insecure --open prod-ssh shell_run '{\"cmd\": \"date\"}'")]
    Call {
        #[command(flatten)]
        auth: McpAuth,
        /// The server's URL, https://HOST:PORT [default: the agent file's url].
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// --dev's state directory, which holds dev-agent.json.
        #[arg(long, value_name = "DIR", requires = "dev")]
        state_dir: Option<std::path::PathBuf>,
        /// just dev-cluster's node I (1 to 9), or its front: with --dev, that node's dev agent at
        /// its URL (the front's: node 1's, its token asked of node 1, which alone knows its key,
        /// and its calls made through the front); with --token, just dev-cluster --login's node I
        /// at the public URL (connected to on the node's own port), or its front.
        #[arg(long, value_name = "I|front", conflicts_with = "state_dir")]
        node: Option<String>,
        /// First session_open TARGET with a fixed open_key, and call TOOL with its handle: the
        /// same command again reuses the session, and so finds the same held approval.
        #[arg(long, value_name = "TARGET")]
        open: Option<String>,
        /// --open's open_key [default: salsa-dev-mcp:TARGET].
        #[arg(long, value_name = "KEY", requires = "open")]
        open_key: Option<String>,
        /// With --dev or --agent-file, this access token (salsa-dev agent token's access_token)
        /// instead of a new one: an agent's next call with the token it has.
        #[arg(
            long,
            value_name = "TOKEN",
            conflicts_with = "token",
            allow_hyphen_values = true
        )]
        access_token: Option<String>,
        /// Trust these PEM certificates [default: the agent file's ca_file, else the web PKI's].
        #[arg(long, value_name = "FILE")]
        ca_file: Option<std::path::PathBuf>,
        /// Accept any server certificate.
        #[arg(long)]
        insecure: bool,
        /// Send this W3C trace context with each request, as a traced MCP client does (in
        /// params._meta): with [telemetry], each call's span is a child of this one.
        #[arg(long, value_name = "00-TRACE-SPAN-01")]
        traceparent: Option<String>,
        /// The tool: session_open, shell_run, act… (api/mcp-tools.json).
        tool: String,
        /// Its arguments, a JSON object [default: {}].
        #[arg(value_name = "JSON")]
        arguments: Option<String>,
    },
    /// Sign in to a login-mode server (just dev-login) as one of its test IdP's users, through
    /// the IdP's password page, and make a connector token of theirs: print the token alone, for
    /// mcp call --token. Any certificate is accepted (a development server and IdP).
    #[command(after_help = "Example (just dev-login, slot 1):
  TOKEN=$(salsa-dev mcp token --url https://localhost:8544 --user alice@example.test --target prod-ssh)")]
    Token {
        /// The login-mode server's public URL.
        #[arg(long, value_name = "URL")]
        url: String,
        /// The user's email, such as alice@example.test.
        #[arg(long, value_name = "EMAIL")]
        user: String,
        #[arg(long, value_name = "PASSWORD", default_value = "password")]
        password: String,
        /// A target the token may use; repeat it for more. The user needs a role of the target's.
        #[arg(long = "target", value_name = "NAME", required = true)]
        targets: Vec<String>,
        /// A tool the token may call, besides session_open and session_close; repeat it for more
        /// [default: shell_run, shell_write, fs_read, fs_write, wait_event].
        #[arg(long = "tool", value_name = "NAME")]
        tools: Vec<String>,
        /// The token's name, as Your agents lists it [default: salsa-dev-mcp-RANDOM].
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// How long it lives: 300 to 86400 seconds.
        #[arg(long, value_name = "SECONDS", default_value_t = 3600)]
        ttl_s: u64,
    },
}

#[derive(Subcommand)]
enum Bench {
    /// SSH sessions: open time, echo latency, flood throughput, PSS and orphans. Uses
    /// $SALSA_BIN, or the salsa binary next to this one.
    Ssh {
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
    /// Terminal state sync: echo and Ctrl-C latency, flood bandwidth and throughput,
    /// divergence over the fixtures and random streams, and PSS. Uses $SALSA_BIN, or the salsa
    /// binary next to this one; run from the repository root (for testdata/term).
    Term {
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
        /// What carries the bench's SWP connections.
        #[arg(long, value_enum, default_value = "wss")]
        transport: salsa_dev::client::Transport,
    },
    /// Terminal recording: spool throughput under a flood, lost records, how soon records are
    /// durable, and how fast a recording's cast is made. Uses $SALSA_BIN, or the salsa binary
    /// next to this one.
    Record {
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
    /// Desktop playback's records endpoint: a terminal session flooded until its
    /// recording holds 64 MB, then downloaded once from the API's recording_records to its
    /// end marker, with the edge's VmRSS sampled every 20 ms. Prints {"recording_bytes",
    /// "records_first_byte_ms", "records_mb_s", "records_rss_mb"}. Uses $SALSA_BIN, or the salsa
    /// binary next to this one.
    Playback {
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
    /// S7 for SSH: PSS per terminal and agent session with N of each open, vCPU per
    /// Gbps relayed by four floods at once, and with --cgroup-dir each class's heavy work's
    /// peaks (anon, pids, OOM kills) in its session cgroup.
    Density {
        /// The salsa binary to start (a wrapper that moves itself into a delegated cgroup, say):
        /// $SALSA_BIN, or the salsa binary next to this one, by default.
        #[arg(long, value_name = "PATH")]
        bin: Option<std::path::PathBuf>,
        /// salsa serve's own delegated cgroup, where each session gets a cgroup.
        #[arg(long, value_name = "DIR")]
        cgroup_dir: Option<std::path::PathBuf>,
        /// Terminal sessions held at once, and as many agent sessions.
        #[arg(long, value_name = "N", default_value_t = 40)]
        sessions: usize,
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
    /// The relay: a keystroke's echo in a terminal and a desktop that one node
    /// holds, resumed alternately at that node and through another node of the same `--dev`
    /// instance, and that each resume holds; and an agent's observe of a desktop, at that node and
    /// through the other alternately. Prints {"terminal": {"direct_ms", "relayed_ms",
    /// "added_p50_ms"}, "desktop": {…}, "observe": {…}, "resumed"}.
    Relay {
        /// The node that holds the sessions: its URL (https://HOST:PORT) or SWP URL.
        #[arg(long, value_name = "URL")]
        direct: String,
        /// Another node of the instance, through which the sessions are resumed.
        #[arg(long, value_name = "URL")]
        via: String,
        /// Accept the nodes' self-signed certificate.
        #[arg(long)]
        insecure: bool,
        /// The terminal target.
        #[arg(long, value_name = "TARGET")]
        terminal: Option<String>,
        /// The desktop target: a testenv VNC desktop, whose xterm echoes the keys.
        #[arg(long, value_name = "TARGET")]
        desktop: Option<String>,
        /// Rounds of (direct, relayed).
        #[arg(long, default_value_t = 2)]
        rounds: usize,
        /// Echoes in each leg.
        #[arg(long, default_value_t = 50)]
        samples: usize,
        /// Then hold the terminal through --via for up to N s, until its session ends: prints
        /// {"held": SESSION} first, and the report's "closed" says how it ended.
        #[arg(long, value_name = "N")]
        hold_s: Option<u64>,
        /// An agent's MCP observe of this desktop target, opened at
        /// --direct, then observed at --direct and through --via alternately: "observe" in the
        /// report.
        #[arg(long, value_name = "TARGET", requires_all = ["agent_file", "via_agent_file"])]
        observe: Option<String>,
        /// --observe's agent at --direct (a --dev node's dev-agent.json).
        #[arg(long, value_name = "FILE")]
        agent_file: Option<std::path::PathBuf>,
        /// --observe's agent at --via: the same principal (another --dev node's dev-agent.json).
        #[arg(long, value_name = "FILE")]
        via_agent_file: Option<std::path::PathBuf>,
        /// Connect for --direct to this address (its port kept), the URL's host still the
        /// `Host` and TLS name: a node of a login-mode cluster, whose URLs are all the public one.
        #[arg(long, value_name = "IP")]
        direct_at: Option<std::net::IpAddr>,
        /// Connect for --via to this address, as --direct-at.
        #[arg(long, value_name = "IP")]
        via_at: Option<std::net::IpAddr>,
        /// A header for the launches, redeems and WebSocket upgrades, such as 'Cookie: …' (a
        /// login-mode server's sign-in); repeat it for more.
        #[arg(long, value_name = "NAME: VALUE")]
        header: Vec<String>,
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
    /// The Phase 1 chaos suite: kill -9 of an adapter, the edge, the keys process, the dialer and
    /// salsa serve in turn, under N people's terminal sessions and launches begun all along,
    /// salsa serve started again after each death that stops it, as a service manager would; each
    /// SLO's figure, its target and whether it was met (docs/reports/slo.md).
    Chaos {
        /// The salsa binary to start: $SALSA_BIN, or the salsa binary next to this one, by
        /// default.
        #[arg(long, value_name = "PATH")]
        bin: Option<std::path::PathBuf>,
        /// People's terminal sessions held across each fault.
        #[arg(long, value_name = "N", default_value_t = 10)]
        sessions: usize,
        /// A fault to run, repeatable: all five, in the order listed, by default.
        #[arg(long, value_enum, value_name = "NAME")]
        fault: Vec<salsa_dev::bench::ChaosFault>,
        /// Also write the SLO report's Markdown to FILE.
        #[arg(long, value_name = "FILE")]
        report: Option<std::path::PathBuf>,
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
    /// T10, edge-restart survival: N terminal sessions held across kill -9 of the edge, each
    /// viewer resumed as its page would; how many resumed with their own shell, and how soon.
    /// With --desktops, desktops on a vnc testenv instead, each resumed from a key frame, and
    /// what the node's resyncs' bucket let through.
    Restart {
        /// The salsa binary to start: $SALSA_BIN, or the salsa binary next to this one, by
        /// default.
        #[arg(long, value_name = "PATH")]
        bin: Option<std::path::PathBuf>,
        /// Terminal sessions held across the kill.
        #[arg(long, value_name = "N", default_value_t = 200)]
        sessions: usize,
        /// Hold N desktops (over V, on a vnc testenv) across the kill instead of terminals.
        #[arg(long, value_name = "N")]
        desktops: Option<usize>,
        /// With --desktops, the server's `[resync] events_per_s`.
        #[arg(long, value_name = "R", requires = "desktops")]
        resyncs_per_s: Option<u32>,
        /// Print one JSON object (the only output format).
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum Fuzz {
    /// Write the terminal cases (gateway engine → diff) to stdout, for
    /// web/tests/fuzz/ghostty-web.ts.
    Term {
        /// How many seeds, from --seed-base.
        #[arg(long, default_value_t = 100_000)]
        cases: u64,
        #[arg(long, value_name = "S", default_value_t = 0)]
        seed_base: u64,
        /// Keep only the seeds with seed % N == I.
        #[arg(long, value_name = "I/N", default_value = "0/1", value_parser = parse_shard)]
        shard: (u64, u64),
        /// Grapheme clustering (mode 2027) on in both engines: evidence only.
        #[arg(long, value_name = "off|on", default_value = "off", value_parser = parse_on_off, action = clap::ArgAction::Set)]
        mode2027: bool,
        /// Corrupt one cell of each case's last expected screen; the harness must flag them all.
        #[arg(long)]
        self_test: bool,
        /// Make the cases in this process (a worker of the command without it).
        #[arg(long, hide = true)]
        worker: bool,
    },
}

/// `probe desktop`'s hold: `--end-file`, `--attend`, `--video-received`, `--link-kbps`,
/// `--link-lifts-ms`, `--ping-every-ms` and `--key-every-ms`, boxed:
/// they keep `Probe`'s size down.
#[derive(clap::Args)]
struct EndArgs {
    /// End the hold once FILE exists, or at --hold-ms: a check that has read what it needs of the
    /// open session (its dev stats) ends it then, and doesn't wait out the hold.
    #[arg(long, value_name = "FILE")]
    end_file: Option<std::path::PathBuf>,
    /// Through the hold, send a Pointer to X,Y with no button every MS ms: a person at the
    /// controls, whose input the edge hears (it sends the native rung's pictures unpaced), while
    /// a check draws what they would see with xdotool. A pointer that doesn't move changes
    /// nothing on the screen.
    #[arg(long, value_name = "X,Y,MS")]
    attend: Option<salsa_dev::desktop::Attend>,
    /// Over V, send VideoReceived for each VideoFrame as it arrives, with the time on
    /// the probe's own clock, as a page does, and say so in Hello: the server's rate control paces
    /// the native rung by them, from the first access unit.
    #[arg(long)]
    video_received: bool,
    /// Read what the server sends at no more than N kbit/s, as a link of that rate would carry
    /// it: the connection's buffers fill, and back up to the server. A message counts
    /// as arrived once the link would have carried it.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    link_kbps: Option<u64>,
    /// With --link-kbps: from MS after the first frame on, read what the server sends as it
    /// comes, as a link that got fast would (the rate grows back).
    #[arg(long, value_name = "MS", requires = "link_kbps")]
    link_lifts_ms: Option<u64>,
    /// From the first frame on, send a Ping every MS ms, and report each one's round trip
    /// (`pongs_ms`): how long a control message waits behind the picture.
    #[arg(long, value_name = "MS", value_parser = clap::value_parser!(u64).range(1..))]
    ping_every_ms: Option<u64>,
    /// From the first frame on, every MS ms send Visibility away then visible, which brings a V
    /// slot a key frame: a large access unit, often.
    #[arg(long, value_name = "MS", value_parser = clap::value_parser!(u64).range(1..))]
    key_every_ms: Option<u64>,
}

/// `probe desktop`'s sign-in flags, boxed: they keep `Probe`'s size down.
#[derive(clap::Args)]
struct SignInArgs {
    /// Answer a sign-in round (a prompt target's) from FILE: a JSON array of rounds, each an
    /// array of strings, as `probe term --answers` takes it. Without it, a round goes unanswered.
    #[arg(long, value_name = "FILE")]
    answers: Option<std::path::PathBuf>,
    /// Write one JSON line per control message from Open to its outcome to FILE, as `probe term
    /// --prompts-out` does: AuthPrompt, the AuthAnswers sent, Error and Opened.
    #[arg(long, value_name = "FILE")]
    prompts_out: Option<std::path::PathBuf>,
}

#[derive(Subcommand)]
enum Testenv {
    /// An unprivileged OpenSSH sshd on 127.0.0.1 that logs in as the current user, with
    /// certificates only: it trusts the user CAs in its user_ca_keys for the principals in its
    /// principals file, and presents a host certificate from its own host CA.
    Sshd {
        /// Print one JSON line: port, user, host_key_sha256, host_ca, user_ca_keys, principals,
        /// auth_log, log_file, pid, dir.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        options: salsa_dev::testenv::SshdOptions,
    },
    /// An SSH server on russh, on 127.0.0.1 and a free port, with scripted accounts that log in
    /// with a certificate, a password, keyboard-interactive prompts, or several in order, as the
    /// current user. Its host key is trusted by its pin. It runs until SIGTERM or SIGINT.
    Authsshd {
        /// The accounts, as JSON: {"accounts": [{"user", "methods", "password"?, "rounds"?,
        /// "offers"?}]}.
        #[arg(long, value_name = "FILE")]
        config: std::path::PathBuf,
        /// Print one JSON line once it listens: port, host_key_sha256, user_ca_keys, principals,
        /// auth_log, log_file, pid, dir.
        #[arg(long)]
        json: bool,
    },
    /// A test OIDC provider (Dex) on 127.0.0.1, with users alice, bob, carol and dave @example.test
    /// (password: password) and one client, salsa.
    Idp {
        /// Print one JSON line: issuer, client_id, client_secret_file, ca_file, users, port, pid,
        /// dir, log_file.
        #[arg(long)]
        json: bool,
        /// The client's redirect URI, such as https://localhost:8444/auth/oidc/callback.
        #[arg(long, value_name = "URL")]
        redirect_uri: String,
        /// Listen on this port [default: a free one].
        #[arg(long, value_name = "N")]
        port: Option<u16>,
    },
    /// An X desktop over VNC: Xvfb on a free display with an xterm running bash
    /// (PS1 'salsa-test$ '), and x11vnc on 127.0.0.1, with VNC authentication or none; or
    /// TigerVNC's Xvnc, the X server and the VNC server in one. It runs until SIGTERM
    /// or SIGINT, then stops them and removes its directory.
    Vnc {
        /// The X screen, each side 64–4096.
        #[arg(long, value_name = "WxH", default_value = "1024x768", value_parser = salsa_dev::vnc::parse_size)]
        size: (u16, u16),
        /// VNC authentication with this file's first line as the password; security type None
        /// without it.
        #[arg(long, value_name = "FILE")]
        password_file: Option<std::path::PathBuf>,
        /// The VNC server.
        #[arg(long, value_enum, default_value = "x11vnc")]
        server: salsa_dev::vnc::VncServer,
        /// The RFB version TigerVNC speaks: 3.3 is its -Protocol3.3.
        #[arg(long, value_enum, default_value = "3.8")]
        rfb: salsa_dev::vnc::RfbVersion,
        /// TigerVNC's security type: default (VNC authentication with --password-file, None
        /// without), VeNCrypt's x509none, x509vnc (with --password-file) or x509plain (users
        /// checked through PAM's service vnc), each with a fresh certificate for the name
        /// localhost alone, signed by a fresh CA, whose SHA-256 the JSON line gives as cert_sha256
        /// and the CA's PEM file as cert_ca; or tlsvnc (anonymous TLS, with --password-file).
        #[arg(long, value_enum, default_value = "default")]
        security: salsa_dev::vnc::VncSecurity,
        /// TigerVNC's -RawKeyboard: a key sent as QEMU's Extended Key Event is typed by its
        /// scancode, in the server's (US) layout, as QEMU types it.
        #[arg(long)]
        raw_keyboard: bool,
        /// Print one JSON line once the VNC server listens: port, display, width, height,
        /// password, server, rfb, security, cert_sha256 and cert_ca (null without an X.509
        /// security type), raw_keyboard, pid, dir, log_file.
        #[arg(long)]
        json: bool,
    },
    /// An X desktop over RDP: Xvfb on a free display with an xterm running bash
    /// (PS1 'salsa-test$ '), and FreeRDP's shadow server on 127.0.0.1 with NLA, its own
    /// self-signed certificate, GFX with one codec, and relative mouse input. It runs until
    /// SIGTERM or SIGINT, then stops them and removes its directory.
    Rdp {
        /// The X screen, each side 200–4096.
        #[arg(long, value_name = "WxH", default_value = "1024x768", value_parser = salsa_dev::rdp::parse_size)]
        size: (u16, u16),
        /// What the shadow server sends: planar (Planar alone), progressive
        /// (RemoteFX Progressive alone, a whole screen a frame), avc420 (AVC420 to a client that
        /// allows AVC, Planar otherwise; needs --gfx-reset), avc444 (AVC444v2 to a client that
        /// allows AVC, Planar otherwise), legacy (no graphics pipeline: Bitmap Updates, as a
        /// legacy host such as xrdp 0.9 sends), legacy-rfx and legacy-nsc (no graphics pipeline:
        /// RemoteFX or NSCodec surface bits) or cavideo (RemoteFX inside GFX).
        #[arg(long, value_name = "CODEC", default_value = "planar", value_parser = salsa_dev::rdp::GfxCodec::parse)]
        codec: salsa_dev::rdp::GfxCodec,
        /// Run the dev shell's patched shadow server ($SALSA_SHADOW_GFX_RESET), which resets its
        /// graphics pipeline in-channel when a client re-advertises, as MS-RDPEGFX allows
        /// from GFX 10.3; Windows doesn't. The stock server confirms and draws on.
        #[arg(long)]
        gfx_reset: bool,
        /// Play sound: make DIR/audio.fifo, whose signed 16-bit stereo PCM at 44,100 Hz
        /// the patched shadow server plays to its clients' RDPSND (`salsa-dev tone` writes it).
        /// Implies --gfx-reset, since only the patched server has the source.
        #[arg(long)]
        audio: bool,
        /// AAC passthrough: --audio, with the server offering AAC as well as PCM, and sending
        /// one raw AAC-LC access unit a wave, as Windows Server 2025 does. Without it the server
        /// offers PCM alone.
        #[arg(long)]
        aac: bool,
        /// A desktop that resizes: TigerVNC's Xvnc in place of Xvfb, and the patched
        /// shadow server's Display Control channel, whose monitor layouts resize the X screen.
        /// Implies --gfx-reset; --size is the starting screen.
        #[arg(long)]
        resize: bool,
        /// The account's password: this file's first line. Required; checked after --gfx-reset's
        /// shadow server, so that a dev shell without it is named first.
        #[arg(long, value_name = "FILE")]
        password_file: Option<std::path::PathBuf>,
        /// The account's user, with no domain.
        #[arg(long, value_name = "NAME", default_value = salsa_dev::rdp::DEFAULT_USER)]
        user: String,
        /// Accept Kerberos: FILE is `testenv kdc --json`'s output, whose keytab and
        /// krb5.conf the patched server takes. The SAM file stays, so NTLM works too. Implies
        /// --gfx-reset.
        #[arg(long, value_name = "FILE")]
        kerberos: Option<std::path::PathBuf>,
        /// Refuse Restricted Admin: FreeRDP's -restricted-admin.
        #[arg(long)]
        no_restricted_admin: bool,
        /// Offer TLS alone, no NLA, as xrdp does (xrdp hosts): FreeRDP's `/sec:tls -auth`. The
        /// shadow server then checks no password: any account the Client Info PDU names opens.
        #[arg(long, conflicts_with = "kerberos")]
        tls: bool,
        /// Serve the same display over VNC too (`just demo-local`): x11vnc on 127.0.0.1 with VNC
        /// authentication, this file's first line being the password.
        #[arg(long, value_name = "FILE")]
        vnc_password_file: Option<std::path::PathBuf>,
        /// The xterm's HOME and working directory [default: the testenv's own directory].
        #[arg(long, value_name = "DIR")]
        home: Option<std::path::PathBuf>,
        /// Print one JSON line once the shadow server listens: port, display, width, height,
        /// codec, gfx_reset, user, cert_sha256, pid, server_pid, dir, log_file, audio_fifo
        /// (null without --audio), resize, kerberos, spn (null without --kerberos),
        /// restricted_admin, tls and vnc_port (null without --vnc-password-file).
        #[arg(long)]
        json: bool,
    },
    /// A Kerberos realm, SALSA.TEST: MIT's KDC from the dev shell ($SALSA_KDC_BIN,
    /// patched as AD's AS-REP is) on 127.0.0.1, its keytab for TERMSRV/localhost, and a KDC proxy
    /// (MS-KKDCP) over HTTPS beside it. It runs until SIGTERM or SIGINT, then stops them and
    /// removes its directory.
    Kdc {
        /// An account NAME@SALSA.TEST whose password is FILE's first line. Repeatable.
        #[arg(long = "account", value_name = "NAME=FILE")]
        accounts: Vec<String>,
        /// Print one JSON line once both listen: realm, kdc, kdc_port, proxy, proxy_port,
        /// proxy_cert_sha256, keytab, krb5_conf, spn, accounts, pid, kdc_pid, host_kdc_port,
        /// host_kdc_pid, host_kdc_log, dir, log_file and proxy_log.
        #[arg(long)]
        json: bool,
    },
    /// A stand-in for an RDS farm's connection broker, on 127.0.0.1 and a
    /// free port: NLA with NTLM for one account, the connection sequence to licensing, then a
    /// Server Redirection PDU to --to-fqdn, and it closes. Its certificate is fresh and
    /// self-signed; its log has a JSON line a connection. It runs until SIGTERM or SIGINT.
    RdpBroker {
        /// The account's password: FILE's first line.
        #[arg(long, value_name = "FILE")]
        password_file: std::path::PathBuf,
        /// The account's user.
        #[arg(long, default_value = salsa_dev::rdp::DEFAULT_USER)]
        user: String,
        /// The session host the redirect names by FQDN (TargetFQDN). Without it the redirect
        /// names an address alone, which Salsa refuses.
        #[arg(long, value_name = "FQDN")]
        to_fqdn: Option<String>,
        /// The redirect's address (TargetNetAddress).
        #[arg(long, value_name = "ADDRESS", default_value = "127.0.0.1")]
        to_address: String,
        /// The session id the redirect names.
        #[arg(long, default_value_t = 7)]
        session_id: u32,
        /// The routing token: the load-balancing information is `Cookie: msts=TOKEN` and CRLF.
        #[arg(long, value_name = "TOKEN", default_value = "3640205228.15629.0000")]
        routing_token: String,
        /// Print one JSON line once it listens: port, cert_sha256, log_file, pid.
        #[arg(long)]
        json: bool,
    },
    /// A stand-in for a sandbox host's HTTPS front, such as E2B's: TLS with a fresh
    /// self-signed certificate (for localhost, 127.0.0.1 and the listen address); a request
    /// without every --require-header gets 403 (body "missing or wrong header"); the others go to
    /// --to untouched, head and all, so the WebSocket server there (websockify, websocat) answers.
    /// Its log has a JSON line per request (at, path, headers: the names, lowercase and sorted,
    /// protocol, status) and per closed connection (at, bytes_up, bytes_down), never a value.
    /// SIGUSR1 drops every connection it relays at once, with no goodbye, as a sandbox paused by
    /// its provider does, and logs (at, dropped); it keeps listening. It runs until SIGTERM or
    /// SIGINT, then removes its directory.
    Wsproxy {
        /// The server behind it: HOST:PORT.
        #[arg(long, value_name = "HOST:PORT")]
        to: String,
        /// Where it listens.
        #[arg(long, value_name = "ADDR:PORT", default_value = "127.0.0.1:0")]
        listen: std::net::SocketAddr,
        /// A header every request must carry with exactly this value; repeatable.
        #[arg(long = "require-header", value_name = "NAME=VALUE")]
        require: Vec<String>,
        /// Print one JSON line once listening: port, addr, cert_sha256, log_file, pid and dir.
        #[arg(long)]
        json: bool,
    },
    /// A stand-in for a Proxmox VE node's API, for its console flows (Proxmox consoles): TLS with a
    /// fresh self-signed certificate; node pve with VM 100 (running: its console is --vnc's VNC
    /// server), container 101 (running: its console is a shell on a PTY) and VM 102 (stopped).
    /// Every request needs Authorization with exactly --token-file's line. It serves each guest's
    /// status/current, vncproxy and termproxy (a ticket for one WebSocket), and vncwebsocket (RFB
    /// for a VM, termproxy's framing for a terminal), answering as a Proxmox VE 8.4 does. Its log
    /// has a JSON line per request (at, method, path, status, headers: the names) and per console
    /// ended (at, console, bytes_up, bytes_down), never a value or a ticket. It runs until SIGTERM
    /// or SIGINT, then removes its directory.
    Proxmox {
        /// A file whose first line is the Authorization it wants:
        /// PVEAPIToken=USER@REALM!TOKENID=SECRET.
        #[arg(long, value_name = "FILE")]
        token_file: std::path::PathBuf,
        /// VM 100's VNC server: HOST:PORT. Without one, its console's WebSocket ends at once.
        #[arg(long, value_name = "HOST:PORT")]
        vnc: Option<String>,
        /// A file whose first line is that VNC server's password, which vncproxy answers as the
        /// ticket's password.
        #[arg(long, value_name = "FILE")]
        vnc_password_file: Option<std::path::PathBuf>,
        /// The token may open consoles (VM.Console) and not read a guest's status (VM.Audit):
        /// status/current answers 403.
        #[arg(long)]
        no_audit: bool,
        /// Where it listens.
        #[arg(long, value_name = "ADDR:PORT", default_value = "127.0.0.1:0")]
        listen: std::net::SocketAddr,
        /// Print one JSON line once listening: port, addr, cert_sha256, log_file, pid, dir, node,
        /// vm, container and stopped.
        #[arg(long)]
        json: bool,
    },
    /// A TCP relay that makes a host slow, for testing races (an answer that arrives after the
    /// form changed): nothing passes either way for each connection's first --ms milliseconds,
    /// then it connects to --to and relays both directions untouched (a --to that refuses closes
    /// the connection then). Its log has a JSON line per closed connection (at, connected,
    /// bytes_up, bytes_down). It runs until SIGTERM or SIGINT, then removes its directory.
    Delay {
        /// The host behind it: HOST:PORT.
        #[arg(long, value_name = "HOST:PORT")]
        to: String,
        /// How long each connection is held, in milliseconds.
        #[arg(long, value_name = "N")]
        ms: u64,
        /// Where it listens.
        #[arg(long, value_name = "ADDR:PORT", default_value = "127.0.0.1:0")]
        listen: std::net::SocketAddr,
        /// Print one JSON line once listening: port, addr, to, ms, log_file, pid and dir.
        #[arg(long)]
        json: bool,
    },
    /// A stand-in S3 bucket with Object Lock, for salsa serve's [storage] (salsa-devkit's FakeS3:
    /// in memory, over HTTPS on 127.0.0.1 and a free port with a test CA's certificate, checking
    /// each request's SigV4, keeping Object Lock's rules). Its directory holds ca.pem, secret and
    /// storage.toml, the [storage] table to give `just dev-ssh` as SALSA_DEV_TOML=FILE; it prints
    /// the table. `testenv s3-fault --dir DIR` changes its faults while it runs. It runs until
    /// SIGTERM or SIGINT, then removes its directory and what the bucket held.
    S3 {
        /// Print one JSON line once listening: port, url, bucket, region, access_key_id, secret,
        /// secret_access_key_file, ca_file, storage_toml, control, pid and dir.
        #[arg(long)]
        json: bool,
    },
    /// Changes a running `testenv s3`'s faults, and prints one JSON line: the faults in force
    /// (down, object_lock, put_delay_ms, lose_puts), the PUTs taken, and each key's versions and
    /// newest size (objects).
    S3Fault {
        /// The testenv's directory: the dir its --json prints.
        #[arg(long, value_name = "DIR")]
        dir: std::path::PathBuf,
        #[command(subcommand)]
        fault: salsa_dev::s3env::Fault,
    },
    /// A fresh test CA and a server certificate it signs, valid for 90 days, for salsa serve's
    /// [tls]: DIR/ca.pem, DIR/cert.pem and DIR/key.pem (mode 0600). Prints one JSON line:
    /// ca_file, cert_file, key_file, names, ips and sha256 (the certificate's).
    Cert {
        /// Where to write the files; made 0700 if needed. Existing files are never replaced.
        #[arg(long, value_name = "DIR")]
        dir: std::path::PathBuf,
        /// A DNS name the certificate covers; the first is its CN. Repeatable.
        #[arg(long = "name", value_name = "HOST", required = true)]
        names: Vec<String>,
        /// An IP address the certificate covers. Repeatable.
        #[arg(long = "ip", value_name = "ADDR")]
        ips: Vec<std::net::IpAddr>,
    },
}

/// Runs sshd in a user namespace (see `salsa_dev::testenv`). Internal.
#[derive(clap::Args)]
struct UsernsHelper {
    group_file: std::path::PathBuf,
    program: std::path::PathBuf,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<std::ffi::OsString>,
}

// The command line is parsed once: a boxed variant would buy nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Probe {
    /// Launch a target and complete an SWP handshake with its ticket (never opening it), then
    /// time Ping → Pong round trips, one at a time.
    Hello {
        /// The SWP endpoint, such as wss://127.0.0.1:8443/swp.
        #[arg(long)]
        url: String,
        /// The target to launch.
        #[arg(long, value_name = "NAME")]
        target: String,
        /// Accept any server certificate (the dev certificate is self-signed).
        #[arg(long)]
        insecure: bool,
        /// How many pings to time.
        #[arg(long, default_value_t = 200)]
        count: usize,
        /// What carries the SWP connection. Over webtransport it pins the certificate hashes
        /// that redeeming the ticket answered.
        #[arg(long, value_enum, default_value = "wss")]
        transport: salsa_dev::client::Transport,
        /// Print one JSON object instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// Open a desktop session on a vnc target: wait for its first frame, optionally type
    /// into it, hold it, then Close it; print one JSON line of what came.
    Desktop {
        /// The SWP endpoint, such as wss://127.0.0.1:8443/swp.
        #[arg(long)]
        url: String,
        /// The target's name.
        #[arg(long, value_name = "NAME")]
        target: String,
        /// Accept any server certificate (the dev certificate is self-signed).
        #[arg(long)]
        insecure: bool,
        /// How long to hold the session after its first frame (and the typing), in milliseconds.
        #[arg(long, value_name = "N", default_value_t = 0)]
        hold_ms: u64,
        /// Move the pointer to (100, 100), over the testenv's xterm, then type TEXT and Return as
        /// keysyms.
        #[arg(long = "type", value_name = "TEXT")]
        type_text: Option<String>,
        /// Write {"session_id": S} to FILE once the session opens and its first frame comes.
        #[arg(long, value_name = "FILE")]
        session_file: Option<std::path::PathBuf>,
        /// Succeed only if Open fails with this error code.
        #[arg(long, value_name = "CODE")]
        expect_error: Option<String>,
        /// Send Open's egress: v (H.264 on channel 17), rects (channel 16) or
        /// passthrough (channel 16, which the probe composes with salsa frame's model,
        /// sending Presented after each FrameEnd), or stills, which an Open is refused
        /// (for a check to see it). Without it, none is sent, and the server's default (v)
        /// applies.
        #[arg(long, value_name = "EGRESS", value_parser = ["v", "rects", "passthrough", "stills"])]
        egress: Option<String>,
        /// With --egress passthrough, send no Presented: the target's acks stall.
        #[arg(long)]
        no_present: bool,
        /// With --egress passthrough, send no Received: the frames go overdue, and the
        /// acks follow the presents.
        #[arg(long)]
        no_received: bool,
        /// With --egress passthrough, send each Presented N ms after the frame is applied, in
        /// order, as a page presents at its next animation frame.
        #[arg(long, value_name = "N", default_value_t = 0)]
        present_delay_ms: u64,
        /// N ms after the first frame, drop the connection without Close, wait --drop-for-ms,
        /// and resume: over passthrough with the display_seq held, keeping the picture.
        #[arg(long, value_name = "N")]
        drop_at_ms: Option<u64>,
        /// With --drop-at-ms, how long the connection stays dropped.
        #[arg(long, value_name = "M", default_value_t = 0, requires = "drop_at_ms")]
        drop_for_ms: u64,
        /// With --drop-at-ms, resume without display_seq, as a page without its picture does.
        #[arg(long, requires = "drop_at_ms")]
        drop_fresh: bool,
        /// Resume a connection the server lost during the hold, as a page does (edge-restart
        /// survival): every 200 ms for up to 30 s. The JSON's `losses` lists each.
        #[arg(long)]
        resume_on_loss: bool,
        /// Send Visibility hidden N ms after the first frame.
        #[arg(long, value_name = "N")]
        hide_at_ms: Option<u64>,
        /// Send Visibility away N ms after the first frame.
        #[arg(long, value_name = "N")]
        away_at_ms: Option<u64>,
        /// Send Visibility visible N ms after the first frame.
        #[arg(long, value_name = "N")]
        show_at_ms: Option<u64>,
        /// Send Lost N ms after the first frame.
        #[arg(long, value_name = "N")]
        lost_at_ms: Option<u64>,
        /// With --type, type as set-1 scancodes on a US layout, for an rdp target:
        /// letters, digits, space and -=[];',./\` with Left Shift around shifted characters.
        #[arg(long, requires = "type_text")]
        scancodes: bool,
        /// With --type as keysyms, press Left Shift around each character that needs Shift on a
        /// US layout, as a person's typing does.
        #[arg(long, requires = "type_text", conflicts_with = "scancodes")]
        with_shift: bool,
        /// With --type as keysyms, each KeySym carries the US scancode of TEXT's character at its
        /// place, as a page on another layout sends them (the VNC keyboard extensions: QEMU's
        /// Extended Key Event): TEXT has --type's length, and unshifted characters only.
        #[arg(long, value_name = "TEXT", requires = "type_text", conflicts_with_all = ["scancodes", "with_shift"])]
        codes_of: Option<String>,
        /// Send TEXT as a clipboard Text once the session is open, before --type's keys.
        #[arg(long, value_name = "TEXT", conflicts_with = "clipboard_send_file")]
        clipboard_send: Option<String>,
        /// As --clipboard-send, with FILE's contents, which must be UTF-8.
        #[arg(long, value_name = "FILE")]
        clipboard_send_file: Option<std::path::PathBuf>,
        /// Send a clipboard Rich (the rich clipboard) in --clipboard-send's place: its text, if
        /// there is one, and HTML.
        #[arg(long, value_name = "HTML")]
        clipboard_send_html: Option<String>,
        /// Send a clipboard Rich with FILE's PNG (and --clipboard-send's text and
        /// --clipboard-send-html's HTML, if given).
        #[arg(long, value_name = "FILE")]
        clipboard_send_png: Option<std::path::PathBuf>,
        /// End once N clipboard Texts have arrived, or at --hold-ms.
        #[arg(long, value_name = "N")]
        until_clipboard: Option<u64>,
        /// --end-file.
        #[command(flatten)]
        end: Box<EndArgs>,
        /// Send Open's size: the desktop an rdp target asks its server for.
        #[arg(long, value_name = "WxH", value_parser = parse_desktop_size)]
        size: Option<[u16; 2]>,
        /// Send ID as Open's keyboard, as it is: an rdp target connects with that
        /// layout. An id the server doesn't know is refused with invalid_value.
        #[arg(long, value_name = "ID")]
        keyboard: Option<String>,
        /// Send a Sync of N (0–255) once the session is open, before --clipboard-send's
        /// text and --type's keys; repeat it for more, sent in order. Over 15 is refused.
        #[arg(long = "sync", value_name = "N")]
        syncs: Vec<u8>,
        /// Send a Pointer at X,Y with BUTTONS and SEQ, VIA stream or datagram, once the first frame
        /// has come and before --type's keys; repeat it for more, sent in order. A
        /// datagram needs --transport webtransport.
        #[arg(long = "pointer", value_name = "X,Y,BUTTONS,SEQ,VIA")]
        pointers: Vec<salsa_dev::desktop::PointerStep>,
        /// The time between two --pointer steps, in ms.
        #[arg(long, value_name = "N", default_value_t = 100)]
        pointer_gap_ms: u64,
        /// Send these bytes (hex) as one datagram after the --pointer steps: over
        /// webtransport only. Repeat it for more.
        #[arg(long = "raw-datagram", value_name = "HEX", value_parser = parse_hex)]
        raw_datagrams: Vec<Vec<u8>>,
        /// Succeed only if the server closes the connection with CODE.
        #[arg(long, value_name = "CODE")]
        expect_close: Option<u16>,
        /// Send Open's audio, opus: an rdp session sends its sound on channel 7, which
        /// the probe decodes and reports as `audio`.
        #[arg(long)]
        audio: bool,
        /// Send Open's audio as aac (AAC passthrough), with or without --audio: an rdp session
        /// whose host offers AAC passes it through as AacFrames, which the probe counts (it
        /// doesn't decode them) and reports in `audio` as `aac_frames`, `aac_bytes` and
        /// `aac_config`.
        #[arg(long)]
        audio_aac: bool,
        /// Discard every N-th channel-7 datagram received, before anything else, as a lossy link
        /// would.
        #[arg(long, value_name = "N", default_value_t = 0)]
        drop_audio_every: u64,
        /// Send one AudioDelay of MS (0–2000) after the first OpusFrame.
        #[arg(long, value_name = "MS")]
        audio_delay: Option<u16>,
        /// Send Open's scale N (100–500): the desktop scale factor, in percent, for an
        /// rdp desktop opened at --size.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(100..=500))]
        scale: Option<u16>,
        /// Send a Resize of W x H at scale S once the first frame has come, after --pointer's and
        /// before --type's keys; repeat it for more, sent in order, --resize-gap-ms
        /// apart. The width is even and each side 200–8192; the scale 100–500.
        #[arg(long = "resize", value_name = "WxH@S")]
        resizes: Vec<salsa_dev::desktop::ResizeStep>,
        /// The time between two --resize steps, in ms.
        #[arg(long, value_name = "N", default_value_t = 100)]
        resize_gap_ms: u64,
        /// Send each --resize once the one before has been shown (the first frame of its size),
        /// or 10 s after it, in place of the gap; and count --hold-ms from the last one's showing.
        #[arg(long)]
        resize_wait: bool,
        /// A prompt target's sign-in.
        #[command(flatten)]
        signin: Box<SignInArgs>,
        /// What carries the SWP connection.
        #[arg(long, value_enum, default_value = "wss")]
        transport: salsa_dev::client::Transport,
    },
    /// Watch an agent's session: launch {"join": ID}, join, and run a script of JSON
    /// steps while taking every message; write DIR/session.json, DIR/events.jsonl and, for a
    /// terminal, DIR/screen.json.
    Watch {
        /// The SWP endpoint, such as wss://127.0.0.1:8443/swp (not with --live, whose ticket
        /// names its own).
        #[arg(long, required_unless_present = "live")]
        url: Option<String>,
        /// Accept any server certificate (the dev certificate is self-signed).
        #[arg(long)]
        insecure: bool,
        /// A header for the launch, the redeem, the WebSocket upgrade and the lease's POSTs, such
        /// as 'Cookie: …'; repeat it for more.
        #[arg(long = "header", value_name = "NAME: VALUE")]
        headers: Vec<String>,
        /// The watch id: an agent desktop session's handle, or HANDLE/JOB.
        #[arg(long, value_name = "ID")]
        join: String,
        /// Send Join's egress: v, rects or stills. Without it, none is sent (the
        /// server's default, v).
        #[arg(long, value_name = "EGRESS", value_parser = ["v", "rects", "stills"])]
        egress: Option<String>,
        /// What carries the SWP connection.
        #[arg(long, value_enum, default_value_t)]
        transport: salsa_dev::client::Transport,
        /// SO_RCVBUF on the TCP socket, set before it connects, or over WebTransport the
        /// QUIC connection's receive window: a small one backs up the server's queue as soon as
        /// the probe stalls.
        #[arg(long, value_name = "BYTES")]
        rcvbuf: Option<u32>,
        /// Read video and stills no faster than a link of N kbit/s carries them: with a small
        /// --rcvbuf, the server's queue to the probe is a slow link's.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
        link_kbps: Option<u64>,
        /// Send VideoReceived for each VideoFrame as it arrives, and say so in Hello, as a page
        /// does: the server measures the watcher's link by them.
        #[arg(long)]
        video_received: bool,
        /// Decode each VideoFrame with salsa frame's decoder, from each VideoConfig; write
        /// DIR/video.json and the newest still, DIR/still.jpg, at the end.
        #[arg(long)]
        decode: bool,
        /// A live view: instead of a launch, call the app-only MCP tool
        /// live_view_ticket as --agent-file's agent, with a key of the probe's, write
        /// DIR/ticket.json, and connect to its url with client_mode lite.
        #[arg(long, requires = "agent_file")]
        live: bool,
        /// The agent file for --live (salsa serve --dev's dev-agent.json).
        #[arg(long, value_name = "FILE")]
        agent_file: Option<std::path::PathBuf>,
        /// --live's run_id, for a session opened in a run.
        #[arg(long, requires = "live")]
        run_id: Option<String>,
        /// --live: connect here instead of the ticket's url (a check sends a view ticket to /swp).
        #[arg(long, requires = "live", value_name = "URL")]
        live_url: Option<String>,
        /// The Origin header of the WebSocket upgrade, and of nothing else.
        #[arg(long, value_name = "ORIGIN")]
        origin: Option<String>,
        /// Succeed only if the join fails with this code (a launch's 404 is unknown_session); the
        /// report is `{"error", "message"}`, the message the server's, or null.
        #[arg(long, value_name = "CODE")]
        expect_error: Option<String>,
        /// The script: one JSON step per line.
        #[arg(long, value_name = "FILE")]
        script: std::path::PathBuf,
        /// Where session.json, events.jsonl and screen.json go.
        #[arg(long, value_name = "DIR")]
        out: std::path::PathBuf,
    },
    /// Open a terminal session on a target, then end it: by default, wait for the first output,
    /// send `exit`, and wait for Closed.
    Term {
        /// The SWP endpoint, such as wss://127.0.0.1:8443/swp.
        #[arg(long)]
        url: String,
        /// Accept any server certificate (the dev certificate is self-signed).
        #[arg(long)]
        insecure: bool,
        /// The target's name.
        #[arg(long, required_unless_present = "join", conflicts_with = "join")]
        target: Option<String>,
        /// Join this session as a viewer instead of opening one: wait for the first diff, then
        /// close the connection (or, with --expect-error, expect Join to fail).
        #[arg(long, value_name = "SESSION_ID", conflicts_with_all = ["open_then_close", "open_then_drop", "cmd", "script"])]
        join: Option<String>,
        /// A header for the launch, the redeem and the WebSocket upgrade, such as 'Cookie: …' or
        /// 'Origin: …'; repeat it for more.
        #[arg(long = "header", value_name = "NAME: VALUE")]
        headers: Vec<String>,
        /// Connect to ADDR when the URL's host and port are HOST:PORT, as curl's --resolve does.
        /// TLS (SNI) and the Host header keep the URL's host.
        #[arg(long, value_name = "HOST:PORT:ADDR")]
        resolve: Option<String>,
        /// What carries the SWP connection.
        #[arg(long, value_enum, default_value = "wss")]
        transport: salsa_dev::client::Transport,
        /// The terminal's size.
        #[arg(long, value_name = "COLSxROWS", default_value = "80x24", value_parser = parse_size)]
        size: (u16, u16),
        /// Succeed only if Open (or Join) fails with this error code.
        #[arg(long, value_name = "CODE", conflicts_with_all = ["open_then_close", "open_then_drop", "cmd", "script"])]
        expect_error: Option<String>,
        /// Type this command and Enter, wait until no diff arrives for 500 ms, write every
        /// diff's data to --dump-diffs, then Close.
        #[arg(long, value_name = "STRING", requires = "dump_diffs", conflicts_with_all = ["open_then_close", "open_then_drop", "script"])]
        cmd: Option<String>,
        /// Run the steps in this script (JSON lines; see `salsa_dev::script`), writing what the
        /// client received to --out, then Close.
        #[arg(long, value_name = "FILE", requires = "out", conflicts_with_all = ["open_then_close", "open_then_drop"])]
        script: Option<std::path::PathBuf>,
        /// Where --script writes session.json, events.jsonl, snapshots and saved endpoints.
        #[arg(long, value_name = "DIR", requires = "script")]
        out: Option<std::path::PathBuf>,
        /// Where --cmd or --script writes the concatenated data of the diffs it received.
        #[arg(long, value_name = "FILE")]
        dump_diffs: Option<std::path::PathBuf>,
        /// After the first output, hold, then send Close and wait for Closed.
        #[arg(long, conflicts_with = "open_then_drop")]
        open_then_close: bool,
        /// After the first output, hold, then drop the TCP connection without a Close.
        #[arg(long)]
        open_then_drop: bool,
        /// How long to hold the session open, in milliseconds.
        #[arg(long, value_name = "N", default_value_t = 0)]
        hold_ms: u64,
        /// Answer the target's keyboard-interactive prompts from FILE: a JSON array of rounds,
        /// each an array of strings. The n-th prompt gets the n-th entry, as given; with none
        /// left, it isn't answered.
        #[arg(long, value_name = "FILE")]
        answers: Option<std::path::PathBuf>,
        /// Write one JSON line per control message from Open to its outcome (pings aside) to
        /// FILE: AuthPrompt, the AuthAnswers sent (their count), Error and Opened, each with t_ms
        /// from Open.
        #[arg(long, value_name = "FILE")]
        prompts_out: Option<std::path::PathBuf>,
        /// At the first prompt, drop the TCP connection without a Close, print
        /// {"dropped_at_round": N}, and exit 0.
        #[arg(long)]
        drop_at_prompt: bool,
        /// Print one JSON object instead of a summary.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Command::Fuzz(Fuzz::Term {
        cases,
        seed_base,
        shard,
        mode2027,
        self_test,
        worker,
    }) = cli.command
    {
        let options = salsa_dev::fuzz::Options {
            cases,
            seed_base,
            shard,
            mode2027,
            self_test,
        };
        let stdout = std::io::BufWriter::with_capacity(1 << 20, std::io::stdout().lock());
        let run = if worker {
            salsa_dev::fuzz::run_worker
        } else {
            salsa_dev::fuzz::run
        };
        return match run(&options, stdout) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("salsa-dev fuzz term: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Fleet(args) = &cli.command {
        return match salsa_dev::fleet::main(args.clone()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("salsa-dev fleet: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Seed(sizes) = &cli.command {
        return match salsa_dev::seed::seed(sizes) {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("salsa-dev seed: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Rec(Rec::Rewrite {
        state_dir,
        recording,
        replace,
    }) = &cli.command
    {
        return match salsa_dev::rec::rewrite(
            state_dir,
            recording,
            replace[0].as_bytes(),
            replace[1].as_bytes(),
        ) {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("salsa-dev rec rewrite: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Rec(Rec::Picture {
        state_dir,
        recording,
        at_ms,
        rgb,
    }) = &cli.command
    {
        return match salsa_dev::picture::picture(state_dir, recording, *at_ms, rgb.as_deref()) {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("salsa-dev rec picture: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Rec(Rec::Frames {
        state_dir,
        recording,
    }) = &cli.command
    {
        return match salsa_dev::picture::frames(state_dir, recording) {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("salsa-dev rec frames: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Rec(Rec::Sound {
        state_dir,
        recording,
    }) = &cli.command
    {
        return match salsa_dev::sound::recorded(state_dir, recording) {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("salsa-dev rec sound: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::Gfx(Gfx::Replay {
        file,
        json,
        png,
        rgb,
        ops,
        swp,
        frames,
        profile,
    }) = &cli.command
    {
        let args = salsa_dev::gfx::Replay {
            profile: *profile,
            file: file.clone(),
            json: *json,
            png: png.clone(),
            rgb: rgb.clone(),
            ops: ops.clone(),
            swp: swp.clone(),
            frames: *frames,
        };
        return match salsa_dev::gfx::replay(&args) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("salsa-dev gfx replay: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    if let Command::QueryProbe { out, repeat } = &cli.command {
        return match salsa_dev::query_probe::run(out, *repeat) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("salsa-dev query-probe: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    // `--codec avc420` needs the patched server, named before the rest.
    if let Command::Testenv(Testenv::Rdp {
        codec,
        gfx_reset,
        audio,
        aac,
        resize,
        ..
    }) = &cli.command
        && codec.needs_gfx_reset()
        && !gfx_reset
        && !audio
        && !aac
        && !resize
    {
        eprintln!(
            "salsa-dev testenv rdp: {}",
            salsa_dev::rdp::AVC420_NEEDS_RESET
        );
        return ExitCode::FAILURE;
    }
    // `testenv rdp --gfx-reset` needs the dev shell's patched server, and
    // so do `--audio`, `--aac` and `--resize`.
    if let Command::Testenv(Testenv::Rdp {
        gfx_reset,
        audio,
        aac,
        resize,
        kerberos,
        ..
    }) = &cli.command
        && (*gfx_reset || *audio || *aac || *resize || kerberos.is_some())
        && salsa_dev::rdp::shadow_server(true).is_err()
    {
        eprintln!(
            "salsa-dev testenv rdp: {}",
            salsa_dev::rdp::GFX_RESET_MISSING
        );
        return ExitCode::FAILURE;
    }
    // Before the runtime starts any threads: a sandbox is applied while the process is one
    // thread.
    if let Command::Sandbox(args) = &cli.command {
        let inputs = &args.inputs;
        let line = match (&args.op, &args.arg) {
            (Some(op), Some(arg)) if !args.describe => salsa_dev::sandbox::probe(inputs, op, arg),
            _ => salsa_dev::sandbox::describe(inputs),
        };
        return match line {
            Ok(line) => {
                println!("{line}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("salsa-dev sandbox: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    // Before the runtime starts any threads: unsharing a user namespace needs a single thread.
    if let Command::UsernsHelper(h) = cli.command {
        let Err(e) = salsa_dev::testenv::userns_exec(&h.group_file, &h.program, &h.args);
        eprintln!("salsa-dev: {e:#}");
        return ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("salsa-dev: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(async {
        let server = match &cli.command {
            Command::Probe(Probe::Term {
                headers, resolve, ..
            }) => Some((headers, resolve)),
            Command::Ticket(ticket) => Some((&ticket.args().headers, &ticket.args().resolve)),
            _ => None,
        };
        // `--transport`, for every connection this process makes.
        let transport = match &cli.command {
            Command::Probe(
                Probe::Hello { transport, .. }
                | Probe::Desktop { transport, .. }
                | Probe::Watch { transport, .. }
                | Probe::Term { transport, .. },
            )
            | Command::Bench(Bench::Term { transport, .. }) => *transport,
            Command::Ticket(ticket) => ticket.args().transport,
            _ => salsa_dev::client::Transport::Wss,
        };
        salsa_dev::client::set_transport(transport)?;
        // Every one of those commands' JSON objects says which.
        let with_transport = move |mut report: serde_json::Value| {
            if report.is_object() && report.get("transport").is_none() {
                report["transport"] = transport.as_str().into();
            }
            report
        };
        if let Some((headers, resolve)) = server {
            salsa_dev::client::set_upgrade_headers(headers)?;
            if let Some(resolve) = resolve {
                salsa_dev::client::set_resolve(resolve)?;
            }
        }
        match cli.command {
            Command::Probe(Probe::Hello {
                url,
                insecure,
                target,
                count,
                json,
                transport: _,
            }) => {
                let report = salsa_dev::probe::hello(&url, insecure, &target, count).await?;
                if json {
                    println!("{}", with_transport(report.to_json()));
                } else {
                    println!(
                        "SWP {} · {} pings · p50 {:.3} ms · p95 {:.3} ms · max {:.3} ms",
                        report.version,
                        report.rtts.len(),
                        report.percentile_ms(50.0),
                        report.percentile_ms(95.0),
                        report.max_ms()
                    );
                }
                anyhow::Ok(())
            }
            Command::Probe(Probe::Term {
                url,
                insecure,
                join: Some(session_id),
                expect_error,
                json,
                ..
            }) => {
                let report = with_transport(
                    salsa_dev::probe::join(&url, insecure, &session_id, expect_error.as_deref())
                        .await?,
                );
                if json {
                    println!("{report}");
                } else {
                    println!("{session_id}: {report}");
                }
                anyhow::Ok(())
            }
            Command::Probe(Probe::Term {
                url,
                insecure,
                target: Some(target),
                size: (cols, rows),
                script: Some(script),
                out: Some(out),
                dump_diffs,
                ..
            }) => {
                let script = salsa_dev::script::Script {
                    url,
                    insecure,
                    target,
                    cols,
                    rows,
                    script,
                    out,
                    dump_diffs,
                };
                println!("{}", with_transport(salsa_dev::script::run(&script).await?));
                anyhow::Ok(())
            }
            Command::Probe(Probe::Term {
                url,
                insecure,
                target,
                size,
                expect_error,
                open_then_close,
                open_then_drop,
                hold_ms,
                cmd,
                dump_diffs,
                json,
                answers,
                prompts_out,
                drop_at_prompt,
                ..
            }) => {
                use salsa_dev::probe::TermMode;
                let answers = read_answers(answers)?;
                let prompts = salsa_dev::term::Prompts {
                    answers,
                    trace: prompts_out,
                    drop_at_prompt,
                };
                if dump_diffs.is_some() && cmd.is_none() {
                    anyhow::bail!("--dump-diffs needs --cmd or --script");
                }
                let hold = std::time::Duration::from_millis(hold_ms);
                let mode = match (
                    expect_error,
                    open_then_close,
                    open_then_drop,
                    cmd,
                    dump_diffs,
                ) {
                    (Some(code), ..) => TermMode::ExpectError(code),
                    (None, true, ..) => TermMode::OpenThenClose { hold },
                    (None, false, true, ..) => TermMode::OpenThenDrop { hold },
                    (None, false, false, Some(cmd), Some(dump)) => TermMode::Command { cmd, dump },
                    (None, false, false, ..) => TermMode::Exit,
                };
                let target = target.unwrap_or_default();
                let report = with_transport(
                    salsa_dev::probe::term(&url, insecure, &target, size, &mode, &prompts).await?,
                );
                if json {
                    println!("{report}");
                } else {
                    println!("{target}: {report}");
                }
                anyhow::Ok(())
            }
            Command::Ticket(ticket) => {
                use salsa_dev::ticket::Launch;
                use salsa_dev::ticket_cmd as cmd;
                let out = match ticket {
                    Ticket::Launch {
                        args,
                        target,
                        join,
                        resume,
                        viewer,
                    } => {
                        let what = match (target, join, resume, viewer) {
                            (Some(target), ..) => Launch::Open(target),
                            (_, Some(session), ..) => Launch::Join(session),
                            (_, _, Some(session), Some(viewer)) => {
                                Launch::Resume { session, viewer }
                            }
                            _ => unreachable!("clap requires one of them"),
                        };
                        cmd::launch(&args.url, &what, args.insecure).await?
                    }
                    Ticket::Redeem { args, code, key } => {
                        cmd::redeem(&args.url, &code, &key, args.insecure).await?
                    }
                    Ticket::Connect {
                        args,
                        ticket,
                        edge,
                        key,
                        proof,
                        attach,
                        cert_sha256,
                        each,
                    } => {
                        cmd::connect(&cmd::Connect {
                            url: &args.url,
                            insecure: args.insecure,
                            ticket: &ticket,
                            edge: &edge,
                            key_file: &key,
                            proof,
                            steps: &attach,
                            pins: &cert_sha256,
                            each: each.as_deref(),
                        })
                        .await?
                    }
                    Ticket::Bench {
                        args,
                        target,
                        count,
                    } => cmd::bench(&args.url, &target, count, args.insecure).await?,
                };
                println!("{out}");
                anyhow::Ok(())
            }
            Command::Agent(agent) => run_agent(agent).await,
            Command::Mcp(mcp) => run_mcp(mcp).await,
            Command::Flood(args) => {
                println!("{}", salsa_dev::flood::run(&args).await?);
                anyhow::Ok(())
            }
            Command::Node(Node::Hello(args)) => {
                println!("{}", salsa_dev::node::hello(&args).await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Ssh { json: _ }) => {
                println!("{}", salsa_dev::bench::ssh().await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Record { json: _ }) => {
                println!("{}", salsa_dev::bench::record().await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Playback { json: _ }) => {
                println!("{}", salsa_dev::bench::playback().await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Density {
                bin,
                cgroup_dir,
                sessions,
                json: _,
            }) => {
                let options = salsa_dev::bench::DensityOptions {
                    bin,
                    cgroup_dir,
                    sessions,
                };
                println!("{}", salsa_dev::bench::density(&options).await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Relay {
                direct,
                via,
                insecure,
                terminal,
                desktop,
                rounds,
                samples,
                hold_s,
                observe,
                agent_file,
                via_agent_file,
                direct_at,
                via_at,
                header,
                json: _,
            }) => {
                salsa_dev::client::set_upgrade_headers(&header)?;
                if terminal.is_none() && desktop.is_none() && observe.is_none() {
                    anyhow::bail!(
                        "bench relay measures --terminal TARGET, --desktop TARGET, --observe \
                         TARGET or more than one"
                    );
                }
                let swp = |url: String| {
                    if url.ends_with("/swp") {
                        url
                    } else {
                        format!(
                            "{}/swp",
                            url.trim_end_matches('/').replacen("https://", "wss://", 1)
                        )
                    }
                };
                let options = salsa_dev::bench::RelayOptions {
                    direct: swp(direct),
                    via: swp(via),
                    insecure,
                    terminal,
                    desktop,
                    rounds,
                    samples,
                    hold: hold_s.map(std::time::Duration::from_secs),
                    observe,
                    agent_files: agent_file.zip(via_agent_file),
                    direct_at,
                    via_at,
                };
                println!("{}", salsa_dev::bench::relay(&options).await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Chaos {
                bin,
                sessions,
                fault,
                report,
                json: _,
            }) => {
                let options = salsa_dev::bench::ChaosOptions {
                    bin,
                    sessions,
                    faults: fault,
                };
                let result = salsa_dev::bench::chaos(&options).await?;
                if let Some(path) = report {
                    use anyhow::Context;
                    std::fs::write(&path, salsa_dev::bench::chaos_report(&result))
                        .with_context(|| format!("writing {}", path.display()))?;
                }
                println!("{}", serde_json::to_string_pretty(&result)?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Restart {
                bin,
                desktops: Some(desktops),
                resyncs_per_s,
                ..
            }) => {
                let options = salsa_dev::bench::RestartDesktopsOptions {
                    bin,
                    desktops,
                    resyncs_per_s,
                };
                println!("{}", salsa_dev::bench::restart_desktops(&options).await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Restart {
                bin,
                sessions,
                desktops: None,
                ..
            }) => {
                let options = salsa_dev::bench::RestartOptions { bin, sessions };
                println!("{}", salsa_dev::bench::restart(&options).await?);
                anyhow::Ok(())
            }
            Command::Bench(Bench::Term { .. }) => {
                println!("{}", with_transport(salsa_dev::bench::term().await?));
                anyhow::Ok(())
            }
            Command::Testenv(Testenv::Sshd { json, options }) => testenv_sshd(json, &options).await,
            Command::Testenv(Testenv::Wsproxy {
                to,
                listen,
                require,
                json,
            }) => testenv_wsproxy(to, listen, &require, json).await,
            Command::Testenv(Testenv::Proxmox {
                token_file,
                vnc,
                vnc_password_file,
                no_audit,
                listen,
                json,
            }) => {
                let guests = (vnc, vnc_password_file, no_audit);
                testenv_proxmox(&token_file, guests, listen, json).await
            }
            Command::Testenv(Testenv::Delay {
                to,
                ms,
                listen,
                json,
            }) => testenv_delay(to, ms, listen, json).await,
            Command::Testenv(Testenv::S3 { json }) => testenv_s3(json).await,
            Command::Testenv(Testenv::S3Fault { dir, fault }) => {
                let status = salsa_dev::s3env::send(&dir, &fault).await?;
                println!("{status}");
                anyhow::Ok(())
            }
            Command::Testenv(Testenv::Authsshd { config, json }) => {
                testenv_authsshd(&config, json).await
            }
            Command::Testenv(Testenv::Idp {
                json,
                redirect_uri,
                port,
            }) => testenv_idp(json, &redirect_uri, port).await,
            Command::Testenv(Testenv::Kdc { accounts, json }) => testenv_kdc(&accounts, json).await,
            Command::Testenv(Testenv::RdpBroker {
                password_file,
                user,
                to_fqdn,
                to_address,
                session_id,
                routing_token,
                json,
            }) => {
                let password = std::fs::read_to_string(&password_file)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", password_file.display()))?;
                let options = salsa_dev::rdp_broker::BrokerOptions {
                    user,
                    password: password.lines().next().unwrap_or_default().to_owned(),
                    to_fqdn,
                    to_address,
                    session_id,
                    routing_token,
                };
                testenv_rdp_broker(options, json).await
            }
            Command::Testenv(Testenv::Vnc {
                size,
                password_file,
                server,
                rfb,
                security,
                raw_keyboard,
                json,
            }) => {
                let options = salsa_dev::vnc::VncOptions {
                    server,
                    rfb,
                    security,
                    raw_keyboard,
                };
                testenv_vnc(size, password_file.as_deref(), options, json).await
            }
            Command::Testenv(Testenv::Rdp {
                size,
                codec,
                gfx_reset,
                audio,
                aac,
                resize,
                password_file,
                user,
                kerberos,
                no_restricted_admin,
                tls,
                vnc_password_file,
                home,
                json,
            }) => {
                let password_file = password_file.ok_or_else(|| {
                    anyhow::anyhow!("testenv rdp: --password-file FILE is required")
                })?;
                let kerberos = kerberos
                    .map(|file| salsa_dev::rdp::Kerberos::from_json_file(&file))
                    .transpose()?;
                let rdp = salsa_dev::rdp::RdpOptions {
                    size,
                    codec,
                    gfx_reset,
                    audio,
                    aac,
                    resize,
                    kerberos,
                    restricted_admin: !no_restricted_admin,
                    tls,
                    vnc_password_file,
                    home,
                };
                testenv_rdp(rdp, &password_file, &user, json).await
            }
            Command::Tone {
                out,
                hz,
                ms,
                amplitude,
                burst_ms,
                every_ms,
            } => {
                let tone = salsa_dev::tone::Tone {
                    out,
                    hz,
                    ms,
                    amplitude,
                    bursts: burst_ms.zip(every_ms),
                };
                let pieces = tokio::task::spawn_blocking(move || tone.play()).await??;
                println!("{}", serde_json::json!({ "pieces": pieces }));
                anyhow::Ok(())
            }
            Command::Probe(Probe::Watch {
                url,
                insecure,
                headers,
                join,
                egress,
                transport: _,
                rcvbuf,
                link_kbps,
                video_received,
                decode,
                live,
                agent_file,
                run_id,
                live_url,
                origin,
                expect_error,
                script,
                out,
            }) => {
                salsa_dev::client::set_upgrade_headers(&headers)?;
                if let Some(origin) = &origin {
                    salsa_dev::client::set_upgrade_origin(origin)?;
                }
                if let Some(bytes) = rcvbuf {
                    salsa_dev::client::set_rcvbuf(bytes)?;
                }
                if video_received {
                    salsa_dev::client::set_video_received();
                }
                let live = live.then(|| salsa_dev::watch::Live {
                    agent_file: agent_file.expect("clap requires it with --live"),
                    run_id,
                    url: live_url,
                });
                let options = salsa_dev::watch::Options {
                    url: url.unwrap_or_default(),
                    live,
                    insecure,
                    join,
                    egress: egress
                        .as_deref()
                        .and_then(salsa_proto::control::Egress::parse),
                    expect_error,
                    script,
                    out,
                    decode,
                    link_kbps,
                    video_received,
                };
                let (report, ok) = salsa_dev::watch::run(&options).await?;
                println!("{report}");
                if !ok {
                    std::process::exit(1);
                }
                anyhow::Ok(())
            }
            Command::Probe(Probe::Desktop {
                url,
                target,
                insecure,
                hold_ms,
                type_text,
                session_file,
                expect_error,
                egress,
                no_present,
                no_received,
                present_delay_ms,
                drop_at_ms,
                drop_for_ms,
                drop_fresh,
                resume_on_loss,
                hide_at_ms,
                away_at_ms,
                show_at_ms,
                lost_at_ms,
                scancodes,
                with_shift,
                codes_of,
                clipboard_send,
                clipboard_send_file,
                clipboard_send_html,
                clipboard_send_png,
                until_clipboard,
                end,
                size,
                keyboard,
                syncs,
                pointers,
                pointer_gap_ms,
                raw_datagrams,
                expect_close,
                audio,
                audio_aac,
                drop_audio_every,
                audio_delay,
                scale,
                resizes,
                resize_gap_ms,
                resize_wait,
                signin,
                transport: _,
            }) => {
                use anyhow::Context;
                let SignInArgs {
                    answers,
                    prompts_out,
                } = *signin;
                let answers = read_answers(answers)?;
                if end.video_received {
                    salsa_dev::client::set_video_received();
                }
                let clipboard_send = match clipboard_send_file {
                    Some(file) => Some(
                        std::fs::read_to_string(&file)
                            .with_context(|| format!("reading {}", file.display()))?,
                    ),
                    None => clipboard_send,
                };
                let clipboard_send_png = clipboard_send_png
                    .map(|file| {
                        std::fs::read(&file).with_context(|| format!("reading {}", file.display()))
                    })
                    .transpose()?;
                let options = salsa_dev::desktop::Options {
                    url,
                    insecure,
                    target,
                    hold_ms,
                    type_text,
                    session_file,
                    expect_error,
                    egress: egress
                        .as_deref()
                        .and_then(salsa_proto::control::Egress::parse),
                    scancodes,
                    size,
                    keyboard,
                    syncs,
                    with_shift,
                    codes_of,
                    clipboard_send,
                    clipboard_send_html,
                    clipboard_send_png,
                    until_clipboard,
                    end_file: end.end_file,
                    no_present,
                    no_received,
                    present_delay: std::time::Duration::from_millis(present_delay_ms),
                    drop: drop_at_ms.map(|at| salsa_dev::desktop::Drop {
                        at_ms: at,
                        for_ms: drop_for_ms,
                        fresh: drop_fresh,
                    }),
                    resume_on_loss,
                    hide_at_ms,
                    away_at_ms,
                    show_at_ms,
                    lost_at_ms,
                    pointers,
                    pointer_gap: std::time::Duration::from_millis(pointer_gap_ms),
                    raw_datagrams,
                    expect_close,
                    audio: audio || audio_aac,
                    audio_aac,
                    drop_audio_every,
                    audio_delay,
                    scale,
                    resizes,
                    resize_gap: std::time::Duration::from_millis(resize_gap_ms),
                    resize_wait,
                    attend: end.attend,
                    video_received: end.video_received,
                    link_kbps: end.link_kbps,
                    link_lifts: end.link_lifts_ms.map(std::time::Duration::from_millis),
                    ping_every: end.ping_every_ms.map(std::time::Duration::from_millis),
                    key_every: end.key_every_ms.map(std::time::Duration::from_millis),
                    answers,
                    prompts_out,
                };
                let (report, ok) = salsa_dev::desktop::probe(&options).await?;
                println!("{report}");
                if !ok {
                    std::process::exit(1);
                }
                anyhow::Ok(())
            }
            Command::Testenv(Testenv::Cert { dir, names, ips }) => {
                println!("{}", salsa_dev::cert::write_test_cert(&dir, &names, &ips)?);
                anyhow::Ok(())
            }
            Command::UsernsHelper(_)
            | Command::Sandbox(_)
            | Command::QueryProbe { .. }
            | Command::Fuzz(_)
            | Command::Gfx(_)
            | Command::Seed(_)
            | Command::Fleet(_)
            | Command::Rec(_) => {
                unreachable!("handled before the runtime starts")
            }
        }
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("salsa-dev: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run_agent(agent: Agent) -> anyhow::Result<()> {
    use salsa_dev::agent as a;
    match agent {
        Agent::Token { args, mut options } => {
            options.insecure = args.insecure;
            println!("{}", a::token(&args.agent_file, &options).await?.to_json());
        }
        Agent::Headers { args, mut options } => {
            options.insecure = args.insecure;
            for (name, value) in a::headers(&args.agent_file, &options).await? {
                println!("{name}: {value}");
            }
        }
        Agent::Bench { args, count } => {
            println!(
                "{}",
                a::bench(&args.agent_file, count, args.insecure).await?
            );
        }
    }
    Ok(())
}

async fn run_mcp(mcp: Mcp) -> anyhow::Result<()> {
    use anyhow::{Context, bail};
    use salsa_dev::mcp as m;
    match mcp {
        Mcp::Call {
            auth,
            mut url,
            mut state_dir,
            node,
            open,
            open_key,
            access_token,
            ca_file,
            insecure,
            traceparent,
            tool,
            arguments,
        } => {
            let arguments = match arguments.as_deref() {
                None => serde_json::Map::new(),
                Some(text) => match serde_json::from_str(text)
                    .with_context(|| format!("the arguments aren't JSON: {text}"))?
                {
                    serde_json::Value::Object(map) => map,
                    other => bail!("the arguments must be a JSON object, not {other}"),
                },
            };
            // Through the front, each connection may reach another node, and a dev agent's key
            // is its own node's alone (each node's --dev makes one at its start): its token is
            // asked of the node its agent file names, and the calls go through the front, where
            // any node takes the token.
            let token_at_own_node = node.as_deref() == Some("front");
            if let Some(node) = &node {
                let at = cluster_node(node, auth.token.is_some())?;
                if let Some((authority, address)) = at.connect_to {
                    salsa_dev::agent::connect_to(authority, address);
                }
                state_dir = at.state_dir;
                if url.is_none() {
                    url = Some(at.url);
                }
            }
            let agent_file = match (auth.dev, auth.agent_file) {
                (true, _) => Some(m::dev_agent_file(state_dir.as_deref())?),
                (false, file) => file,
            };
            let mut own_token = None;
            let (auth, url) = match (agent_file, auth.token) {
                (Some(file), _) => {
                    let agent = salsa_dev::agent::AgentFile::read(&file)?;
                    let url = url.unwrap_or_else(|| agent.url.clone());
                    if token_at_own_node && access_token.is_none() && url != agent.url {
                        own_token = Some(
                            agent_token_at_its_url(&agent, ca_file.as_deref(), insecure).await?,
                        );
                    }
                    (m::Auth::Agent(agent), url)
                }
                (None, Some(token)) => (
                    m::Auth::Token(token),
                    url.context("--token needs --url: the server's, https://HOST:PORT")?,
                ),
                (None, None) => bail!("one of --dev, --agent-file and --token is needed"),
            };
            let mut client = m::Client::connect(&url, auth, ca_file.as_deref(), insecure).await?;
            if let Some(token) = access_token.or(own_token) {
                client.use_access_token(token);
            }
            if let Some(traceparent) = traceparent {
                client.trace(traceparent);
            }
            let key = open
                .as_deref()
                .map(|target| open_key.clone().unwrap_or_else(|| m::open_key(target)));
            let outcome = m::call(
                &mut client,
                open.as_deref().zip(key.as_deref()),
                &tool,
                arguments,
            )
            .await?;
            if let Some(handle) = &outcome.handle {
                eprintln!(
                    "session_open {}: {handle} (open_key {})",
                    open.as_deref().unwrap_or_default(),
                    key.as_deref().unwrap_or_default()
                );
            }
            println!("{}", serde_json::to_string_pretty(&outcome.result)?);
            if !outcome.opened {
                bail!(
                    "session_open {} answered isError (above), so {tool} wasn't called",
                    open.as_deref().unwrap_or_default()
                );
            }
        }
        Mcp::Token {
            url,
            user,
            password,
            targets,
            tools,
            name,
            ttl_s,
        } => {
            let tools = if tools.is_empty() {
                [
                    "shell_run",
                    "shell_write",
                    "fs_read",
                    "fs_write",
                    "wait_event",
                ]
                .map(str::to_owned)
                .to_vec()
            } else {
                tools
            };
            let name = name.unwrap_or_else(|| {
                format!("salsa-dev-mcp-{}", &salsa_dev::agent::random_jti()[..8])
            });
            let made = m::connector_token(&m::TokenRequest {
                url,
                email: user.clone(),
                password,
                name: name.clone(),
                tools: tools.clone(),
                targets: targets.clone(),
                ttl_s,
            })
            .await?;
            let token = made["token"]
                .as_str()
                .with_context(|| format!("the answer has no token: {made}"))?;
            eprintln!(
                "connector token {name} of {user}'s: agent {}, targets {}, tools {}, for {ttl_s} s",
                made["agent"].as_str().unwrap_or("?"),
                targets.join(","),
                tools.join(",")
            );
            println!("{token}");
        }
    }
    Ok(())
}

/// `I/N`, with 0 ≤ I < N.
/// `--answers FILE`'s sign-in answers, one array of strings per round; none without a file.
fn read_answers(file: Option<std::path::PathBuf>) -> anyhow::Result<Vec<Vec<String>>> {
    use anyhow::Context;
    let Some(file) = file else {
        return Ok(Vec::new());
    };
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("reading --answers {}", file.display()))?;
    serde_json::from_str(&text).with_context(|| {
        format!(
            "--answers {}: a JSON array of arrays of strings",
            file.display()
        )
    })
}

fn parse_shard(s: &str) -> Result<(u64, u64), String> {
    let bad = || format!("{s:?} isn't I/N with 0 ≤ I < N");
    let (i, n) = s.split_once('/').ok_or_else(bad)?;
    let (i, n) = (i.parse().map_err(|_| bad())?, n.parse().map_err(|_| bad())?);
    if n == 0 || i >= n {
        return Err(bad());
    }
    Ok((i, n))
}

fn parse_on_off(s: &str) -> Result<bool, String> {
    match s {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("{s:?} isn't on or off")),
    }
}

/// `--size WxH` for `probe desktop`: any two sides, sent as they are.
fn parse_desktop_size(s: &str) -> Result<[u16; 2], String> {
    let bad = || format!("{s:?} isn't WxH");
    let (w, h) = s.split_once('x').ok_or_else(bad)?;
    Ok([w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?])
}

/// `--raw-datagram HEX`: an even number of hex digits.
fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return Err(format!("{s:?} isn't an even number of hex digits"));
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| format!("{s:?}: {e}")))
        .collect()
}

/// `COLSxROWS`, each 1–1000.
fn parse_size(s: &str) -> Result<(u16, u16), String> {
    let (cols, rows) = s
        .split_once('x')
        .ok_or_else(|| format!("{s:?} isn't COLSxROWS"))?;
    let dim = |d: &str| {
        d.parse::<u16>()
            .ok()
            .filter(|n| (1..=salsa_proto::control::MAX_TERMINAL_SIZE).contains(n))
            .ok_or_else(|| format!("{d:?} isn't a size from 1 to 1000"))
    };
    Ok((dim(cols)?, dim(rows)?))
}

/// Starts the test sshd, reports it, and runs until SIGTERM or SIGINT (or until sshd dies).
async fn testenv_sshd(json: bool, options: &salsa_dev::testenv::SshdOptions) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut sshd = salsa_dev::testenv::Sshd::start_with(options)?;
    let info = sshd.info();
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", info.to_json())?;
    } else {
        writeln!(
            stdout,
            "sshd on 127.0.0.1:{} (pid {}, directory {}) for {}, host key {}, log {}, \
             certificates {}",
            info.port,
            info.pid,
            info.dir.display(),
            info.user,
            info.host_key_sha256,
            info.log_file.display(),
            info.auth_log.display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    let mut poll = tokio::time::interval(std::time::Duration::from_millis(200));
    loop {
        tokio::select! {
            _ = term.recv() => break,
            _ = int.recv() => break,
            _ = poll.tick() => {
                if let Some(status) = sshd.try_wait()? {
                    anyhow::bail!("sshd exited unexpectedly ({status})");
                }
            }
        }
    }
    sshd.stop();
    Ok(())
}

/// Waits for SIGTERM or SIGINT, asking `exited` every 200 ms whether one of a desktop's programs
/// has exited: the one that did, if that ended the wait.
///
/// A signal is said on stderr, with the time: a testenv that a check didn't stop was stopped by
/// someone else, and this line says when (a session's `pkill -f "salsa-dev testenv vnc"` once
/// stopped the testenvs of a check in another checkout, which then failed with no word of why).
async fn until_signal(
    term: &mut tokio::signal::unix::Signal,
    int: &mut tokio::signal::unix::Signal,
    mut exited: impl FnMut() -> Option<&'static str>,
) -> Option<&'static str> {
    fn stopped_by(signal: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        eprintln!(
            "salsa-dev testenv: stopped by {signal} at unix time {}.{:03}",
            now.as_secs(),
            now.subsec_millis()
        );
    }
    let mut poll = tokio::time::interval(std::time::Duration::from_millis(200));
    loop {
        tokio::select! {
            _ = term.recv() => {
                stopped_by("SIGTERM");
                return None;
            }
            _ = int.recv() => {
                stopped_by("SIGINT");
                return None;
            }
            _ = poll.tick() => {
                if let Some(name) = exited() {
                    return Some(name);
                }
            }
        }
    }
}

/// Starts the VNC desktop, reports it, and runs until SIGTERM or SIGINT; then it stops it. If one
/// of its programs exits first, it says which and fails.
async fn testenv_vnc(
    size: (u16, u16),
    password_file: Option<&std::path::Path>,
    options: salsa_dev::vnc::VncOptions,
    json: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut env = salsa_dev::vnc::VncEnv::start_with(size, password_file, options)?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", env.info_json())?;
    } else {
        writeln!(
            stdout,
            "{} :{} ({}x{}) with an xterm; {} on 127.0.0.1:{} (RFB {}) with {} (directory {})",
            env.x_server(),
            env.display,
            env.size.0,
            env.size.1,
            match env.options.server {
                salsa_dev::vnc::VncServer::X11vnc => "x11vnc",
                salsa_dev::vnc::VncServer::Tigervnc => "TigerVNC",
            },
            env.port,
            env.options.rfb.name(),
            if env.password {
                "VNC authentication"
            } else {
                "no password"
            },
            env.dir.path().display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    let died = until_signal(&mut term, &mut int, || env.exited()).await;
    env.stop();
    if let Some(name) = died {
        anyhow::bail!("{name} exited unexpectedly");
    }
    Ok(())
}

/// Starts the RDP desktop, reports it, and runs until SIGTERM or SIGINT; then it stops it. If one
/// of its programs exits first, it says which and fails.
async fn testenv_rdp(
    rdp: salsa_dev::rdp::RdpOptions,
    password_file: &std::path::Path,
    user: &str,
    json: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut env = salsa_dev::rdp::RdpEnv::start(rdp, password_file, user)?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", env.info_json())?;
    } else {
        writeln!(
            stdout,
            "{} :{} ({}x{}) with an xterm; FreeRDP's {}shadow server on 127.0.0.1:{}, sending {} \
             (user {}, certificate {}, directory {})",
            env.x_server().name(),
            env.display,
            env.size.0,
            env.size.1,
            if env.gfx_reset {
                "patched (in-channel reset) "
            } else {
                ""
            },
            env.port,
            env.codec.as_str(),
            env.user,
            env.cert_sha256,
            env.dir.path().display()
        )?;
        if let Some(port) = env.vnc_port {
            writeln!(
                stdout,
                "the same display over VNC: x11vnc on 127.0.0.1:{port}"
            )?;
        }
    }
    stdout.flush()?;
    drop(stdout);
    let died = until_signal(&mut term, &mut int, || env.exited()).await;
    env.stop();
    if let Some(name) = died {
        anyhow::bail!("{name} exited unexpectedly");
    }
    Ok(())
}

/// Starts the realm and its KDC proxy, reports them, and runs until SIGTERM or SIGINT; then it
/// stops them.
async fn testenv_kdc(accounts: &[String], json: bool) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let accounts = accounts
        .iter()
        .map(|a| match a.split_once('=') {
            Some((name, file)) if !file.is_empty() => Ok((name.to_owned(), file.into())),
            _ => Err(anyhow::anyhow!("--account {a:?}: it is NAME=FILE")),
        })
        .collect::<anyhow::Result<Vec<(String, std::path::PathBuf)>>>()?;
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut env = salsa_dev::kdc::KdcEnv::start(&accounts).await?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", env.info_json())?;
    } else {
        let info = env.info_json();
        writeln!(
            stdout,
            "realm {}: KDC {} (log {}), KDC proxy {} (pin {}, log {}); keytab {}",
            info["realm"].as_str().unwrap_or_default(),
            info["kdc"].as_str().unwrap_or_default(),
            info["log_file"].as_str().unwrap_or_default(),
            info["proxy"].as_str().unwrap_or_default(),
            info["proxy_cert_sha256"].as_str().unwrap_or_default(),
            info["proxy_log"].as_str().unwrap_or_default(),
            info["keytab"].as_str().unwrap_or_default(),
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    let died = until_signal(&mut term, &mut int, || env.exited()).await;
    env.stop();
    if let Some(name) = died {
        anyhow::bail!("{name} exited unexpectedly");
    }
    Ok(())
}

/// Starts the stand-in RDS broker, reports it, and runs until SIGTERM or
/// SIGINT; its log is in a directory of its own, removed then.
async fn testenv_rdp_broker(
    options: salsa_dev::rdp_broker::BrokerOptions,
    json: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let dir = tempfile::Builder::new()
        .prefix("salsa-rdp-broker-")
        .tempdir()?;
    let broker = salsa_dev::rdp_broker::Broker::start(options, dir.path().join("broker.log"))?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", broker.info_json())?;
    } else {
        writeln!(
            stdout,
            "RDS broker on 127.0.0.1:{} (cert_sha256 {}, log {})",
            broker.port,
            broker.cert_sha256,
            broker.log_file.display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    until_signal(&mut term, &mut int, || None).await;
    Ok(())
}

/// Starts the WebSocket front, reports it, and runs until SIGTERM or SIGINT.
async fn testenv_wsproxy(
    to: String,
    listen: std::net::SocketAddr,
    require: &[String],
    json: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let required = require
        .iter()
        .map(|h| match h.split_once('=') {
            Some((name, value)) if !name.is_empty() => Ok((name.to_owned(), value.to_owned())),
            _ => Err(anyhow::anyhow!("--require-header {h:?}: it is NAME=VALUE")),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    // SIGUSR1 drops every connection it relays, as a paused sandbox does.
    let mut usr1 = signal(SignalKind::user_defined1())?;
    let proxy = salsa_dev::wsproxy::start(listen, to.clone(), required).await?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", proxy.info_json())?;
    } else {
        writeln!(
            stdout,
            "wss://{} for {to} (cert_sha256 {}, log {})",
            proxy.addr,
            proxy.cert_sha256,
            proxy.log_file.display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    loop {
        tokio::select! {
            _ = until_signal(&mut term, &mut int, || None) => break,
            Some(()) = usr1.recv() => {
                proxy.drop_connections();
            }
        }
    }
    drop(proxy);
    Ok(())
}

/// Starts the Proxmox API's stand-in, reports it, and runs until SIGTERM or SIGINT.
async fn testenv_proxmox(
    token_file: &std::path::Path,
    (vnc, vnc_password_file, no_audit): (Option<String>, Option<std::path::PathBuf>, bool),
    listen: std::net::SocketAddr,
    json: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let first_line = |file: &std::path::Path| {
        let text = std::fs::read_to_string(file)
            .map_err(|e| anyhow::anyhow!("reading {}: {e}", file.display()))?;
        match text.lines().next() {
            Some(line) if !line.is_empty() => Ok(line.to_owned()),
            _ => Err(anyhow::anyhow!("{} has no first line", file.display())),
        }
    };
    let options = salsa_dev::proxmox::Options {
        listen,
        token: first_line(token_file)?,
        vnc,
        vnc_password: vnc_password_file.as_deref().map(first_line).transpose()?,
        no_audit,
    };
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let proxmox = salsa_dev::proxmox::start(options).await?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", proxmox.info_json())?;
    } else {
        writeln!(
            stdout,
            "https://{} is node {} with VM {}, container {} and the stopped VM {} (cert_sha256 {}, log {})",
            proxmox.addr,
            salsa_dev::proxmox::NODE,
            salsa_dev::proxmox::VM,
            salsa_dev::proxmox::CONTAINER,
            salsa_dev::proxmox::STOPPED,
            proxmox.cert_sha256,
            proxmox.log_file.display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    until_signal(&mut term, &mut int, || None).await;
    drop(proxmox);
    Ok(())
}

/// Starts the delaying relay, reports it, and runs until SIGTERM or SIGINT.
async fn testenv_delay(
    to: String,
    ms: u64,
    listen: std::net::SocketAddr,
    json: bool,
) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let relay = salsa_dev::delay::start(listen, to, ms).await?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", relay.info_json())?;
    } else {
        writeln!(
            stdout,
            "{} for {}, each connection held {ms} ms (pid {}, log {})",
            relay.addr,
            relay.to,
            std::process::id(),
            relay.log_file.display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    until_signal(&mut term, &mut int, || None).await;
    drop(relay);
    Ok(())
}

/// Starts the bucket, reports it, and runs until SIGTERM or SIGINT.
async fn testenv_s3(json: bool) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let env = salsa_dev::s3env::start().await?;
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", env.info_json())?;
    } else {
        writeln!(
            stdout,
            "{} (pid {}); faults: salsa-dev testenv s3-fault --dir {} down|up|delay MS|lose N|lock on|off|status\n\
             # {}, for SALSA_DEV_TOML:\n{}",
            env.bucket.url,
            std::process::id(),
            env.dir.path().display(),
            env.storage_toml.display(),
            env.storage_table()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    until_signal(&mut term, &mut int, || None).await;
    drop(env);
    Ok(())
}

/// Starts the authsshd, reports it, and runs until SIGTERM or SIGINT; then it stops listening and
/// kills its sessions' process groups.
async fn testenv_authsshd(config: &std::path::Path, json: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let text = std::fs::read_to_string(config)
        .with_context(|| format!("reading --config {}", config.display()))?;
    let accounts = salsa_dev::testenv::AuthConfig::parse(&text)
        .with_context(|| format!("in --config {}", config.display()))?;
    let server = salsa_dev::testenv::AuthSshd::start(&accounts)?;
    let info = server.info();
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{}", info.to_json())?;
    } else {
        writeln!(
            stdout,
            "authsshd on 127.0.0.1:{} (pid {}, directory {}), host key {}, auth log {}",
            info.port,
            info.pid,
            info.dir.display(),
            info.host_key_sha256,
            info.auth_log.display()
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    server.stop();
    Ok(())
}

/// Starts the test IdP, reports it, and runs until SIGTERM or SIGINT (or until Dex dies).
async fn testenv_idp(json: bool, redirect_uri: &str, port: Option<u16>) -> anyhow::Result<()> {
    use std::io::Write;
    use tokio::signal::unix::{SignalKind, signal};

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut idp = salsa_dev::idp::Idp::start(redirect_uri, port).await?;
    let info = idp.info().clone();
    let mut stdout = std::io::stdout().lock();
    if json {
        writeln!(stdout, "{info}")?;
    } else {
        writeln!(
            stdout,
            "Dex at {} (pid {}): client {}, secret in {}, CA {}, log {}; users {} with password {}",
            info["issuer"].as_str().unwrap_or_default(),
            info["pid"],
            info["client_id"].as_str().unwrap_or_default(),
            info["client_secret_file"].as_str().unwrap_or_default(),
            info["ca_file"].as_str().unwrap_or_default(),
            info["log_file"].as_str().unwrap_or_default(),
            salsa_dev::idp::USERS
                .iter()
                .map(|(email, ..)| *email)
                .collect::<Vec<_>>()
                .join(", "),
            salsa_dev::idp::PASSWORD,
        )?;
    }
    stdout.flush()?;
    drop(stdout);
    let mut poll = tokio::time::interval(std::time::Duration::from_millis(200));
    loop {
        tokio::select! {
            _ = term.recv() => break,
            _ = int.recv() => break,
            _ = poll.tick() => {
                if let Some(status) = idp.try_wait()? {
                    anyhow::bail!("dex exited unexpectedly ({status})");
                }
            }
        }
    }
    idp.stop();
    Ok(())
}

/// `agent`'s access token, asked of its own URL (the node that knows its key) on a connection
/// of its own: `mcp call --node front`'s, whose calls may each reach another node.
async fn agent_token_at_its_url(
    agent: &salsa_dev::agent::AgentFile,
    ca_file: Option<&std::path::Path>,
    insecure: bool,
) -> anyhow::Result<String> {
    use anyhow::Context as _;
    use salsa_dev::agent;
    let ca_file = ca_file.or(agent.ca_file.as_deref());
    let mut conn = agent::Conn::open(&agent.url, ca_file, insecure)
        .await
        .with_context(|| format!("the agent's own node, {}, for its token", agent.url))?;
    agent::token_on(&mut conn, agent, &agent::TokenOptions::default())
        .await?
        .access_token()
        .with_context(|| format!("the agent's token, asked of its own node, {}", agent.url))
}

/// A node of `just dev-cluster`, as `mcp call --node` reaches it.
struct ClusterNode {
    url: String,
    state_dir: Option<std::path::PathBuf>,
    /// The public URL's authority, and the node's own address (`--login`'s numbered node).
    connect_to: Option<(String, String)>,
}

/// Node `node` (1…9, or `front`) of the running `just dev-cluster` (`login`: `--login`'s), from
/// `dev-cluster.json` in its first node's state directory (tools/harness/cluster).
fn cluster_node(node: &str, login: bool) -> anyhow::Result<ClusterNode> {
    use anyhow::Context as _;
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state"))
        })
        .context("no XDG_STATE_HOME and no HOME")?;
    let slot = std::env::var("SALSA_SLOT")
        .ok()
        .filter(|s| !s.is_empty())
        .map_or(String::new(), |s| format!("-slot{s}"));
    let recipe = if login { "salsa-login" } else { "salsa" };
    let path = base
        .join(format!("{recipe}{slot}"))
        .join("dev-cluster.json");
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "--node: no just dev-cluster{} runs in this checkout ({} is missing)",
            if login { " --login" } else { "" },
            path.display()
        )
    })?;
    let d: serde_json::Value = serde_json::from_str(&text)?;
    let public = d["public_url"].as_str().map(str::to_owned);
    let nodes = d["nodes"].as_array().context("no nodes")?;
    if node == "front" {
        // `--dev` through the front is node 1's dev agent.
        return Ok(ClusterNode {
            url: d["front"]["url"].as_str().context("no front")?.to_owned(),
            state_dir: nodes
                .first()
                .and_then(|n| n["state_dir"].as_str())
                .map(std::path::PathBuf::from),
            connect_to: None,
        });
    }
    let n = node
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=nodes.len()).contains(n))
        .with_context(|| format!("--node {node}: 1 to {}, or front", nodes.len()))?;
    let n = &nodes[n - 1];
    let port = n["port"].as_u64().context("a node with no port")?;
    let state_dir = n["state_dir"].as_str().map(std::path::PathBuf::from);
    Ok(match public {
        Some(public) => {
            let authority = public.split_once("://").map_or(public.as_str(), |(_, a)| a);
            ClusterNode {
                connect_to: Some((authority.to_owned(), format!("127.0.0.1:{port}"))),
                url: public.clone(),
                state_dir,
            }
        }
        None => ClusterNode {
            url: n["url"].as_str().context("a node with no URL")?.to_owned(),
            state_dir,
            connect_to: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_dev::s3env::{Fault, OnOff};

    /// The `testenv s3-fault` lines the harness README gives parse to their faults.
    #[test]
    fn testenv_s3_fault_takes_the_readme_s_lines() {
        let fault = |args: &[&str]| {
            let argv = ["salsa-dev", "testenv", "s3-fault", "--dir", "/d"];
            match Cli::try_parse_from(argv.iter().chain(args))
                .unwrap()
                .command
            {
                Command::Testenv(Testenv::S3Fault { dir, fault }) => {
                    assert_eq!(dir, std::path::Path::new("/d"));
                    fault
                }
                _ => panic!("{args:?} isn't s3-fault"),
            }
        };
        assert_eq!(fault(&["down"]), Fault::Down);
        assert_eq!(fault(&["up"]), Fault::Up);
        assert_eq!(fault(&["delay", "3000"]), Fault::Delay { ms: 3000 });
        assert_eq!(fault(&["lose", "1"]), Fault::Lose { n: 1 });
        assert_eq!(fault(&["lock", "off"]), Fault::Lock { state: OnOff::Off });
        assert_eq!(fault(&["lock", "on"]), Fault::Lock { state: OnOff::On });
        assert_eq!(fault(&["status"]), Fault::Status);
        for bad in [&["delay", "soon"][..], &["lock", "maybe"], &["sideways"]] {
            let argv = ["salsa-dev", "testenv", "s3-fault", "--dir", "/d"];
            assert!(
                Cli::try_parse_from(argv.iter().chain(bad)).is_err(),
                "{bad:?}"
            );
        }
        assert!(Cli::try_parse_from(["salsa-dev", "testenv", "s3-fault", "down"]).is_err());
    }
}
