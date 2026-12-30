//! Integration tests: `salsa serve --dev` as a black box, driven over WSS by the salsa-dev client.

use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use salsa_dev::client::{Client, Event};
use salsa_dev::ticket::{self, Issued, Launch, process_key};
use salsa_proto::channel::CONTROL;
use salsa_proto::control::{ClientMode, ControlMessage, Hello, Proof};
use salsa_proto::frame::{FLAG_MORE, Frame, encode_message};

struct Server {
    child: Child,
    swp: String,
    /// Its log, when started with [`Server::start_logged`].
    log: Arc<Mutex<String>>,
    _stdout: BufReader<ChildStdout>,
    _state: tempfile::TempDir,
}

impl Server {
    fn start(extra: &[&str]) -> Self {
        Self::start_with(extra, false)
    }

    /// As [`Server::start`], with its log (stderr) kept in `log` as well as passed on.
    fn start_logged(extra: &[&str]) -> Self {
        Self::start_with(extra, true)
    }

    fn start_with(extra: &[&str], logged: bool) -> Self {
        let state = tempfile::tempdir().unwrap();
        let web = state.path().join("web");
        std::fs::create_dir_all(web.join("app")).unwrap();
        std::fs::write(
            web.join("app/index.html"),
            "<div data-testid=\"app\"></div>",
        )
        .unwrap();
        // A target to launch, never opened: nothing listens at its address.
        let config = state.path().join("hello.toml");
        std::fs::write(
            &config,
            "[[target]]\nname = \"hello\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 9\n\
             user = \"nobody\"\n\
             host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n",
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(["serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir"])
            .arg(state.path().join("state"))
            .arg("--web-root")
            .arg(&web)
            .arg("--config")
            .arg(&config)
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(if logged {
                Stdio::piped()
            } else {
                Stdio::inherit()
            })
            .spawn()
            .unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let log = log.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    eprintln!("{line}");
                    let mut log = log.lock().unwrap();
                    log.push_str(&line);
                    log.push('\n');
                }
            });
        }
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let startup: serde_json::Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("bad startup line {line:?}: {e}"));
        assert_eq!(startup["event"], "listening");
        assert_eq!(startup["pid"], child.id());
        Self {
            swp: startup["swp"].as_str().unwrap().to_owned(),
            child,
            log,
            _stdout: stdout,
            _state: state,
        }
    }

    async fn connect(&self) -> Client {
        Client::connect(&self.swp, true).await.unwrap()
    }

    /// A ticket for the hello target, bound to the process's key.
    async fn ticket(&self) -> Issued {
        let what = Launch::Open("hello".into());
        ticket::issue(&self.swp, &what, process_key(), &[], true)
            .await
            .unwrap()
    }

    /// A connection with a fresh ticket, after the handshake with `versions`.
    async fn handshake(&self, versions: &[u64]) -> (Client, salsa_proto::control::Welcome) {
        let issued = self.ticket().await;
        let mut client = self.connect().await;
        let welcome = client
            .handshake_with_ticket(versions, &issued.ticket, &issued.edge, process_key())
            .await
            .unwrap();
        (client, welcome)
    }

    fn signal(&self, signal: &str) {
        let status = Command::new("kill")
            .args([format!("-{signal}"), self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// Waits up to `limit` for the server to exit.
    fn wait_exit(&mut self, limit: Duration) -> Option<ExitStatus> {
        let start = Instant::now();
        while start.elapsed() < limit {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn hello(versions: &[u64], ticket: &Issued) -> ControlMessage {
    ControlMessage::Hello(Hello {
        versions: versions.to_vec(),
        client_mode: ClientMode::Desktop,
        user_agent: None,
        ticket: Some(ticket.ticket.clone()),
        video_received: false,
        exact: false,
        screen: false,
        exact_zstd: false,
        packed_many: false,
    })
}

/// Waits for `Challenge`, answers it with a `Proof` for `ticket`, and expects `Welcome`.
async fn prove(client: &mut Client, ticket: &Issued) {
    let Event::Message(ControlMessage::Challenge(challenge)) = client.recv().await.unwrap() else {
        panic!("expected Challenge");
    };
    let input = ticket::pop_input(&challenge.nonce, &ticket.ticket, &ticket.edge, "wss");
    let signature = process_key().sign(input.as_bytes());
    client
        .send(&ControlMessage::Proof(Proof { signature }))
        .await
        .unwrap();
    assert!(matches!(
        client.recv().await.unwrap(),
        Event::Message(ControlMessage::Welcome(_))
    ));
}

/// The next event that isn't the server's heartbeat `Ping`.
async fn next_non_ping(client: &mut Client) -> Event {
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Ping { .. }) => {}
            other => return other,
        }
    }
}

fn close_code(event: &Event) -> Option<u16> {
    match event {
        Event::Closed(code, _) => *code,
        other => panic!("expected a close, got {other:?}"),
    }
}

#[tokio::test]
async fn swp_handshake_version_negotiation() {
    let server = Server::start(&[]);

    let (mut client, welcome) = server.handshake(&[1]).await;
    assert_eq!(welcome.version, 1);
    assert_eq!(welcome.heartbeat_ms, 1000);
    assert_eq!(welcome.server_version, env!("CARGO_PKG_VERSION"));
    assert!(
        welcome.connection_id.starts_with("c-"),
        "{}",
        welcome.connection_id
    );
    client
        .send(&ControlMessage::Ping { nonce: 42 })
        .await
        .unwrap();
    assert_eq!(
        next_non_ping(&mut client).await,
        Event::Message(ControlMessage::Pong { nonce: 42 })
    );

    // The highest common version wins; unknown versions are fine.
    let (_other, welcome2) = server.handshake(&[7, 1, 2]).await;
    assert_eq!(welcome2.version, 1);
    assert_ne!(welcome2.connection_id, welcome.connection_id);

    // No common version: Error{unsupported_version}, then close 4001, before the ticket is
    // looked at: it isn't spent, and works on the next connection.
    let ticket = server.ticket().await;
    let mut client = server.connect().await;
    client.send(&hello(&[2, 3], &ticket)).await.unwrap();
    match client.recv().await.unwrap() {
        Event::Message(ControlMessage::Error { code, .. }) => {
            assert_eq!(code, "unsupported_version")
        }
        other => panic!("expected Error, got {other:?}"),
    }
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4001));
    let mut client = server.connect().await;
    client.send(&hello(&[1], &ticket)).await.unwrap();
    prove(&mut client, &ticket).await;

    // A Hello that doesn't decode: Error{code}, then close 4000.
    let mut client = server.connect().await;
    let bad = ControlMessage::Hello(Hello {
        versions: vec![1],
        client_mode: ClientMode::Lite,
        user_agent: Some("x".repeat(257)),
        ticket: Some(server.ticket().await.ticket),
        video_received: false,
        exact: false,
        screen: false,
        exact_zstd: false,
        packed_many: false,
    });
    client.send(&bad).await.unwrap();
    match client.recv().await.unwrap() {
        Event::Message(ControlMessage::Error { code, .. }) => assert_eq!(code, "invalid_value"),
        other => panic!("expected Error, got {other:?}"),
    }
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4000));

    // A second Hello after the handshake is a protocol error.
    let (mut client, _) = server.handshake(&[1]).await;
    let again = server.ticket().await;
    client.send(&hello(&[1], &again)).await.unwrap();
    assert_eq!(close_code(&next_non_ping(&mut client).await), Some(4000));
}

