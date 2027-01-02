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
    edge_with(dir, None).await
}

/// One in login mode at `public_url`, or a dev one.
async fn edge_with(dir: &std::path::Path, public_url: Option<&str>) -> AppState {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = EdgeConfig {
        listen: listener.local_addr().unwrap(),
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        dev: public_url.is_none(),
        public_url: public_url.map(Into::into),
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

/// A file's parts sent side by side: those that wait, unread, leave room for the one they wait
/// for.
#[tokio::test]
async fn bodies_that_wait_leave_room_for_another() {
    const WAITING: usize = 4;
    const PART: usize = 8 * 1024 * 1024;
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    let (held, mut holding) = tokio::sync::mpsc::unbounded_channel();
    let service = hyper::service::service_fn(move |request: Request<hyper::body::Incoming>| {
        let held = held.clone();
        async move {
            if request.uri().path() == "/waits" {
                // Kept, never read.
                held.send(request.into_body()).unwrap();
                std::future::pending::<()>().await;
                unreachable!();
            }
            let whole = http_body_util::BodyExt::collect(request.into_body())
                .await
                .unwrap()
                .to_bytes();
            Ok::<_, std::convert::Infallible>(axum::http::Response::new(Body::from(
                whole.len().to_string(),
            )))
        }
    });
    let http = crate::Http::new();
    tokio::spawn(async move {
        http.two
            .serve_connection(TokioIo::new(theirs), service)
            .await
    });
    let (mut send, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(ours))
            .await
            .unwrap();
    tokio::spawn(conn);
    let part = |path: &str| {
        Request::put(format!("https://salsa.test{path}"))
            .body(Body::from(vec![7; PART]))
            .unwrap()
    };
    let mut bodies = Vec::new();
    for _ in 0..WAITING {
        tokio::spawn(send.send_request(part("/waits")));
        bodies.push(holding.recv().await.unwrap());
    }
    // Their bytes come until each has filled its own window.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        send.send_request(part("/read")),
    )
    .await
    .expect("the part that is read isn't held up by those that wait")
    .unwrap();
    let text = http_body_util::BodyExt::collect(answer.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(text, PART.to_string());
}

/// A connection may have [`crate::H2_CONNECTION_WINDOW`] of bodies on their way or unread. Nobody
/// gets the server to keep that much who hasn't signed in: every address and every operation of
/// the API answers, or cuts, a body without an end, and keeps none of its bytes.
#[tokio::test(flavor = "multi_thread")]
async fn no_body_waits_unread_before_the_sign_in() {
    const PUBLIC: &str = "https://localhost:8444";
    let dir = tempfile::tempdir().unwrap();
    let state = edge_with(dir.path(), Some(PUBLIC)).await;

    let mut asked: Vec<(String, String)> = Vec::new();
    for route in crate::http::routes(false) {
        use crate::http::Methods;
        let methods: &[&str] = match route.methods {
            Methods::Get => &[],
            Methods::Post => &["POST"],
            Methods::Any => &["POST", "PUT"],
        };
        asked.extend(methods.iter().map(|m| ((*m).into(), route.path.into())));
    }
    let document: serde_json::Value =
        serde_json::from_str(include_str!("../../../api/openapi.json")).unwrap();
    for (path, item) in document["paths"].as_object().unwrap() {
        for method in ["post", "put", "patch", "delete"] {
            if item.get(method).is_some() {
                asked.push((method.to_uppercase(), format!("/api/v1{path}")));
            }
        }
    }
    assert!(asked.len() > 100, "{}", asked.len());

    let (tls, chosen) = connect(&state, &[b"h2"]).await;
    assert_eq!(chosen.as_deref(), Some(&b"h2"[..]));
    let (send, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(conn);
    let ask = async |method: &str, path: &str, body: Body| {
        let request = Request::builder()
            .method(method)
            .uri(format!("{PUBLIC}{path}"))
            .header("origin", PUBLIC)
            .header("sec-fetch-site", "same-origin")
            .header("content-type", "application/json")
            .body(body)
            .unwrap();
        let answer = send.clone().send_request(request);
        tokio::time::timeout(std::time::Duration::from_secs(10), answer).await
    };
    // All on the one connection: what any of them left unread would be missing for the rest.
    for (method, path) in &asked {
        let path = path.replace("{*", "{");
        let mut concrete = String::new();
        for part in path.split_inclusive('/') {
            let end = if part.ends_with('/') { "/" } else { "" };
            let parameter = part.starts_with('{');
            concrete += &if parameter {
                format!("x{end}")
            } else {
                part.into()
            };
        }
        let endless = futures_util::stream::repeat_with(|| {
            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(&[b' '; 16 * 1024]))
        });
        let answer = ask(method, &concrete, Body::from_stream(endless)).await;
        let answer = answer.unwrap_or_else(|_| panic!("{method} {path} waits with a body unread"));
        // (Some answer without a look at the body, as a passkey's start does.)
        if let Ok(answer) = answer {
            assert_ne!(
                answer.status(),
                StatusCode::TOO_MANY_REQUESTS,
                "{method} {path} wasn't asked"
            );
        }
    }
    // The window is whole: a body still gets through to who reads it.
    let answer = ask("POST", "/api/ticket", Body::from("{}")).await;
    assert!(answer.expect("the connection still takes a body").is_ok());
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
