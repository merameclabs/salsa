//! The HTTP surface: one route table ([`routes`]) per mode, from which
//! the router is built, each route behind its checks; and the security headers on every
//! response.

use axum::Router;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_ENCODING, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HOST, ORIGIN,
    REFERRER_POLICY, VARY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any, get, get_service, post};
use salsa_control::Principal;
use tokio::time::Instant;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::swp;
use crate::{AppState, api, auth, mcp, oauth, passkeys, tickets};

/// The Content-Security-Policy on every response, in both modes (design/security.md §10).
/// `'wasm-unsafe-eval'` lets the terminal (ghostty-web) compile its
/// WebAssembly; nothing else is relaxed. Trusted Types close the DOM's script sinks: the one
/// policy, `salsa`, vouches for the net worker's URL (`web/packages/client/src/trusted-types.ts`).
pub const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; \
    img-src 'self' data: blob:; connect-src 'self'; worker-src 'self'; object-src 'none'; \
    base-uri 'none'; form-action 'self'; frame-ancestors 'none'; \
    require-trusted-types-for 'script'; trusted-types salsa";

/// [`CSP`] with `node_urls` (`https://HOST[:PORT]`, the cluster's nodes' own URLs)
/// in its `connect-src`, each as `https:` (WebTransport) and `wss:`, so that a page connects
/// straight to its session's node.
pub(crate) fn csp(node_urls: &[String]) -> String {
    let sources: String = node_urls
        .iter()
        .filter_map(|url| url.strip_prefix("https://"))
        .map(|authority| format!(" https://{authority} wss://{authority}"))
        .collect();
    debug_assert!(CSP.contains("connect-src 'self';"));
    CSP.replace(
        "connect-src 'self';",
        &format!("connect-src 'self'{sources};"),
    )
}

/// Cross-origin isolation, on every response (design/security.md §10 makes it optional). With it
/// the page may share memory with its net worker, which it needs to paint an echo in the first
/// frame after it arrives (`web/packages/client/src/net/ring.ts`). Every resource the page loads
/// is its own.
pub const COOP: HeaderName = HeaderName::from_static("cross-origin-opener-policy");
pub const COEP: HeaderName = HeaderName::from_static("cross-origin-embedder-policy");

/// The largest WebSocket message the edge accepts. A message carries whole SWP frames of at
/// most 64 KiB each.
pub const MAX_WS_MESSAGE: usize = 1024 * 1024;

/// How long a dev endpoint waits for the adapter's answer.
const DEV_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Who may use a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// No auth.
    Public,
    /// Login mode: a login session.
    Login,
    /// Dev mode: no auth.
    Open,
    /// A service principal's DPoP-bound access token and a fresh proof,
    /// which the route's handler checks.
    Token,
}

impl Access {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Login => "login",
            Self::Open => "open",
            Self::Token => "token",
        }
    }
}

/// A route's methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Methods {
    Get,
    Post,
    Any,
}

impl Methods {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Any => "ANY",
        }
    }
}

/// Login mode's `Sec-Fetch-Site` and `Origin` rule for a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    /// Not checked.
    Any,
    /// `same-origin`, or `none` (a typed URL or a bookmark): for GETs.
    SameOriginOrNone,
    /// `same-origin` only.
    SameOrigin,
    /// The WebSocket handshake, which browsers send without `Sec-Fetch-Site`: `Origin` must be
    /// the public origin, and `Sec-Fetch-Site`, if sent, `same-origin`.
    WebSocket,
}

/// What serves a route, given `--web-root` (without it, the web client built in).
type Serve = fn(Option<&std::path::Path>) -> MethodRouter<AppState>;

/// One row of the route table.
#[derive(Debug, Clone, Copy)]
pub struct Route {
    pub methods: Methods,
    pub path: &'static str,
    pub access: Access,
    pub fetch: Fetch,
    serve: Serve,
}

const fn route(
    methods: Methods,
    path: &'static str,
    access: Access,
    fetch: Fetch,
    serve: Serve,
) -> Route {
    Route {
        methods,
        path,
        access,
        fetch,
        serve,
    }
}

/// The route table: the router is built from it and nothing else (`salsa routes` prints it).
pub fn routes(dev: bool) -> Vec<Route> {
    use Access::*;
    use Fetch::{Any as Unchecked, SameOrigin, SameOriginOrNone, WebSocket};
    use Methods::{Any, Get, Post};
    let shell = [
        // The server's root opens the app, and the links the old page gave out
        // open the app's view of the same thing.
        route(Get, "/", Public, Unchecked, |web| {
            let index = web.map(|w| w.join("app").join("index.html"));
            get(
                move |state: State<AppState>, uri: Uri, headers: HeaderMap| {
                    root(state, uri, headers, index.clone())
                },
            )
        }),
        // The web application: its page at /app/ and at every
        // deep link under it, and its assets.
        route(Get, "/app", Public, Unchecked, |_| {
            get(|| async { axum::response::Redirect::permanent("/app/") })
        }),
        route(Get, "/app/", Public, Unchecked, |web| {
            app_page(web).layer(middleware::map_response(cache_index))
        }),
        route(Get, "/app/assets/{*path}", Public, Unchecked, |web| {
            match web {
                Some(web) => {
                    get_service(ServeDir::new(web).append_index_html_on_directories(false))
                }
                None => built_in_assets("app/assets/"),
            }
            .layer(middleware::map_response(cache_asset))
        }),
        // The app's service worker: Web Push's notifications, with the app's tab
        // closed. At /app/ so that its scope is the app's, and fetched again each time, so that a
        // new build's replaces it.
        route(Get, "/app/sw.js", Public, Unchecked, |web| {
            app_file(web, "sw.js").layer(middleware::map_response(cache_index))
        }),
        // The app's web app manifest and its icons: they make the app one a
        // person can add to a phone's Home Screen, where an iPhone's Safari offers Web Push. Fixed
        // names, fetched again each time, as the worker is.
        route(Get, "/app/manifest.webmanifest", Public, Unchecked, |web| {
            app_file(web, "manifest.webmanifest").layer(middleware::map_response(cache_index))
        }),
        route(Get, "/app/icons/{file}", Public, Unchecked, |web| {
            app_icon(web).layer(middleware::map_response(cache_index))
        }),
        route(Get, "/app/{*path}", Public, Unchecked, |web| {
            app_page(web).layer(middleware::map_response(cache_index))
        }),
        // The iframe page: framed by another site's page, so its
        // navigation is cross-site; its `frame-ancestors` names the origins `[embed]` lists.
        route(Get, "/embed/frame", Public, Unchecked, |web| {
            crate::embed::frame::page(web)
        }),
        route(Get, "/healthz", Public, Unchecked, |_| get(healthz)),
        // A load balancer's readiness check: 503 while the node is drained or
        // stopping, so that it sends new connections to the nodes that serve.
        route(Get, "/readyz", Public, Unchecked, |_| get(readyz)),
        // Which build is serving, for a person and a script (a deployment's health check
        // reads it after each deploy).
        route(Get, "/version", Public, Unchecked, |_| get(version)),
        // Only a key holder can make an assertion: no cookie or Origin rule.
        route(Post, "/oauth/token", Public, Unchecked, |_| {
            post(oauth::token).fallback(oauth::token_method_not_allowed)
        }),
        // The Teams bot's messaging endpoint: the Bot Framework's requests,
        // each with its own bearer token, which the handler checks; no cookie stands in for it.
        route(Post, "/teams/messages", Public, Unchecked, |_| {
            post(crate::teams::messages)
        }),
        // Slack's Events API and interactivity, and Discord's interactions:
        // each request signed by the platform, which the handler checks.
        route(Post, "/slack/events", Public, Unchecked, |_| {
            post(crate::chat::slack::events)
        }),
        route(Post, "/discord/interactions", Public, Unchecked, |_| {
            post(crate::chat::discord::interactions)
        }),
        // The Salsa client: a program on a computer, not a browser. Its code
        // is its credential at enrolment, then its token, which each handler checks; the
        // download is public.
        route(Post, "/client/enrol", Public, Unchecked, |_| {
            post(crate::salsa_client::enrol)
        }),
        route(Get, "/client/link", Public, Unchecked, |_| {
            get(crate::salsa_client::link)
        }),
        route(Get, "/client/stream/{id}", Public, Unchecked, |_| {
            get(crate::salsa_client::stream)
        }),
        route(Get, "/download/{file}", Public, Unchecked, |_| {
            get(crate::salsa_client::download)
        }),
        // Salsa's licence and its third-party notices, which go with every copy of the server
        // and of the client it offers: for anyone, as the download is.
        route(Get, "/licences/{file}", Public, Unchecked, |_| {
            get(crate::notices::file)
        }),
        // Another node's hello: its signature, by that node's key in the
        // store, is its credential, which the handler checks; no cookie stands in for it.
        route(Post, "/cluster/hello", Public, Unchecked, |_| {
            post(crate::cluster::hello)
        }),
        // Who is attached to this node's sessions, asked by another node over a link its bound
        // hello marked: the handler refuses any other connection.
        route(Post, "/cluster/live", Public, Unchecked, |_| {
            post(crate::live_api::cluster_live)
        }),
        // A Salsa client's stream asked of the node that holds its link, or the client's word
        // back, by another node over a link its bound hello marked: the handler
        // refuses any other connection.
        route(Post, "/cluster/client", Public, Unchecked, |_| {
            post(crate::salsa_client::cluster_client)
        }),
        // A recording's file and the anchor log, read by another node's `salsa recording verify`
        // and `export` over a link its bound hello marked: the handler
        // refuses any other connection.
        route(Post, "/cluster/recording", Public, Unchecked, |_| {
            post(crate::recording::cluster_recording)
        }),
    ];
    // The agent API and MCP, in both modes: their handlers refuse a foreign Origin, then check
    // the token and the proof.
    let agent = [
        route(Any, "/api/v1", Token, Unchecked, |_| any(api::handle)),
        // `{*rest}` needs a character, so `/api/v1/` gets a route of its own.
        route(Any, "/api/v1/", Token, Unchecked, |_| any(api::handle)),
        route(Any, "/api/v1/{*rest}", Token, Unchecked, |_| {
            any(api::handle)
        }),
        route(Any, "/mcp", Token, Unchecked, |_| any(mcp::handle)),
    ];
    if !dev {
        return shell
            .into_iter()
            .chain([
                // Which sign-ins the server has, and first run.
                route(Get, "/auth/methods", Public, SameOriginOrNone, |_| {
                    get(crate::first_run::methods)
                }),
                route(Post, "/auth/setup/start", Public, SameOrigin, |_| {
                    post(crate::first_run::start)
                }),
                route(Post, "/auth/setup/finish", Public, SameOrigin, |_| {
                    post(crate::first_run::finish)
                }),
                // An invitation's link, used with a new passkey.
                route(Post, "/auth/invite/start", Public, SameOrigin, |_| {
                    post(crate::invites_api::start)
                }),
                route(Post, "/auth/invite/finish", Public, SameOrigin, |_| {
                    post(crate::invites_api::finish)
                }),
                route(Get, "/auth/oidc/start", Public, SameOriginOrNone, |_| {
                    get(auth::start)
                }),
                route(Get, "/auth/oidc/callback", Public, Unchecked, |_| {
                    get(auth::callback)
                }),
                // Guacamole's encrypted JSON: an application's backend
                // posts its blob; the blob is the credential, which the handler checks.
                route(Post, "/api/tokens", Public, Unchecked, |_| {
                    post(crate::guacamole_json::tokens)
                }),
                // Guacamole's own addresses, where an application
                // that framed Guacamole points its frame: `/guacamole/#/client/ID?token=…` is the
                // iframe page, which reads the address, and its token posts there too.
                route(Get, "/guacamole", Public, Unchecked, |_| {
                    get(|| async { axum::response::Redirect::permanent("/guacamole/") })
                }),
                route(Get, "/guacamole/", Public, Unchecked, |web| {
                    crate::embed::frame::page(web)
                }),
                route(Post, "/guacamole/api/tokens", Public, Unchecked, |_| {
                    post(crate::guacamole_json::tokens)
                }),
                route(Post, "/auth/logout", Login, SameOrigin, |_| {
                    post(auth::logout)
                }),
                // An admin's step-up, with a passkey, for a risky change.
                route(Post, "/auth/step-up/start", Login, SameOrigin, |_| {
                    post(crate::step_up::start)
                }),
                route(Post, "/auth/step-up/finish", Login, SameOrigin, |_| {
                    post(crate::step_up::finish)
                }),
                // The ticket in its first frame authorizes it.
                route(Get, "/swp", Public, WebSocket, |_| get(swp_upgrade)),
                // The iframe page's WebSocket: Salsa's own origin,
                // and only embed tickets.
                route(Get, "/swp/embed", Public, WebSocket, |_| {
                    get(swp_embed_upgrade)
                }),
                // A live view in an MCP host's iframe: any Origin, or none;
                // only a view ticket, bound to the app's key, opens it.
                route(Get, "/swp/live", Public, Unchecked, |_| {
                    get(swp_live_upgrade)
                }),
                route(Post, "/api/ticket", Public, SameOrigin, |_| {
                    post(tickets::ticket)
                }),
                // Passkeys: signing in. A person's own passkeys are the
                // contract's `passkey_*` operations.
                route(Post, "/auth/passkey/start", Public, SameOrigin, |_| {
                    post(passkeys::sign_in_start)
                }),
                route(Post, "/auth/passkey/finish", Public, SameOrigin, |_| {
                    post(passkeys::sign_in_finish)
                }),
                // The MCP authorization server: discovery and a
                // client's authorization link are cross-site by nature. The consent, the grants
                // and connector tokens are the contract's operations under `/api/v1/me/`.
                route(
                    Get,
                    "/.well-known/oauth-protected-resource/mcp",
                    Public,
                    Unchecked,
                    |_| get(oauth::server::protected_resource),
                ),
                route(
                    Get,
                    "/.well-known/oauth-authorization-server",
                    Public,
                    Unchecked,
                    |_| get(oauth::server::metadata),
                ),
                route(Get, "/oauth/authorize", Public, Unchecked, |_| {
                    get(oauth::server::authorize)
                }),
            ])
            .chain(agent)
            .collect();
    }
    shell
        .into_iter()
        .chain([
            route(Get, "/swp", Public, Unchecked, |_| get(swp_upgrade)),
            route(Get, "/swp/embed", Public, Unchecked, |_| {
                get(swp_embed_upgrade)
            }),
            route(Get, "/swp/live", Public, Unchecked, |_| {
                get(swp_live_upgrade)
            }),
            route(Post, "/api/ticket", Open, Unchecked, |_| {
                post(tickets::ticket)
            }),
            route(
                Get,
                "/api/dev/sessions/{id}/snapshot",
                Open,
                Unchecked,
                |_| get(dev_snapshot),
            ),
            route(Get, "/api/dev/sessions/{id}/stats", Open, Unchecked, |_| {
                get(dev_stats)
            }),
            // The frame budget's places and rungs.
            route(Get, "/api/dev/budget", Open, Unchecked, |_| get(dev_budget)),
            // The node's resyncs' bucket (storm control).
            route(Get, "/api/dev/resyncs", Open, Unchecked, |_| {
                get(dev_resyncs)
            }),
            route(
                Get,
                "/api/dev/sessions/{id}/policy",
                Open,
                Unchecked,
                |_| get(dev_policy),
            ),
            route(
                Post,
                "/api/dev/sessions/{id}/probe",
                Token,
                Unchecked,
                |_| post(dev_probe),
            ),
            // The recorder's counters and the dev stall.
            route(
                Get,
                "/api/dev/sessions/{id}/recording",
                Open,
                Unchecked,
                |_| get(dev_recording),
            ),
            route(
                Post,
                "/api/dev/sessions/{id}/spool",
                Open,
                Unchecked,
                |_| post(dev_spool),
            ),
            // The outage model's state, and its dev fault.
            route(Get, "/api/dev/outage", Open, Unchecked, |_| get(dev_outage)),
            route(Post, "/api/dev/outage", Open, Unchecked, |_| {
                post(dev_outage_cut)
            }),
            // Entries through the audit queue, for a measure of several writers.
            route(Post, "/api/dev/audit", Open, Unchecked, |_| post(dev_audit)),
            // The links this node holds and its store calls, for the fleet's measure.
            route(Get, "/api/dev/clients", Open, Unchecked, |_| {
                get(dev_clients)
            }),
        ])
        .chain(agent)
        .collect()
}

/// The router: every route of [`routes`], each behind its checks, then the security headers.
pub(crate) fn router(state: AppState) -> Router {
    let web_root = state.config.web_root.clone();
    let mut router: Router<AppState> = Router::new();
    for r in routes(state.config.dev) {
        let service = (r.serve)(web_root.as_deref());
        let service = if matches!(r.path, "/healthz" | "/readyz") {
            service
        } else {
            service.layer(middleware::from_fn_with_state(
                (state.clone(), r),
                request_checks,
            ))
        };
        router = router.route(r.path, service);
    }
    router
        .fallback(not_found)
        // An open another node placed here holds its desktop's place first.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::placement::hold,
        ))
        .with_state(state.clone())
        .layer(middleware::from_fn(no_store))
        // Every page's policy but the iframe page's, which sets its own `frame-ancestors`
        // (`embed::frame`); no other handler sets one.
        .layer(middleware::map_response_with_state(
            state,
            |State(state): State<AppState>, mut response: Response| async move {
                if !response.headers().contains_key(CONTENT_SECURITY_POLICY) {
                    let csp = state.csp.read().expect("not poisoned").clone();
                    response.headers_mut().insert(CONTENT_SECURITY_POLICY, csp);
                }
                response
            },
        ))
        .layer(SetResponseHeaderLayer::overriding(
            X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            COOP,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            COEP,
            HeaderValue::from_static("require-corp"),
        ))
}

/// Every route's checks but `/healthz`'s.
///
/// Login mode, in this order: the `Host`, then `Sec-Fetch-Site` and `Origin` by the
/// route's rule (a missing header counts as cross-site), then the session for `login` routes.
/// The principal is the session's user. Dev mode checks nothing here; the principal is the dev
/// user. `token` routes get no principal here, in either mode, and no cookie is read for them:
/// their handlers take it from the access token.
async fn request_checks(
    State((state, route)): State<(AppState, Route)>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(login) = state.login.clone() else {
        if route.access != Access::Token {
            request.extensions_mut().insert(Principal::Dev);
        }
        return next.run(request).await;
    };
    let headers = request.headers();
    // At this node's own URL, a session's connection alone, from a page of the
    // instance's (its `Origin` the public origin, or a listed embed origin); that page is on
    // another host, so its `Sec-Fetch-Site`, if sent, isn't `same-origin`.
    let own = !login.host_ok(headers) && at_own_url(&state, headers);
    if !login.host_ok(headers) && !(own && route.fetch == Fetch::WebSocket) {
        return misdirected(&login.public_url);
    }
    // A listed embed origin's `/swp` upgrade, whatever its `Sec-Fetch-Site`
    // says. Its Hello then takes only an embed ticket; no HTTP route has this exception.
    let embed = route.fetch == Fetch::WebSocket && embed_origin(&state, headers);
    let allowed = if own {
        login.origin_ok(headers)
    } else {
        fetch_allowed(route.fetch, &login, headers)
    };
    if !embed && !allowed {
        return auth::forbidden();
    }
    if route.access == Access::Login {
        let authed = match auth::signed_in(&state, headers).await {
            Ok(Some(authed)) => authed,
            Ok(None) => return auth::unauthenticated(),
            Err(e) => return auth::internal(e),
        };
        // A JSON sign-in signs out, and has no step-up.
        if authed.method == salsa_control::guacamole::json::store::METHOD
            && route.path != "/auth/logout"
        {
            return crate::api::ApiError::new(
                crate::api::Code::Forbidden,
                crate::guacamole_json::NOT_ALLOWED,
            )
            .into_response();
        }
        request
            .extensions_mut()
            .insert(Principal::User(authed.user_id.clone()));
        request.extensions_mut().insert(authed);
    }
    next.run(request).await
}