#[tokio::test]
async fn swp_first_frame_deadline() {
    let server = Server::start(&["--first-frame-timeout", "300"]);

    // Silence: closed with 4008 at the deadline.
    let mut client = server.connect().await;
    let start = Instant::now();
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4008));
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(200) && elapsed < Duration::from_secs(2),
        "closed after {elapsed:?}"
    );

    // Half a Hello isn't a Hello.
    let mut client = server.connect().await;
    let ticket = server.ticket().await;
    let payload = hello(&[1], &ticket).encode();
    let mut wire = Vec::new();
    Frame {
        channel: CONTROL,
        flags: FLAG_MORE,
        payload: payload[..3].to_vec(),
    }
    .encode(&mut wire);
    client.send_binary(wire).await.unwrap();
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4008));

    // A first message other than Hello: 4008 at once.
    let mut client = server.connect().await;
    let start = Instant::now();
    client
        .send(&ControlMessage::Ping { nonce: 1 })
        .await
        .unwrap();
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4008));
    assert!(start.elapsed() < Duration::from_millis(250));

    // Protocol errors before Hello: 4000.
    let mut client = server.connect().await;
    client.send_text("hello").await.unwrap();
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4000));

    let mut client = server.connect().await;
    client.send_binary(vec![0x00, 0x02, 0x00]).await.unwrap(); // a reserved flag bit
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4000));

    let mut client = server.connect().await;
    client
        .send_binary(vec![0x00, 0x00, 0x80, 0x01, 0x00, 0x01])
        .await
        .unwrap(); // len 65,537
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4000));

    let mut client = server.connect().await;
    client
        .send_binary(vec![0x00, 0x00, 0x05, 0x01])
        .await
        .unwrap(); // a frame cut short
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4000));

    let mut client = server.connect().await;
    let mut wire = Vec::new();
    encode_message(1, &payload, &mut wire); // channel 1 isn't open
    client.send_binary(wire).await.unwrap();
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4000));

    // The deadline covers the proof: a Hello with a ticket and no Proof is closed with 4008
    // at the deadline.
    let ticket = server.ticket().await;
    let mut client = server.connect().await;
    let start = Instant::now();
    client.send(&hello(&[1], &ticket)).await.unwrap();
    assert!(matches!(
        client.recv().await.unwrap(),
        Event::Message(ControlMessage::Challenge(_))
    ));
    assert_eq!(close_code(&client.recv().await.unwrap()), Some(4008));
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(200) && elapsed < Duration::from_secs(2),
        "closed after {elapsed:?}"
    );

    // A Hello split across frames counts once it is whole, and once Welcome answers its proof
    // the deadline stops applying.
    let ticket = server.ticket().await;
    let payload = hello(&[1], &ticket).encode();
    let mut client = server.connect().await;
    let mut wire = Vec::new();
    for (i, chunk) in payload.chunks(2).enumerate() {
        let last = (i + 1) * 2 >= payload.len();
        Frame {
            channel: CONTROL,
            flags: if last { 0 } else { FLAG_MORE },
            payload: chunk.to_vec(),
        }
        .encode(&mut wire);
    }
    client.send_binary(wire).await.unwrap();
    prove(&mut client, &ticket).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    client
        .send(&ControlMessage::Ping { nonce: 9 })
        .await
        .unwrap();
    assert_eq!(
        next_non_ping(&mut client).await,
        Event::Message(ControlMessage::Pong { nonce: 9 })
    );
}

