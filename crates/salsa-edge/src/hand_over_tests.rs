//! Planned maintenance's hand-over, as an HTTP client sees it: the edge told to hand over to another
//! answers what it has been asked before it leaves. A request in flight is answered, a connection
//! that hasn't sent its first request yet (its TLS handshake under way, or done) is given an
//! answer to it, and a long-poll answers at once; and the edge leaves once they have.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

use crate::{AppState, Edge, EdgeConfig, HandedOver};

/// A dev edge serving TLS on a port of its own, and its `serve`.
async fn edge(dir: &std::path::Path) -> (AppState, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = EdgeConfig {
        listen: listener.local_addr().unwrap(),
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        dev: true,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let keys = crate::keys::in_process_at(&dir.join("keys-dir")).await;
    let state = crate::test_state_with(config, supervisor, keys).await;
    let edge = Edge::with_state(state.clone(), listener, None)
        .await
        .unwrap();
    let serving = tokio::spawn(edge.serve(std::future::pending()));
    (state, serving)
}

/// The TLS handshake on `tcp`, offering HTTP/1.1 alone.
async fn handshake(tcp: TcpStream) -> TlsStream<TcpStream> {
    let mut config = crate::relay::link_tls().unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .unwrap()
}

/// The head of an HTTP/1.1 request to `state`'s edge.
fn head(state: &AppState, line: &str, rest: &str) -> String {
    let authority = state.config.listen;
    format!("{line} HTTP/1.1\r\nhost: {authority}\r\norigin: https://{authority}\r\n{rest}\r\n")
}

/// The answer read from `stream` until the edge closes it: its status, and the whole of it.
async fn answer(stream: &mut TlsStream<TcpStream>) -> (u16, String) {
    let mut read = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut read))
        .await
        .expect("the edge closed the connection within 10 s");
    let text = String::from_utf8_lossy(&read).into_owned();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no answer: {text:?}"));
    (status, text)
}

/// Waits until the edge has taken `n` connections more than `before` (its tracker counts each
/// from its accept).
async fn taken(state: &AppState, before: usize, n: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while state.tracker.len() < before + n {
        assert!(
            Instant::now() < deadline,
            "the edge didn't take the connections"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_hand_over_answers_the_http_requests_it_has_before_it_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let (state, serving) = edge(dir.path()).await;
    let addr = state.config.listen;

    // A request in flight: its head is read, and its body is still coming.
    let mut in_flight = handshake(TcpStream::connect(addr).await.unwrap()).await;
    let post = head(
        &state,
        "POST /api/ticket",
        "content-type: application/json\r\ncontent-length: 2\r\n",
    );
    in_flight
        .write_all(format!("{post}{{").as_bytes())
        .await
        .unwrap();
    // A long-poll, which would wait 25 s for a change to what waits for the dev person.
    let mut now = handshake(TcpStream::connect(addr).await.unwrap()).await;
    let read = head(&state, "GET /api/v1/me/waiting", "connection: close\r\n");
    now.write_all(read.as_bytes()).await.unwrap();
    let (status, text) = answer(&mut now).await;
    assert_eq!(status, 200, "{text}");
    let body: serde_json::Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap())
        .unwrap_or_else(|e| panic!("{e}: {text}"));
    let version = body["version"].as_str().unwrap();
    let mut poll = handshake(TcpStream::connect(addr).await.unwrap()).await;
    let line = format!("GET /api/v1/me/waiting?after={version}&wait_ms=25000");
    poll.write_all(head(&state, &line, "").as_bytes())
        .await
        .unwrap();
    // A connection whose request hasn't come yet, its handshake done.
    let fresh = handshake(TcpStream::connect(addr).await.unwrap()).await;
    // And one whose handshake hasn't begun.
    let before = state.tracker.len();
    let early = TcpStream::connect(addr).await.unwrap();
    taken(&state, before, 1).await;
    // Let the edge read the request in flight's head, and start the long-poll's wait.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let handed_over = Instant::now();
    state.supervisor.hand_over().cancel();
    let (status, text) = answer(&mut poll).await;
    assert_eq!(status, 200, "the long-poll's answer: {text}");
    assert!(
        handed_over.elapsed() < Duration::from_millis(500),
        "the long-poll answered {:?} after the hand-over",
        handed_over.elapsed()
    );

    // Each of the others is answered once it asks, after the edge was told to leave.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !serving.is_finished(),
        "the edge left with requests unanswered"
    );
    in_flight.write_all(b"}").await.unwrap();
    let (status, text) = answer(&mut in_flight).await;
    assert_eq!(status, 400, "the request in flight's answer: {text}");
    let mut fresh = fresh;
    fresh
        .write_all(head(&state, "GET /healthz", "").as_bytes())
        .await
        .unwrap();
    let (status, text) = answer(&mut fresh).await;
    // And the connection closed after it ([`answer`] reads to its end): the client's next
    // request goes to the other edge.
    assert_eq!(status, 200, "the fresh connection's answer: {text}");
    let mut early = handshake(early).await;
    early
        .write_all(head(&state, "GET /healthz", "").as_bytes())
        .await
        .unwrap();
    let (status, text) = answer(&mut early).await;
    assert_eq!(status, 200, "the early connection's answer: {text}");

    // Then the edge leaves, handed over, within its grace.
    let left = tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .expect("the edge left")
        .unwrap();
    assert!(
        left.as_ref()
            .is_err_and(|e| e.downcast_ref::<HandedOver>().is_some()),
        "{left:?}"
    );
    assert!(handed_over.elapsed() < Duration::from_secs(2));
}

