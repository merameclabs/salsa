//! Integration tests: SSH sessions through `salsa serve --dev`, each in its own adapter process,
//! against a throwaway sshd (`salsa_dev::testenv`).

use std::process::Command;
use std::time::{Duration, Instant};

use salsa_dev::client::{Client, Event};
use salsa_dev::term::Term;
use salsa_proto::control::{CloseReason, ControlMessage};

mod common;
use common::{Env, Launch, PROMPT, STEP, STRAY_FD, cmdline, exists, gone_within, refused};

async fn expect_error(client: &mut Client, want: &str) {
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Error { code, .. }) => {
                assert_eq!(code, want);
                return;
            }
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            other => panic!("expected Error {want}, got {other:?}"),
        }
    }
}

/// The connection is still open: a Ping gets its Pong.
async fn still_open(client: &mut Client) {
    client
        .send(&ControlMessage::Ping { nonce: 4242 })
        .await
        .unwrap();
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Pong { nonce: 4242 }) => return,
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            other => panic!("expected our Pong, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn ssh_session_lifecycle() {
    let env = Env::start();
    let (mut term, _) = Term::open(&env.swp, true, "dev-ssh", 80, 24).await.unwrap();
    assert!(term.session_id.starts_with("s-"), "{}", term.session_id);
    term.wait_text(PROMPT, STEP).await.unwrap();

    // The session runs in its own adapter: `salsa adapter …`, a child of the server. It isn't
    // dumpable, so its environment and fds are hidden even from its own uid; the
    // supervisor's tests check what it starts adapters with (a cleared environment, stdout on
    // /dev/null, sockets at 3 and 4).
    let adapter = env.adapter();
    let args = cmdline(adapter);
    assert_eq!(&args[..3], ["salsa", "adapter", "--session"], "{args:?}");
    assert_eq!(args[3], term.session_id);
    let environ = std::fs::read(format!("/proc/{adapter}/environ")).unwrap_err();
    assert_eq!(
        environ.kind(),
        std::io::ErrorKind::PermissionDenied,
        "{environ}"
    );
    for fd in [1, 3] {
        let err = std::fs::read_link(format!("/proc/{adapter}/fd/{fd}")).unwrap_err();
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::PermissionDenied,
            "fd {fd}: {err}"
        );
    }

    // Commands run, and resizes reach the PTY.
    term.input(b"echo $((6*7))\r").await.unwrap();
    term.wait_text("\n42\nsalsa-test$", STEP).await.unwrap();
    term.resize(100, 30).await.unwrap();
    term.input(b"stty size\r").await.unwrap();
    term.wait_text("\n30 100\n", STEP).await.unwrap();

    // One session per connection.
    term.client()
        .send(&ControlMessage::Open(salsa_proto::control::Open {
            target: "dev-ssh".into(),
            cols: Some(80),
            rows: Some(24),
            ..Default::default()
        }))
        .await
        .unwrap();
    let mut saw_limit = false;
    while !saw_limit {
        match term.client().recv().await.unwrap() {
            Event::Message(ControlMessage::Error { code, .. }) => {
                assert_eq!(code, "session_limit");
                saw_limit = true;
            }
            Event::Message(ControlMessage::Ping { nonce }) => {
                term.client()
                    .send(&ControlMessage::Pong { nonce })
                    .await
                    .unwrap();
            }
            Event::Terminal(_)
            | Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            other => panic!("expected session_limit, got {other:?}"),
        }
    }

    // Close ends the session, and its adapter is gone within 3 s.
    term.close().await.unwrap();
    let closed = term.wait_closed(STEP).await.unwrap();
    assert_eq!(closed.reason, CloseReason::ClientClosed);
    assert!(
        gone_within(adapter, Duration::from_secs(3)),
        "the adapter outlived its session"
    );

    // The connection stays open, but its ticket made its one attachment: another Open is
    // ticket_used. A new launch opens dev-ssh.
    let mut client = term.into_client();
    still_open(&mut client).await;
    assert_eq!(
        refused(Term::open_on(client, "dev-ssh", 80, 24).await),
        "ticket_used"
    );
    let (mut again, _) = Term::open(&env.swp, true, "dev-ssh", 80, 24).await.unwrap();
    again.wait_text(PROMPT, STEP).await.unwrap();
}