#[tokio::test]
async fn swp_heartbeat_timeout() {
    let server = Server::start(&[]);

    // A client that never answers is closed with 4002 after 3 heartbeats.
    let silent = async {
        let (mut client, _) = server.handshake(&[1]).await;
        let start = Instant::now();
        let mut nonces = Vec::new();
        loop {
            match client.recv().await.unwrap() {
                Event::Message(ControlMessage::Ping { nonce }) => nonces.push(nonce),
                Event::Closed(code, _) => return (code, start.elapsed(), nonces),
                other => panic!("unexpected {other:?}"),
            }
        }
    };

    // A client that answers each Ping stays connected.
    let lively = async {
        let (mut client, _) = server.handshake(&[1]).await;
        let until = Instant::now() + Duration::from_millis(4500);
        let mut pings = 0;
        while let Ok(event) = tokio::time::timeout_at(until.into(), client.recv()).await {
            match event.unwrap() {
                Event::Message(ControlMessage::Ping { nonce }) => {
                    pings += 1;
                    client.send(&ControlMessage::Pong { nonce }).await.unwrap();
                }
                other => panic!("the answering client got {other:?}"),
            }
        }
        client
            .send(&ControlMessage::Ping { nonce: 5 })
            .await
            .unwrap();
        (pings, next_non_ping(&mut client).await)
    };

    let ((code, elapsed, nonces), (pings, last)) = tokio::join!(silent, lively);
    assert_eq!(code, Some(4002));
    assert!(
        elapsed >= Duration::from_millis(2700) && elapsed < Duration::from_millis(4000),
        "closed after {elapsed:?}"
    );
    assert!(nonces.len() >= 2, "pings before the timeout: {nonces:?}");
    assert!(
        nonces.windows(2).all(|w| w[0] != w[1]),
        "nonces repeat: {nonces:?}"
    );
    assert!(pings >= 3, "the answering client saw {pings} pings");
    assert_eq!(last, Event::Message(ControlMessage::Pong { nonce: 5 }));
}

