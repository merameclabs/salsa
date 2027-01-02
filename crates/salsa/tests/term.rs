//! Integration tests for terminal state sync: the engine in the adapter, input
//! first, and sessions that outlive their connections, through `salsa serve --dev` against a
//! test sshd.

use std::time::{Duration, Instant};

use salsa_dev::client::{Client, Event, Transport, process_headers};
use salsa_dev::term::{Term, TermEvent};
use salsa_dev::ticket::{Launch, process_key};
use salsa_proto::control::{CloseReason, ControlMessage, Role};

mod common;
use common::{Env, PROMPT, STEP, exists, gone_within, refused};

/// Applies diffs until the screen has been still for 300 ms.
async fn settle(term: &mut Term) {
    term.settle(Duration::from_millis(300), STEP).await.unwrap();
}

/// The next diff, or a failure.
async fn next_diff(term: &mut Term) -> salsa_proto::terminal::Diff {
    match tokio::time::timeout(STEP, term.next())
        .await
        .unwrap()
        .unwrap()
    {
        TermEvent::Diff(d) => d,
        TermEvent::Closed(c) => panic!("expected a diff, got {c:?}"),
    }
}

/// The dev snapshot's lines, without trailing blank lines.
fn lines(snapshot: &serde_json::Value) -> Vec<String> {
    let mut lines: Vec<String> = snapshot["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_owned())
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

fn screen_lines(term: &mut Term) -> Vec<String> {
    let mut lines = term.screen().lines();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[tokio::test]
async fn term_input_not_queued_behind_output() {
    let env = Env::start();
    let mut term = env.shell().await;
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("typed");
    // A flood of output from a background job, while the shell reads input.
    term.type_text("yes &\r").await.unwrap();
    term.wait_for(STEP, |t| t.text().contains("y\ny\ny\ny"))
        .await
        .unwrap();
    term.pump(Duration::from_millis(500)).await.unwrap();
    let before = env.pty_bytes(&term.session_id).await;

    let start = Instant::now();
    term.type_text(&format!("touch {}\r", marker.display()))
        .await
        .unwrap();
    while !marker.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "typed input took over 1 s to reach the shell during a flood"
        );
        // Keep consuming diffs, as a client would.
        let _ = tokio::time::timeout(Duration::from_millis(5), term.next()).await;
    }
    let reached = start.elapsed();
    let after = env.pty_bytes(&term.session_id).await;
    assert!(
        after > before,
        "the flood didn't keep flowing ({before} → {after} bytes)"
    );
    eprintln!("input reached the shell in {reached:?} during the flood");
    // Stop the flood: the screen goes still.
    term.type_text("kill %1\r").await.unwrap();
    settle(&mut term).await;
}

#[tokio::test]
async fn term_ctrl_c_under_flood() {
    let env = Env::start();
    let mut term = env.shell().await;
    term.type_text("yes\r").await.unwrap();
    term.pump(Duration::from_secs(1)).await.unwrap();
    let pty_before = env.pty_bytes(&term.session_id).await;
    assert!(
        pty_before > 1_000_000,
        "yes produced only {pty_before} bytes in 1 s"
    );

    let start = Instant::now();
    term.ctrl('c').await.unwrap();
    term.wait_for(Duration::from_secs(2), Term::at_prompt)
        .await
        .unwrap();
    let stopped = start.elapsed();
    // And it stays stopped: the rows stop changing.
    settle(&mut term).await;
    assert!(term.at_prompt(), "{}", term.text());
    let pty_after = env.pty_bytes(&term.session_id).await;
    term.pump(Duration::from_millis(300)).await.unwrap();
    assert_eq!(
        env.pty_bytes(&term.session_id).await,
        pty_after,
        "output continued after Ctrl-C"
    );
    eprintln!("Ctrl-C reached a prompt in {stopped:?}");
}

#[tokio::test]
async fn term_late_join_full_diff() {
    let env = Env::start();
    let mut a = env.shell().await;
    a.type_text("printf 'join\\x2dmarker \\033[31mred\\033[0m\\n'; seq 1 40\r")
        .await
        .unwrap();
    a.wait_for(STEP, |t| t.text().contains("\n40\n") && t.at_prompt())
        .await
        .unwrap();
    settle(&mut a).await;

    let mut b = Term::join(&env.swp, true, &a.session_id).await.unwrap();
    assert_eq!(b.role, Role::Viewer);
    assert_ne!(b.viewer_id, a.viewer_id);
    let first = next_diff(&mut b).await;
    assert!(first.full, "a late join starts with a full diff");
    assert_eq!(first.seq, 1);
    assert_eq!((first.cols, first.rows), (80, 24));
    // Both show the same screen, and so does the engine.
    assert_eq!(screen_lines(&mut b), screen_lines(&mut a));
    assert_eq!(b.screen().divergent_cells(&a.screen()), 0);
    let snapshot = env.snapshot(&a.session_id).await;
    assert_eq!(lines(&snapshot), screen_lines(&mut b));

    // The viewer follows the controller's typing.
    a.type_text("echo $((6*7))\r").await.unwrap();
    b.wait_text("\n42\nsalsa-test$", STEP).await.unwrap();

    // A viewer's keys are dropped, with at most one not_controller a second.
    for _ in 0..5 {
        b.type_text("x").await.unwrap();
    }
    b.pump(Duration::from_millis(300)).await.unwrap();
    assert_eq!(b.errors, ["not_controller"]);
    a.pump(Duration::from_millis(100)).await.unwrap();
    assert!(
        !a.text().contains('x'),
        "a viewer's key reached the shell:\n{}",
        a.text()
    );

    // Joining a session that doesn't exist fails.
    assert_eq!(
        refused(Term::join(&env.swp, true, "s-nonexistent").await),
        "unknown_session"
    );
}

#[tokio::test]
async fn term_resume_from_acked_seq() {
    let env = Env::start();
    let mut a = env.shell().await;
    a.type_text("echo before-drop\r").await.unwrap();
    a.wait_for(STEP, |t| {
        t.text().contains("\nbefore-drop\n") && t.at_prompt()
    })
    .await
    .unwrap();
    settle(&mut a).await;
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());
    // The acks reach the server before the drop.
    env.wait_acked(&session, a.last_seq).await;

    let (model, last_seq) = a.drop_connection();
    let mut a = Term::resume(&env.swp, true, &session, &viewer, last_seq, Some(model))
        .await
        .unwrap();
    assert_eq!(a.role, Role::Controller, "a resumed viewer keeps its role");
    let first = next_diff(&mut a).await;
    assert!(
        !first.full,
        "resuming from an acknowledged diff needs no full repaint"
    );
    assert_eq!(first.seq, last_seq + 1, "seq continues per viewer");

    // Typing works again, and nothing is duplicated.
    a.type_text("echo after-resume\r").await.unwrap();
    a.wait_for(STEP, |t| {
        t.text().contains("\nafter-resume\n") && t.at_prompt()
    })
    .await
    .unwrap();
    settle(&mut a).await;
    let text = a.text();
    assert_eq!(text.matches("\nbefore-drop\n").count(), 1, "{text}");
    assert_eq!(text.matches("\nafter-resume\n").count(), 1, "{text}");
    let snapshot = env.snapshot(&session).await;
    assert_eq!(lines(&snapshot), screen_lines(&mut a));

    // Resuming an unknown viewer fails.
    assert_eq!(
        refused(Term::resume(&env.swp, true, &session, "v-nobody", 1, None).await),
        "unknown_viewer"
    );
}