/// Regression: fds that `salsa serve` inherits without close-on-exec must not reach
/// the adapter, which refuses to run with any fd but 0–3.
#[tokio::test]
async fn ssh_session_opens_when_the_edge_inherits_stray_fds() {
    let env = Env::start_with(true, None);
    assert!(
        !std::path::Path::new(&format!("/proc/{}/fd/{STRAY_FD}", env.server.id())).exists(),
        "salsa serve kept the stray fd"
    );
    // The adapter checks its fds at startup, so a shell means it saw only 0-3.
    let mut term = env.shell().await;
    term.input(b"exit\r").await.unwrap();
    let closed = term.wait_closed(STEP).await.unwrap();
    assert_eq!(closed.reason, CloseReason::Exit);
}

#[tokio::test]
async fn ssh_host_key_mismatch_refuses_before_auth() {
    let env = Env::start();
    let mut client = env.client(Launch::Open("dev-ssh-badpin".into())).await;
    client
        .send(&ControlMessage::Open(salsa_proto::control::Open {
            target: "dev-ssh-badpin".into(),
            cols: Some(80),
            rows: Some(24),
            ..Default::default()
        }))
        .await
        .unwrap();
    expect_error(&mut client, "host_key_mismatch").await;
    still_open(&mut client).await;

    // sshd saw the connection, but no authentication attempt: no credential left the gateway.
    std::thread::sleep(Duration::from_millis(300));
    let log = std::fs::read_to_string(&env.sshd.info().log_file).unwrap();
    assert!(log.contains("Connection from 127.0.0.1"), "{log}");
    for auth in [
        "Accepted ",
        "Failed ",
        "Postponed ",
        "authenticating user",
        "Invalid user",
    ] {
        assert!(!log.contains(auth), "sshd logged {auth:?}:\n{log}");
    }
    // The failed session's adapter is gone too.
    let start = Instant::now();
    while !env.adapters().is_empty() && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(env.adapters(), Vec::<u32>::new());
}

#[tokio::test]
async fn ssh_unknown_target() {
    let env = Env::start();
    // The launch is refused: no ticket, no connection, no adapter.
    assert_eq!(
        refused(Term::open(&env.swp, true, "no-such-target", 80, 24).await),
        "unknown_target"
    );
    assert!(
        env.adapters().is_empty(),
        "no adapter for an unknown target"
    );

    // On a connection whose ticket names dev-ssh, another target is ticket_mismatch, which
    // doesn't use the connection up: dev-ssh then opens.
    let mut client = env.client(Launch::Open("dev-ssh".into())).await;
    client
        .send(&ControlMessage::Open(salsa_proto::control::Open {
            target: "nope".into(),
            cols: Some(80),
            rows: Some(24),
            ..Default::default()
        }))
        .await
        .unwrap();
    expect_error(&mut client, "ticket_mismatch").await;
    let mut term = Term::open_on(client, "dev-ssh", 80, 24).await.unwrap();
    term.wait_text(PROMPT, STEP).await.unwrap();
}

#[tokio::test]
async fn ssh_open_failures_map_to_codes() {
    let env = Env::start();
    for (target, want) in [
        ("closed-port", "target_unreachable"),
        ("dev-ssh-wrongkey", "auth_failed"),
        ("dev-ssh-badpin", "host_key_mismatch"),
    ] {
        assert_eq!(
            refused(Term::open(&env.swp, true, target, 80, 24).await),
            want,
            "{target}"
        );
    }
    // Each failed session's adapter exits.
    let start = Instant::now();
    while !env.adapters().is_empty() && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(env.adapters(), Vec::<u32>::new());
}

#[tokio::test]
async fn ssh_exit_status_propagates() {
    let env = Env::start();
    let mut term = env.shell().await;
    let adapter = env.adapter();
    term.input(b"exit 7\r").await.unwrap();
    let closed = term.wait_closed(STEP).await.unwrap();
    assert_eq!(closed.reason, CloseReason::Exit);
    assert_eq!(closed.exit_status, Some(7));
    assert!(gone_within(adapter, Duration::from_secs(3)));

    // A shell killed by a signal reports the signal.
    let mut term = env.shell().await;
    term.input(b"kill -KILL $$\r").await.unwrap();
    let closed = term.wait_closed(STEP).await.unwrap();
    assert_eq!(closed.reason, CloseReason::Exit);
    assert_eq!(closed.exit_signal.as_deref(), Some("KILL"), "{closed:?}");
}

