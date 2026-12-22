use super::*;

// The web application at /app/, from the built-in client
// and from --web-root, and the server's root sending the browser to it. Included
// in http.rs's tests, whose helpers it uses.

/// The built-in client's table with the app: sorted by path, as `salsa_web::FILES` has it.
const APP_TABLE: &[(&str, &[u8])] = &[
    ("app/assets/client-0123456789abcdef/net-worker.js", b"// worker"),
    ("app/assets/index-1.css", b":root{}"),
    ("app/assets/index-1.js", b"export {};"),
    ("app/index.html", b"<!doctype html><html lang=\"en\">app</html>"),
    ("assets/app-1.js", b"export {};"),
    ("index.html", b"<div data-testid=\"app\">built in</div>"),
];

/// HEAD `uri`: its status, headers and body length.
async fn head(app: &Router, uri: &str) -> (StatusCode, HeaderMap, usize) {
    let response = app
        .clone()
        .oneshot(Request::head(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, body.len())
}

/// What the app serves, on `app`, whose page is `page` and whose assets include `assets`.
async fn serves_the_app(app: &Router, page: &str, assets: &[(&str, &str)], exact_types: bool) {
    let (status, headers, _) = get(app, "/app").await;
    assert_eq!(status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(headers["location"], "/app/");
    assert_secure(&headers, "/app");
    for uri in [
        "/app/",
        "/app/targets/dev-ssh",
        "/app/targets/a%20b",
        "/app/targets/%zz",
        "/app/gallery",
        "/app/sign-in?return_to=%2Fapp%2F&login_error=login_failed",
        "/app/no/such/route",
        "/app/assets",
    ] {
        let (status, headers, body) = get(app, uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(body, page, "{uri}");
        assert_eq!(headers[CONTENT_TYPE], "text/html; charset=utf-8", "{uri}");
        assert_eq!(headers[CACHE_CONTROL], "no-cache", "{uri}");
        assert_secure(&headers, uri);
    }
    let (status, headers, len) = head(app, "/app/targets/dev-ssh").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(len, 0, "HEAD has no body");
    assert_eq!(headers[CACHE_CONTROL], "no-cache");
    for (uri, bytes) in assets {
        let (status, headers, body) = get(app, uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(body, *bytes, "{uri}");
        assert_eq!(headers[CACHE_CONTROL], CACHE_ASSET, "{uri}");
        if exact_types {
            assert_eq!(headers[CONTENT_TYPE], content_type(uri), "{uri}");
        }
        assert_secure(&headers, uri);
    }
    // A missing asset never becomes a page, and nothing escapes app/assets/.
    for uri in [
        "/app/assets/",
        "/app/assets/no-such-file.js",
        "/app/assets/client-0000000000000000/net-worker.js",
        "/app/assets/../index.html",
        "/app/assets/..%2Findex.html",
        "/app/assets/%2e%2e/index.html",
        "/app/%61ssets/index-1.js",
        "/app/assets/client-0123456789abcdef",
        "/app/index.html/x",
    ] {
        let (status, headers, body) = get(app, uri).await;
        let page_or_404 = status == StatusCode::NOT_FOUND || body == page;
        assert!(page_or_404, "{uri}: {status}");
        if uri.contains("assets") {
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert!(headers.get(CACHE_CONTROL).is_none(), "{uri}");
        }
    }
    // The server's root sends the browser to the app, and the old page's
    // files a build left beside it aren't served.
    let (status, headers, _) = get(app, "/").await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(headers["location"], "/app/");
    for uri in ["/assets/app-1.js", "/index.html"] {
        let (status, _, _) = get(app, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[tokio::test]
async fn the_app_is_served_at_app_with_deep_links() {
    // The built-in client.
    let (built_in, _dir) = built_in_app(APP_TABLE).await;
    let page = "<!doctype html><html lang=\"en\">app</html>";
    serves_the_app(
        &built_in,
        page,
        &[
            ("/app/assets/index-1.js", "export {};"),
            ("/app/assets/index-1.css", ":root{}"),
            (
                "/app/assets/client-0123456789abcdef/net-worker.js",
                "// worker",
            ),
        ],
        true,
    )
    .await;
    // A build without the app (the old page's alone): /app/ is 404, and so is every deep link.
    const OLD_PAGE: &[(&str, &[u8])] = &[
        ("assets/app-1.js", b"export {};"),
        ("index.html", b"<div data-testid=\"app\">built in</div>"),
    ];
    let (without, _dir) = built_in_app(OLD_PAGE).await;
    for uri in ["/app/", "/app/targets/dev-ssh", "/app/assets/app-1.js"] {
        let (status, _, _) = get(&without, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }

    // --web-root DIR: DIR/app/index.html and DIR/app/assets/.
    let root = web_root();
    let dir = root.path().join("app");
    std::fs::create_dir_all(dir.join("assets/client-0123456789abcdef")).unwrap();
    std::fs::write(dir.join("index.html"), "<html lang=\"en\">from the root</html>").unwrap();
    std::fs::write(dir.join("assets/index-9.js"), "export const x = 1;").unwrap();
    std::fs::write(
        dir.join("assets/client-0123456789abcdef/ghostty-vt.wasm"),
        "\0asm",
    )
    .unwrap();
    let rooted = app(root.path()).await;
    serves_the_app(
        &rooted,
        "<html lang=\"en\">from the root</html>",
        &[
            ("/app/assets/index-9.js", "export const x = 1;"),
            (
                "/app/assets/client-0123456789abcdef/ghostty-vt.wasm",
                "\0asm",
            ),
        ],
        false,
    )
    .await;
    // Nothing outside DIR/app/assets: the root's own files aren't the app's.
    for uri in ["/app/assets/../../secret.txt", "/app/assets/index.html"] {
        let (status, _, _) = get(&rooted, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
    // A root without app/: 404.
    let bare = web_root();
    let bare = app(bare.path()).await;
    for uri in ["/app/", "/app/targets/dev-ssh"] {
        let (status, _, _) = get(&bare, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
}