#[tokio::test]
async fn term_resume_falls_back_to_full() {
    let env = Env::start();
    let mut a = env.shell().await;
    // Each line waits for the prompt after it: typed before the shell's prompt is back, the tty
    // echoes the next command ahead of the prompt, and its output then follows the prompt on one
    // row (`salsa-test$ line-4`), never `\nline-4\n`.
    for i in 0..20 {
        a.type_text(&format!("echo line-{i}\r")).await.unwrap();
        a.wait_for(STEP, |t| {
            t.text().contains(&format!("\nline-{i}\n")) && t.at_prompt()
        })
        .await
        .unwrap();
    }
    settle(&mut a).await;
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());
    env.wait_acked(&session, a.last_seq).await;
    let (_, last_seq) = a.drop_connection();
    assert!(last_seq > 20);

    // The server no longer has the screen it sent at seq 1: a full diff, onto a fresh model.
    let mut a = Term::resume(&env.swp, true, &session, &viewer, 1, None)
        .await
        .unwrap();
    let first = next_diff(&mut a).await;
    assert!(first.full, "a resume from a forgotten seq gets a full diff");
    assert_eq!(first.seq, last_seq + 1);
    let snapshot = env.snapshot(&session).await;
    assert_eq!(lines(&snapshot), screen_lines(&mut a));

    // And so does a client that has nothing (last_seq 0).
    let (_, last_seq) = a.drop_connection();
    let mut a = Term::resume(&env.swp, true, &session, &viewer, 0, None)
        .await
        .unwrap();
    let first = next_diff(&mut a).await;
    assert!(first.full);
    assert_eq!(first.seq, last_seq + 1);
    assert_eq!(lines(&snapshot), screen_lines(&mut a));
}

