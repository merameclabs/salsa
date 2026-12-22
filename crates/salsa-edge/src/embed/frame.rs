//! The iframe page: `GET /embed/frame`, Salsa's own page for a host
//! that keeps Salsa's code out of its page. It is one element filling the frame, which the host
//! drives by `postMessage` (`web/app/src/frame/`): it asks the host for each ticket, and connects
//! over `/swp/embed`, on Salsa's own origin, where only embed tickets are taken.
//!
//! - **Who may frame it:** its `Content-Security-Policy` is every page's ([`crate::http::CSP`])
//!   with `frame-ancestors` naming the origins `[embed] origins` lists, so a browser shows it only
//!   inside a page of one of them; without `[embed]` it is `'none'`, as on every other page.
//! - **What it is:** `app/frame.html` of the web client (the app's build has it), from the
//!   built-in client or from `--web-root`'s `DIR/app/`; 404 when the client hasn't it.
//! - **At Guacamole's address**, `/guacamole/` in login mode, it
//!   is the same page, which reads Guacamole's client address instead of a host's messages
//!   (`web/app/src/frame/guacamole.ts`), framed by the same origins.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use axum::response::IntoResponse;
use axum::routing::{MethodRouter, get};

use crate::AppState;
use crate::config::Embed;
use crate::http::{CSP, content_type};

/// Every page's `frame-ancestors`, which the frame's policy replaces.
const NONE: &str = "frame-ancestors 'none'";

/// The frame page's policy: `csp` (every page's, [`CSP`] with the nodes' own URLs) with
/// `frame-ancestors` the listed origins, or `'none'`.
pub(crate) fn policy(csp: &str, embed: Option<&Embed>) -> String {
    let ancestors = match embed {
        Some(embed) if !embed.origins.is_empty() => {
            format!("frame-ancestors {}", embed.origins.join(" "))
        }
        _ => NONE.to_owned(),
    };
    debug_assert!(csp.contains(NONE));
    csp.replace(NONE, &ancestors)
}

/// `GET /embed/frame`.
pub(crate) fn page(web: Option<&std::path::Path>) -> MethodRouter<AppState> {
    let file = web.map(|w| w.join("app").join("frame.html"));
    get(move |State(state): State<AppState>| {
        let file = file.clone();
        async move {
            let bytes = match file {
                Some(file) => tokio::fs::read(&file).await.ok().map(Bytes::from),
                None => state
                    .config
                    .web_files
                    .get("app/frame.html")
                    .map(Bytes::from_static),
            };
            let Some(bytes) = bytes else {
                return (axum::http::StatusCode::NOT_FOUND, "not found").into_response();
            };
            let csp = state.csp.read().expect("not poisoned").clone();
            let policy = policy(
                csp.to_str().unwrap_or(CSP),
                state.config.targets.embed.as_ref(),
            );
            let mut response =
                ([(CONTENT_TYPE, content_type("frame.html"))], bytes).into_response();
            let headers = response.headers_mut();
            // The router's layer sets every other page's policy, and leaves this one's.
            headers.insert(
                CONTENT_SECURITY_POLICY,
                HeaderValue::from_str(&policy).expect("the origins are header values"),
            );
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            response
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_may_be_framed_only_by_the_listed_origins() {
        let embed = Embed {
            origins: vec![
                "https://portal.example.com".into(),
                "http://localhost:8453".into(),
            ],
            principals: vec!["portal".into()],
        };
        let listed = policy(CSP, Some(&embed));
        assert!(
            listed.contains("; frame-ancestors https://portal.example.com http://localhost:8453; "),
            "{listed}"
        );
        assert!(!listed.contains("'none'; require"), "{listed}");
        // Everything else is every page's policy.
        assert_eq!(
            listed.replace(
                "frame-ancestors https://portal.example.com http://localhost:8453",
                NONE
            ),
            CSP
        );
        // Without [embed], no one frames it.
        assert_eq!(policy(CSP, None), CSP);
    }
}
