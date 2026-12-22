//! Integration tests for the terminal client's server side: the dev latency injector
//! and echo acknowledgements, through `salsa serve --dev` against a test sshd.

use std::time::{Duration, Instant};

use salsa_dev::client::{Client, Event};
use salsa_dev::term::{Term, TermEvent};
use salsa_dev::ticket::Launch;
use salsa_proto::control::ControlMessage;

mod common;
use common::{Env, PROMPT, STEP};

const INJECTED: Duration = Duration::from_millis(100);

/// Sends `Ping{nonce}` and waits for its `Pong`, answering the server's pings meanwhile.
async fn ping(client: &mut Client, nonce: u64) -> Duration {
    let start = Instant::now();
    client.send(&ControlMessage::Ping { nonce }).await.unwrap();
    loop {
        match tokio::time::timeout(STEP, client.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Message(ControlMessage::Pong { nonce: n }) if n == nonce => {
                return start.elapsed();
            }
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await.unwrap();
            }
            other => panic!("unexpected {other:?} while waiting for Pong"),
        }
    }
}

#[tokio::test]
async fn serve_dev_latency_delays_messages() {
    let env = Env::start();
    let url = format!("{}?dev_latency_ms={}", env.swp, INJECTED.as_millis());
    let mut client = Client::attach(&url, true, &Launch::Open("dev-ssh".into()))
        .await
        .unwrap();
    for nonce in 1..=5 {
        let rtt = ping(&mut client, nonce).await;
        assert!(rtt >= INJECTED, "Ping → Pong took {rtt:?}");
    }
    // Without the parameter, the same server answers at once.
    let mut plain = env.client(Launch::Open("dev-ssh".into())).await;
    let rtt = ping(&mut plain, 1).await;
    assert!(
        rtt < INJECTED,
        "without dev_latency_ms, Ping → Pong took {rtt:?}"
    );

    // A session on the delayed connection: every diff arrives in order, and at least 100 ms
    // after the key that caused it.
    let mut term = Term::open_on(client, "dev-ssh", 80, 24).await.unwrap();
    term.wait_text(PROMPT, STEP).await.unwrap();
    term.settle(Duration::from_millis(300), STEP).await.unwrap();
    let mut last_seq = term.last_seq;
    for c in "echo slow".chars() {
        let sent = Instant::now();
        term.type_text(&c.to_string()).await.unwrap();
        // The key's diffs: the first within STEP, then any more until 300 ms of quiet.
        let mut limit = STEP;
        while let Ok(event) = tokio::time::timeout(limit, term.next()).await {
            let TermEvent::Diff(diff) = event.unwrap() else {
                panic!("the session closed");
            };
            let after = sent.elapsed();
            assert!(
                after >= INJECTED,
                "a diff arrived {after:?} after key {c:?}"
            );
            assert_eq!(diff.seq, last_seq + 1, "diffs arrive in order");
            last_seq = diff.seq;
            limit = Duration::from_millis(300);
        }
        assert!(limit < STEP, "key {c:?} caused no diff");
    }
    term.wait_text("echo slow", STEP).await.unwrap();
}

#[tokio::test]
async fn term_echo_ack_reaches_controller() {
    let env = Env::start();
    let mut term = env.shell().await;
    term.settle(Duration::from_millis(300), STEP).await.unwrap();
    assert_eq!(term.echo_ack, None, "no ack before any numbered input");
    term.number_input();
    let sent = Instant::now();
    term.type_text("e").await.unwrap();
    term.wait_for(STEP, |t| t.echo_ack == Some(1))
        .await
        .unwrap();
    let acked = sent.elapsed();
    assert!(
        acked >= Duration::from_millis(50),
        "acknowledged after {acked:?}"
    );
    // The echo is on the screen the ack came with.
    assert!(
        term.cursor_row_is(&format!("{PROMPT} e")),
        "{}",
        term.text()
    );
    term.type_text("cho").await.unwrap();
    term.wait_for(STEP, |t| t.echo_ack == Some(4))
        .await
        .unwrap();
}