#[tokio::test]
async fn term_geometry_epoch() {
    let env = Env::start();
    let mut a = env.shell().await;
    let mut b = Term::join(&env.swp, true, &a.session_id).await.unwrap();
    let first = next_diff(&mut b).await;
    assert_eq!(first.epoch, 1);
    settle(&mut a).await;
    let epoch1 = a.epoch;
    assert_eq!(epoch1, 1);

    // The controller's Resize starts epoch 2; every viewer's first diff of it is full.
    a.resize(100, 30).await.unwrap();
    for term in [&mut a, &mut b] {
        let d = next_diff(term).await;
        assert_eq!((d.epoch, d.cols, d.rows), (2, 100, 30));
        assert!(d.full, "the first diff of an epoch is full");
    }
    a.type_text("stty size\r").await.unwrap();
    a.wait_text("\n30 100\n", STEP).await.unwrap();
    b.wait_text("\n30 100\n", STEP).await.unwrap();
    settle(&mut a).await;
    settle(&mut b).await;
    assert_eq!(screen_lines(&mut b), screen_lines(&mut a));
    let snapshot = env.snapshot(&a.session_id).await;
    assert_eq!(snapshot["epoch"], 2);
    assert_eq!(
        (snapshot["cols"].as_u64(), snapshot["rows"].as_u64()),
        (Some(100), Some(30))
    );

    // A viewer's Resize is dropped: no new epoch.
    b.resize(60, 20).await.unwrap();
    b.pump(Duration::from_millis(300)).await.unwrap();
    assert_eq!(b.errors, ["not_controller"]);
    assert_eq!(env.snapshot(&a.session_id).await["epoch"], 2);
}

/// The shell's pid, which `echo` prints between markers: the same shell after a resume.
async fn shell_pid(term: &mut Term, tag: &str) -> String {
    term.type_text(&format!("echo {tag}-$$-END\r"))
        .await
        .unwrap();
    let start = format!("\n{tag}-");
    term.wait_for(STEP, |t| t.text().contains(&start) && t.at_prompt())
        .await
        .unwrap();
    let text = term.text();
    let after = &text[text.find(&start).unwrap() + start.len()..];
    after[..after.find("-END").unwrap()].to_owned()
}

