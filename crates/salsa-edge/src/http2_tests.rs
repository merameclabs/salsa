//! HTTP/2 on the edge's TLS listener: a browser that offers `h2`
//! gets it, so that its tabs share one connection; a client that offers only HTTP/1.1, or no ALPN
//! (the relay's link, the CLIs), gets HTTP/1.1; and an HTTP/2 request, whose host is its
//! `:authority` and whose URI is in absolute form, reads as an HTTP/1.1 one does: its `Host`
//! passes the origin check, and a handler sees its path alone.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};

use crate::{AppState, Edge, EdgeConfig};

/// A dev edge, serving TLS on a port of its own.
async fn edge(dir: &std::path::Path) -> AppState {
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
    tokio::spawn(edge.serve(std::future::pending()));
    state
}

/// A TLS connection to `state`'s edge that offers `alpn`, and the protocol the edge chose.
async fn connect(
    state: &AppState,
    alpn: &[&[u8]],
) -> (
    tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    Option<Vec<u8>>,
) {
    let mut config = crate::relay::link_tls().unwrap();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    let tcp = tokio::net::TcpStream::connect(state.config.listen)
        .await
        .unwrap();
    let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .unwrap();
    let chosen = tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
    (tls, chosen)
}

/// `POST /api/ticket` with an empty object, from `origin`, to `authority`: as a browser sends it,
/// with the host in the URI over HTTP/2 and in `Host` over HTTP/1.1.
fn ticket(authority: &str, origin: &str, h2: bool) -> Request<Body> {
    let builder = if h2 {
        Request::post(format!("https://{authority}/api/ticket"))
    } else {
        Request::post("/api/ticket").header("host", authority)
    };
    builder
        .header("origin", origin)
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap()
}

#[tokio::test]
async fn a_browser_gets_http2_and_its_host_is_its_authority() {
    let dir = tempfile::tempdir().unwrap();
    let state = edge(dir.path()).await;
    let authority = state.config.listen.to_string();
    let origin = format!("https://{authority}");

    let (tls, chosen) = connect(&state, &[b"h2", b"http/1.1"]).await;
    assert_eq!(chosen.as_deref(), Some(&b"h2"[..]));
    let (mut send, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(conn);
    // Many requests at once on the one connection, as a browser's tabs make them.
    let answers = futures_util::future::join_all((0..32).map(|_| {
        let request = Request::get(format!("https://{authority}/healthz"))
            .body(Body::empty())
            .unwrap();
        send.send_request(request)
    }))
    .await;
    for answer in answers {
        let answer = answer.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.version(), axum::http::Version::HTTP_2);
    }
    // The same-origin check reads `Host`, which the authority stands for: the ticket's body is
    // what is refused, not its origin; another origin is.
    let same = send
        .send_request(ticket(&authority, &origin, true))
        .await
        .unwrap();
    assert_eq!(same.status(), StatusCode::BAD_REQUEST);
    let other = send
        .send_request(ticket(&authority, "https://evil.test", true))
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_client_that_offers_no_h2_gets_http1() {
    let dir = tempfile::tempdir().unwrap();
    let state = edge(dir.path()).await;
    let authority = state.config.listen.to_string();
    let origin = format!("https://{authority}");
    for (alpn, expected) in [
        (&[&b"http/1.1"[..]][..], Some(&b"http/1.1"[..])),
        (&[][..], None),
    ] {
        let (tls, chosen) = connect(&state, alpn).await;
        assert_eq!(chosen.as_deref(), expected);
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .unwrap();
        tokio::spawn(conn);
        let answer = send
            .send_request(ticket(&authority, &origin, false))
            .await
            .unwrap();
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        assert_eq!(answer.version(), axum::http::Version::HTTP_11);
    }
}

#[test]
fn an_http2_request_reads_as_an_http1_one() {
    // As hyper gives an HTTP/2 request: the URI in absolute form, no `Host`.
    let mut request = Request::get("https://salsa.test:8443/api/v1/live-sessions?limit=50")
        .body(())
        .unwrap();
    crate::as_http1(&mut request);
    assert_eq!(request.uri(), "/api/v1/live-sessions?limit=50");
    assert_eq!(request.headers()["host"], "salsa.test:8443");
    // A `Host` it sent is kept; a path alone stays as it is.
    let mut request = Request::get("https://salsa.test/")
        .header("host", "other.test")
        .body(())
        .unwrap();
    crate::as_http1(&mut request);
    assert_eq!(request.uri(), "/");
    assert_eq!(request.headers()["host"], "other.test");
    let mut request = Request::get("/healthz").body(()).unwrap();
    crate::as_http1(&mut request);
    assert_eq!(request.uri(), "/healthz");
    assert!(!request.headers().contains_key("host"));
}