/// Whether `headers` name this node's own public URL (`[node] url`), not the
/// instance's: where a page connects straight to a session this node holds. Only a session's
/// connection is served there (`/swp` and `/swp/embed`, and WebTransport), and it is never
/// carried to another node: a ticket for another node's session is refused there.
pub(crate) fn at_own_url(state: &AppState, headers: &HeaderMap) -> bool {
    let Some(own) = state
        .config
        .targets
        .node
        .url
        .as_deref()
        .and_then(|u| u.strip_prefix("https://"))
    else {
        return false;
    };
    headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|host| {
            host.eq_ignore_ascii_case(own)
                || host
                    .strip_suffix(":443")
                    .is_some_and(|h| h.eq_ignore_ascii_case(own))
        })
}

/// Login mode's `Sec-Fetch-Site` and `Origin` rule.
pub(crate) fn fetch_allowed(rule: Fetch, login: &auth::Login, headers: &HeaderMap) -> bool {
    site_allowed(rule, headers) && (rule != Fetch::WebSocket || login.origin_ok(headers))
}

/// Whether `headers`' `Sec-Fetch-Site` meets `rule`, whatever the origin: `--dev`'s browser's rule
/// for the API's operations.
pub(crate) fn site_allowed(rule: Fetch, headers: &HeaderMap) -> bool {
    let site = headers
        .get(SEC_FETCH_SITE)
        .map(|v| v.to_str().unwrap_or(""));
    match rule {
        Fetch::Any => true,
        Fetch::SameOriginOrNone => matches!(site, Some("same-origin" | "none")),
        Fetch::SameOrigin => site == Some("same-origin"),
        Fetch::WebSocket => matches!(site, None | Some("same-origin")),
    }
}

/// `Sec-Fetch-Site`, which browsers send with every request but WebSocket handshakes.
pub const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

/// What a 421's body says before the public URL: a node's CLI that links to another node
/// names that URL's authority next.
pub const MISDIRECTED_PREFIX: &str = "this server answers at ";

/// 421: the request named another authority.
fn misdirected(public_url: &str) -> Response {
    (
        StatusCode::MISDIRECTED_REQUEST,
        [(CONTENT_TYPE, "text/plain; charset=utf-8")],
        format!("{MISDIRECTED_PREFIX}{public_url}"),
    )
        .into_response()
}

/// `Cache-Control: no-store` on every `/auth/*`, `/api/*` and `/oauth/*` response, in both
/// modes.
async fn no_store(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let api =
        path.starts_with("/api/") || path.starts_with("/auth/") || path.starts_with("/oauth/");
    let mut response = next.run(request).await;
    if api {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// `Cache-Control` on the app's page: the page is fetched again each time,
/// and names the current assets.
const CACHE_INDEX: &str = "no-cache";
/// `Cache-Control` on `/app/assets/*`: Vite names each file by a hash of its content.
const CACHE_ASSET: &str = "public, max-age=31536000, immutable";
/// `/`'s answer from a build without the web client (the app) and no `--web-root`.
pub const NO_WEB_CLIENT: &str = "This salsa was built without its web client: build it with just \
    release, or serve one with --web-root.";

/// The root's 503 when `--web-root` has no app: an older build of the old page's alone, say.
pub const NO_WEB_ROOT_APP: &str = "The --web-root directory has no build of the app \
    (app/index.html): build the web client into it with just web-build.";

/// The app's page: [`CACHE_INDEX`] on a page served.
async fn cache_index(response: Response) -> Response {
    cache(response, CACHE_INDEX)
}

/// `/app/assets/*`: [`CACHE_ASSET`] on a file served.
async fn cache_asset(response: Response) -> Response {
    cache(response, CACHE_ASSET)
}

fn cache(mut response: Response, value: &'static str) -> Response {
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_MODIFIED {
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(value));
    }
    response
}

/// `/`: a 303 to the app, or a 503 that says why there is none: a build without
/// it and no `--web-root`, or a `--web-root` (`index`, its `app/index.html`) with no app in it,
/// which an older build of the old page's alone is. The old page's links go to the app's view of the same thing, so that
/// those Salsa gave out keep working: `?consent=ID` to `/app/consent/ID`, `?confirm=ID` to
/// `/app/confirmations/ID`, `?join=ID` to `/app/sessions/ID?kind=KIND`, `?play=ID` to
/// `/app/recordings/ID` and `?login_error=CODE` to `/app/sign-in?login_error=CODE`, the first of
/// those the query has (an empty value isn't one); anything else to `/app/`. The page's own
/// parameters (`?transport=`, `?egress=`, `?dev_latency_ms=`) go with it. A join's kind is the
/// running session's or the watched agent session's ([`session_kind`]), and a terminal's when
/// none runs by that id: the app then says the session is gone, as it does for its own link of a
/// session that ended.
async fn root(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
    index: Option<std::path::PathBuf>,
) -> Response {
    // Guacamole's address: `?token=` or `?data=` signs the browser in.
    if state.login.is_some() {
        let query = uri.query().unwrap_or("");
        let value = |name: &str| {
            url::form_urlencoded::parse(query.as_bytes())
                .find(|(k, v)| k == name && !v.is_empty())
                .map(|(_, v)| v.into_owned())
        };
        let (token, data) = (value("token"), value("data"));
        if token.is_some() || data.is_some() {
            return crate::guacamole_json::browser(&state, &headers, token, data).await;
        }
    }
    let missing = match &index {
        None => state
            .config
            .web_files
            .get("app/index.html")
            .is_none()
            .then_some(NO_WEB_CLIENT),
        Some(file) => {
            (!tokio::fs::metadata(file).await.is_ok_and(|m| m.is_file())).then_some(NO_WEB_ROOT_APP)
        }
    };
    if let Some(text) = missing {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(CONTENT_TYPE, "text/plain; charset=utf-8")],
            text,
        )
            .into_response();
    }
    axum::response::Redirect::to(&app_link(&state, uri.query().unwrap_or(""))).into_response()
}

/// Where `/?QUERY` goes in the app ([`root`]).
fn app_link(state: &AppState, query: &str) -> String {
    let params: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let value = |name: &str| {
        params
            .iter()
            .find(|(k, v)| k == name && !v.is_empty())
            .map(|(_, v)| v.as_str())
    };
    let link = if let Some(id) = value("consent") {
        format!("/app/consent/{}", path_segment(id))
    } else if let Some(id) = value("confirm") {
        format!("/app/confirmations/{}", path_segment(id))
    } else if let Some(id) = value("join") {
        format!(
            "/app/sessions/{}?kind={}",
            path_segment(id),
            session_kind(state, id)
        )
    } else if let Some(id) = value("play") {
        format!("/app/recordings/{}", path_segment(id))
    } else if let Some(code) = value("login_error") {
        let code: String = url::form_urlencoded::byte_serialize(code.as_bytes()).collect();
        format!("/app/sign-in?login_error={code}")
    } else {
        "/app/".to_owned()
    };
    // The page's own parameters, which the app reads from the URL it loads at
    // (web/app/src/workspace/page-params.ts), go with the link: an old link's `&egress=stills`, or
    // a bookmark of `/?transport=wss`, keeps asking for what it asked for.
    let mut carried = url::form_urlencoded::Serializer::new(String::new());
    let mut any = false;
    for name in PAGE_PARAMS {
        if let Some(v) = value(name) {
            carried.append_pair(name, v);
            any = true;
        }
    }
    if !any {
        return link;
    }
    let joiner = if link.contains('?') { '&' } else { '?' };
    format!("{link}{joiner}{}", carried.finish())
}

/// The query parameters of the page that the app reads from its URL, which the root's redirect
/// carries ([`app_link`]).
const PAGE_PARAMS: [&str; 3] = ["transport", "egress", "dev_latency_ms"];

/// `text` as one path segment: every byte but an unreserved one (RFC 3986) percent-encoded.
pub(crate) fn path_segment(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The kind of what a join of `id` attaches to, as the app's join link names it: a running
/// session's own (a person's or an embed's, by its session id), or that of an agent's session by
/// its watch id ([`crate::watch`]), which the old page's Watch links carried: a desktop's handle
/// is a desktop, and `HANDLE/JOB`, a tty job's, a terminal. `terminal` when `id` names neither.
fn session_kind(state: &AppState, id: &str) -> &'static str {
    let hub = crate::hub::lookup(&state.sessions, id)
        .filter(|h| !h.is_closed())
        .map(|h| h.info.desktop);
    let desktop = hub.or_else(|| state.agents.by_handle(id).map(|a| a.is_desktop()));
    if desktop == Some(true) {
        "desktop"
    } else {
        "terminal"
    }
}

/// The built-in client's `/app/assets/P` (`prefix` `app/assets/`): the table's `{prefix}P`, by an
/// exact match of the decoded `P`. There are no path joins, so nothing outside the table is
/// reachable.
fn built_in_assets(prefix: &'static str) -> MethodRouter<AppState> {
    get(
        move |State(state): State<AppState>,
              headers: HeaderMap,
              path: Result<Path<String>, axum::extract::rejection::PathRejection>| async move {
            let found = path.ok().and_then(|Path(p)| {
                let name = format!("{prefix}{p}");
                state.config.web_files.get(&name).map(|b| (name, b))
            });
            match found {
                Some((name, bytes)) => web_file(&state, &headers, &name, bytes),
                None => (StatusCode::NOT_FOUND, "not found").into_response(),
            }
        },
    )
}

/// The app's page: `app/index.html`, from the built-in client or from
/// `--web-root`'s `DIR/app/`, for `/app/` and for `/app/{*path}`, where a path that starts with
/// `assets/` or `icons/` (once decoded) is 404: a missing asset or icon never becomes a page. A
/// client without the app is 404.
fn app_page(web: Option<&std::path::Path>) -> MethodRouter<AppState> {
    let index = web.map(|w| w.join("app").join("index.html"));
    get(
        move |State(state): State<AppState>, uri: Uri, headers: HeaderMap| {
            let index = index.clone();
            async move {
                let rest = uri.path().strip_prefix("/app/").unwrap_or("");
                let decoded = crate::app_api::percent_decode(rest);
                let rest = decoded.as_deref().unwrap_or(rest);
                if rest.starts_with("assets/") || rest.starts_with("icons/") {
                    return (StatusCode::NOT_FOUND, "not found").into_response();
                }
                read_app_file(&state, &headers, index.as_deref(), "app/index.html").await
            }
        },
    )
}

/// A file of the app's at a fixed name (`app/NAME`: the service worker; the manifest),
/// from the built-in client or from `--web-root`'s `DIR/app/`; 404 from a
/// client without it.
fn app_file(web: Option<&std::path::Path>, name: &'static str) -> MethodRouter<AppState> {
    let file = web.map(|w| w.join("app").join(name));
    get(move |State(state): State<AppState>, headers: HeaderMap| {
        let file = file.clone();
        async move { read_app_file(&state, &headers, file.as_deref(), &format!("app/{name}")).await }
    })
}

/// `/app/icons/{file}`: the manifest's and the Home Screen's icons,
/// `app/icons/NAME` from the built-in client or `--web-root`'s `DIR/app/icons/`. A name is a plain
/// file name (letters, digits, `-`, `_` and `.`, and no leading `.`), so nothing outside the
/// directory is reachable; anything else is 404.
fn app_icon(web: Option<&std::path::Path>) -> MethodRouter<AppState> {
    let dir = web.map(|w| w.join("app").join("icons"));
    get(
        move |State(state): State<AppState>,
              headers: HeaderMap,
              path: Result<Path<String>, axum::extract::rejection::PathRejection>| {
            let dir = dir.clone();
            async move {
                let name = match path {
                    Ok(Path(name)) if icon_name(&name) => name,
                    _ => return (StatusCode::NOT_FOUND, "not found").into_response(),
                };
                let file = dir.map(|d| d.join(&name));
                let built_in = format!("app/icons/{name}");
                read_app_file(&state, &headers, file.as_deref(), &built_in).await
            }
        },
    )
}

/// Whether `name` is an icon's plain file name: see [`app_icon`].
fn icon_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `file` from `--web-root` when there is one, else the built-in client's `built_in`; 404 when the
/// one asked has no such file.
async fn read_app_file(
    state: &AppState,
    headers: &HeaderMap,
    file: Option<&std::path::Path>,
    built_in: &str,
) -> Response {
    match file {
        Some(file) => match tokio::fs::read(file).await {
            Ok(bytes) => ([(CONTENT_TYPE, content_type(built_in))], bytes).into_response(),
            Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
        },
        None => match state.config.web_files.get(built_in) {
            Some(bytes) => web_file(state, headers, built_in, bytes),
            None => (StatusCode::NOT_FOUND, "not found").into_response(),
        },
    }
}

/// The built-in client's file at `path`: as zstd to a request that takes it, once the file is
/// compressed ([`crate::web_pack`]); as it is otherwise. A file of a kind that is compressed
/// says `Vary: Accept-Encoding` either way, since its answer depends on it.
fn web_file(state: &AppState, headers: &HeaderMap, path: &str, bytes: &'static [u8]) -> Response {
    let kind = [(CONTENT_TYPE, content_type(path))];
    if !crate::web_pack::compressible(path) {
        return (kind, bytes).into_response();
    }
    let vary = (VARY, HeaderValue::from_static("accept-encoding"));
    let packed = crate::web_pack::takes_zstd(headers)
        .then(|| state.web_packed.zstd(path))
        .flatten();
    match packed {
        Some(zstd) => {
            let coding = (CONTENT_ENCODING, HeaderValue::from_static("zstd"));
            (kind, [vary, coding], zstd).into_response()
        }
        None => (kind, [vary], bytes).into_response(),
    }
}

/// A built-in file's `Content-Type`, by its extension.
pub fn content_type(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn healthz() -> &'static str {
    "ok"
}

/// `GET /readyz`: `ok` while this node takes new sessions, runs and client links;
/// 503 `draining` once an admin drained it, and `stopping` as it stops. What a load balancer's
/// health check reads, as `just dev-cluster`'s front does, so that a drained node gets no new
/// connection. `/healthz` stays `ok`: the node is alive, and what it holds goes on.
async fn readyz(State(state): State<AppState>) -> Response {
    if state.shutdown.is_cancelled() {
        (StatusCode::SERVICE_UNAVAILABLE, "stopping").into_response()
    } else if state.trust.draining() {
        (StatusCode::SERVICE_UNAVAILABLE, "draining").into_response()
    } else {
        "ok".into_response()
    }
}

/// `GET /version`: `{"version": "0.2.0", "commit": "<sha>"}`, the commit null in a build that
/// wasn't given one (`SALSA_COMMIT`). Public, as `/healthz` is: it says which build answers, and
/// nothing of the server's state.
async fn version(State(state): State<AppState>) -> Response {
    axum::Json(serde_json::json!({
        "version": state.config.server_version,
        "commit": state.config.commit,
    }))
    .into_response()
}

/// `GET /api/dev/sessions/{id}/snapshot` (`--dev` only): the engine's screen.
async fn dev_snapshot(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    dev_query(&state, &id, salsa_ipc::Query::Snapshot).await
}

/// `GET /api/dev/sessions/{id}/stats` (`--dev` only): PTY bytes, each viewer's diffs, query
/// latency, and the adapter's PSS. For an agent session's adapter, by its session id or its
/// handle: its PSS, and a desktop's hub's stats.
async fn dev_stats(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match ask_session(&state, &id, salsa_ipc::Query::Stats).await {
        Some(answer) => dev_reply(answer),
        None => (StatusCode::NOT_FOUND, "no such session").into_response(),
    }
}

/// `GET /api/dev/clients` (`--dev` only): `{"links", "store_calls"}`, the
/// Salsa clients' links this node holds and every store call it made since it started, so that a
/// measure reads what idle links cost the store.
async fn dev_clients(State(state): State<AppState>) -> Response {
    axum::Json(serde_json::json!({
        "links": state.salsa_clients.links(),
        "store_calls": state.db.calls(),
    }))
    .into_response()
}

/// `GET /api/dev/budget` (`--dev` only): the desktops that hold a place, the
/// encode units in use, and each wanted rung with its level.
async fn dev_budget(State(state): State<AppState>) -> Response {
    axum::Json(state.budget.json()).into_response()
}

/// `GET /api/dev/resyncs` (`--dev` only, storm control): the node's resyncs' rates, what was
/// taken and held back, and the most events and bytes any second saw.
async fn dev_resyncs(State(state): State<AppState>) -> Response {
    axum::Json(state.budget.resyncs.json()).into_response()
}

/// `GET /api/dev/sessions/{id}/policy` (`--dev` only): the side-effect policy's recent events
/// and totals.
async fn dev_policy(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    dev_query(&state, &id, salsa_ipc::Query::Policy).await
}

/// `GET /api/dev/sessions/{id}/recording` (`--dev` only): the recorder's counters. A session
/// that doesn't record is 404, as one that isn't running.
async fn dev_recording(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    dev_recorder(&state, &id, salsa_ipc::Query::Recording).await
}

/// `POST /api/dev/sessions/{id}/spool` (`--dev` only): the dev stall, `{"stall": BOOL}`, which
/// holds the recorder's writes as a hung disk would. Answers the counters.
async fn dev_spool(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !same_origin(&state, &headers) {
        return (StatusCode::FORBIDDEN, "a cross-origin request").into_response();
    }
    let stall = match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(serde_json::Value::Object(fields)) if fields.len() == 1 => {
            fields.get("stall").and_then(|v| v.as_bool())
        }
        _ => None,
    };
    let Some(stall) = stall else {
        return (
            StatusCode::BAD_REQUEST,
            "the body must be exactly {\"stall\": true} or {\"stall\": false}",
        )
            .into_response();
    };
    dev_recorder(&state, &id, salsa_ipc::Query::StallSpool(stall)).await
}

/// The most entries one `POST /api/dev/audit` appends.
const DEV_AUDIT_MAX: u64 = 100_000;

/// `POST /api/dev/audit` (`--dev` only): `{"entries": N}` appends N `dev.marked`
/// entries through this node's audit queue, as its sessions' entries go, and answers once the
/// queue is written: `{"entries","subject","ms"}`, the subject each entry has (`dev:NODE:START`)
/// and how long the queue took, from the first entry queued.
async fn dev_audit(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !same_origin(&state, &headers) {
        return (StatusCode::FORBIDDEN, "a cross-origin request").into_response();
    }
    let entries = match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(serde_json::Value::Object(fields)) if fields.len() == 1 => fields
            .get("entries")
            .and_then(|v| v.as_u64())
            .filter(|n| (1..=DEV_AUDIT_MAX).contains(n)),
        _ => None,
    };
    let Some(entries) = entries else {
        return (
            StatusCode::BAD_REQUEST,
            format!("the body must be exactly {{\"entries\": N}}, N from 1 to {DEV_AUDIT_MAX}"),
        )
            .into_response();
    };
    let subject = format!("dev:{}:{}", state.db.node(), salsa_control::store::now_ms());
    let started = std::time::Instant::now();
    for n in 1..=entries {
        state.audit.append(
            crate::oauth::DEV_PRINCIPAL,
            &subject,
            salsa_control::audit::Event::DevMarked { n },
        );
    }
    state.audit.written().await;
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    axum::Json(serde_json::json!({"entries": entries, "subject": subject, "ms": ms}))
        .into_response()
}

/// `GET /api/dev/outage` (`--dev` only): the outage model's state,
/// `{"locking","stale_after_s","lease_s","stale_ms","fenced","frozen","ending","applied"}`.
async fn dev_outage(State(state): State<AppState>) -> Response {
    dev_reply(Some(state.node.json().to_string()))
}

/// `POST /api/dev/outage` (`--dev` only): the dev fault, `{"stale_s": N}`: the node's view of the
/// kill log is N seconds old and no reading refreshes it, as when the store can't be reached;
/// `{"stale_s": null}`: readings count again. Answers the state.
async fn dev_outage_cut(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !same_origin(&state, &headers) {
        return (StatusCode::FORBIDDEN, "a cross-origin request").into_response();
    }
    let age = match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(serde_json::Value::Object(fields)) if fields.len() == 1 => match fields.get("stale_s") {
            Some(serde_json::Value::Null) => Some(None),
            Some(v) => v
                .as_u64()
                .filter(|s| *s <= 7 * 86_400)
                .map(|s| Some(std::time::Duration::from_secs(s))),
            None => None,
        },
        _ => None,
    };
    let Some(age) = age else {
        return (
            StatusCode::BAD_REQUEST,
            "the body must be exactly {\"stale_s\": N} (seconds, at most a week) or \
             {\"stale_s\": null}",
        )
            .into_response();
    };
    if !state.node.cut(age) {
        return (
            StatusCode::NOT_FOUND,
            "this edge keeps no view of the kill log: it wasn't started",
        )
            .into_response();
    }
    tracing::warn!(stale_s = ?age.map(|a| a.as_secs()), "the view of the kill log aged (dev fault)");
    dev_reply(Some(state.node.json().to_string()))
}