/// A connection that never sends its first request doesn't keep the edge past its grace.
#[tokio::test]
async fn a_connection_that_asks_nothing_holds_a_hand_over_for_its_grace_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (state, serving) = edge(dir.path()).await;
    let _silent = handshake(TcpStream::connect(state.config.listen).await.unwrap()).await;
    let handed_over = Instant::now();
    state.supervisor.hand_over().cancel();
    let left = tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .expect("the edge left")
        .unwrap();
    assert!(
        left.is_err_and(|e| e.downcast_ref::<HandedOver>().is_some()),
        "it handed over"
    );
    let took = handed_over.elapsed();
    assert!(
        took >= crate::FINISH_GRACE && took < crate::FINISH_GRACE + Duration::from_secs(2),
        "{took:?}"
    );
}

/// An edge started beside a serving one (`--restarted`) takes up the node's files
/// only once its adoptions are offered, when the serving edge has gone. Before, it read the anchor
/// log as it started, the serving edge anchored on meanwhile, and the next two anchors had one
/// number: the log was damaged, and no edge could start on it.
#[tokio::test]
async fn an_edge_that_takes_over_anchors_after_what_the_one_before_anchored() {
    use salsa_ipc::control::{FromSupervisor, ToSupervisor};
    use salsa_ipc::{Channel, IpcSocket};

    let env = crate::anchor::testrec::env().await;
    let anchors_dir = crate::anchor::anchors_dir(&env.state);
    // The serving edge's anchor log.
    let (_, mut serving) = env.anchorer();
    env.audit("before the reload").await;
    assert_eq!(serving.tick().await.unwrap().anchor.seq, 1);
    let listing = || {
        let mut names: Vec<String> = std::fs::read_dir(&anchors_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let before = listing();

    // The new edge starts, and comes as far as adopting; the test plays the supervisor.
    let (edge_end, ours) = IpcSocket::pair().unwrap();
    let ours = IpcSocket::from_owned(ours).unwrap();
    let (supervisor, hello) = tokio::join!(
        crate::supervisor::Supervisor::connect(edge_end),
        ours.hello(Channel::Control)
    );
    hello.unwrap();
    let config = EdgeConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        web_root: Some(env.state.join("web")),
        state_dir: env.state.clone(),
        dev: true,
        restarted: true,
        ..EdgeConfig::default()
    };
    let starting = tokio::spawn(Edge::bind(config, supervisor.unwrap(), env.keys.clone()));
    loop {
        let said = tokio::time::timeout(Duration::from_secs(30), ours.recv::<ToSupervisor>())
            .await
            .expect("the new edge comes as far as adopting");
        match said.unwrap() {
            Some(ToSupervisor::Adopting) => break,
            Some(_) => {}
            None => panic!(
                "the new edge closed its control channel: {:?}",
                starting.await.map(|started| started.err())
            ),
        }
    }
    assert_eq!(
        listing(),
        before,
        "the new edge wrote in anchors/ beside the serving one"
    );

    // The serving edge hands over, anchoring once more before it leaves.
    env.audit("during the hand-over").await;
    assert_eq!(serving.tick().await.unwrap().anchor.seq, 2);
    drop(serving);
    ours.send(&FromSupervisor::Adopted).await.unwrap();
    let edge = tokio::time::timeout(Duration::from_secs(30), starting)
        .await
        .expect("the new edge starts")
        .unwrap()
        .unwrap();
    assert_eq!(
        edge.state.anchors.last_seq(),
        2,
        "the anchor made in the overlap"
    );

    // Its own anchors follow on.
    env.audit("after the reload").await;
    let state = edge.state.clone();
    let serving = tokio::spawn(edge.serve(std::future::pending()));
    let mut seen = state.anchors.watch();
    tokio::time::timeout(Duration::from_secs(10), seen.wait_for(|&seq| seq >= 3))
        .await
        .expect("the new edge anchors")
        .unwrap();
    let log = env.verified();
    let seqs: Vec<u64> = log.lines.iter().map(|l| l.anchor.seq).collect();
    assert_eq!(seqs, [1, 2, 3]);
    serving.abort();
}