/// A dropped connection leaves the session lingering for a resume; once the
/// linger expires with no viewer connected, the adapter disconnects and exits.
#[tokio::test]
async fn adapter_exits_when_client_disconnects() {
    const LINGER: Duration = Duration::from_millis(1500);
    let env = Env::start_with(false, Some(LINGER.as_millis() as u64));
    let term = env.shell().await;
    let adapter = env.adapter();
    // No Close and no WebSocket close: the TCP connection just goes away.
    let dropped = Instant::now();
    term.into_client().drop_connection();
    std::thread::sleep(LINGER / 2);
    assert!(exists(adapter), "the adapter didn't linger for a resume");
    assert!(
        gone_within(adapter, LINGER + Duration::from_secs(3)),
        "the adapter outlived its linger"
    );
    assert!(
        dropped.elapsed() >= LINGER,
        "the adapter exited before the linger expired"
    );
}

#[tokio::test]
async fn adapter_crash_reports_adapter_failed() {
    let env = Env::start();
    let mut term = env.shell().await;
    let adapter = env.adapter();
    let status = Command::new("kill")
        .args(["-KILL", &adapter.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    let closed = term.wait_closed(STEP).await.unwrap();
    assert_eq!(closed.reason, CloseReason::AdapterFailed);
    // The edge reaped it: no zombie is left.
    assert!(gone_within(adapter, Duration::from_secs(3)));
    still_open(term.client()).await;
}

/// Process memory (`design/reliability-and-scale.md` §1): the edge and the supervisor are the
/// last the OOM killer picks. Each process sets its `oom_score_adj` as it applies its sandbox:
/// the edge and the supervisor as low as they may (-900 with `CAP_SYS_RESOURCE`; unprivileged,
/// what `salsa serve` inherited), and above that a session's adapter 500, the keys process and the
/// dialer 100 (counted from what was inherited, when that is above 0); and the kernel's own
/// score, which the killer compares, is lower for the edge and the supervisor than for any other
/// process of the tree.
#[tokio::test]
async fn the_edge_and_the_supervisor_are_the_last_the_oom_killer_picks() {
    let env = Env::start();
    let _term = env.shell().await;
    let read = |pid: u32, file: &str| -> i32 {
        std::fs::read_to_string(format!("/proc/{pid}/{file}"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    };
    let one = |role: &str| {
        let pids = salsa_dev::bench::children_of(env.server.id(), role);
        let [pid] = pids[..] else {
            panic!("expected one {role}, found {pids:?}")
        };
        pid
    };
    let supervisor = env.server.id();
    let (edge, keys, dialer, adapter) = (one("edge"), one("keys"), one("dialer"), env.adapter());
    // This test runs unprivileged: the protected two keep what the test started them with.
    let inherited = read(std::process::id(), "oom_score_adj");
    // A session's processes are 500 above it, and 1000 is the largest there is: started higher
    // than 500 (a CI runner's jobs are at 500), they would all be at 1000 and the sums below
    // wouldn't hold.
    assert!(
        inherited <= 500,
        "the test runs at oom_score_adj {inherited}"
    );
    let above = inherited.max(0);
    assert_eq!(read(supervisor, "oom_score_adj"), inherited);
    assert_eq!(read(edge, "oom_score_adj"), inherited);
    assert_eq!(read(keys, "oom_score_adj"), above + 100);
    assert_eq!(read(dialer, "oom_score_adj"), above + 100);
    assert_eq!(read(adapter, "oom_score_adj"), above + 500);
    // What the killer compares.
    for protected in [supervisor, edge] {
        for other in [keys, dialer, adapter] {
            assert!(
                read(protected, "oom_score") < read(other, "oom_score"),
                "pid {protected} would be picked before pid {other}"
            );
        }
    }
}