/// [`dev_query`] for the recorder, of a terminal session or, by its session id, an agent session:
/// a session that doesn't record answers `null`, which is 404.
async fn dev_recorder(state: &AppState, id: &str, query: salsa_ipc::Query) -> Response {
    match ask_session(state, id, query).await {
        None => (StatusCode::NOT_FOUND, "no such session").into_response(),
        Some(Some(json)) if json == "null" => {
            (StatusCode::NOT_FOUND, "the session isn't recorded").into_response()
        }
        Some(answer) => dev_reply(answer),
    }
}

/// Asks a terminal session or, by its session id, an agent session: `None` when neither is
/// running, or one ended while it was asked; else its answer (`None` when it doesn't come in
/// time).
async fn ask_session(
    state: &AppState,
    id: &str,
    query: salsa_ipc::Query,
) -> Option<Option<String>> {
    if let Some(hub) = crate::hub::lookup(&state.sessions, id) {
        answered(state, id, hub.query(query)).await
    } else {
        let agent = agent_session(state, id)?;
        answered(state, id, agent.query(query)).await
    }
}

/// The agent's session whose session id or handle is `id`: a page that watches one knows its
/// handle alone.
fn agent_session(state: &AppState, id: &str) -> Option<std::sync::Arc<crate::agent::Agent>> {
    (state.agents.by_session_id(id)).or_else(|| state.agents.by_handle(id))
}

/// The answer of the session with the session id `id` to `ask`: `None` when it ended while it
/// was asked, else its answer (`None` when it doesn't come in time). A session leaves its
/// registry before it drops the queries it hasn't answered, so a query it never answered tells
/// an ended session (404) from a silent one (503).
async fn answered(
    state: &AppState,
    id: &str,
    ask: impl Future<Output = Option<String>>,
) -> Option<Option<String>> {
    let answer = tokio::time::timeout(DEV_QUERY_TIMEOUT, ask)
        .await
        .ok()
        .flatten();
    let running =
        || crate::hub::lookup(&state.sessions, id).is_some() || agent_session(state, id).is_some();
    if answer.is_none() && !running() {
        return None;
    }
    Some(answer)
}

async fn dev_query(state: &AppState, id: &str, query: salsa_ipc::Query) -> Response {
    let Some(hub) = crate::hub::lookup(&state.sessions, id) else {
        return (StatusCode::NOT_FOUND, "no such session").into_response();
    };
    match answered(state, id, hub.query(query)).await {
        None => (StatusCode::NOT_FOUND, "no such session").into_response(),
        Some(answer) => dev_reply(answer),
    }
}

/// A dev endpoint's reply: the session's JSON, or 503 when it doesn't answer in time.
async fn dev_answer(answer: impl Future<Output = Option<String>>) -> Response {
    dev_reply(
        tokio::time::timeout(DEV_QUERY_TIMEOUT, answer)
            .await
            .ok()
            .flatten(),
    )
}

fn dev_reply(json: Option<String>) -> Response {
    match json {
        Some(json) => (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            json,
        )
            .into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "the session didn't answer").into_response(),
    }
}

/// `POST /api/dev/sessions/{id}/probe` (`--dev` only): a terminal
/// session's adapter tries what its sandbox forbids, and says what happened. Guarded like
/// `/api/v1`: a foreign `Origin` is 403, then no access token and proof 401, in plain text.
async fn dev_probe(
    State(state): State<AppState>,
    Path(id): Path<String>,
    method: axum::http::Method,
    uri: Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !same_origin(&state, &headers) {
        return (StatusCode::FORBIDDEN, "a cross-origin request").into_response();
    }
    match oauth::authenticate(&state, &method, &uri, &headers).await {
        Ok(_) => {}
        Err(refusal) if let Some(e) = refusal.store_error() => return e.into_response(),
        Err(refusal) => {
            return (
                StatusCode::UNAUTHORIZED,
                [(
                    axum::http::header::WWW_AUTHENTICATE,
                    refusal.www_authenticate(),
                )],
                refusal.message("the probe"),
            )
                .into_response();
        }
    }
    let probe = match parse_probe(&body) {
        Ok(probe) => probe,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    let Some(hub) = crate::hub::lookup(&state.sessions, &id) else {
        return (StatusCode::NOT_FOUND, "no such session").into_response();
    };
    dev_answer(hub.probe(probe)).await
}

/// The probe's body: `{"op": OP, …}` with exactly the fields its op takes.
fn parse_probe(body: &[u8]) -> Result<salsa_ipc::Probe, String> {
    use salsa_ipc::Probe;
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_slice(body) else {
        return Err("the body must be a JSON object".into());
    };
    let Some(serde_json::Value::String(op)) = fields.remove("op") else {
        return Err("op must be a string".into());
    };
    let mut path = || match fields.remove("path") {
        Some(serde_json::Value::String(p)) if p.starts_with('/') && !p.contains('\0') => Ok(p),
        _ => Err(format!("{op} needs path, an absolute path")),
    };
    let probe = match op.as_str() {
        "read" => Probe::Read { path: path()? },
        "write" => Probe::Write { path: path()? },
        "exec" => Probe::Exec { path: path()? },
        "signal" | "ptrace" => {
            let pid = fields
                .remove("pid")
                .and_then(|p| p.as_i64())
                .and_then(|p| i32::try_from(p).ok())
                .filter(|p| *p > 0)
                .ok_or_else(|| format!("{op} needs pid, a process id"))?;
            if op == "signal" {
                Probe::Signal { pid }
            } else {
                Probe::Ptrace { pid }
            }
        }
        "connect" | "socket" => {
            let port = fields
                .remove("port")
                .and_then(|p| p.as_u64())
                .and_then(|p| u16::try_from(p).ok())
                .ok_or_else(|| format!("{op} needs port, from 0 to 65535"))?;
            if op == "connect" {
                Probe::Connect { port }
            } else {
                Probe::Socket { port }
            }
        }
        "unshare" => Probe::Unshare,
        other => {
            return Err(format!(
                "unknown op {other:?}: one of read, write, signal, connect, socket, exec, ptrace, unshare"
            ));
        }
    };
    if let Some(extra) = fields.keys().next() {
        return Err(format!("{op} doesn't take {extra}"));
    }
    Ok(probe)
}

/// Paths outside the table: 404, after login mode's `Host` check.
async fn not_found(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(login) = &state.login
        && !login.host_ok(&headers)
    {
        return misdirected(&login.public_url);
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}

/// `GET /swp`. Login mode's checks have run; dev mode keeps its own `Origin` rule, which this
/// node's own URL doesn't have: `--dev` knows no instance's origin, and the ticket,
/// from a launch that rule held, is the credential. It is never carried from there. It reads no
/// cookie: the connection acts for its ticket's principal. An upgrade from
/// a listed embed origin is the `Embed` endpoint.
async fn swp_upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    held: Option<axum::Extension<crate::placement::Held>>,
    tcp: Option<axum::Extension<crate::wss::Tcp>>,
    ws: WebSocketUpgrade,
) -> Response {
    // An `Origin` that `[embed] origins` lists is admitted, in both modes,
    // and its connection takes only embed tickets.
    let embed = embed_origin(&state, &headers);
    let own = at_own_url(&state, &headers);
    if state.login.is_none() && !embed && !own && !same_origin(&state, &headers) {
        return (StatusCode::FORBIDDEN, "cross-origin WebSocket refused").into_response();
    }
    let endpoint = if embed {
        swp::Endpoint::Embed
    } else {
        swp::Endpoint::Swp
    };
    let carry = crate::relay::Upgrade::of(&uri, &headers).filter(|_| !own);
    let held = held.map(|h| h.0);
    upgrade(state, uri, ws, endpoint, carry, (held, tcp.map(|t| t.0)))
}

/// `GET /swp/embed`: the iframe page's connection, from Salsa's own
/// origin (login mode's route rule has checked it; `--dev` checks it here), or from a listed one,
/// as `/swp`'s. It is the `Embed` endpoint, which takes only embed tickets; without `[embed]`
/// nothing is framed, and the upgrade is refused.
async fn swp_embed_upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    held: Option<axum::Extension<crate::placement::Held>>,
    tcp: Option<axum::Extension<crate::wss::Tcp>>,
    ws: WebSocketUpgrade,
) -> Response {
    if state.config.targets.embed.is_none() {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let own = at_own_url(&state, &headers);
    if state.login.is_none()
        && !own
        && !embed_origin(&state, &headers)
        && !same_origin(&state, &headers)
    {
        return (StatusCode::FORBIDDEN, "cross-origin WebSocket refused").into_response();
    }
    let carry = crate::relay::Upgrade::of(&uri, &headers).filter(|_| !own);
    upgrade(
        state,
        uri,
        ws,
        swp::Endpoint::Embed,
        carry,
        (held.map(|h| h.0), tcp.map(|t| t.0)),
    )
}

/// Whether the request's `Origin` is one that `[embed] origins` lists, exactly.
pub(crate) fn embed_origin(state: &AppState, headers: &HeaderMap) -> bool {
    let Some(embed) = state.config.targets.embed.as_ref() else {
        return false;
    };
    headers
        .get(ORIGIN)
        .and_then(|o| o.to_str().ok())
        .is_some_and(|o| embed.lists_origin(o))
}

/// `GET /swp/live`: the same connection as `/swp`'s, for live views only.
/// It takes any `Origin` header, `null` or none, and reads no cookie: an MCP host's sandboxed
/// iframe is on an origin of its own, and its view ticket is the only credential.
async fn swp_live_upgrade(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    tcp: Option<axum::Extension<crate::wss::Tcp>>,
    ws: WebSocketUpgrade,
) -> Response {
    let carry = crate::relay::Upgrade::of(&uri, &headers);
    let tcp = tcp.map(|t| t.0);
    upgrade(state, uri, ws, swp::Endpoint::Live, carry, (None, tcp))
}

/// Upgrades an SWP route's request to a connection on `endpoint`; `carry` is the request to carry
/// to another node, should its `Hello` name a session another node holds; `held`,
/// the desktop's place held for it when another node placed its open here;
/// `tcp`, the handle to the connection's socket, when the request came on one of its own.
fn upgrade(
    state: AppState,
    uri: Uri,
    ws: WebSocketUpgrade,
    endpoint: swp::Endpoint,
    carry: Option<crate::relay::Upgrade>,
    (held, tcp): (Option<crate::placement::Held>, Option<crate::wss::Tcp>),
) -> Response {
    let upgraded_at = Instant::now();
    let Ok(latency) = swp::dev_latency(uri.query(), state.config.dev) else {
        return (
            StatusCode::BAD_REQUEST,
            "dev_latency_ms must be an integer from 0 to 1000",
        )
            .into_response();
    };
    let early = swp::early_challenge(uri.query());
    // Pre-auth hardening: until `Welcome`, the connection is one of its address's unproven ones.
    let peer = crate::Peer::current().map_or(crate::Peer::UNKNOWN.0.ip(), |p| p.ip());
    let Some(slot) = state.pre_auth.admit(crate::pre_auth::Transport::Tcp, peer) else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many connections from this address are still to authenticate",
        )
            .into_response();
    };
    ws.max_message_size(MAX_WS_MESSAGE)
        .max_frame_size(MAX_WS_MESSAGE)
        .on_failed_upgrade(|e| tracing::debug!(error = %e, "WebSocket upgrade failed"))
        .on_upgrade(move |socket| {
            swp::run(
                socket,
                state,
                upgraded_at,
                (latency, early),
                endpoint,
                carry,
                (held, tcp, slot),
            )
        })
}

/// Browsers always send `Origin` on WebSocket requests; it must be this server's own origin, of
/// the scheme it serves (`http` on a plain-HTTP loopback edge alone, else `https`). Clients that
/// aren't browsers (the probe, websocat, the CLI) send none.
pub(crate) fn same_origin(state: &AppState, headers: &HeaderMap) -> bool {
    same_origin_as(state.http_scheme(), headers)
}

/// [`same_origin`] for a server of `scheme`.
fn same_origin_as(scheme: &str, headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let (Ok(origin), Some(Ok(host))) = (origin.to_str(), headers.get(HOST).map(|h| h.to_str()))
    else {
        return false;
    };
    origin
        .strip_prefix(scheme)
        .and_then(|o| o.strip_prefix("://"))
        == Some(host)
}

#[cfg(test)]
pub(crate) mod tests {
    // The records endpoint, with the helpers here.
    mod records_tests {
        include!("records_tests.rs");
    }
    // The web application at /app/.
    mod app_serve_tests {
        include!("app_serve_tests.rs");
    }
    // The recordings' operations, with the helpers here and `app_api`'s.
    mod recordings_api_tests {
        include!("recordings_api_tests.rs");
    }
    // The live sessions and the audit log, with the helpers here and `app_api`'s.
    mod live_api_tests {
        include!("live_api_tests.rs");
    }
    // A person's file transfers, with the helpers here and `app_api`'s.
    mod files_api_tests {
        include!("files_api_tests.rs");
    }
    // Agents' access: service principals, the policy and the kill switch, as an admin uses them.
    mod agents_admin_tests {
        include!("agents_admin_tests.rs");
    }
    // A host's key or certificate, fetched for a pin.
    mod host_fetch_tests {
        include!("host_fetch_tests.rs");
    }
    // Test connection: a saved target's connection tried.
    mod target_test_tests {
        include!("target_test_tests.rs");
    }

    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;
    use crate::EdgeConfig;

    /// An embed session's user, in its `session.opened` (absent for every
    /// other session), in its recording's header (written for it alone; read with and without
    /// it), and in `recording_list`'s `who`: "NAME for USER".
    #[tokio::test]
    async fn an_embed_session_records_its_user_in_the_audit_and_the_recording() {
        let root = web_root();
        let state = dev_state(root.path()).await;
        // The audit: the hub's `opened`, with an embed session's user and without one.
        let embed_id = rec_id(0x5201);
        let plain_id = rec_id(0x5202);
        state.audit.opened(
            &embed_id,
            "dev",
            "terminal",
            "dev-ssh",
            "alice",
            None,
            Some("a@b.example"),
        );
        state
            .audit
            .opened(&plain_id, "dev", "terminal", "dev-ssh", "alice", None, None);
        state.audit.written().await;
        let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
        let opened = |id: &str| {
            entries
                .iter()
                .find(|e| e.action == "session.opened" && e.subject == id)
                .unwrap_or_else(|| panic!("{id}'s session.opened"))
                .detail
                .clone()
        };
        assert_eq!(
            opened(&embed_id),
            serde_json::json!({"kind": "terminal", "target": "dev-ssh", "ssh_user": "alice",
                               "handle": null, "user": "a@b.example"})
        );
        assert_eq!(
            opened(&plain_id),
            serde_json::json!({"kind": "terminal", "target": "dev-ssh", "ssh_user": "alice",
                               "handle": null}),
            "no user for any other session"
        );
        // The recording: the plan of an embed session writes the header's user.
        let spool = crate::recording::spool_dir(&state.config.state_dir);
        let certs = crate::certs::CertPlan {
            keys: state.keys.clone(),
            target: "dev-ssh".into(),
            target_owner: String::new(),
            user: "alice".into(),
            kind: salsa_ipc::keys::CertKind::Terminal,
            principal: "dev".into(),
            ttl_s: 60,
        };
        for (id, user) in [(&embed_id, Some("a@b.example")), (&plain_id, None)] {
            let plan = crate::recording::Plan {
                spool: spool.clone(),
                policy: Default::default(),
                embed_user: user.map(str::to_owned),
                index: Some(crate::recording::Index::of(&state)),
            };
            plan.make(
                id,
                &certs,
                crate::recording::Kind::Terminal { cols: 80, rows: 24 },
            )
            .await
            .unwrap();
            let mut file = std::fs::File::open(salsa_rec::recording_path(&spool, id)).unwrap();
            let header = salsa_rec::read_header(&mut file, id).unwrap().unwrap();
            assert_eq!(header.user.as_deref(), user, "{id}");
            assert_eq!(header.principal, "dev");
            let json = String::from_utf8_lossy(&header.to_bytes()).into_owned();
            assert_eq!(json.contains("\"user\""), user.is_some(), "{json}");
        }
        // `who`: the principal's name, for the embed session's user.
        let app = router(state);
        let (status, body) = send(&app, "GET", "/api/v1/recordings", &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let who = |id: &str| {
            v["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .unwrap_or_else(|| panic!("{id} listed: {body}"))["who"]
                .clone()
        };
        assert_eq!(who(&embed_id), "dev for a@b.example");
        assert_eq!(who(&plain_id), "dev");
    }

    async fn app(web_root: &std::path::Path) -> Router {
        router(dev_state(web_root).await)
    }

    /// Dev mode's state, with the target dev-ssh.
    async fn dev_state(web_root: &std::path::Path) -> AppState {
        let targets = crate::config::Config::parse(
            "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"10.9.8.7\"\nport = 22\n\
             user = \"alice\"\n\
             host_key_sha256 = \"SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg\"\n",
            std::path::Path::new("/"),
        )
        .unwrap();
        let config = EdgeConfig {
            web_root: Some(web_root.to_path_buf()),
            state_dir: web_root.join("state"),
            targets,
            dev: true,
            ..EdgeConfig::default()
        };
        // These requests start no session: an adapter program that doesn't exist will do.
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        crate::test_state(config, supervisor).await
    }

    async fn get(app: &Router, uri: &str) -> (StatusCode, HeaderMap, String) {
        let response = app
            .clone()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&body).into_owned())
    }