#[tokio::test]
async fn serve_graceful_shutdown() {
    let mut server = Server::start(&[]);
    let (mut client, _) = server.handshake(&[1]).await;
    // A connection stuck before its TLS handshake must not hold up shutdown.
    let addr = server
        .swp
        .trim_start_matches("wss://")
        .trim_end_matches("/swp")
        .to_owned();
    let _idle = tokio::net::TcpStream::connect(&addr).await.unwrap();

    let start = Instant::now();
    server.signal("TERM");
    assert_eq!(close_code(&next_non_ping(&mut client).await), Some(1001));
    let status = server
        .wait_exit(Duration::from_secs(2))
        .expect("salsa serve exits within 2 s of SIGTERM");
    assert!(status.success(), "exit status {status}");
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(
        tokio::net::TcpStream::connect(&addr).await.is_err(),
        "still listening"
    );

    // SIGINT works the same way.
    let mut server = Server::start(&[]);
    server.signal("INT");
    let status = server
        .wait_exit(Duration::from_secs(2))
        .expect("exits on SIGINT");
    assert!(status.success(), "exit status {status}");
}

/// The limits inside the 2 s a stop may take nest with room to spare: an
/// adapter's final recording write inside the edge's grace, the edge's grace and its runtime's
/// inside the supervisor's, which kills the edge, then gives up on what it can't reap, then gives
/// its runtime its own.
#[test]
fn serve_stop_limits_nest_within_2_s() {
    use salsa_supervisor::{EDGE_GRACE, RUNTIME_GRACE, STOP_BUDGET, STOP_LIMIT};
    let ms = Duration::from_millis;
    // The adapter waits 0.2 s past FINAL_WRITE for its recorder (lib.rs, exec.rs, vnc, rdp).
    let adapter = salsa_adapter::recorder::FINAL_WRITE + ms(200);
    // The edge's runtime: `salsa edge`'s shutdown_timeout.
    let edge = salsa_edge::SHUTDOWN_GRACE + ms(100);
    assert!(adapter < salsa_edge::SHUTDOWN_GRACE);
    assert!(edge < EDGE_GRACE);
    assert!(EDGE_GRACE < STOP_LIMIT);
    assert_eq!(STOP_BUDGET, Duration::from_secs(2));
    assert!(
        STOP_LIMIT + RUNTIME_GRACE + ms(200) <= STOP_BUDGET,
        "0.2 s of the 2 s are left for the process's own exit and a busy machine"
    );
}

/// The pid of `parent`'s child that runs `salsa ROLE`.
fn child_running(parent: u32, role: &str) -> i32 {
    for entry in std::fs::read_dir("/proc").unwrap().map_while(Result::ok) {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // `PID (COMM) STATE PPID …`: COMM may hold spaces and parentheses.
        let ppid = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1))
            .and_then(|p| p.parse::<u32>().ok());
        let argv = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        let mut argv = argv.split(|b| *b == 0);
        if ppid == Some(parent) && argv.nth(1) == Some(role.as_bytes()) {
            return pid;
        }
    }
    panic!("no salsa {role} under pid {parent}");
}