/// Edge-restart survival: kill -9 of the edge leaves salsa serve running; another edge starts in
/// its place and adopts the terminal session, whose viewer resumes it, with the same shell
/// (and adapter), from the last diff it applied, and typing works.
#[tokio::test]
async fn term_survives_kill_9_of_the_edge() {
    let env = Env::start();
    let mut a = env.shell().await;
    let pid = shell_pid(&mut a, "before").await;
    settle(&mut a).await;
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());
    env.wait_acked(&session, a.last_seq).await;
    let adapter = env.adapter();
    let edge = env.kill_edge();
    let mut carried = Some(a.drop_connection());
    // The page's backoff: it resumes once the new edge serves. A failed attempt took the model:
    // the next asks for everything.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut a = loop {
        let (model, last_seq) = match carried.take() {
            Some((model, last_seq)) => (Some(model), last_seq),
            None => (None, 0),
        };
        match Term::resume(&env.swp, true, &session, &viewer, last_seq, model).await {
            Ok(term) => break term,
            Err(e) => {
                assert!(Instant::now() < deadline, "no resume within 20 s: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    };
    assert_eq!(a.role, Role::Controller, "a resumed viewer keeps its role");
    let edges = salsa_dev::bench::children_of(env.server.id(), "edge");
    assert!(
        edges.len() == 1 && edges[0] != edge,
        "another edge serves: {edges:?}"
    );
    assert_eq!(
        env.adapters(),
        [adapter],
        "the same adapter runs the session"
    );
    assert_eq!(shell_pid(&mut a, "after").await, pid, "the same shell");
    settle(&mut a).await;
    let text = a.text();
    assert_eq!(text.matches("\nbefore-").count(), 1, "{text}");
    // The session ends as any other: its controller closes it.
    a.close().await.unwrap();
    assert!(gone_within(adapter, STEP), "the adapter outlived the close");
}

/// A connection with a ticket for `what` over WebTransport, as a page with
/// `?transport=webtransport` makes, after the handshake.
async fn attach_webtransport(env: &Env, what: &Launch) -> anyhow::Result<Client> {
    let (client, _) = Client::attach_over(
        Transport::Webtransport,
        &env.swp,
        true,
        what,
        &process_headers(),
        process_key(),
    )
    .await?;
    Ok(client)
}

/// Edge-restart survival over WebTransport: the edge started in a kill -9'd one's place has its
/// QUIC keys, so the viewer's next packet (the page's RTT probe, a `Ping` a second) gets a
/// stateless reset back and the connection ends at once, where it would wait out the 10 s idle
/// timeout; the viewer resumes over WebTransport, with the same shell.
#[tokio::test]
async fn term_on_webtransport_survives_kill_9_of_the_edge() {
    let env = Env::start();
    let open = Launch::Open("dev-ssh".into());
    let client = attach_webtransport(&env, &open).await.unwrap();
    let mut a = Term::open_on(client, "dev-ssh", 80, 24).await.unwrap();
    a.wait_text(PROMPT, STEP).await.unwrap();
    let pid = shell_pid(&mut a, "before").await;
    settle(&mut a).await;
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());
    env.wait_acked(&session, a.last_seq).await;
    let conn = (**a.client().webtransport().unwrap().session()).clone();
    let edge = env.kill_edge();
    let killed = Instant::now();
    let mut probes = tokio::time::interval(Duration::from_secs(1));
    let ended = loop {
        tokio::select! {
            ended = conn.closed() => break ended,
            _ = probes.tick() => {
                let _ = a.client().send(&ControlMessage::Ping { nonce: 1 }).await;
            }
        }
    };
    let after = killed.elapsed();
    eprintln!("the connection ended {after:?} after the kill ({ended})");
    // Nothing else ends it before the idle timeout (10 s): the reset's own error isn't what
    // `closed` says, which the session's teardown overwrites with its local close.
    assert!(
        after < Duration::from_secs(5),
        "it ended {after:?} after the kill: the idle timeout, not a stateless reset"
    );
    let mut carried = Some(a.drop_connection());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut a = loop {
        let (model, last_seq) = match carried.take() {
            Some((model, last_seq)) => (Some(model), last_seq),
            None => (None, 0),
        };
        let what = Launch::Resume {
            session: session.clone(),
            viewer: viewer.clone(),
        };
        let client = match attach_webtransport(&env, &what).await {
            Ok(client) => client,
            Err(e) => {
                assert!(Instant::now() < deadline, "no resume within 20 s: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        break Term::resume_on(client, &session, &viewer, last_seq, model)
            .await
            .unwrap();
    };
    eprintln!("resumed {:?} after the kill", killed.elapsed());
    assert_eq!(a.client().transport(), Transport::Webtransport);
    assert_ne!(
        salsa_dev::bench::children_of(env.server.id(), "edge"),
        [edge]
    );
    assert_eq!(shell_pid(&mut a, "after").await, pid, "the same shell");
    a.close().await.unwrap();
}

/// Sends `salsa serve` SIGHUP: planned maintenance, a new edge to move the sessions to.
fn sighup(env: &Env) {
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(env.server.id() as i32),
        nix::sys::signal::Signal::SIGHUP,
    )
    .unwrap();
}

/// The server's one edge, once it is the only one: `salsa serve` runs two while one hands over.
fn one_edge(env: &Env) -> u32 {
    let deadline = Instant::now() + STEP;
    loop {
        let edges = salsa_dev::bench::children_of(env.server.id(), "edge");
        match edges[..] {
            [edge] => return edge,
            _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => panic!("expected one edge, found {edges:?}"),
        }
    }
}

/// Planned maintenance (make-before-break): SIGHUP starts a new edge beside the serving one,
/// which tells its viewer to move (close code 4005) and exits; the viewer resumes on the new
/// edge at its first try, with the same shell (and adapter), from the last diff it applied.
#[tokio::test]
async fn term_moves_to_a_new_edge_on_sighup() {
    let env = Env::start();
    let mut a = env.shell().await;
    let pid = shell_pid(&mut a, "before").await;
    settle(&mut a).await;
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());
    env.wait_acked(&session, a.last_seq).await;
    let adapter = env.adapter();
    let old = one_edge(&env);
    sighup(&env);
    let moved_at = Instant::now();
    let closed = loop {
        match tokio::time::timeout(STEP, a.next_event()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => break e.to_string(),
            Err(_) => panic!("the viewer wasn't told to move within {STEP:?}"),
        }
    };
    assert!(closed.contains("Some(4005)"), "told to move: {closed}");
    let (model, last_seq) = a.drop_connection();
    // As the page does: at once, and its first try works.
    let mut a = Term::resume(&env.swp, true, &session, &viewer, last_seq, Some(model))
        .await
        .expect("the resume on the new edge");
    eprintln!("resumed {:?} after the SIGHUP", moved_at.elapsed());
    assert_eq!(a.role, Role::Controller, "a resumed viewer keeps its role");
    assert!(gone_within(old, STEP), "the old edge didn't exit");
    assert_ne!(one_edge(&env), old, "another edge serves");
    assert_eq!(
        env.adapters(),
        [adapter],
        "the same adapter runs the session"
    );
    assert_eq!(shell_pid(&mut a, "after").await, pid, "the same shell");
    settle(&mut a).await;
    let text = a.text();
    assert_eq!(text.matches("\nbefore-").count(), 1, "{text}");
    a.close().await.unwrap();
    assert!(gone_within(adapter, STEP), "the adapter outlived the close");
}

/// Planned maintenance: a new edge that can't start (here, `salsa.toml` broken meanwhile) leaves
/// the serving edge serving, its viewer still connected; once the file is mended, SIGHUP moves
/// the session.
#[tokio::test]
async fn a_new_edge_that_fails_leaves_the_serving_one() {
    let env = Env::start();
    let mut a = env.shell().await;
    let old = one_edge(&env);
    let config = env.state.parent().unwrap().join("salsa.toml");
    let good = std::fs::read(&config).unwrap();
    std::fs::write(&config, "[target\nbroken").unwrap();
    sighup(&env);
    // The new edge refuses the file and exits; nothing reaches the viewer meanwhile.
    a.pump(Duration::from_secs(2)).await.unwrap();
    assert_eq!(one_edge(&env), old, "the serving edge serves on");
    a.type_text("echo still-here\r").await.unwrap();
    a.wait_text("\nstill-here\n", STEP).await.unwrap();
    std::fs::write(&config, good).unwrap();
    sighup(&env);
    let closed = loop {
        match tokio::time::timeout(STEP, a.next_event()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => break e.to_string(),
            Err(_) => panic!("the viewer wasn't told to move within {STEP:?}"),
        }
    };
    assert!(closed.contains("Some(4005)"), "told to move: {closed}");
    assert!(gone_within(old, STEP), "the old edge didn't exit");
}

#[tokio::test]
async fn term_session_lingers_then_exits() {
    const LINGER: Duration = Duration::from_millis(1500);
    let env = Env::start_with(false, Some(LINGER.as_millis() as u64));
    let a = env.shell().await;
    let adapter = env.adapter();
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());

    // With a viewer still connected, the controller's drop doesn't start the linger.
    let mut b = Term::join(&env.swp, true, &session).await.unwrap();
    next_diff(&mut b).await;
    let (_, last_seq) = a.drop_connection();
    b.pump(LINGER * 2).await.unwrap();
    assert!(exists(adapter), "the session ended with a viewer connected");

    // With nobody connected it lingers, and a resume within the linger keeps it.
    b.into_client().drop_connection();
    tokio::time::sleep(LINGER / 2).await;
    assert!(exists(adapter), "the session didn't linger");
    let mut a = Term::resume(&env.swp, true, &session, &viewer, last_seq, None)
        .await
        .unwrap();
    a.type_text("echo still-here\r").await.unwrap();
    a.wait_text("\nstill-here\n", STEP).await.unwrap();

    // Then it ends once the linger expires with no viewer, and the adapter exits.
    let dropped = Instant::now();
    a.into_client().drop_connection();
    assert!(
        gone_within(adapter, LINGER + Duration::from_secs(3)),
        "the adapter outlived the linger"
    );
    assert!(
        dropped.elapsed() >= LINGER,
        "the session ended before the linger expired"
    );
    assert_eq!(
        refused(Term::resume(&env.swp, true, &session, &viewer, 0, None).await),
        "unknown_session"
    );
}

/// An upload that goes keeps its session past the linger when its page is gone, and the session
/// ends once the upload has.
#[tokio::test]
async fn term_an_upload_that_goes_holds_its_session() {
    const LINGER: Duration = Duration::from_millis(1000);
    let env = Env::start_with(false, Some(LINGER.as_millis() as u64));
    let mut a = env.shell().await;
    let adapter = env.adapter();
    let base = format!("/api/v1/live-sessions/{}/transfers", a.session_id);
    let dir = tempfile::tempdir().unwrap();
    let ask = async |path: String, body: Vec<u8>| {
        let headers = [
            ("sec-fetch-site", "same-origin"),
            ("content-type", "application/json"),
        ];
        let (status, bytes) =
            salsa_dev::client::http_request(&env.url, "POST", &path, &headers, Some(&body), true)
                .await
                .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
        assert!((200..300).contains(&status), "{path}: {status} {answer}");
        answer
    };
    let upload = serde_json::json!({"direction": "upload", "way": "folder",
        "path": dir.path(), "files": [{"name": "a", "size": 6}]});
    let t = ask(base.clone(), upload.to_string().into_bytes()).await;
    let part = format!("{base}/{}/files/0", t["id"].as_str().unwrap());
    ask(format!("{part}?offset=0"), b"abc".to_vec()).await;

    // What it is told of the files doesn't trouble a terminal.
    a.settle(Duration::from_millis(200), STEP).await.unwrap();
    a.into_client().drop_connection();
    tokio::time::sleep(LINGER * 3).await;
    assert!(exists(adapter), "the session ended under its upload");
    ask(format!("{part}?offset=3"), b"def".to_vec()).await;
    assert_eq!(std::fs::read(dir.path().join("a")).unwrap(), b"abcdef");
    // It looks again every 5 s.
    assert!(
        gone_within(adapter, LINGER + Duration::from_secs(8)),
        "the adapter outlived its upload"
    );
}

/// Waits for `Closed` and returns its reason.
async fn closed_reason(term: &mut Term) -> CloseReason {
    term.wait_closed(STEP).await.unwrap().reason
}

#[tokio::test]
async fn term_controller_close_ends_session() {
    let env = Env::start();
    let mut a = env.shell().await;
    let adapter = env.adapter();
    let mut b = Term::join(&env.swp, true, &a.session_id).await.unwrap();
    next_diff(&mut b).await;

    a.close().await.unwrap();
    let closed_at = Instant::now();
    assert_eq!(closed_reason(&mut a).await, CloseReason::ClientClosed);
    assert_eq!(closed_reason(&mut b).await, CloseReason::ClientClosed);
    assert!(
        gone_within(adapter, Duration::from_secs(3)),
        "the adapter outlived the controller's Close"
    );
    assert!(closed_at.elapsed() < Duration::from_secs(3));
    assert_eq!(
        refused(Term::join(&env.swp, true, &a.session_id).await),
        "unknown_session"
    );
}

#[tokio::test]
async fn term_viewer_close_detaches_only_viewer() {
    let env = Env::start();
    let mut a = env.shell().await;
    let adapter = env.adapter();
    let mut b = Term::join(&env.swp, true, &a.session_id).await.unwrap();
    next_diff(&mut b).await;
    let viewers = env.stats(&a.session_id).await["viewers"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(viewers, 2);

    b.close().await.unwrap();
    assert_eq!(closed_reason(&mut b).await, CloseReason::ClientClosed);
    // The viewer's connection stays open, and the session goes on for the controller.
    let mut client = b.into_client();
    client
        .send(&ControlMessage::Ping { nonce: 7 })
        .await
        .unwrap();
    loop {
        match client.recv().await.unwrap() {
            Event::Message(ControlMessage::Pong { nonce: 7 }) => break,
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_))
            | Event::Terminal(_) => {}
            other => panic!("expected Pong, got {other:?}"),
        }
    }
    a.type_text("echo still-open\r").await.unwrap();
    a.wait_text("\nstill-open\n", STEP).await.unwrap();
    assert!(exists(adapter));
    let viewers = env.stats(&a.session_id).await["viewers"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(viewers, 1, "the viewer's slot is gone");
}

/// A FIFO at `path` that a thread reads only after `after`: a write to it blocks until then, as
/// a write on a stalled disk does.
struct SlowFile {
    path: std::path::PathBuf,
    reader: std::thread::JoinHandle<Vec<u8>>,
}

impl SlowFile {
    fn new(path: &std::path::Path, after: Duration) -> Self {
        nix::unistd::mkfifo(path, nix::sys::stat::Mode::S_IRWXU).unwrap();
        let reader = std::thread::spawn({
            let path = path.to_owned();
            move || {
                std::thread::sleep(after);
                std::fs::read(path).unwrap()
            }
        });
        Self {
            path: path.to_owned(),
            reader,
        }
    }

    /// What was written, once the writer is done. A writer that never came is stood in for by an
    /// empty one, so the reader ends whatever the probe did.
    fn written(self) -> Vec<u8> {
        use std::os::unix::fs::OpenOptionsExt;
        while !self.reader.is_finished() {
            // Opens only while the reader has it open; closing it at once is an end of file.
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(nix::libc::O_NONBLOCK)
                .open(&self.path);
            std::thread::sleep(Duration::from_millis(50));
        }
        self.reader.join().unwrap()
    }
}

/// Longer than the edge's heartbeat timeout (three missed 1 s heartbeats) and the close's linger.
const BLOCKED: Duration = Duration::from_secs(5);

/// `probe term --cmd` writes its dump once the session is closed. Its runtime has one thread,
/// which answers the edge's pings only while it reads: a dump written with the connection open,
/// on a disk that stalled for 3 s, was closed as a heartbeat timeout, and `Close` then broke the
/// pipe.
#[tokio::test]
async fn probe_cmd_writes_its_dump_once_closed() {
    let env = Env::start();
    let dir = tempfile::tempdir().unwrap();
    let dump = dir.path().join("dump");
    let slow = SlowFile::new(&dump, BLOCKED);
    let mode = salsa_dev::probe::TermMode::Command {
        cmd: "echo dump-ok".into(),
        dump: dump.clone(),
    };
    let report = salsa_dev::probe::term(
        &env.swp,
        true,
        "dev-ssh",
        (80, 24),
        &mode,
        &salsa_dev::term::Prompts::default(),
    )
    .await;
    let written = slow.written();
    let report = report.expect("probe term --cmd");
    assert!(report["diffs"].as_u64().unwrap() > 0, "{report}");
    // The dump is the session's diffs, and they are read as a client reads them: applied, they
    // are its screen. Their bytes alone say less: a diff may end anywhere in the echo of what
    // was typed (`echo dump`, the cursor's place, then `-ok` in the next).
    let mut client = salsa_term::Terminal::new(80, 24, salsa_term::DEFAULT_SCROLLBACK).unwrap();
    client.feed(&written).unwrap();
    let screen = client.snapshot().unwrap().lines();
    // The command as typed, then its output.
    let typed = format!("{} echo dump-ok", salsa_dev::testenv::PROMPT);
    let at = screen.iter().position(|line| *line == typed);
    assert!(
        at.is_some_and(|at| screen[at + 1] == "dump-ok"),
        "the dump's screen: {screen:?}, from {:?}",
        String::from_utf8_lossy(&written)
    );
}

/// `probe term --script` writes a step's file on a writer of its own: the connection goes on
/// while the write blocks, and the file is there when the probe ends.
#[tokio::test]
async fn probe_script_writes_its_files_off_the_connection() {
    let env = Env::start();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let slow = SlowFile::new(&out.join("early.json"), BLOCKED);
    let script = dir.path().join("script.jsonl");
    std::fs::write(
        &script,
        [
            r#"{"wait_prompt": true}"#,
            r#"{"scrollback": "early"}"#,
            &format!(r#"{{"sleep_ms": {}}}"#, BLOCKED.as_millis() + 500),
            r#"{"type": "echo still-here\r"}"#,
            r#"{"wait": "still-here"}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let run = salsa_dev::script::Script {
        url: env.swp.clone(),
        insecure: true,
        target: "dev-ssh".into(),
        cols: 80,
        rows: 24,
        script,
        out: out.clone(),
        dump_diffs: None,
    };
    let report = salsa_dev::script::run(&run).await;
    let written = slow.written();
    report.expect("probe term --script");
    let saved: serde_json::Value = serde_json::from_slice(&written).unwrap();
    assert!(saved["lines"].is_array(), "{saved}");
    let session: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("session.json")).unwrap()).unwrap();
    assert!(session["session_id"].is_string(), "{session}");
}

/// The edge's flight recorder, through the real (sandboxed) edge: an open
/// session's record is written to `flight/SESSION.jsonl` when an operator makes `flight/dump`,
/// with its events, and the file is removed.
#[tokio::test]
async fn an_open_sessions_flight_record_is_written_on_demand() {
    let env = Env::start();
    let _term = env.shell().await;
    let flight = env.state.join("flight");
    assert!(flight.is_dir(), "the edge makes flight/ as it starts");
    std::fs::write(flight.join("dump"), "").unwrap();
    let deadline = Instant::now() + STEP;
    let record = loop {
        let found = std::fs::read_dir(&flight)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "jsonl"));
        if let Some(path) = found
            && !flight.join("dump").exists()
        {
            break path;
        }
        assert!(
            Instant::now() < deadline,
            "no flight record within {STEP:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let text = std::fs::read_to_string(&record).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let session = record.file_stem().unwrap().to_str().unwrap();
    assert_eq!(lines[0]["session"], session, "{text}");
    assert_eq!(lines[0]["reason"], "requested", "{text}");
    assert!(lines.len() > 1, "the session's events: {text}");
    assert!(
        lines[1..]
            .iter()
            .all(|e| e["target"].as_str().is_some_and(|t| t.starts_with("salsa"))),
        "{text}"
    );
}