    /// `/licences/` serves Salsa's licence and its third-party notices, the build's own, as text,
    /// to anyone, with or without `[client] downloads`; and nothing else.
    #[tokio::test]
    async fn licences_are_served_to_anyone() {
        let web = web_root();
        let app = app(web.path()).await;
        for name in salsa_notices::NAMES {
            let (status, headers, body) = get(&app, &format!("/licences/{name}")).await;
            assert_eq!(status, StatusCode::OK, "{name}");
            assert_eq!(
                headers[axum::http::header::CONTENT_TYPE],
                "text/plain; charset=utf-8"
            );
            assert!(body == salsa_notices::text(name).unwrap(), "{name} differs");
        }
        for uri in [
            "/licences/secret",
            "/licences/LICENSE.gz",
            "/licences/..%2FNOTICE",
        ] {
            let (status, _, body) = get(&app, uri).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::NOT_FOUND, "no such file")
            );
        }
    }

    /// `/download/` serves `[client] downloads`' builds, byte for byte, as an
    /// attachment, and nothing else.
    #[tokio::test]
    async fn downloads_are_the_client_builds_alone() {
        let web = web_root();
        let downloads = tempfile::tempdir().unwrap();
        let build = vec![0x7fu8; 300 * 1024];
        std::fs::write(downloads.path().join("salsa-client-linux-aarch64"), &build).unwrap();
        std::fs::write(web.path().join("secret"), "no").unwrap();
        let none = app(web.path()).await;
        let (status, _, body) = get(&none, "/download/salsa-client-linux-aarch64").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::NOT_FOUND, "this server offers no downloads")
        );
        let mut state = dev_state(web.path()).await;
        let mut config = (*state.config).clone();
        config.targets.client_downloads = Some(downloads.path().to_path_buf());
        state.config = std::sync::Arc::new(config);
        let app = router(state);
        let response = app
            .clone()
            .oneshot(
                Request::get("/download/salsa-client-linux-aarch64")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[axum::http::header::CONTENT_DISPOSITION],
            "attachment; filename=\"salsa-client-linux-aarch64\""
        );
        assert_eq!(
            response.headers()[axum::http::header::CONTENT_TYPE],
            "application/octet-stream"
        );
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert!(body == build, "the download isn't the build");
        for uri in [
            "/download/salsa-client-linux-x86_64",
            "/download/salsa-client-..%2F..%2Fsecret",
            "/download/secret",
        ] {
            let (status, _, body) = get(&app, uri).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::NOT_FOUND, "no such download"),
                "{uri}"
            );
        }
    }

    /// A `--web-root` without the app (the tests that want it add `app/`), but with what an
    /// older build left: the old page's `index.html` and `assets/`, which nothing serves.
    fn web_root() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            "<div data-testid=\"app\"></div>",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/app.js"), "export {};").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "no").unwrap();
        std::fs::create_dir(dir.path().join("mcp-app")).unwrap();
        std::fs::write(
            dir.path().join("mcp-app/live-view.html"),
            "<!doctype html><title>live view</title>",
        )
        .unwrap();
        dir
    }

    /// The iframe page: `app/frame.html`, whose policy is every
    /// page's but for `frame-ancestors`, the origins `[embed]` lists, or `'none'` without it;
    /// every other page keeps `'none'`. A client without the file is 404.
    #[tokio::test]
    async fn the_frame_page_may_be_framed_by_the_listed_origins_alone() {
        let root = web_root();
        std::fs::create_dir_all(root.path().join("app/assets")).unwrap();
        std::fs::write(root.path().join("app/frame.html"), "<title>frame</title>").unwrap();
        std::fs::write(root.path().join("app/index.html"), "<title>app</title>").unwrap();
        std::fs::write(root.path().join("app/assets/app.js"), "export {};").unwrap();
        let mut state = dev_state(root.path()).await;
        let (status, headers, body) = get(&router(state.clone()), "/embed/frame").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::OK, "<title>frame</title>")
        );
        assert_secure(&headers, "/embed/frame");
        let mut config = (*state.config).clone();
        config.targets.embed = Some(crate::config::Embed {
            origins: vec![
                "https://portal.example".into(),
                "http://localhost:8453".into(),
            ],
            principals: vec!["dev".into()],
        });
        state.config = std::sync::Arc::new(config);
        let app = router(state);
        let (status, headers, _) = get(&app, "/embed/frame").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers[CONTENT_SECURITY_POLICY],
            CSP.replace(
                "frame-ancestors 'none'",
                "frame-ancestors https://portal.example http://localhost:8453"
            )
            .as_str()
        );
        assert_eq!(headers[CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(headers[CACHE_CONTROL], "no-cache");
        // The rest of the site isn't framed by them.
        for uri in ["/", "/app/", "/app/assets/app.js", "/healthz"] {
            let (_, headers, _) = get(&app, uri).await;
            assert_eq!(headers[CONTENT_SECURITY_POLICY], CSP, "{uri}");
        }
        // Without the file (a client that predates it), 404.
        std::fs::remove_file(root.path().join("app/frame.html")).unwrap();
        let (status, _, _) = get(&app, "/embed/frame").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // The built-in client's.
        const BUILT_IN: &[(&str, &[u8])] = &[("app/frame.html", b"f"), ("app/index.html", b"i")];
        let (app, _dir) = built_in_app(BUILT_IN).await;
        let (status, headers, body) = get(&app, "/embed/frame").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "f"));
        assert_secure(&headers, "/embed/frame");
    }

    /// The app's manifest and its icons: `app/manifest.webmanifest` and
    /// `app/icons/NAME`, with their types, fetched again each time, from `--web-root` and from the
    /// built-in client. An icon's name is a plain file name: nothing outside `app/icons/` answers.
    #[tokio::test]
    async fn the_manifest_and_its_icons_are_served() {
        let root = web_root();
        std::fs::create_dir_all(root.path().join("app/icons")).unwrap();
        std::fs::write(root.path().join("app/index.html"), "<title>app</title>").unwrap();
        std::fs::write(root.path().join("app/manifest.webmanifest"), "{}").unwrap();
        std::fs::write(root.path().join("app/icons/icon-192.png"), "png").unwrap();
        let app = app(root.path()).await;
        for (uri, body, kind) in [
            (
                "/app/manifest.webmanifest",
                "{}",
                "application/manifest+json",
            ),
            ("/app/icons/icon-192.png", "png", "image/png"),
        ] {
            let (status, headers, got) = get(&app, uri).await;
            assert_eq!((status, got.as_str()), (StatusCode::OK, body), "{uri}");
            assert_eq!(headers[CONTENT_TYPE], kind, "{uri}");
            assert_eq!(headers[CACHE_CONTROL], "no-cache", "{uri}");
            assert_secure(&headers, uri);
        }
        for uri in [
            "/app/icons/missing.png",
            "/app/icons/..%2Findex.html",
            "/app/icons/%2e%2e",
            "/app/icons/.hidden",
            "/app/icons/",
            "/app/icons/a/b.png",
        ] {
            let (status, _, _) = get(&app, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        // The built-in client's; one without them (a client that predates them) is 404.
        // (Sorted by path, as `salsa_web::FILES` is.)
        const BUILT_IN: &[(&str, &[u8])] = &[
            ("app/icons/icon-512.png", b"p"),
            ("app/index.html", b"i"),
            ("app/manifest.webmanifest", b"m"),
        ];
        let (app, _dir) = built_in_app(BUILT_IN).await;
        for (uri, body) in [
            ("/app/manifest.webmanifest", "m"),
            ("/app/icons/icon-512.png", "p"),
        ] {
            let (status, headers, got) = get(&app, uri).await;
            assert_eq!((status, got.as_str()), (StatusCode::OK, body), "{uri}");
            assert_secure(&headers, uri);
        }
        let (status, _, _) = get(&app, "/app/icons/icon-192.png").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (app, _dir) = built_in_app(&[("app/index.html", b"i")]).await;
        let (status, _, _) = get(&app, "/app/manifest.webmanifest").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn version_says_which_build_serves() {
        let root = web_root();
        let (_, headers, body) = get(&app(root.path()).await, "/version").await;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"version": env!("CARGO_PKG_VERSION"), "commit": null})
        );
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        let mut state = dev_state(root.path()).await;
        let mut config = (*state.config).clone();
        config.commit = Some("0123456789abcdef0123456789abcdef01234567".to_owned());
        state.config = std::sync::Arc::new(config);
        let (status, headers, body) = get(&router(state), "/version").await;
        assert_eq!(status, StatusCode::OK);
        assert_secure(&headers, "/version");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["commit"],
            "0123456789abcdef0123456789abcdef01234567"
        );
    }

    #[tokio::test]
    async fn routes_and_security_headers() {
        let root = web_root();
        std::fs::create_dir_all(root.path().join("app/assets")).unwrap();
        std::fs::write(root.path().join("app/index.html"), "<title>app</title>").unwrap();
        std::fs::write(root.path().join("app/assets/app.js"), "export {};").unwrap();
        let app = app(root.path()).await;
        for (uri, status) in [
            ("/", StatusCode::SEE_OTHER),
            ("/app/", StatusCode::OK),
            ("/app/assets/app.js", StatusCode::OK),
            ("/healthz", StatusCode::OK),
            ("/api/v1/targets", StatusCode::OK),
            ("/api/nothing", StatusCode::NOT_FOUND),
            ("/app/assets/missing.js", StatusCode::NOT_FOUND),
            ("/app/assets/", StatusCode::NOT_FOUND),
            ("/app/assets/../../secret.txt", StatusCode::NOT_FOUND),
            // The old page's files, left in the root by an older build, aren't served.
            ("/assets/app.js", StatusCode::NOT_FOUND),
            ("/assets/", StatusCode::NOT_FOUND),
            ("/assets/../secret.txt", StatusCode::NOT_FOUND),
            ("/secret.txt", StatusCode::NOT_FOUND),
            ("/index.html", StatusCode::NOT_FOUND),
            ("/no-such-page", StatusCode::NOT_FOUND),
            // The live view's HTML is a resource of /mcp's, never a page.
            ("/mcp-app/live-view.html", StatusCode::NOT_FOUND),
        ] {
            let (got, headers, _) = get(&app, uri).await;
            assert_eq!(got, status, "{uri}");
            assert_secure(&headers, uri);
        }
        let (_, headers, body) = get(&app, "/healthz").await;
        assert_eq!(body, "ok");
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/plain")
        );
        let (_, headers, _) = get(&app, "/app/assets/app.js").await;
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .contains("javascript")
        );
        // --web-root's files are cached as the built-in client's are, and
        // a 404 isn't, nor the root's redirect.
        assert_eq!(headers[CACHE_CONTROL], CACHE_ASSET);
        let (_, headers, _) = get(&app, "/app/").await;
        assert_eq!(headers[CACHE_CONTROL], "no-cache");
        let (_, headers, _) = get(&app, "/app/assets/missing.js").await;
        assert!(headers.get(CACHE_CONTROL).is_none());
        let (_, headers, _) = get(&app, "/").await;
        assert_eq!(headers["location"], "/app/");
        assert!(headers.get(CACHE_CONTROL).is_none());
    }

    /// The built-in client's table, as `salsa_web::FILES` has it: sorted by path.
    const TABLE: &[(&str, &[u8])] = &[
        ("app/assets/app-1.css", b"body{}"),
        ("app/assets/app-1.js", b"export {};"),
        ("app/assets/empty-2.js", b""),
        ("app/assets/noext", b"raw"),
        ("app/assets/vt-3.wasm", b"\0asm\x01\0\0\0"),
        ("app/index.html", b"<div data-testid=\"app\">built in</div>"),
        // What an older build had: the old page, which nothing serves.
        ("assets/app-1.js", b"export {};"),
        ("index.html", b"<div data-testid=\"app\">the old page</div>"),
        ("other.txt", b"not served"),
    ];

    async fn built_in_app(
        files: &'static [(&'static str, &'static [u8])],
    ) -> (Router, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let config = EdgeConfig {
            web_files: crate::WebFiles(files),
            web_root: None,
            state_dir: dir.path().join("state"),
            dev: true,
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        (router(crate::test_state(config, supervisor).await), dir)
    }

    fn assert_secure(headers: &HeaderMap, uri: &str) {
        assert_eq!(headers[CONTENT_SECURITY_POLICY], CSP, "{uri}");
        assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff", "{uri}");
        assert_eq!(headers[REFERRER_POLICY], "no-referrer", "{uri}");
        assert_eq!(headers[COOP], "same-origin", "{uri}");
        assert_eq!(headers[COEP], "require-corp", "{uri}");
    }

    /// A browser that takes zstd gets the built-in client's text and WebAssembly as zstd, once
    /// they are compressed ([`crate::web_pack`]); any other, and any other file, gets it as it
    /// is.
    #[tokio::test]
    async fn the_built_in_web_client_goes_as_zstd_to_a_browser_that_takes_it() {
        static SCRIPT: [u8; 20_000] = [b'x'; 20_000];
        static PAGE: [u8; 4_000] = [b' '; 4_000];
        static FILES: &[(&str, &[u8])] = &[
            ("app/assets/app-1.js", &SCRIPT),
            ("app/assets/small-2.js", b"export {};"),
            ("app/icons/icon.png", &SCRIPT),
            ("app/index.html", &PAGE),
        ];
        let dir = tempfile::tempdir().unwrap();
        let config = EdgeConfig {
            web_files: crate::WebFiles(FILES),
            web_root: None,
            state_dir: dir.path().join("state"),
            dev: true,
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let state = crate::test_state(config, supervisor).await;
        // The edge compresses them on a thread of its own as it starts: here, now.
        state.web_packed.fill();
        let app = router(state);
        let fetch = |method: &'static str, uri: &'static str, accept: Option<&'static str>| {
            let app = app.clone();
            async move {
                let mut request = Request::builder().method(method).uri(uri);
                if let Some(accept) = accept {
                    request = request.header("accept-encoding", accept);
                }
                let response = app
                    .oneshot(request.body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{uri}");
                let headers = response.headers().clone();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (headers, body)
            }
        };
        const CHROME: Option<&str> = Some("gzip, deflate, br, zstd");
        for (uri, bytes, kind, cache) in [
            (
                "/app/assets/app-1.js",
                &SCRIPT[..],
                "text/javascript; charset=utf-8",
                CACHE_ASSET,
            ),
            ("/app/", &PAGE[..], "text/html; charset=utf-8", "no-cache"),
            (
                "/app/targets/dev-ssh",
                &PAGE[..],
                "text/html; charset=utf-8",
                "no-cache",
            ),
        ] {
            let (headers, body) = fetch("GET", uri, CHROME).await;
            assert_eq!(headers[CONTENT_ENCODING], "zstd", "{uri}");
            assert_eq!(headers[VARY], "accept-encoding", "{uri}");
            assert_eq!(headers[CONTENT_TYPE], kind, "{uri}");
            assert_eq!(headers[CACHE_CONTROL], cache, "{uri}");
            assert_secure(&headers, uri);
            assert!(body.len() < bytes.len() / 10, "{uri}: {}", body.len());
            assert_eq!(
                zstd::bulk::decompress(&body, bytes.len()).unwrap(),
                bytes,
                "{uri}"
            );
            // HEAD: the compressed length.
            let (head, none) = fetch("HEAD", uri, CHROME).await;
            assert_eq!(head[CONTENT_ENCODING], "zstd", "HEAD {uri}");
            assert_eq!(
                head[axum::http::header::CONTENT_LENGTH],
                body.len().to_string().as_str(),
                "HEAD {uri}"
            );
            assert!(none.is_empty(), "HEAD {uri}");
            // A browser that doesn't take zstd, or refuses it: the file as it is, and the
            // answer still says what it depends on.
            for accept in [None, Some("gzip, deflate, br"), Some("gzip, zstd;q=0")] {
                let (headers, body) = fetch("GET", uri, accept).await;
                assert!(headers.get(CONTENT_ENCODING).is_none(), "{uri} {accept:?}");
                assert_eq!(headers[VARY], "accept-encoding", "{uri} {accept:?}");
                assert_eq!(headers[CACHE_CONTROL], cache, "{uri} {accept:?}");
                assert_eq!(&body[..], bytes, "{uri} {accept:?}");
            }
        }
        // A file that compression gains nothing for goes as it is; one of a kind that is
        // never compressed doesn't depend on what the browser takes.
        let (headers, body) = fetch("GET", "/app/assets/small-2.js", CHROME).await;
        assert!(headers.get(CONTENT_ENCODING).is_none());
        assert_eq!(headers[VARY], "accept-encoding");
        assert_eq!(&body[..], b"export {};");
        let (headers, body) = fetch("GET", "/app/icons/icon.png", CHROME).await;
        assert!(headers.get(CONTENT_ENCODING).is_none());
        assert!(headers.get(VARY).is_none());
        assert_eq!(&body[..], &SCRIPT[..]);
    }

    #[tokio::test]
    async fn the_built_in_web_client_is_served_exactly() {
        let (app, _dir) = built_in_app(TABLE).await;
        for (uri, file, kind, cache) in [
            (
                "/app/",
                "app/index.html",
                "text/html; charset=utf-8",
                "no-cache",
            ),
            (
                "/app/assets/app-1.js",
                "app/assets/app-1.js",
                "text/javascript; charset=utf-8",
                CACHE_ASSET,
            ),
            (
                "/app/assets/app-1.css",
                "app/assets/app-1.css",
                "text/css; charset=utf-8",
                CACHE_ASSET,
            ),
            (
                "/app/assets/vt-3.wasm",
                "app/assets/vt-3.wasm",
                "application/wasm",
                CACHE_ASSET,
            ),
            (
                "/app/assets/noext",
                "app/assets/noext",
                "application/octet-stream",
                CACHE_ASSET,
            ),
            (
                "/app/assets/empty-2.js",
                "app/assets/empty-2.js",
                "text/javascript; charset=utf-8",
                CACHE_ASSET,
            ),
        ] {
            let bytes = TABLE.iter().find(|(p, _)| *p == file).unwrap().1;
            let response = app
                .clone()
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let headers = response.headers().clone();
            assert_eq!(headers[CONTENT_TYPE], kind, "{uri}");
            assert_eq!(headers[CACHE_CONTROL], cache, "{uri}");
            assert_secure(&headers, uri);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&body[..], bytes, "{uri}");
            // HEAD: the length, and no body.
            let response = app
                .clone()
                .oneshot(Request::head(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "HEAD {uri}");
            assert_eq!(
                response.headers()[axum::http::header::CONTENT_LENGTH],
                bytes.len().to_string().as_str(),
                "HEAD {uri}"
            );
            assert_eq!(response.headers()[CACHE_CONTROL], cache, "HEAD {uri}");
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert!(body.is_empty(), "HEAD {uri}");
        }
        // Nothing else of the table (the old page's files neither), and no path out of it.
        for uri in [
            "/index.html",
            "/other.txt",
            "/assets/",
            "/assets/app-1.js",
            "/app/assets/",
            "/app/assets/missing.js",
            "/app/assets/../index.html",
            "/app/assets/%2e%2e/index.html",
            "/app/assets/..%2Findex.html",
            "/app/assets/../../index.html",
            "/app/assets/app-1.jsx",
            "/app/assets/assets/app-1.js",
            "/app/assets/app/assets/app-1.js",
        ] {
            let (status, headers, _) = get(&app, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert!(headers.get(CACHE_CONTROL).is_none(), "{uri}");
            assert_secure(&headers, uri);
        }
        // The root sends the browser to the app.
        let (status, headers, _) = get(&app, "/").await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers["location"], "/app/");
        assert_secure(&headers, "/");
        // A build without the web client, or with the old page alone: / is the 503, and no asset
        // is served.
        const OLD_PAGE: &[(&str, &[u8])] = &[
            ("assets/app-1.js", b"export {};"),
            ("index.html", b"<div data-testid=\"app\">the old page</div>"),
        ];
        for files in [&[][..], OLD_PAGE] {
            let (app, _dir) = built_in_app(files).await;
            let (status, headers, body) = get(&app, "/").await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(headers[CONTENT_TYPE], "text/plain; charset=utf-8");
            assert_eq!(
                body,
                "This salsa was built without its web client: build it with just release, or \
                 serve one with --web-root."
            );
            assert_secure(&headers, "/");
            for uri in ["/assets/app-1.js", "/app/assets/x.js"] {
                let (status, _, _) = get(&app, uri).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            }
        }
        // A --web-root with the old page's build alone: the 503 says so, rather than a 303 to an
        // /app/ that is 404. The directory is read at each request, so a build
        // into it is served without a restart.
        let root = web_root();
        let rooted = router(dev_state(root.path()).await);
        let (status, headers, body) = get(&rooted, "/?join=s-1").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(headers[CONTENT_TYPE], "text/plain; charset=utf-8");
        assert_eq!(
            body,
            "The --web-root directory has no build of the app (app/index.html): build the web \
             client into it with just web-build."
        );
        assert_secure(&headers, "/");
        std::fs::create_dir(root.path().join("app")).unwrap();
        let (status, _, _) = get(&rooted, "/").await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "a directory app/ alone"
        );
        std::fs::create_dir(root.path().join("app/index.html")).unwrap();
        let (status, _, _) = get(&rooted, "/").await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "app/index.html a directory"
        );
        std::fs::remove_dir(root.path().join("app/index.html")).unwrap();
        std::fs::write(root.path().join("app/index.html"), "<title>app</title>").unwrap();
        let (status, headers, _) = get(&rooted, "/?join=s-1").await;
        assert_eq!(status, StatusCode::SEE_OTHER);
        assert_eq!(headers["location"], "/app/sessions/s-1?kind=terminal");
    }

    /// The root opens the app, and each link the old page gave out opens the
    /// app's view of the same thing, from the built-in client and from `--web-root`.
    #[tokio::test]
    async fn the_root_opens_the_app_and_the_old_page_s_links_its_views() {
        let root = web_root();
        std::fs::create_dir(root.path().join("app")).unwrap();
        std::fs::write(root.path().join("app/index.html"), "<title>app</title>").unwrap();
        let (built_in, _dir) = built_in_app(TABLE).await;
        for app in [built_in, app(root.path()).await] {
            for (uri, location) in [
                ("/", "/app/"),
                // The page's own parameters go with the link, to the view or to the app's root.
                ("/?transport=wss", "/app/?transport=wss"),
                (
                    "/?egress=stills&transport=webtransport&keyboard=physical",
                    "/app/?transport=webtransport&egress=stills",
                ),
                ("/?transport=&dev_latency_ms=40", "/app/?dev_latency_ms=40"),
                (
                    "/?join=s-1&egress=stills",
                    "/app/sessions/s-1?kind=terminal&egress=stills",
                ),
                (
                    "/?confirm=ap-1&transport=wss",
                    "/app/confirmations/ap-1?transport=wss",
                ),
                (
                    "/?login_error=x&egress=a%26b",
                    "/app/sign-in?login_error=x&egress=a%26b",
                ),
                ("/?consent=AbC_-0123456789", "/app/consent/AbC_-0123456789"),
                (
                    "/?confirm=ap-0123456789abcdef01234567",
                    "/app/confirmations/ap-0123456789abcdef01234567",
                ),
                (
                    "/?join=s-0123456789abcdef01234567",
                    "/app/sessions/s-0123456789abcdef01234567?kind=terminal",
                ),
                (
                    "/?play=s-0123456789abcdef01234567&kind=desktop",
                    "/app/recordings/s-0123456789abcdef01234567",
                ),
                (
                    "/?login_error=login_expired",
                    "/app/sign-in?login_error=login_expired",
                ),
                // The first the query has, of those with a value.
                ("/?confirm=&consent=c1&join=s-1", "/app/consent/c1"),
                ("/?join=s-1&confirm=ap-1", "/app/confirmations/ap-1"),
                ("/?play=&login_error=x", "/app/sign-in?login_error=x"),
                // A value is one path segment, or one query value, whatever it holds.
                (
                    "/?confirm=a%2Fb%20c%3F%23",
                    "/app/confirmations/a%2Fb%20c%3F%23",
                ),
                ("/?consent=..", "/app/consent/.."),
                (
                    "/?join=%2F%2Fevil.example",
                    "/app/sessions/%2F%2Fevil.example?kind=terminal",
                ),
                (
                    "/?login_error=a%26return_to%3D%2F%2Fevil",
                    "/app/sign-in?login_error=a%26return_to%3D%2F%2Fevil",
                ),
            ] {
                let (status, headers, _) = get(&app, uri).await;
                assert_eq!(status, StatusCode::SEE_OTHER, "{uri}");
                assert_eq!(headers["location"], location, "{uri}");
                assert_secure(&headers, uri);
            }
        }
        // A join link names its session's kind: a running desktop's is `desktop`; once it ends,
        // `terminal` (the app says the session is gone).
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("app")).unwrap();
        std::fs::write(dir.path().join("app/index.html"), "<title>app</title>").unwrap();
        let state = dev_state(dir.path()).await;
        let (mut hub, rx) = crate::hub::Hub::played("dev", false);
        std::sync::Arc::get_mut(&mut hub.info).unwrap().desktop = true;
        let (terminal, terminal_rx) = crate::hub::Hub::played("dev", false);
        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.insert("s-desk".to_owned(), hub);
            sessions.insert("s-term".to_owned(), terminal);
        }
        // An agent's session is joined by its watch id, as the old page's Watch links had it: a
        // desktop's handle, and `HANDLE/JOB` for a tty job of an ssh session (a terminal, as is
        // anything else that names no desktop).
        let (desk, _played) = state.agents.insert_desk("o", "", "dev-vnc", false);
        let (ssh, _closed) = state.agents.insert_for_test("o", "dev-ssh");
        let watches = [
            (
                format!("/?join={}", desk.handle),
                format!("/app/sessions/{}?kind=desktop", desk.handle),
            ),
            (
                format!("/?join={}%2Fj-1", ssh.handle),
                format!("/app/sessions/{}%2Fj-1?kind=terminal", ssh.handle),
            ),
            (
                format!("/?join={}", ssh.handle),
                format!("/app/sessions/{}?kind=terminal", ssh.handle),
            ),
            (
                format!("/?join={}%2Fj-1", desk.handle),
                format!("/app/sessions/{}%2Fj-1?kind=terminal", desk.handle),
            ),
        ];
        let app = router(state);
        for (uri, location) in [
            ("/?join=s-desk", "/app/sessions/s-desk?kind=desktop"),
            ("/?join=s-term", "/app/sessions/s-term?kind=terminal"),
        ]
        .map(|(uri, location)| (uri.to_owned(), location.to_owned()))
        .into_iter()
        .chain(watches)
        {
            let (_, headers, _) = get(&app, &uri).await;
            assert_eq!(headers["location"], location.as_str(), "{uri}");
        }
        drop((rx, terminal_rx));
        let (_, headers, _) = get(&app, "/?join=s-desk").await;
        assert_eq!(headers["location"], "/app/sessions/s-desk?kind=terminal");
    }

    #[test]
    fn built_in_types_follow_the_extension() {
        for (path, kind) in [
            ("index.html", "text/html; charset=utf-8"),
            ("assets/a.mjs", "text/javascript; charset=utf-8"),
            ("assets/a.json", "application/json"),
            ("assets/a.js.map", "application/json"),
            ("assets/a.svg", "image/svg+xml"),
            ("assets/a.png", "image/png"),
            ("assets/a.ico", "image/x-icon"),
            ("assets/a.woff2", "font/woff2"),
            ("assets/a.txt", "text/plain; charset=utf-8"),
            ("assets/a.JS", "application/octet-stream"),
            ("assets/.hidden", "application/octet-stream"),
            ("assets/v1.2/noext", "application/octet-stream"),
        ] {
            assert_eq!(content_type(path), kind, "{path}");
        }
    }

    /// A person sees a target's name, kind and host, and nothing else of it:
    /// not its user, its key or its host key's pin.
    #[tokio::test]
    async fn targets_expose_only_names_kinds_and_hosts() {
        let root = web_root();
        let (status, headers, body) = get(&app(root.path()).await, "/api/v1/targets").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        assert_eq!(headers[CONTENT_SECURITY_POLICY], CSP);
        assert_eq!(
            body,
            r#"{"items":[{"name":"dev-ssh","kind":"ssh","host":"10.9.8.7","group":null}],"next_cursor":null}"#
        );
        for secret in ["alice", "/secret/key", "SHA256"] {
            assert!(!body.contains(secret), "{secret}");
        }
    }

    #[tokio::test]
    async fn swp_without_an_upgrade_is_refused_with_headers() {
        let root = web_root();
        let (status, headers, _) = get(&app(root.path()).await, "/swp").await;
        assert!(status.is_client_error(), "{status}");
        assert_eq!(headers[CONTENT_SECURITY_POLICY], CSP);
    }

    #[test]
    fn origin_rules() {
        let headers = |origin: Option<&str>| {
            let mut h = HeaderMap::new();
            h.insert(HOST, HeaderValue::from_static("127.0.0.1:8443"));
            if let Some(o) = origin {
                h.insert(ORIGIN, HeaderValue::from_str(o).unwrap());
            }
            h
        };
        let same_origin = |h: &HeaderMap| same_origin_as("https", h);
        assert!(same_origin(&headers(None)));
        assert!(same_origin(&headers(Some("https://127.0.0.1:8443"))));
        assert!(!same_origin(&headers(Some("https://evil.example"))));
        assert!(!same_origin(&headers(Some("http://127.0.0.1:8443"))));
        assert!(!same_origin(&headers(Some("null"))));
        // A plain-HTTP loopback edge (the quick start): its own http origin, and no other.
        let plain = |h: &HeaderMap| same_origin_as("http", h);
        assert!(plain(&headers(None)));
        assert!(plain(&headers(Some("http://127.0.0.1:8443"))));
        assert!(!plain(&headers(Some("https://127.0.0.1:8443"))));
        assert!(!plain(&headers(Some("http://evil.example"))));
        assert!(!plain(&headers(Some("httpx://127.0.0.1:8443"))));
    }

    const PUBLIC: &str = "https://localhost:8444";

    /// A login-mode state, with an empty store, and its state directory's holder.
    async fn login_state() -> (AppState, tempfile::TempDir) {
        login_state_with("/nonexistent".into()).await
    }

    /// [`login_state`], whose supervisor starts `program` for every process.
    async fn login_state_with(program: std::path::PathBuf) -> (AppState, tempfile::TempDir) {
        let root = web_root();
        let settings = salsa_control::oidc::Settings {
            issuer: "https://127.0.0.1:9/dex".into(),
            client_id: "salsa".into(),
            client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
            scopes: vec!["openid".into()],
            extra_roots: Vec::new(),
        };
        let config = EdgeConfig {
            web_root: Some(root.path().to_path_buf()),
            state_dir: root.path().join("state"),
            public_url: Some(PUBLIC.into()),
            targets: crate::config::Config {
                oidc: Some(crate::config::Oidc(std::sync::Arc::new(settings))),
                ..crate::config::Config::default()
            },
            dev: false,
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process(program).await;
        (crate::test_state(config, supervisor).await, root)
    }

    /// A session for the user of subject `sub` (made at the first call), made by `method`
    /// `age` seconds ago: its token, and the user's id.
    async fn session_for(
        state: &AppState,
        sub: &str,
        method: salsa_control::sessions::Method,
        age: i64,
    ) -> (String, String) {
        let sub = sub.to_owned();
        state
            .db
            .run(move |s| {
                let user = s.upsert_user(
                    &salsa_control::users::Identity {
                        issuer: "https://127.0.0.1:9/dex".into(),
                        subject: sub.clone(),
                        email: Some(format!("{sub}@example.test")),
                        email_verified: true,
                        name: None,
                    },
                    salsa_control::store::now(),
                )?;
                let token =
                    s.create_session(&user, method, 3600, salsa_control::store::now() - age)?;
                Ok((token.expose().to_owned(), user))
            })
            .await
            .unwrap()
    }

    /// A complete recording of `id` owned by `principal`, started at `started_at`, sealed under a
    /// data key from the state's keys service, in the state's spool.
    async fn recording(state: &AppState, id: &str, principal: &str, started_at: &str) {
        let output = format!("OUTPUT-OF-{id}\r\n");
        let records = [(1000, salsa_rec::kind::OUTPUT, output.into_bytes())];
        recording_of(
            state, id, principal, started_at, "terminal", "dev-ssh", &records,
        )
        .await;
    }

    /// A complete recording of `id`, of `kind` on `target`, with `records` then its end.
    pub(crate) async fn recording_of(
        state: &AppState,
        id: &str,
        principal: &str,
        started_at: &str,
        kind: &str,
        target: &str,
        records: &[(u64, u8, Vec<u8>)],
    ) {
        let (key, kek, wrapped) = state.keys.new_recording_key(id).await.unwrap();
        let header = salsa_rec::Header {
            recording: id.into(),
            kind: kind.into(),
            target: target.into(),
            ssh_user: "u".into(),
            principal: principal.into(),
            user: None,
            started_at: started_at.into(),
            cols: if kind == "desktop" { 0 } else { 80 },
            rows: if kind == "desktop" { 0 } else { 24 },
            mode: "best_effort".into(),
            input: false,
            freeze_after_s: 30,
            key: salsa_rec::HeaderKey {
                alg: "A256GCM".into(),
                kek,
                wrapped: salsa_rec::encode_wrapped(&wrapped),
            },
        };
        let mut file = header.to_bytes();
        let key = salsa_rec::DataKey::from_bytes(key.expose()).unwrap();
        let mut sealer = salsa_rec::Sealer::new(&key, salsa_rec::sha256(&file));
        let mut plain = Vec::new();
        for (t, k, payload) in records {
            salsa_rec::encode_record(&mut plain, *t, *k, payload);
        }
        salsa_rec::encode_record(
            &mut plain,
            2_500_000,
            salsa_rec::kind::EVENT,
            br#"{"event":"end","reason":"closed"}"#,
        );
        let meta = salsa_rec::SegmentMeta {
            t_first_us: records.iter().map(|r| r.0).min().unwrap_or(2_500_000),
            t_last_us: 2_500_000,
            records: records.len() as u32 + 1,
            last: true,
        };
        sealer.seal(&plain, meta, &mut file);
        let spool = crate::recording::spool_dir(&state.config.state_dir);
        std::fs::write(spool.join(format!("{id}.rec")), file).unwrap();
        // Its row in the recordings' index, as its end writes it.
        crate::recording::Index::of(state).index(id).await.unwrap();
    }

    fn rec_id(n: u32) -> String {
        format!("s-{n:024x}")
    }

    #[tokio::test]
    async fn recordings_api_follows_access_rules() {
        let (state, _root) = login_state().await;
        let oidc = salsa_control::sessions::Method::Oidc;
        let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
        let (bob, bob_id) = session_for(&state, "bob", oidc, 0).await;
        let (carol, _) = session_for(&state, "carol", oidc, 0).await;
        state
            .db
            .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
            .await
            .unwrap();
        let (a, b) = (rec_id(0xa), rec_id(0xb));
        recording(&state, &a, &alice_id, "2026-11-06T12:00:00Z").await;
        recording(&state, &b, &bob_id, "2026-11-06T12:00:01Z").await;
        let unknown = rec_id(0);
        let app = router(state.clone());
        let as_user = |token: &str| {
            vec![
                ("host".to_owned(), "localhost:8444".to_owned()),
                ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
                ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
            ]
        };
        let call = |headers: Vec<(String, String)>, uri: String| {
            let app = app.clone();
            async move {
                let h: Vec<(&str, &str)> = headers
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                send(&app, "GET", &uri, &h).await
            }
        };
        let ids = |body: &str| -> Vec<String> {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            v["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_owned())
                .collect()
        };

        // An owner: their own recording only; 403 for another's, an unknown id and a bad one.
        // (The old page's `/api/recordings` routes were these: the contract's `recording_list`
        // and `recording_cast` are what the page and the tools ask now.)
        let (status, body) = call(as_user(&alice), "/api/v1/recordings".into()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(ids(&body), [a.as_str()]);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        // A list's `Recording`, its members in the contract's order (`16.rec.api` holds it
        // too), its verification null.
        let keys: Vec<&str> = v["items"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "kind",
                "target",
                "principal",
                "who",
                "started_at",
                "duration_ms",
                "state",
                "bytes",
                "verification"
            ]
        );
        assert_eq!(v["items"][0]["who"], "alice@example.test");
        assert_eq!(v["items"][0]["state"], "complete");
        assert_eq!(v["items"][0]["duration_ms"], 2500);
        assert_eq!(v["items"][0]["verification"], serde_json::Value::Null);
        assert_eq!(v["next_cursor"], serde_json::Value::Null);
        let cast = |id: &str| format!("/api/v1/recordings/{id}/cast");
        let (status, body) = call(as_user(&alice), cast(&a)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.starts_with("{\"version\":2,"), "{body}");
        assert!(body.contains(&format!("OUTPUT-OF-{a}")), "{body}");
        for id in [b.clone(), unknown.clone(), "abc".into()] {
            let (status, body) = call(as_user(&alice), cast(&id)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{id}: {body}");
            assert!(problem(&body, "forbidden"), "{body}");
        }
        let (status, body) = call(as_user(&bob), cast(&a)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (_, body) = call(as_user(&bob), "/api/v1/recordings".into()).await;
        assert_eq!(ids(&body), [b.as_str()]);

        // An auditor: every recording, newest first, and 404 for what doesn't exist.
        let (status, body) = call(as_user(&carol), "/api/v1/recordings".into()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(ids(&body), [b.clone(), a.clone()]);
        for id in [&a, &b] {
            let (status, body) = call(as_user(&carol), cast(id)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        for id in [unknown.clone(), "abc".into()] {
            let (status, body) = call(as_user(&carol), cast(&id)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{id}: {body}");
            assert!(problem(&body, "not_found"), "{body}");
        }

        // A tampered recording: 409, and nothing of it is sent.
        let path = crate::recording::spool_dir(&state.config.state_dir).join(format!("{a}.rec"));
        let original = std::fs::read(&path).unwrap();
        let mut tampered = original.clone();
        let n = tampered.len();
        tampered[n - 20] ^= 1;
        std::fs::write(&path, &tampered).unwrap();
        let (status, body) = call(as_user(&carol), cast(&a)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["code"], "recording_invalid");
        assert_eq!(v["detail"], "segment 0: the seal doesn't open");
        std::fs::write(&path, &original).unwrap();

        // No session: 401.
        let (status, _) = call(
            vec![
                ("host".into(), "localhost:8444".into()),
                ("sec-fetch-site".into(), "same-origin".into()),
            ],
            "/api/v1/recordings".into(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // The list's order and its pages: the newest 100, then the rest after its cursor; and a
        // running session is live.
        for n in 1..=105u32 {
            let started = format!("2026-11-07T00:{:02}:{:02}Z", n / 60, n % 60);
            recording(&state, &rec_id(0x1000 + n), &alice_id, &started).await;
        }
        let live = rec_id(0x1000 + 105);
        state
            .sessions
            .lock()
            .unwrap()
            .insert(live.clone(), crate::hub::Hub::stand_in(&alice_id));
        let (_, body) = call(as_user(&alice), "/api/v1/recordings?limit=100".into()).await;
        let listed = ids(&body);
        let want: Vec<String> = (6..=105).rev().map(|n| rec_id(0x1000 + n)).collect();
        assert_eq!(listed, want);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["items"][0]["state"], "live");
        assert_eq!(v["items"][1]["state"], "complete");
        let cursor = v["next_cursor"].as_str().expect("a next page").to_owned();
        let (status, body) = call(
            as_user(&alice),
            format!("/api/v1/recordings?limit=100&cursor={cursor}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut want: Vec<String> = (1..=5).rev().map(|n| rec_id(0x1000 + n)).collect();
        want.push(a.clone());
        assert_eq!(ids(&body), want);

        // --dev: every recording, and 404 for an unknown one.
        let root = web_root();
        let dev = dev_state(root.path()).await;
        recording(&dev, &a, "dev", "2026-11-06T12:00:00Z").await;
        recording(&dev, &b, &bob_id, "2026-11-06T12:00:01Z").await;
        let app = router(dev);
        let (status, body) = send(&app, "GET", "/api/v1/recordings", &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(ids(&body), [b.clone(), a.clone()]);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["items"][1]["who"], "dev");
        let (status, _) = send(&app, "GET", &cast(&b), &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (status, body) = send(&app, "GET", &cast(&unknown), &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    /// Registers `id` as a live session of `owner` whose adapter answers history pieces: `More`
    /// until the last, then the lines `["L1", "L2"]`. Counts the pieces it was sent.
    fn live_history(
        state: &AppState,
        id: &str,
        owner: &str,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        answer_history(crate::hub::Hub::register_detached(
            &state.sessions,
            id,
            owner,
        ))
    }

    /// Plays the adapter of the hub whose commands `rx` receives, as [`live_history`]'s.
    pub(crate) fn answer_history(
        mut rx: tokio::sync::mpsc::Receiver<crate::hub::Cmd>,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        use salsa_ipc::{HistoryAnswer, ToAdapter};
        let pieces = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = pieces.clone();
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                if let crate::hub::Cmd::History {
                    message,
                    reply: Some(reply),
                } = cmd
                    && let ToAdapter::HistoryData { last, .. } = *message
                {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = reply.send(if last {
                        HistoryAnswer::Lines {
                            lines: vec![Some("L1".into()), Some("L2".into())],
                            complete: false,
                        }
                    } else {
                        HistoryAnswer::More
                    });
                }
            }
        });
        pieces
    }

    #[tokio::test]
    async fn history_lines_follow_access_rules() {
        let (state, _root) = login_state().await;
        let oidc = salsa_control::sessions::Method::Oidc;
        let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
        let (bob, bob_id) = session_for(&state, "bob", oidc, 0).await;
        let (carol, carol_id) = session_for(&state, "carol", oidc, 0).await;
        state
            .db
            .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
            .await
            .unwrap();
        // Alice's live session, her ended one, her agent session's, one that lost records, and
        // Bob's live one.
        let (live, ended, agent, lost, bobs) = (
            rec_id(0xa),
            rec_id(0xe),
            rec_id(0x6),
            rec_id(0x1),
            rec_id(0xb),
        );
        let t = "2026-11-06T12:00:00Z";
        recording(&state, &live, &alice_id, t).await;
        recording(&state, &ended, &alice_id, t).await;
        recording_of(&state, &agent, &alice_id, t, "agent", "dev-ssh", &[]).await;
        let records = [
            (1000, salsa_rec::kind::OUTPUT, b"1\r\n".to_vec()),
            (
                1001,
                salsa_rec::kind::LOST,
                br#"{"records":1,"bytes":20}"#.to_vec(),
            ),
            (1002, salsa_rec::kind::OUTPUT, b"3\r\n".to_vec()),
        ];
        recording_of(&state, &lost, &alice_id, t, "terminal", "dev-ssh", &records).await;
        recording(&state, &bobs, &bob_id, t).await;
        let pieces = live_history(&state, &live, &alice_id);
        live_history(&state, &lost, &alice_id);
        live_history(&state, &agent, &alice_id);
        live_history(&state, &bobs, &bob_id);
        let unknown = rec_id(0);
        let app = router(state.clone());
        let get = |token: Option<&str>, site: &str, uri: String| {
            let app = app.clone();
            let mut headers = vec![
                ("host".to_owned(), "localhost:8444".to_owned()),
                ("sec-fetch-site".to_owned(), site.to_owned()),
            ];
            if let Some(token) = token {
                headers.push(("cookie".into(), format!("__Host-salsa_session={token}")));
            }
            async move {
                let h: Vec<(&str, &str)> = headers
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                send(&app, "GET", &uri, &h).await
            }
        };
        // `recording_lines`, which the old page's `/api/recordings/{id}/lines` was.
        let lines = |id: &str, q: &str| format!("/api/v1/recordings/{id}/lines?{q}");
        let ok = "first=10&count=2";
        let code = |body: &str| -> String {
            serde_json::from_str::<serde_json::Value>(body).unwrap()["code"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };

        // 1. The query first: a bad one is 400 whatever the id.
        for (id, q) in [
            (bobs.as_str(), "first=x"),
            (bobs.as_str(), "count=0"),
            (unknown.as_str(), "first=x"),
            ("abc", "first=-1&count=1"),
        ] {
            for token in [&alice, &carol] {
                let (status, body) = get(Some(token), "same-origin", lines(id, q)).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{id} {q}: {body}");
                assert_eq!(code(&body), "invalid_request");
            }
        }
        // 2. Then access: a non-auditor gets 403 for any id that isn't theirs.
        for id in [&bobs, &unknown] {
            let (status, body) = get(Some(&alice), "same-origin", lines(id, ok)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{id}: {body}");
            assert_eq!(code(&body), "forbidden");
        }
        let (status, _) = get(Some(&alice), "same-origin", lines("abc", ok)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // 3. Then 404, for an auditor.
        for id in [unknown.as_str(), "abc"] {
            let (status, body) = get(Some(&carol), "same-origin", lines(id, ok)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{id}: {body}");
            assert_eq!(code(&body), "not_found");
        }
        // The query's every rule, on a recording the caller reads.
        for q in [
            "",
            "first=1",
            "count=1",
            "first=-1&count=1",
            "first=1.5&count=1",
            "first=9007199254740992&count=1",
            "first=0&count=0",
            "first=0&count=1001",
            "first=0&count=x",
        ] {
            let (status, body) = get(Some(&alice), "same-origin", lines(&live, q)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{q:?}: {body}");
            assert_eq!(code(&body), "invalid_request");
        }
        // 4. Then history_unavailable: an agent's recording, an ended session.
        let (status, body) = get(Some(&alice), "same-origin", lines(&agent, ok)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(code(&body), "history_unavailable");
        assert!(
            body.contains(&format!("recording {agent} is an agent session's")),
            "{body}"
        );
        let (status, body) = get(Some(&alice), "same-origin", lines(&ended, ok)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(
            body.contains(&format!("session {ended} has ended")),
            "{body}"
        );
        // 5. Then the recording itself: one that lost records can't be replayed past them.
        let (status, body) = get(Some(&alice), "same-origin", lines(&lost, ok)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(body.contains("the recording lost records"), "{body}");

        // The owner and the auditor get the lines; another user doesn't.
        let first = 9_007_199_254_740_991u64;
        for token in [&alice, &carol] {
            let q = format!("first={first}&count=1000");
            let (status, body) = get(Some(token), "same-origin", lines(&live, &q)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                v,
                serde_json::json!({"recording": live, "first": first, "count": 1000,
                    "lines": ["L1", "L2"], "complete": false})
            );
        }
        let (status, _) = get(Some(&bob), "same-origin", lines(&live, ok)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A cross-site request, and no session.
        let (status, _) = get(Some(&alice), "cross-site", lines(&live, ok)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = get(None, "same-origin", lines(&live, ok)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // A tampered recording shows nothing, and its adapter isn't asked.
        let path = crate::recording::spool_dir(&state.config.state_dir).join(format!("{live}.rec"));
        let original = std::fs::read(&path).unwrap();
        let mut tampered = original.clone();
        let n = tampered.len();
        tampered[n - 20] ^= 1;
        std::fs::write(&path, &tampered).unwrap();
        let asked = pieces.load(std::sync::atomic::Ordering::SeqCst);
        let (status, body) = get(Some(&carol), "same-origin", lines(&live, ok)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(code(&body), "recording_invalid");
        assert!(!body.contains("L1"), "{body}");
        assert_eq!(pieces.load(std::sync::atomic::Ordering::SeqCst), asked);
        std::fs::write(&path, &original).unwrap();

        // Each 200 is audited: recording.played, format lines, by who read them.
        let want = |actor: &str| {
            (
                actor.to_owned(),
                live.clone(),
                serde_json::json!({"format": "lines"}),
            )
        };
        let mut played = Vec::new();
        for _ in 0..200 {
            played = state
                .db
                .run(|s| s.audit_entries(0))
                .await
                .unwrap()
                .into_iter()
                .filter(|e| e.action == "recording.played")
                .map(|e| (e.actor, e.subject, e.detail))
                .collect::<Vec<_>>();
            if played.len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(played, [want(&alice_id), want(&carol_id)]);

        // --dev: every recording; 404 for an unknown one, after the query (400).
        let root = web_root();
        let dev = dev_state(root.path()).await;
        recording(&dev, &live, "dev", t).await;
        live_history(&dev, &live, "dev");
        let app = router(dev);
        let (status, body) = send(&app, "GET", &lines(&live, ok), &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = send(&app, "GET", &lines(&unknown, ok), &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let (status, body) = send(&app, "GET", &lines(&unknown, "first=x"), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    #[tokio::test]
    async fn playback_checks_the_anchors() {
        let (logs, _guard) = crate::testlog::Logs::capture();
        let root = web_root();
        let dev = dev_state(root.path()).await;
        let (a, c) = (rec_id(0xa), rec_id(0xc));
        recording(&dev, &a, "dev", "2026-11-06T12:00:00Z").await;
        let mut anchorer = crate::anchor::Anchorer::new(
            dev.anchors.clone(),
            &dev.config.state_dir,
            dev.keys.clone(),
            dev.db.clone(),
        )
        .unwrap();
        let line = anchorer.tick().await.expect("an anchor of the recording");
        assert_eq!(line.leaves.len(), 1);
        // One no anchor holds yet.
        recording(&dev, &c, "dev", "2026-11-06T12:00:01Z").await;
        let app = router(dev.clone());
        let cast = |id: String| {
            let app = app.clone();
            async move { send(&app, "GET", &format!("/api/v1/recordings/{id}/cast"), &[]).await }
        };

        // It matches its anchor, or no anchor holds it yet: it plays.
        for id in [&a, &c] {
            let (status, body) = cast(id.clone()).await;
            assert_eq!(status, StatusCode::OK, "{id}: {body}");
        }

        // Rewritten with the node's keys: the recording's own checks accept it, its anchor doesn't.
        let path = crate::recording::spool_dir(&dev.config.state_dir).join(format!("{a}.rec"));
        let original = std::fs::read(&path).unwrap();
        recording(&dev, &a, "dev", "2026-11-06T12:00:00Z").await;
        let (status, body) = cast(a.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["code"], "recording_invalid");
        assert_eq!(v["detail"], "segment 0 isn't the one anchor 1 holds");
        assert!(!body.contains("OUTPUT-OF"), "{body}");

        // Its anchored segment gone: cut at a segment boundary, which reads as
        // incomplete.
        let header_len = salsa_rec::anchor::Chain::open(&mut std::io::Cursor::new(&original), &a)
            .unwrap()
            .unwrap()
            .pos as usize;
        std::fs::write(&path, &original[..header_len]).unwrap();
        let (status, body) = cast(a.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            v["detail"],
            "the recording ends before segment 0, which anchor 1 holds"
        );
        let invalid = logs.lines("recording invalid");
        assert_eq!(invalid.len(), 2, "{invalid:?}");
        assert!(invalid.iter().all(|l| l.contains(&a)), "{invalid:?}");

        // Put back, it plays again: the check holds no state.
        std::fs::write(&path, &original).unwrap();
        let (status, body) = cast(a.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// The pages' policy lets them connect to the nodes' own URLs, over
    /// WebTransport and WSS, and nowhere else new; with none, it is every page's as before.
    #[tokio::test]
    async fn the_pages_policy_names_the_nodes_own_urls_and_nothing_else() {
        assert_eq!(csp(&[]), CSP);
        let urls = [
            "https://n1.salsa.example".to_owned(),
            "https://n2.salsa.example:8443".to_owned(),
        ];
        let policy = csp(&urls);
        assert_eq!(
            policy.replace(
                " https://n1.salsa.example wss://n1.salsa.example https://n2.salsa.example:8443 \
                 wss://n2.salsa.example:8443",
                ""
            ),
            CSP
        );
        assert!(
            policy.contains("connect-src 'self' https://n1.salsa.example wss://n1.salsa.example ")
        );
        // Every response's, as the beat set it.
        let web = web_root();
        let state = dev_state(web.path()).await;
        *state.csp.write().unwrap() = HeaderValue::from_str(&policy).unwrap();
        let app = router(state);
        for uri in ["/", "/app/", "/healthz"] {
            let (_, headers, _) = get(&app, uri).await;
            assert_eq!(headers[CONTENT_SECURITY_POLICY], policy.as_str(), "{uri}");
        }
    }

    /// At this node's own URL (`[node] url`), a session's connection alone, from a
    /// page of the instance's public origin whatever its `Sec-Fetch-Site`; any other route is 421,
    /// and another origin 403. (`--dev`'s rule is the handler's, which needs a real upgrade:
    /// `checks/sandbox/cluster_direct.py`.)
    #[tokio::test]
    async fn a_node_s_own_url_serves_a_session_s_connection_from_the_public_origin_alone() {
        const OWN: &str = "n2.salsa.example:8443";
        let with_url = |mut state: AppState| {
            let mut config = (*state.config).clone();
            config.targets.node.url = Some(format!("https://{OWN}"));
            state.config = std::sync::Arc::new(config);
            router(state)
        };
        let (state, _root) = login_state().await;
        let app = with_url(state);
        for host in [OWN, "N2.Salsa.Example:8443"] {
            for site in [
                None,
                Some("same-site"),
                Some("cross-site"),
                Some("same-origin"),
            ] {
                let mut h = vec![("host", host), ("origin", PUBLIC)];
                if let Some(site) = site {
                    h.push(("sec-fetch-site", site));
                }
                let (status, body) = send(&app, "GET", "/swp", &h).await;
                assert!(
                    ![
                        StatusCode::FORBIDDEN,
                        StatusCode::MISDIRECTED_REQUEST,
                        StatusCode::UNAUTHORIZED
                    ]
                    .contains(&status),
                    "{host} {site:?}: {status} {body}"
                );
            }
            for origin in [
                None,
                Some("https://evil.example"),
                Some("https://n2.salsa.example:8443"),
            ] {
                let mut h = vec![("host", host)];
                if let Some(origin) = origin {
                    h.push(("origin", origin));
                }
                let (status, _) = send(&app, "GET", "/swp", &h).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{host} {origin:?}");
            }
        }
        for uri in [
            "/",
            "/api/v1/me",
            "/swp/live",
            "/api/ticket",
            "/auth/oidc/start",
        ] {
            let h = [
                ("host", OWN),
                ("origin", PUBLIC),
                ("sec-fetch-site", "same-origin"),
            ];
            let (status, body) = send(&app, "GET", uri, &h).await;
            assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{uri}: {body}");
        }
        // Another node's URL is just another host.
        let h = [("host", "n3.salsa.example:8443"), ("origin", PUBLIC)];
        assert_eq!(
            send(&app, "GET", "/swp", &h).await.0,
            StatusCode::MISDIRECTED_REQUEST
        );
    }

    /// A login-mode router, with alice signed in through the store: the router, the state
    /// directory's holder, and her session token.
    async fn login_app() -> (Router, tempfile::TempDir, String) {
        let (state, root) = login_state().await;
        let (token, _) =
            session_for(&state, "alice", salsa_control::sessions::Method::Oidc, 0).await;
        (router(state), root, token)
    }

    /// A request to `app`: its status and body.
    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, String) {
        let body = if method == "POST" {
            Body::from("{\"op\":\"unshare\"}")
        } else {
            Body::empty()
        };
        send_body(app, method, uri, headers, body).await
    }

    /// A path with its parameters filled in.
    fn concrete(path: &str) -> String {
        path.replace("{id}", "s-000000000000000000000000")
            .replace("{*path}", "app.js")
            .replace("{*rest}", "sessions")
    }

    /// The methods to try a route with: ANY as POST.
    fn method_of(r: &Route) -> &'static str {
        match r.methods {
            Methods::Get => "GET",
            Methods::Post | Methods::Any => "POST",
        }
    }

    /// Whether a response came from the route's handler: neither the router's 404 for paths
    /// outside the table, nor a method router's 405.
    fn reached(status: StatusCode, body: &str) -> bool {
        status != StatusCode::METHOD_NOT_ALLOWED
            && !(status == StatusCode::NOT_FOUND && body == "not found")
    }

    /// Whether `body` is the contract's problem details for `code`, with a reason.
    fn problem(body: &str, code: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| {
            v["code"] == code
                && v["retryable"] == false
                && v["detail"].as_str().is_some_and(|m| !m.is_empty())
        })
    }

    fn envelope(body: &str, code: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| {
            v["error"]["code"] == code
                && v["error"]["retryable"] == false
                && v["error"]["message"]
                    .as_str()
                    .is_some_and(|m| !m.is_empty())
        })
    }

    /// The headers a token route takes: its body's type, MCP's Accept, and with `agent` its
    /// token and a proof for `method` at `host` and `uri`.
    fn token_headers(
        agent: Option<&crate::oauth::testing::TestAgent>,
        method: &str,
        host: &str,
        uri: &str,
    ) -> Vec<(&'static str, String)> {
        let mut h = vec![
            ("host", host.to_owned()),
            ("content-type", "application/json".to_owned()),
            ("accept", "application/json, text/event-stream".to_owned()),
        ];
        if let Some(agent) = agent {
            h.extend(agent.headers(method, host, uri));
        }
        h
    }

    /// `send` with owned header values.
    async fn send_owned(
        app: &Router,
        method: &str,
        uri: &str,
        headers: &[(&'static str, String)],
    ) -> (StatusCode, String) {
        let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        send(app, method, uri, &h).await
    }

    #[tokio::test]
    async fn every_route_denies_unauthenticated_access() {
        // Login mode: the router is the table's; each login route refuses a request without a
        // session (401 with the envelope), and reaches its handler with one.
        let (state, _root) = login_state().await;
        let (token, _) =
            session_for(&state, "alice", salsa_control::sessions::Method::Oidc, 0).await;
        // A service principal, for the token routes.
        let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
            &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
        )
        .unwrap()
        .jwk()
        .clone();
        let sp = state
            .db
            .run(move |s| Ok(s.add_principal("ci", &jwk, &[], 1)?))
            .await
            .unwrap();
        let agent = crate::oauth::testing::TestAgent::new(&state, &sp);
        let app = router(state);
        let cookie = format!("__Host-salsa_session={token}");
        let table = routes(false);
        let public: Vec<String> = table
            .iter()
            .filter(|r| r.access == Access::Public)
            .map(|r| format!("{} {}", r.methods.as_str(), r.path))
            .collect();
        assert_eq!(
            public,
            [
                // The root, which sends the browser to the app (the old page's
                // /assets/ went with it).
                "GET /",
                // The web application.
                "GET /app",
                "GET /app/",
                "GET /app/assets/{*path}",
                // The app's service worker.
                "GET /app/sw.js",
                // The app's manifest and its icons.
                "GET /app/manifest.webmanifest",
                "GET /app/icons/{file}",
                "GET /app/{*path}",
                // The iframe page.
                "GET /embed/frame",
                "GET /healthz",
                // A load balancer's readiness check.
                "GET /readyz",
                // Which build is serving.
                "GET /version",
                "POST /oauth/token",
                // The Teams bot's messaging endpoint.
                "POST /teams/messages",
                // Slack's and Discord's: each request signed.
                "POST /slack/events",
                "POST /discord/interactions",
                // The Salsa client: its code, then its token, is checked by
                // each handler; the download is public.
                "POST /client/enrol",
                "GET /client/link",
                "GET /client/stream/{id}",
                "GET /download/{file}",
                // Salsa's licence and its third-party notices.
                "GET /licences/{file}",
                // Another node's hello: its signature is checked.
                "POST /cluster/hello",
                // Who is attached, asked over a node's link.
                "POST /cluster/live",
                // A Salsa client's stream, asked over a node's link.
                "POST /cluster/client",
                // A recording's file and the anchor log, asked over a node's link.
                "POST /cluster/recording",
                // The sign-in methods and first run's setup.
                "GET /auth/methods",
                "POST /auth/setup/start",
                "POST /auth/setup/finish",
                // Invitations.
                "POST /auth/invite/start",
                "POST /auth/invite/finish",
                "GET /auth/oidc/start",
                "GET /auth/oidc/callback",
                // Guacamole's encrypted JSON: the blob is the credential.
                "POST /api/tokens",
                // Guacamole's addresses: the iframe page, and
                // the token's post.
                "GET /guacamole",
                "GET /guacamole/",
                "POST /guacamole/api/tokens",
                "GET /swp",
                // The iframe page's WebSocket.
                "GET /swp/embed",
                // A live view's WebSocket.
                "GET /swp/live",
                "POST /api/ticket",
                "POST /auth/passkey/start",
                "POST /auth/passkey/finish",
                // The MCP authorization server.
                "GET /.well-known/oauth-protected-resource/mcp",
                "GET /.well-known/oauth-authorization-server",
                "GET /oauth/authorize"
            ]
        );
        let token_routes: Vec<String> = table
            .iter()
            .filter(|r| r.access == Access::Token)
            .map(|r| format!("{} {}", r.methods.as_str(), r.path))
            .collect();
        assert_eq!(
            token_routes,
            [
                "ANY /api/v1",
                "ANY /api/v1/",
                "ANY /api/v1/{*rest}",
                "ANY /mcp"
            ]
        );
        assert!(
            table
                .iter()
                .all(|r| matches!(r.access, Access::Public | Access::Login | Access::Token))
        );
        let mut login = 0;
        for r in table.iter().filter(|r| r.access == Access::Login) {
            let (uri, method) = (concrete(r.path), method_of(r));
            let base = [
                ("host", "localhost:8444"),
                ("sec-fetch-site", "same-origin"),
                ("origin", PUBLIC),
            ];
            let (status, body) = send(&app, method, &uri, &base).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
            assert!(envelope(&body, "unauthenticated"), "{method} {uri}: {body}");
            // An unknown or malformed cookie is no session either.
            for bad in [
                "__Host-salsa_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "x=1",
            ] {
                let mut h = base.to_vec();
                h.push(("cookie", bad));
                let (status, _) = send(&app, method, &uri, &h).await;
                assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{method} {uri} with {bad}"
                );
            }
            if r.path != "/auth/logout" {
                let mut h = base.to_vec();
                h.push(("cookie", &cookie));
                let (status, body) = send(&app, method, &uri, &h).await;
                assert!(reached(status, &body), "{method} {uri}: {status} {body}");
                assert_ne!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
            }
            login += 1;
        }
        // The contract's operations that the old page's routes were deny the same, in the
        // contract's problem format: `me`, `target_list` and `launch_create` (its session, targets
        // and launch routes), the recordings' operations, a person's passkeys, apps,
        // connector tokens and authorization requests, the approvals (and
        // their screen), the person's agents' lists, kill and lift, and their
        // sessions and lease. With a session, each reaches its operation, which answers
        // for itself: a POST is refused for `send`'s body (a lift reads none), a `DELETE` with no
        // `If-Match` is 428, an unknown request, approval, agent or session is 404, and a
        // recording the user may not read is 403 to them.
        let rec = "s-000000000000000000000000";
        let request =
            "/api/v1/me/authorization-requests/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        for (method, uri, want) in [
            ("GET", "/api/v1/me/passkeys".to_owned(), StatusCode::OK),
            (
                "POST",
                "/api/v1/me/passkeys/registrations".to_owned(),
                StatusCode::OK,
            ),
            (
                "POST",
                "/api/v1/me/passkeys".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
            (
                "DELETE",
                "/api/v1/me/passkeys/pk-000000000000000000000000".to_owned(),
                StatusCode::PRECONDITION_REQUIRED,
            ),
            ("GET", request.to_owned(), StatusCode::NOT_FOUND),
            ("POST", request.to_owned(), StatusCode::BAD_REQUEST),
            ("GET", "/api/v1/me/apps".to_owned(), StatusCode::OK),
            (
                "DELETE",
                "/api/v1/me/apps/g-000000000000000000000000".to_owned(),
                StatusCode::PRECONDITION_REQUIRED,
            ),
            (
                "GET",
                "/api/v1/me/connector-tokens".to_owned(),
                StatusCode::OK,
            ),
            (
                "POST",
                "/api/v1/me/connector-tokens".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
            (
                "DELETE",
                "/api/v1/me/connector-tokens/ct-000000000000000000000000".to_owned(),
                StatusCode::PRECONDITION_REQUIRED,
            ),
            ("GET", "/api/v1/me".to_owned(), StatusCode::OK),
            ("GET", "/api/v1/targets".to_owned(), StatusCode::OK),
            (
                "POST",
                "/api/v1/launches".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
            ("GET", "/api/v1/recordings".to_owned(), StatusCode::OK),
            (
                "GET",
                format!("/api/v1/recordings/{rec}/cast"),
                StatusCode::FORBIDDEN,
            ),
            (
                "GET",
                format!("/api/v1/recordings/{rec}/records"),
                StatusCode::FORBIDDEN,
            ),
            (
                "GET",
                format!("/api/v1/recordings/{rec}/lines?first=0&count=1"),
                StatusCode::FORBIDDEN,
            ),
            ("GET", "/api/v1/me/approvals".to_owned(), StatusCode::OK),
            (
                "GET",
                "/api/v1/me/approvals/ap-000000000000000000000000".to_owned(),
                StatusCode::NOT_FOUND,
            ),
            (
                "POST",
                "/api/v1/me/approvals/ap-000000000000000000000000".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
            (
                "GET",
                "/api/v1/me/approvals/ap-000000000000000000000000/screen".to_owned(),
                StatusCode::NOT_FOUND,
            ),
            (
                "POST",
                "/api/v1/me/agents/sp-000000000000000000000000/kill".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
            (
                "POST",
                "/api/v1/me/agents/sp-000000000000000000000000/lift".to_owned(),
                StatusCode::NOT_FOUND,
            ),
            (
                "GET",
                "/api/v1/me/agent-sessions".to_owned(),
                StatusCode::OK,
            ),
            (
                "POST",
                "/api/v1/me/agent-sessions/sh-000000000000000000000000/lease".to_owned(),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let uri = uri.as_str();
            let base = [
                ("host", "localhost:8444"),
                ("sec-fetch-site", "same-origin"),
                ("origin", PUBLIC),
            ];
            let (status, body) = send(&app, method, uri, &base).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["code"], "unauthenticated", "{method} {uri}: {body}");
            for bad in [
                "__Host-salsa_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "x=1",
            ] {
                let mut h = base.to_vec();
                h.push(("cookie", bad));
                let (status, _) = send(&app, method, uri, &h).await;
                assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{method} {uri} with {bad}"
                );
            }
            let mut h = base.to_vec();
            h.push(("cookie", &cookie));
            let (status, body) = send(&app, method, uri, &h).await;
            assert_eq!(status, want, "{method} {uri}: {body}");
        }
        // And the step-up's start and finish.
        assert_eq!(login, 3, "logout, step-up start and finish");
        // Each token route refuses a request without a token (401, or 405 for a method it
        // doesn't serve), a session cookie included, and reaches its handler with a service
        // principal's token and a proof.
        let mut tokens = 0;
        for r in table.iter().filter(|r| r.access == Access::Token) {
            let uri = concrete(r.path);
            for method in ["GET", "POST"] {
                let mut h = token_headers(None, method, "localhost:8444", &uri);
                h.push(("cookie", cookie.clone()));
                let (status, body) = send_owned(&app, method, &uri, &h).await;
                assert!(
                    status == StatusCode::UNAUTHORIZED
                        || status == StatusCode::METHOD_NOT_ALLOWED && body.is_empty(),
                    "{method} {uri}: {status} {body}"
                );
                tokens += 1;
            }
            let method = method_of(r);
            let h = token_headers(Some(&agent), method, "localhost:8444", &uri);
            let (status, body) = send_owned(&app, method, &uri, &h).await;
            assert!(reached(status, &body), "{method} {uri}: {status} {body}");
            assert_ne!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
        }
        assert_eq!(tokens, 8);
        // Signing out reaches its handler, and then the token is no session.
        let with = [
            ("host", "localhost:8444"),
            ("sec-fetch-site", "same-origin"),
            ("cookie", cookie.as_str()),
        ];
        assert_eq!(
            send(&app, "POST", "/auth/logout", &with).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            send(&app, "GET", "/api/v1/me", &with).await.0,
            StatusCode::UNAUTHORIZED
        );
        // The dev routes don't exist in login mode.
        for (method, uri) in [
            ("GET", "/api/dev/sessions/s-1/snapshot"),
            ("POST", "/api/dev/sessions/s-1/probe"),
        ] {
            let (status, _) = send(&app, method, uri, &with).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }

        // Dev mode: each token route refuses a request without a token (401, or 405 for a
        // method it doesn't serve), and reaches its handler with one.
        let root = web_root();
        let dir = tempfile::tempdir().unwrap();
        let config = EdgeConfig {
            web_root: Some(root.path().to_path_buf()),
            state_dir: dir.path().join("state"),
            dev: true,
            ..EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let mut state = crate::test_state(config, supervisor).await;
        let agent = crate::oauth::testing::TestAgent::dev(&mut state);
        let app = router(state);
        // A tool's request with no credentials is the dev user for the contract's approvals,
        // its person's kill switch and sessions, which the old page's open
        // routes were.
        let dev_routes = routes(true);
        for (method, uri, want) in [
            ("GET", "/api/v1/me/approvals", StatusCode::OK),
            ("GET", "/api/v1/me/agent-sessions", StatusCode::OK),
            ("POST", "/api/v1/me/agents/dev/lift", StatusCode::NO_CONTENT),
        ] {
            let (status, body) = send(&app, method, uri, &[]).await;
            assert_eq!(status, want, "{method} {uri}: {body}");
        }
        let mut tokens = 0;
        for r in dev_routes {
            let uri = concrete(r.path);
            for method in match r.methods {
                Methods::Get => &["GET"][..],
                Methods::Post => &["POST"][..],
                Methods::Any => &["GET", "POST"][..],
            } {
                let json = [("content-type", "application/json")];
                let (status, body) = send(&app, method, &uri, &json).await;
                match r.access {
                    Access::Token => {
                        assert!(
                            status == StatusCode::UNAUTHORIZED
                                || status == StatusCode::METHOD_NOT_ALLOWED && body.is_empty(),
                            "{method} {uri}: {status} {body}"
                        );
                        tokens += 1;
                    }
                    Access::Public | Access::Open => {
                        assert!(
                            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
                            "{method} {uri}: {status}"
                        );
                    }
                    Access::Login => panic!("dev mode has no login routes"),
                }
            }
            if r.access == Access::Token {
                let method = method_of(&r);
                let h = token_headers(Some(&agent), method, "127.0.0.1:8443", &uri);
                let (status, body) = send_owned(&app, method, &uri, &h).await;
                assert!(reached(status, &body), "{method} {uri}: {status} {body}");
                assert_ne!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
            }
        }
        assert!(tokens >= 9, "{tokens}");
    }

    #[tokio::test]
    async fn request_checks_follow_sec_fetch_site() {
        let (app, _root, token) = login_app().await;
        let cookie = format!("__Host-salsa_session={token}");
        let host = ("host", "localhost:8444");

        // The table, value by value: None is a missing header.
        let values = [
            Some("same-origin"),
            Some("same-site"),
            Some("cross-site"),
            Some("none"),
            None,
        ];
        for (method, uri, passes) in [
            ("GET", "/", &values[..]),
            ("GET", "/app/assets/app.js", &values[..]),
            ("GET", "/auth/oidc/callback", &values[..]),
            (
                "GET",
                "/auth/oidc/start",
                &[Some("same-origin"), Some("none")][..],
            ),
            ("POST", "/auth/logout", &[Some("same-origin")][..]),
            ("POST", "/auth/passkey/start", &[Some("same-origin")][..]),
            ("POST", "/auth/passkey/finish", &[Some("same-origin")][..]),
            ("POST", "/api/ticket", &[Some("same-origin")][..]),
            // A live view's WebSocket: no Sec-Fetch-Site rule.
            ("GET", "/swp/live", &values[..]),
            // The authorization server: discovery and a client's authorization link
            // take any value.
            (
                "GET",
                "/.well-known/oauth-protected-resource/mcp",
                &values[..],
            ),
            (
                "GET",
                "/.well-known/oauth-authorization-server",
                &values[..],
            ),
            (
                "GET",
                "/oauth/authorize?client_id=app&redirect_uri=https%3A%2F%2Fapp.example%2Fcb",
                &values[..],
            ),
        ] {
            for value in values {
                let mut h = vec![host, ("cookie", cookie.as_str())];
                if let Some(v) = value {
                    h.push(("sec-fetch-site", v));
                }
                // Logging out would end the session: only refusals are tried.
                if uri == "/auth/logout" && passes.contains(&value) {
                    continue;
                }
                let (status, body) = send(&app, method, uri, &h).await;
                if passes.contains(&value) {
                    assert_ne!(status, StatusCode::FORBIDDEN, "{method} {uri} {value:?}");
                } else {
                    assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri} {value:?}");
                    assert!(envelope(&body, "forbidden"), "{body}");
                    assert!(body.contains("a cross-site request"), "{body}");
                }
            }
        }
        // The contract's operations that the old page's routes were keep the same table,
        // refusing in the contract's problem format: a `GET` takes same-origin and none, any other
        // method only same-origin. `me`, `target_list` and `launch_create` (the old
        // `/api/session`, `/api/targets` and `/api/launch`); the passkeys, the authorization
        // requests, the apps and the connector tokens (the old `/api/passkeys…` and
        // `/api/oauth/…`); the approvals (and their screen); the
        // person's agents' lists, kill and lift; their live sessions and
        // the input lease. What passes reaches the operation, which
        // answers for itself: a POST refuses `send`'s body (a lift reads none), a `DELETE` with
        // no `If-Match` is 428, and an unknown id is 404.
        let request =
            "/api/v1/me/authorization-requests/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        for (method, uri, reached) in [
            ("GET", "/api/v1/me", StatusCode::OK),
            ("GET", "/api/v1/targets", StatusCode::OK),
            ("POST", "/api/v1/launches", StatusCode::BAD_REQUEST),
            ("GET", "/api/v1/me/passkeys", StatusCode::OK),
            ("POST", "/api/v1/me/passkeys/registrations", StatusCode::OK),
            ("POST", "/api/v1/me/passkeys", StatusCode::BAD_REQUEST),
            (
                "DELETE",
                "/api/v1/me/passkeys/pk-000000000000000000000000",
                StatusCode::PRECONDITION_REQUIRED,
            ),
            ("GET", request, StatusCode::NOT_FOUND),
            ("POST", request, StatusCode::BAD_REQUEST),
            ("GET", "/api/v1/me/apps", StatusCode::OK),
            (
                "DELETE",
                "/api/v1/me/apps/g-000000000000000000000000",
                StatusCode::PRECONDITION_REQUIRED,
            ),
            ("GET", "/api/v1/me/connector-tokens", StatusCode::OK),
            (
                "POST",
                "/api/v1/me/connector-tokens",
                StatusCode::BAD_REQUEST,
            ),
            (
                "DELETE",
                "/api/v1/me/connector-tokens/ct-000000000000000000000000",
                StatusCode::PRECONDITION_REQUIRED,
            ),
            ("GET", "/api/v1/me/approvals", StatusCode::OK),
            (
                "GET",
                "/api/v1/me/approvals/ap-000000000000000000000000",
                StatusCode::NOT_FOUND,
            ),
            (
                "POST",
                "/api/v1/me/approvals/ap-000000000000000000000000",
                StatusCode::BAD_REQUEST,
            ),
            (
                "GET",
                "/api/v1/me/approvals/ap-000000000000000000000000/screen",
                StatusCode::NOT_FOUND,
            ),
            (
                "POST",
                "/api/v1/me/agents/sp-000000000000000000000000/kill",
                StatusCode::BAD_REQUEST,
            ),
            (
                "POST",
                "/api/v1/me/agents/sp-000000000000000000000000/lift",
                StatusCode::NOT_FOUND,
            ),
            ("GET", "/api/v1/me/agent-sessions", StatusCode::OK),
            (
                "POST",
                "/api/v1/me/agent-sessions/sh-000000000000000000000000/lease",
                StatusCode::BAD_REQUEST,
            ),
        ] {
            for value in values {
                let mut h = vec![host, ("cookie", cookie.as_str())];
                if let Some(v) = value {
                    h.push(("sec-fetch-site", v));
                }
                let (status, body) = send(&app, method, uri, &h).await;
                let passes = match method {
                    "GET" => matches!(value, Some("same-origin" | "none")),
                    _ => value == Some("same-origin"),
                };
                if passes {
                    assert_eq!(status, reached, "{method} {uri} {value:?}: {body}");
                } else {
                    assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri} {value:?}");
                    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(
                        (v["code"].as_str(), v["status"].as_u64()),
                        (Some("forbidden"), Some(403)),
                        "{body}"
                    );
                    assert!(body.contains("Salsa's own pages"), "{body}");
                }
            }
        }
        // The cross-site check comes before the session check.
        let (status, _) = send(&app, "GET", "/api/v1/targets", &[host]).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // The token endpoint and the token routes aren't checked here:
        // every value reaches their handlers, which answer for themselves (400, 401), and no
        // cookie stands in for a token.
        for (method, uri) in [
            ("POST", "/oauth/token"),
            ("GET", "/api/v1/sessions"),
            ("POST", "/api/v1/sessions"),
            ("POST", "/mcp"),
        ] {
            for value in values {
                let mut h = vec![host, ("cookie", cookie.as_str())];
                if let Some(v) = value {
                    h.push(("sec-fetch-site", v));
                }
                let (status, body) = send(&app, method, uri, &h).await;
                let want = if uri == "/oauth/token" {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::UNAUTHORIZED
                };
                assert_eq!(status, want, "{method} {uri} {value:?}: {body}");
            }
        }

        // The Host check: another authority is 421, naming the public URL, before anything
        // else, on every path but /healthz. Case doesn't matter.
        for uri in [
            "/",
            "/api/v1/me",
            "/swp",
            "/auth/oidc/start",
            "/oauth/token",
            "/api/v1/sessions",
            "/mcp",
            "/no-such-path",
            "/oauth/authorize",
            "/.well-known/oauth-authorization-server",
            "/api/v1/me/apps",
        ] {
            for other in [
                "127.0.0.1:8444",
                "localhost:8445",
                "localhost",
                "evil.example",
            ] {
                let (status, body) = send(&app, "GET", uri, &[("host", other)]).await;
                assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{uri} at {other}");
                assert_eq!(body, "this server answers at https://localhost:8444");
            }
        }
        let (status, body) = send(&app, "GET", "/healthz", &[("host", "127.0.0.1:8444")]).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "ok"));
        let (status, _) = send(
            &app,
            "GET",
            "/api/v1/me",
            &[
                ("host", "LocalHost:8444"),
                ("sec-fetch-site", "same-origin"),
                ("cookie", &cookie),
            ],
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // /swp: Origin must be the public origin; Sec-Fetch-Site absent or same-origin.
        for (origin, site, ok) in [
            (Some(PUBLIC), None, true),
            (Some(PUBLIC), Some("same-origin"), true),
            (Some("HTTPS://LOCALHOST:8444"), None, true),
            (Some(PUBLIC), Some("cross-site"), false),
            (Some(PUBLIC), Some("same-site"), false),
            (Some(PUBLIC), Some("none"), false),
            (None, None, false),
            (None, Some("same-origin"), false),
            (Some("https://evil.example"), None, false),
            (Some("https://localhost:1"), None, false),
            (Some("http://localhost:8444"), None, false),
            (Some("null"), None, false),
        ] {
            let mut h = vec![host, ("cookie", cookie.as_str())];
            if let Some(o) = origin {
                h.push(("origin", o));
            }
            if let Some(s) = site {
                h.push(("sec-fetch-site", s));
            }
            let (status, _) = send(&app, "GET", "/swp", &h).await;
            if ok {
                assert!(
                    status != StatusCode::FORBIDDEN && status != StatusCode::UNAUTHORIZED,
                    "{origin:?} {site:?}: {status}"
                );
            } else {
                assert_eq!(status, StatusCode::FORBIDDEN, "{origin:?} {site:?}");
            }
        }
        // /swp/live: any Origin, null or none, and any Sec-Fetch-Site.
        for origin in [
            Some(PUBLIC),
            Some("https://evil.example"),
            Some("null"),
            Some("http://localhost:8444"),
            None,
        ] {
            for site in [None, Some("cross-site"), Some("same-site"), Some("none")] {
                let mut h = vec![host];
                if let Some(o) = origin {
                    h.push(("origin", o));
                }
                if let Some(s) = site {
                    h.push(("sec-fetch-site", s));
                }
                let (status, _) = send(&app, "GET", "/swp/live", &h).await;
                assert!(
                    status != StatusCode::FORBIDDEN && status != StatusCode::UNAUTHORIZED,
                    "/swp/live {origin:?} {site:?}: {status}"
                );
            }
        }
        // …and no session is needed: the ticket in the first frame authorizes the connection.
        let (status, _) = send(&app, "GET", "/swp", &[host, ("origin", PUBLIC)]).await;
        assert!(
            status != StatusCode::FORBIDDEN && status != StatusCode::UNAUTHORIZED,
            "{status}"
        );
    }

    /// A P-256 public key as the page sends it.
    fn jwk() -> serde_json::Value {
        salsa_devkit::ticket::PopKey::generate().jwk()
    }

    #[tokio::test]
    async fn launch_routes_follow_the_rules() {
        use serde_json::{Value, json};
        let json_body = |v: &Value| v.to_string();

        // Dev mode, with dev-ssh, and a running session of the dev user's and one of another's.
        let root = web_root();
        let state = dev_state(root.path()).await;
        let _mine = crate::hub::Hub::register_detached(&state.sessions, "s-mine", "dev");
        let _theirs = crate::hub::Hub::register_detached(&state.sessions, "s-theirs", "u-1");
        let edge = state.tickets.edge().to_owned();
        let app = router(state);
        let local = [("host", "127.0.0.1:8443")];
        let post =
            |path: &'static str, body: String, extra: &'static [(&'static str, &'static str)]| {
                let app = app.clone();
                async move {
                    let mut h = local.to_vec();
                    h.extend_from_slice(extra);
                    send_body(&app, "POST", path, &h, body).await
                }
            };
        let code_of = |body: &str| -> String {
            let v: Value = serde_json::from_str(body).unwrap();
            v["code"].as_str().unwrap().to_owned()
        };

        // Launch bodies: anything but exactly one of the three forms is 400; over 4 KiB is 413.
        let long = "a".repeat(129);
        for body in [
            "{}".to_owned(),
            "[]".into(),
            "not json".into(),
            r#"{"target":1}"#.into(),
            r#"{"target":""}"#.into(),
            format!(r#"{{"target":"{long}"}}"#),
            r#"{"target":"dev-ssh","join":"s-mine"}"#.into(),
            r#"{"resume":"s-mine"}"#.into(),
            r#"{"viewer":"v-1"}"#.into(),
            r#"{"join":"s-mine","viewer":"v-1"}"#.into(),
            r#"{"target":"dev-ssh","x":1}"#.into(),
        ] {
            let (status, reply) = post("/api/v1/launches", body.clone(), &[]).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
            assert!(problem(&reply, "invalid_request"), "{reply}");
        }
        let (status, reply) = post(
            "/api/v1/launches",
            format!(r#"{{"target":"{}"}}"#, "a".repeat(5000)),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(problem(&reply, "invalid_request"), "{reply}");

        // 404s: an unknown target, and a session that isn't running.
        for body in [json!({"target": "nope"}), json!({"join": "s-none"})] {
            let (status, reply) = post("/api/v1/launches", json_body(&body), &[]).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            assert!(problem(&reply, "not_found"), "{reply}");
        }
        // Live sessions and the audit log: --dev's principal is an admin, who may join another's session to watch it (a
        // person who isn't an admin gets 404: `live_api_tests`).
        for body in [
            json!({"join": "s-theirs"}),
            json!({"resume": "s-theirs", "viewer": "v-1"}),
        ] {
            let (status, reply) = post("/api/v1/launches", json_body(&body), &[]).await;
            assert_eq!(status, StatusCode::OK, "{body}: {reply}");
        }

        // A foreign Origin is 403 for the launch and the redeem, as for /swp.
        for path in ["/api/v1/launches", "/api/ticket"] {
            let (status, _) = post(
                path,
                json_body(&json!({"target": "dev-ssh"})),
                &[("origin", "https://evil.example")],
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }

        // A launch answers a code; redeeming it with a JWK answers a ticket whose claims match
        // the launch.
        for (launch, act, extra) in [
            (
                json!({"target": "dev-ssh"}),
                "open",
                json!({"target": "dev-ssh"}),
            ),
            (json!({"join": "s-mine"}), "join", json!({"sid": "s-mine"})),
            (
                json!({"resume": "s-mine", "viewer": "v-1"}),
                "resume",
                json!({"sid": "s-mine", "vid": "v-1"}),
            ),
        ] {
            let (status, reply) = post("/api/v1/launches", json_body(&launch), &[]).await;
            assert_eq!(status, StatusCode::OK, "{reply}");
            let answer: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(
                answer.as_object().unwrap().keys().collect::<Vec<_>>(),
                ["code", "expires_at", "ticket"]
            );
            // No key came with the launch: nothing was redeemed, and the code is still good.
            assert!(answer["ticket"].is_null(), "{reply}");
            let code = code_of(&reply);
            assert_eq!(code.len(), 43);
            let key = jwk();
            let (status, reply) = post(
                "/api/ticket",
                json_body(&json!({"code": code, "jwk": key})),
                &[],
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{reply}");
            let answer: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(answer["edge"], edge.as_str());
            let claims =
                salsa_control::ticket::claims_unverified(answer["ticket"].as_str().unwrap());
            assert_eq!(claims["aud"], edge.as_str());
            assert_eq!(claims["sub"], "dev");
            assert_eq!(claims["act"], act);
            assert_eq!(claims["exp"], answer["expires_at"]);
            assert_eq!(claims["cnf"], json!({"jwk": key}));
            for (name, value) in extra.as_object().unwrap() {
                assert_eq!(&claims[name], value, "{act}");
            }
            // The code is single use.
            let (status, reply) = post(
                "/api/ticket",
                json_body(&json!({"code": code, "jwk": key})),
                &[],
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert!(envelope(&reply, "unauthenticated"), "{reply}");
        }

        // Redeem bodies: refused before the code is looked at.
        for body in [
            "{}",
            "[]",
            "not json",
            r#"{"code":"x"}"#,
            r#"{"jwk":{}}"#,
            r#"{"code":1,"jwk":{}}"#,
            r#"{"code":"x","jwk":"k"}"#,
            r#"{"code":"x","jwk":{},"x":1}"#,
        ] {
            let (status, reply) = post("/api/ticket", body.into(), &[]).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
        }
        let (status, _) = post(
            "/api/ticket",
            format!(r#"{{"code":"{}","jwk":{{}}}}"#, "A".repeat(5000)),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

        // Each JWK rule: refused with 400, and the code is gone all the same.
        let good = jwk();
        let mut bad_keys = Vec::new();
        for edit in [
            |k: &mut Value| k["d"] = k["x"].clone(),
            |k: &mut Value| k["kty"] = "RSA".into(),
            |k: &mut Value| k["crv"] = "P-384".into(),
            |k: &mut Value| k["x"] = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            |k: &mut Value| drop(k.as_object_mut().unwrap().remove("y")),
            |k: &mut Value| k["ext"] = true.into(),
        ] {
            let mut key = good.clone();
            edit(&mut key);
            bad_keys.push(key);
        }
        for key in bad_keys {
            let (_, reply) = post(
                "/api/v1/launches",
                json_body(&json!({"target": "dev-ssh"})),
                &[],
            )
            .await;
            let code = code_of(&reply);
            let (status, reply) = post(
                "/api/ticket",
                json_body(&json!({"code": code, "jwk": key})),
                &[],
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{key}");
            assert!(reply.contains("jwk must be a P-256 public key"), "{reply}");
            let (status, _) = post(
                "/api/ticket",
                json_body(&json!({"code": code, "jwk": good})),
                &[],
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{key}");
        }

        // GET is 405 for the redeem. A GET of the launches is no operation of the contract's: the
        // agent API's, which wants a token (401), and launches nothing.
        let (status, _) = send(&app, "GET", "/api/ticket", &local).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        let (status, reply) = send(&app, "GET", "/api/v1/launches", &local).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{reply}");
        assert!(envelope(&reply, "unauthenticated"), "{reply}");

        // Login mode: dev-ssh for role ops, which alice has and bob hasn't.
        use salsa_control::sessions::Method;
        let (state, _root) = login_state().await;
        let (alice_token, alice) = session_for(&state, "alice", Method::Oidc, 0).await;
        let (bob_token, _) = session_for(&state, "bob", Method::Oidc, 0).await;
        state
            .db
            .run(|s| {
                let entry = salsa_control::inventory::TargetInput {
                    group: None,
                    client: false,
                    client_of: None,
                    cert_sha256: None,
                    cert_ca: None,
                    clipboard: None,
                    clipboard_max_bytes: None,
                    clipboard_formats: None,
                    clipboard_max_image_bytes: None,
                    files: None,
                    class: None,
                    audio: None,
                    session_hosts: Vec::new(),
                    rdp_login: Default::default(),
                    name: "dev-ssh".into(),
                    kind: salsa_control::inventory::TargetKind::Ssh,
                    host: Some("10.9.8.7".into()),
                    port: Some(22),
                    url: None,
                    headers: Vec::new(),
                    user: "u".into(),
                    host_key_sha256: Some(
                        "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into(),
                    ),
                    host_ca: None,
                    max_sessions: None,
                    sudo_path: None,
                    password_ref: None,
                    osc52: None,
                    osc8_schemes: None,
                    roles: vec!["ops".into()],
                    tags: Vec::new(),
                }
                .check()
                .map_err(anyhow::Error::msg)?;
                s.add_target(&entry, false, 1)?;
                s.grant("alice@example.test", "ops", 1)
            })
            .await
            .unwrap();
        let _alices = crate::hub::Hub::register_detached(&state.sessions, "s-alice", &alice);
        let edge = state.tickets.edge().to_owned();
        let app = router(state);
        let host = ("host", "localhost:8444");
        let alice_cookie = format!("__Host-salsa_session={alice_token}");
        let bob_cookie = format!("__Host-salsa_session={bob_token}");
        let open = json_body(&json!({"target": "dev-ssh"}));

        // A launch needs a session and Sec-Fetch-Site same-origin.
        let same = ("sec-fetch-site", "same-origin");
        let (status, reply) = send_body(
            &app,
            "POST",
            "/api/v1/launches",
            &[host, same],
            open.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(problem(&reply, "unauthenticated"), "{reply}");
        for site in [Some("cross-site"), Some("same-site"), Some("none"), None] {
            let mut h = vec![host, ("cookie", alice_cookie.as_str())];
            h.extend(site.map(|s| ("sec-fetch-site", s)));
            let (status, _) = send_body(&app, "POST", "/api/v1/launches", &h, open.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{site:?}");
        }
        let as_alice = [host, same, ("cookie", alice_cookie.as_str())];
        let as_bob = [host, same, ("cookie", bob_cookie.as_str())];

        // Alice launches dev-ssh; redeeming needs no cookie; the ticket is hers.
        let (status, reply) =
            send_body(&app, "POST", "/api/v1/launches", &as_alice, open.clone()).await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let body = json_body(&json!({"code": code_of(&reply), "jwk": jwk()}));
        let (status, reply) = send_body(&app, "POST", "/api/ticket", &[host, same], body).await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        let answer: Value = serde_json::from_str(&reply).unwrap();
        let claims = salsa_control::ticket::claims_unverified(answer["ticket"].as_str().unwrap());
        assert_eq!(
            (claims["sub"].as_str(), claims["aud"].as_str()),
            (Some(alice.as_str()), Some(edge.as_str()))
        );

        // Bob can't launch her target, nor a join or resume of her session; she can.
        let (status, _) = send_body(&app, "POST", "/api/v1/launches", &as_bob, open.clone()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        for body in [
            json!({"join": "s-alice"}),
            json!({"resume": "s-alice", "viewer": "v-1"}),
        ] {
            let (status, _) =
                send_body(&app, "POST", "/api/v1/launches", &as_bob, json_body(&body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            let (status, _) = send_body(
                &app,
                "POST",
                "/api/v1/launches",
                &as_alice,
                json_body(&body),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        // A redeem needs Sec-Fetch-Site same-origin too.
        let (_, reply) = send_body(&app, "POST", "/api/v1/launches", &as_alice, open.clone()).await;
        let body = json_body(&json!({"code": code_of(&reply), "jwk": jwk()}));
        let (status, _) = send_body(
            &app,
            "POST",
            "/api/ticket",
            &[host, ("sec-fetch-site", "cross-site")],
            body,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // A GET of the launches launches nothing, signed in or not: the agent API never reads
        // the cookie.
        let (status, reply) = send(&app, "GET", "/api/v1/launches", &as_alice).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{reply}");
    }

    #[tokio::test]
    async fn api_and_auth_responses_are_not_stored() {
        let root = web_root();
        std::fs::create_dir(root.path().join("app")).unwrap();
        std::fs::write(root.path().join("app/index.html"), "<title>app</title>").unwrap();
        let app = app(root.path()).await;
        for uri in ["/api/v1/targets", "/api/v1/me", "/api/nothing"] {
            let (_, headers, _) = get(&app, uri).await;
            assert_eq!(headers[CACHE_CONTROL], "no-store", "{uri}");
        }
        // The page (the app's) isn't the API's no-store: it is revalidated
        // each time.
        let (_, headers, _) = get(&app, "/app/").await;
        assert_eq!(headers[CACHE_CONTROL], "no-cache");
        let (_, _, body) = get(&app, "/api/v1/me").await;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"id": "dev", "kind": "dev", "name": "dev", "email": null,
                "roles": [], "method": "dev", "expires_at": null, "admin": true, "auditor": true,
                "sysadmin": false})
        );
    }

    /// A request with `body`: its status and body.
    async fn send_body(
        app: &Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: impl Into<Body>,
    ) -> (StatusCode, String) {
        let mut request = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        let response = app
            .clone()
            .oneshot(request.body(body.into()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn passkey_routes_follow_the_session_rules() {
        use salsa_control::sessions::Method;
        let (state, _root) = login_state().await;
        let (fresh, alice) = session_for(&state, "alice", Method::Oidc, 599).await;
        let (stale, _) = session_for(&state, "alice", Method::Oidc, 601).await;
        let (by_passkey, _) = session_for(&state, "alice", Method::Passkey, 0).await;
        let (bobs, bob) = session_for(&state, "bob", Method::Oidc, 0).await;
        let login = router(state.clone());
        let as_user = |token: &str| {
            vec![
                ("host", "localhost:8444"),
                ("sec-fetch-site", "same-origin"),
                (
                    "cookie",
                    Box::leak(format!("__Host-salsa_session={token}").into_boxed_str()) as &str,
                ),
            ]
        };

        let with_tag = |token: &str, tag: &'static str| {
            let mut h = as_user(token);
            h.push(("if-match", tag));
            h
        };
        const MINE: &str = "/api/v1/me/passkeys";
        const START: &str = "/api/v1/me/passkeys/registrations";

        // The registration window (`passkey_registration_start` and `passkey_create`): a session
        // made 599 s ago may register; 601 s ago, it may not, whatever the ceremony, and it may
        // still list (`passkey_list`).
        let (status, body) = send_body(&login, "POST", START, &as_user(&fresh), "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let started: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(started["ceremony"].as_str().unwrap().len(), 43);
        assert_eq!(started["publicKey"]["rp"]["id"], "localhost");
        for (uri, body) in [
            (START, ""),
            (MINE, r#"{"ceremony":"AAAA","credential":{}}"#),
        ] {
            let (status, body) = send_body(&login, "POST", uri, &as_user(&stale), body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
            assert!(problem(&body, "forbidden"), "{body}");
            assert!(body.contains("sign in again to add a passkey"), "{body}");
        }
        let (status, body) = send_body(&login, "GET", MINE, &as_user(&stale), "").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::OK, r#"{"items":[],"next_cursor":null}"#)
        );

        // Body errors: 400 for what isn't a finish, 413 beyond 64 KiB. The contract reads the
        // body before the window, so a stale session gets these too. A
        // removal names its passkey in the path: one that isn't a passkey's id is 404, and a
        // query is 400.
        let ceremony = started["ceremony"].as_str().unwrap();
        for token in [&fresh, &stale] {
            for bad in [
                "not json".to_owned(),
                "[]".to_owned(),
                format!(r#"{{"ceremony":"{ceremony}"}}"#),
                r#"{"ceremony":1,"credential":{}}"#.to_owned(),
                format!(r#"{{"ceremony":"{ceremony}","credential":"x"}}"#),
            ] {
                let (status, body) =
                    send_body(&login, "POST", MINE, &as_user(token), bad.clone()).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
                assert!(problem(&body, "invalid_request"), "{body}");
            }
        }
        for bad in ["".to_owned(), r#"{"credential":{}}"#.to_owned()] {
            let (status, body) = send_body(
                &login,
                "POST",
                "/auth/passkey/finish",
                &as_user(&fresh),
                bad.clone(),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
            assert!(envelope(&body, "invalid_request"), "{body}");
        }
        let (status, body) = send_body(
            &login,
            "DELETE",
            "/api/v1/me/passkeys/7",
            &with_tag(&fresh, "*"),
            "",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(problem(&body, "not_found"), "{body}");
        let (status, body) = send_body(
            &login,
            "DELETE",
            "/api/v1/me/passkeys/7?id=7",
            &with_tag(&fresh, "*"),
            "",
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(problem(&body, "invalid_request"), "{body}");
        let big = format!(
            r#"{{"ceremony":"{ceremony}","credential":{{"pad":"{}"}}}}"#,
            "a".repeat(70_000)
        );
        let (status, body) = send_body(&login, "POST", MINE, &as_user(&fresh), big.clone()).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
        assert!(problem(&body, "invalid_request"), "{body}");
        let (status, body) = send_body(
            &login,
            "POST",
            "/auth/passkey/finish",
            &as_user(&fresh),
            big,
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
        assert!(envelope(&body, "invalid_request"), "{body}");
        // Those didn't take the ceremony: a body that parses does, whatever its credential.
        let finish = format!(r#"{{"ceremony":"{ceremony}","credential":{{}}}}"#);
        let (status, body) = send_body(&login, "POST", MINE, &as_user(&bobs), finish.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body.contains("/ceremony") && body.contains("isn't a passkey registration of yours"),
            "{body}"
        );
        let (status, body) =
            send_body(&login, "POST", MINE, &as_user(&fresh), finish.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body.contains("/credential") && body.contains("couldn't be verified"),
            "{body}"
        );
        let (status, body) = send_body(&login, "POST", MINE, &as_user(&fresh), finish).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body.contains("/ceremony") && body.contains("isn't a passkey registration of yours"),
            "{body}"
        );

        // A sign-in finish that doesn't verify: 401, no cookie, and its ceremony is spent.
        let anon = [
            ("host", "localhost:8444"),
            ("sec-fetch-site", "same-origin"),
        ];
        let (status, body) = send_body(&login, "POST", "/auth/passkey/start", &anon, "").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let started: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(started["publicKey"].get("mediation").is_none());
        assert!(started.get("mediation").is_none());
        let finish = format!(
            r#"{{"ceremony":"{}","credential":{{"id":"AAAA"}}}}"#,
            started["ceremony"].as_str().unwrap()
        );
        assert_eq!(state.login.as_ref().unwrap().passkeys.ceremonies.len(), 1);
        let response = login
            .clone()
            .oneshot(
                Request::post("/auth/passkey/finish")
                    .header("host", "localhost:8444")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(finish))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().get("set-cookie").is_none());
        assert!(state.login.as_ref().unwrap().passkeys.ceremonies.is_empty());

        // Another user's passkey: not found, and untouched.
        let bobs_passkey = state
            .db
            .run(move |s| Ok(s.insert_passkey(&bob, b"cred-b", "{}", 1)?.unwrap().id))
            .await
            .unwrap();
        let remove = format!("/api/v1/me/passkeys/{bobs_passkey}");
        let (status, body) = send_body(&login, "DELETE", &remove, &with_tag(&fresh, "*"), "").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(
            problem(&body, "not_found") && body.contains("no such passkey"),
            "{body}"
        );
        let (_, body) = send_body(&login, "GET", MINE, &as_user(&fresh), "").await;
        assert_eq!(body, r#"{"items":[],"next_cursor":null}"#);
        let (_, body) = send_body(&login, "GET", MINE, &as_user(&bobs), "").await;
        assert!(body.contains(&bobs_passkey), "{body}");
        let (status, _) = send_body(&login, "DELETE", &remove, &with_tag(&bobs, "*"), "").await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = send_body(&login, "DELETE", &remove, &with_tag(&bobs, "*"), "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // The listing: RFC 3339 times, null until a first use, and the passkey's tag.
        let mine = state
            .db
            .run(move |s| {
                Ok(s.insert_passkey(&alice, b"cred-a", "{}", 1_793_744_100)?
                    .unwrap()
                    .id)
            })
            .await
            .unwrap();
        let (_, body) = send_body(&login, "GET", MINE, &as_user(&fresh), "").await;
        let mut listed = serde_json::from_str::<serde_json::Value>(&body).unwrap();
        let tag = listed["items"][0]
            .as_object_mut()
            .unwrap()
            .remove("etag")
            .unwrap();
        assert!(tag.as_str().is_some_and(|t| t.len() == 34), "{body}");
        assert_eq!(
            listed,
            serde_json::json!({"items": [
                {"id": mine, "created_at": "2026-11-03T22:15:00Z", "last_used_at": null}
            ], "next_cursor": null})
        );

        // `me` names how the session was made.
        for (token, method) in [(&fresh, "oidc"), (&by_passkey, "passkey")] {
            let (status, body) = send_body(&login, "GET", "/api/v1/me", &as_user(token), "").await;
            assert_eq!(status, StatusCode::OK);
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["method"], method, "{body}");
        }

        // The old page's passkey routes are gone, signed in or not: 404 from the router.
        let old = [
            ("GET", "/api/passkeys"),
            ("POST", "/api/passkeys/register/start"),
            ("POST", "/api/passkeys/register/finish"),
            ("POST", "/api/passkeys/remove"),
        ];
        for (method, uri) in old {
            for h in [as_user(&fresh), as_user("")] {
                let (status, body) = send_body(&login, method, uri, &h, "{}").await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}: {body}");
            }
        }

        // Dev mode has neither the sign-in routes nor the old ones, and its browser, no person,
        // has no passkeys (403).
        let root = web_root();
        let dev = app(root.path()).await;
        for (method, uri) in [
            ("POST", "/auth/passkey/start"),
            ("POST", "/auth/passkey/finish"),
        ]
        .into_iter()
        .chain(old)
        {
            let (status, _) = send_body(&dev, method, uri, &[], "{}").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
        }
        let (status, body) = send_body(
            &dev,
            "GET",
            MINE,
            &[
                ("host", "127.0.0.1:8443"),
                ("sec-fetch-site", "same-origin"),
            ],
            "",
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(problem(&body, "forbidden"), "{body}");
    }
}