/// A child that can't be reaped doesn't hold up a stop: `salsa serve` exits within 2 s of
/// SIGTERM, and names the child it gave up on. The stand-in for a child with a thread inside
/// `fdatasync` on a disk that doesn't answer, which SIGKILL can't end until the call returns:
/// the dialer, traced by this test, which never waits for it. A traced process's zombie is its
/// tracer's to reap, so `salsa serve`, its parent, can't reap it either.
#[test]
fn serve_stop_gives_up_on_a_child_it_cant_reap() {
    use nix::sys::ptrace;
    use nix::unistd::Pid;

    let mut server = Server::start_logged(&[]);
    let dialer = child_running(server.child.id(), "dialer");
    // Seized, it doesn't stop: it goes on serving until it is killed. This thread is the tracer.
    ptrace::seize(Pid::from_raw(dialer), ptrace::Options::empty())
        .expect("tracing the dialer, a child of this test's child");

    let start = Instant::now();
    server.signal("TERM");
    let status = server
        .wait_exit(Duration::from_secs(2))
        .expect("salsa serve exits within 2 s of SIGTERM, a child unreaped");
    assert!(start.elapsed() < Duration::from_secs(2));
    // Something was left behind: not a clean stop.
    assert_eq!(status.code(), Some(1), "exit status {status}");
    // Its log is read on a thread of its own: it may end a moment after the exit.
    let gave_up = format!("stopping without reaping the dialer (pid {dialer}) within 1.7s");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !server.log.lock().unwrap().contains(&gave_up) {
        assert!(
            Instant::now() < deadline,
            "no {gave_up:?} in its log:\n{}",
            server.log.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // The edge stopped on time: only the dialer was left.
    let log = server.log.lock().unwrap().clone();
    assert!(!log.contains("the edge didn't exit"), "{log}");
    // This thread's exit detaches the tracer, and the zombie goes to init.
}

/// An edge that fails to start says why, though the supervisor kills it once its control
/// channel closes. Many at once, since the edge losing that race is rare on an idle machine.
#[test]
fn serve_startup_error_names_its_cause() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("bad.toml");
    std::fs::write(
        &config,
        "[[target]]\nname = \"x\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 22\n\
         user = \"u\"\n\
         host_key_sha256 = \"SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU\"\n\
         max_sessions = 1\n",
    )
    .unwrap();
    let servers: Vec<_> = (0..16)
        .map(|i| {
            Command::new(env!("CARGO_BIN_EXE_salsa"))
                .args(["serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir"])
                .arg(dir.path().join(format!("state-{i}")))
                .arg("--config")
                .arg(&config)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for server in servers {
        let out = server.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{stderr}");
        assert!(stderr.contains("max_sessions is"), "{stderr}");
    }
}

/// `salsa serve` with `env` set and the flags `args`, refused at the start: its exit code and its
/// stderr. The variables the test doesn't set are taken out of its environment.
fn refused(env: &[(&str, &str)], args: &[&str]) -> (Option<i32>, String) {
    let state = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_salsa"));
    for var in [
        "SALSA_PUBLIC_URL",
        "SALSA_WEBTRANSPORT",
        "SALSA_INSTANCE_FILE",
    ] {
        command.env_remove(var);
    }
    let out = command
        .args(["serve", "--listen", "127.0.0.1:0", "--state-dir"])
        .arg(state.path().join("state"))
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A setting the environment gives (a container's -e) that is wrong is refused at
/// the start, naming the variable, not the flag; and a flag beats its variable.
#[test]
fn serve_settings_from_the_environment_are_named_and_a_flag_beats_them() {
    // Refused by salsa serve's own rules, named by the variable, with the fix in its terms.
    let (code, err) = refused(
        &[("SALSA_PUBLIC_URL", "https://salsa.example:8443")],
        &["--container"],
    );
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.starts_with(
            "salsa serve: SALSA_PUBLIC_URL \"https://salsa.example:8443\" is https, which in a \
             container needs [tls]"
        ),
        "{err}"
    );
    assert!(
        err.contains("or use SALSA_PUBLIC_URL=http://localhost:PORT"),
        "{err}"
    );
    let (code, err) = refused(&[("SALSA_PUBLIC_URL", "http://10.0.0.5")], &[]);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.starts_with("salsa serve: SALSA_PUBLIC_URL \"http://10.0.0.5\" must be"),
        "{err}"
    );
    // Refused by clap, which would name the flag.
    let (code, err) = refused(
        &[("SALSA_WEBTRANSPORT", "sometimes")],
        &["--public-url", "https://salsa.example"],
    );
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.starts_with("error: invalid value 'sometimes' for 'SALSA_WEBTRANSPORT'"),
        "{err}"
    );
    // A flag beats its variable: the flag's value is the one used, and named.
    let (code, err) = refused(
        &[("SALSA_PUBLIC_URL", "http://localhost:9443")],
        &["--container", "--public-url", "https://salsa.example:8443"],
    );
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.starts_with("salsa serve: --public-url \"https://salsa.example:8443\" is https"),
        "{err}"
    );
    let (code, err) = refused(
        &[("SALSA_WEBTRANSPORT", "sometimes")],
        &[
            "--public-url",
            "https://salsa.example",
            "--webtransport",
            "blackhole",
        ],
    );
    assert_eq!(code, Some(2), "{err}");
    assert_eq!(err, "salsa serve: --webtransport blackhole needs --dev\n");
    let (code, err) = refused(
        &[("SALSA_WEBTRANSPORT", "blackhole")],
        &["--public-url", "https://salsa.example"],
    );
    assert_eq!(code, Some(2), "{err}");
    assert_eq!(
        err,
        "salsa serve: SALSA_WEBTRANSPORT=blackhole needs --dev\n"
    );
}

/// The public URL from the environment is the one served (the first-run link is
/// at it), and the log says at the start which settings came from there.
#[test]
fn serve_takes_its_public_url_from_the_environment() {
    let state = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["serve", "--listen", "127.0.0.1:0", "--state-dir"])
        .arg(state.path().join("state"))
        .env("SALSA_PUBLIC_URL", "http://localhost:9443")
        .env_remove("SALSA_WEBTRANSPORT")
        .env_remove("SALSA_INSTANCE_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    for line in BufReader::new(child.stderr.take().unwrap())
        .lines()
        .map_while(Result::ok)
    {
        said.push_str(&line);
        said.push('\n');
        if line.contains("first run: open") {
            break;
        }
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        said.contains(
            "settings from the environment: SALSA_PUBLIC_URL=http://localhost:9443 \
             (--public-url)"
        ),
        "{said}"
    );
    assert!(
        said.contains("salsa serve: first run: open http://localhost:9443/app/setup#code="),
        "{said}"
    );
}

/// One server at a time runs on a state directory: a second refuses at once, naming the directory
/// and what to do, and the first serves on. Two would each append to the anchor log, and the next
/// start would refuse it as damaged. The lock is the process's: once the first is killed the next
/// starts, and meanwhile the commands that read and write the directory beside the server do.
#[test]
fn serve_refuses_a_state_directory_another_server_runs_on() {
    let mut first = Server::start(&[]);
    let state = first._state.path().join("state");
    let serve = || {
        Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(["serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir"])
            .arg(&state)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };

    let mut second = serve();
    let started = Instant::now();
    while second.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let ran_on = second.try_wait().unwrap().is_none();
    let _ = second.kill();
    let out = second.wait_with_output().unwrap();
    assert!(!ran_on, "a second server runs on {}", state.display());
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(
        said.contains(&format!(
            "salsa serve: a salsa serve already runs on the state directory {}",
            state.display()
        )) && said.contains("stop it first")
            && said.contains("--state-dir"),
        "{said}"
    );
    assert!(
        out.stdout.is_empty(),
        "a refused start printed a startup line"
    );
    assert!(first.child.try_wait().unwrap().is_none(), "the first ended");

    // What is run beside a server: a command that writes the directory, and a backup, which
    // doesn't list the lock among what it leaves out.
    let beside = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(args)
            .arg("--state-dir")
            .arg(&state)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{args:?}: {said}");
        said
    };
    beside(&["target", "list"]);
    let backup = first._state.path().join("backup.tar");
    let said = beside(&["store", "backup", "--out", backup.to_str().unwrap()]);
    assert!(!said.contains(".serve.lock"), "{said}");

    // Killed, with nothing to tidy up: the next start serves.
    first.signal("KILL");
    first.wait_exit(Duration::from_secs(5)).expect("killed");
    let mut next = serve();
    let mut line = String::new();
    BufReader::new(next.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let _ = next.kill();
    let out = next.wait_with_output().unwrap();
    assert!(
        line.contains("\"listening\""),
        "{line} {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
