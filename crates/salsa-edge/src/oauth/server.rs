//! Control as the MCP authorization server, at the edge, in
//! login mode only:
//! - **discovery:** the protected resource metadata of `/mcp` (RFC 9728) and the authorization
//!   server metadata (RFC 8414);
//! - **`GET /oauth/authorize`:** checks the client ID's and the redirect URI's shapes, holds the
//!   request, and sends the browser to the app's consent page, `/app/consent/ID`. It reads no
//!   cookie, touches no store and fetches nothing;
//! - **the consent:** reading a request as a signed-in user ([`read`]) resolves the client
//!   (fetching a CIMD document through the egress), checks the request, and answers the consent
//!   page, or [`End`]s it: a remembered consent's code, an error redirect, or the client's
//!   refusal. [`decide_as`] takes the decision. The app's two operations
//!   (`authorization_request_get` and `_decide`, in `consent_api`) answer them;
//! - **a revoked grant's end** ([`revoked_grant`]): `app_revoke` (`me_agents_api`) revokes one.
//!
//! Nothing here logs a code, a verifier, a token or `state`. The only URL built with a code and
//! `state` in it is a redirect location, which goes to the browser.

use std::sync::Arc;

use axum::extract::State;
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::keyring::KeyRing;
use salsa_control::oauth::cimd::{self, MAX_REQUEST_REDIRECT_URI};
use salsa_control::oauth::client_token::{ClientTokens, SCOPE, Subject};
use salsa_control::oauth::clients::{Assurance, ClientKind, Grant, Revocation};
use salsa_control::oauth::code::{self, Binding, Codes};
use salsa_control::oauth::connector::ConnectorTokens;
use salsa_control::pending::Pending;
use salsa_control::{Principal, store};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::cimd::{Fetcher, Refused};
use crate::AppState;
use crate::api::{ApiError, Code};
use crate::auth;

/// How long an authorization request is held.
pub const AUTHZ_REQUEST_TTL_S: i64 = 600;
/// The most authorization requests held at once.
pub const MAX_AUTHZ_REQUESTS: usize = 10_000;

/// The authorization server's names and state at the edge. No `Debug`: it holds requests, codes
/// and the client tokens' keys.
pub(crate) struct Server {
    /// `PUBLIC`: the issuer.
    pub(crate) issuer: String,
    /// `PUBLIC/mcp`: the cell's MCP server, every client token's audience.
    pub(crate) resource: String,
    /// `PUBLIC/.well-known/oauth-protected-resource/mcp`.
    pub(crate) prm: String,
    /// `[oauth] cimd`.
    pub(crate) cimd: bool,
    /// Client tokens for `resource`, on the access key ring.
    pub(crate) client_tokens: ClientTokens,
    /// Connector tokens for `resource`, in the store.
    pub(crate) connector_tokens: Arc<ConnectorTokens>,
    pub(crate) codes: Codes,
    /// Held in the store: a request one node holds, another reads and decides.
    requests: Pending<Request>,
    /// The CIMD fetches, through the dialer's egress: `None` when the edge has none.
    fetcher: Option<Fetcher>,
}

impl Server {
    /// The server of `public_url` (no trailing `/`), its client tokens on the access key ring
    /// `keys`.
    pub(crate) fn new(
        public_url: &str,
        cimd: bool,
        fetcher: Option<Fetcher>,
        keys: Arc<KeyRing>,
        shared: Arc<dyn salsa_control::shared::Shared>,
        clock: Arc<dyn salsa_control::oidc::Clock>,
    ) -> Self {
        let resource = format!("{public_url}/mcp");
        Self {
            client_tokens: ClientTokens::new(clock.clone(), keys, &resource),
            connector_tokens: Arc::new(ConnectorTokens::new(clock.clone(), &resource)),
            codes: Codes::on(shared.clone(), clock.clone()),
            resource,
            prm: format!("{public_url}/.well-known/oauth-protected-resource/mcp"),
            issuer: public_url.to_owned(),
            cimd,
            requests: Pending::on(
                shared,
                "authz",
                clock,
                AUTHZ_REQUEST_TTL_S,
                MAX_AUTHZ_REQUESTS,
            ),
            fetcher,
        }
    }

    /// Forgets the spent codes whose windows have passed: the edge's tidy tick.
    pub(crate) fn tidy(&self) {
        self.codes.tidy();
    }
}

pub(crate) fn server(state: &AppState) -> &Server {
    state
        .authz
        .as_deref()
        .expect("the authorization server's routes exist in login mode only")
}

// ---------------------------------------------------------------------------------------------
// Discovery

/// `GET /.well-known/oauth-protected-resource/mcp` (RFC 9728).
pub(crate) async fn protected_resource(State(state): State<AppState>) -> Response {
    let s = server(&state);
    axum::Json(json!({
        "resource": s.resource,
        "authorization_servers": [s.issuer],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
    }))
    .into_response()
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414). The
/// service principals' grant, `private_key_jwt` and DPoP aren't advertised.
pub(crate) async fn metadata(State(state): State<AppState>) -> Response {
    let s = server(&state);
    axum::Json(json!({
        "issuer": s.issuer,
        "authorization_endpoint": format!("{}/oauth/authorize", s.issuer),
        "token_endpoint": format!("{}/oauth/token", s.issuer),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": [SCOPE, "offline_access"],
        "client_id_metadata_document_supported": s.cimd,
        "authorization_response_iss_parameter_supported": true,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------------------------
// Authorization requests

/// An authorization request's parameters. No `Debug`: `state` is the client's secret.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Params {
    client_id: String,
    redirect_uri: String,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
    prompt: Option<String>,
    state: Option<Zeroizing<String>>,
}

/// A held request.
#[derive(serde::Serialize, serde::Deserialize)]
enum Request {
    /// Not yet seen by a signed-in user.
    Fresh(Params),
    /// Bound to `user`, waiting for the decision, with the consent answer to give again.
    Consent {
        user: String,
        answer: Value,
        ready: Box<Ready>,
    },
}

/// A request whose client and redirect URI are known and whose parameters passed.
#[derive(serde::Serialize, serde::Deserialize)]
struct Ready {
    params: Params,
    client: Resolved,
    assurance: Assurance,
}

/// The request's client, resolved.
#[derive(serde::Serialize, serde::Deserialize)]
struct Resolved {
    kind: ClientKind,
    client_id: String,
    name: String,
    /// Whether its grants get refresh tokens.
    refresh: bool,
    /// A registered client's `mc-…` id; a CIMD client's comes at its consent.
    id: Option<String>,
}

/// 400 `text/plain`: `invalid authorization request: REASON`. Nothing is redirected.
fn bad_authorization(reason: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(CONTENT_TYPE, "text/plain; charset=utf-8")],
        format!("invalid authorization request: {reason}"),
    )
        .into_response()
}

/// `GET /oauth/authorize`: each parameter at most once; `client_id` a registered
/// client's name shape or a CIMD client ID (and CIMD on); `redirect_uri` a redirect URI's shape.
/// Then the request is held, and the answer is 303 to the app's consent page, `/app/consent/ID`
/// (the old page's `/?consent=ID`, which Salsa once gave out, goes there too).
pub(crate) async fn authorize(State(state): State<AppState>, uri: Uri) -> Response {
    let s = server(&state);
    let mut seen = match super::form(uri.query().unwrap_or("").as_bytes()) {
        Ok(seen) => seen,
        Err(name) => return bad_authorization(&format!("{name} is sent more than once")),
    };
    let Some(client_id) = seen.remove("client_id") else {
        return bad_authorization("client_id is missing");
    };
    match ClientKind::of(&client_id) {
        ClientKind::Registered if !salsa_control::validate::valid_name(&client_id) => {
            return bad_authorization(
                "client_id is neither a registered client's name nor an https URL",
            );
        }
        ClientKind::Registered => {}
        ClientKind::Cimd => {
            if let Err(e) = cimd::check_client_id(&client_id) {
                return bad_authorization(&e);
            }
            if !s.cimd {
                return bad_authorization(
                    "this server takes no Client ID Metadata Documents: the app must be registered",
                );
            }
        }
    }
    let Some(redirect_uri) = seen.remove("redirect_uri") else {
        return bad_authorization("redirect_uri is missing");
    };
    let redirect = match cimd::check_redirect_uri(&redirect_uri, MAX_REQUEST_REDIRECT_URI) {
        Ok(redirect) => redirect,
        Err(e) => return bad_authorization(&e),
    };
    let redirect_host = cimd::redirect_host(&redirect);
    let params = Params {
        client_id,
        redirect_uri,
        response_type: seen.remove("response_type"),
        code_challenge: seen.remove("code_challenge"),
        code_challenge_method: seen.remove("code_challenge_method"),
        resource: seen.remove("resource"),
        // `scope` names `mcp` and `offline_access`, or others, which are ignored: the granted
        // scope is always `mcp`.
        prompt: seen.remove("prompt"),
        state: seen.remove("state").map(Zeroizing::new),
    };
    let client_id = params.client_id.clone();
    let Ok(id) = s.requests.insert(Request::Fresh(params)) else {
        return auth::too_many("authorization requests");
    };
    tracing::info!(client_id = %client_id, redirect_host = %redirect_host, "authorization requested");
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(
        LOCATION,
        HeaderValue::try_from(format!("/app/consent/{}", id.as_str())).expect("an id is base64url"),
    );
    response
}

/// How reading a request ends short of the consent answer, or how a decision ends: what the old
/// page's consent API and the app's operations each answer in their own form.
pub(crate) enum End {
    /// The request is unknown, expired, decided, or another user's.
    Unknown,
    /// The browser goes to the client: its redirect URI with a code, or with an error.
    Redirect(String),
    /// The client's refusal (`invalid_client`, `invalid_redirect_uri`), or a store call that
    /// failed.
    Error(ApiError),
    /// A decision narrowed the grant to a target the consent answer didn't list. The request
    /// still waits.
    NotYours(String),
    /// Too many codes outstanding (503).
    TooMany(&'static str),
}

impl End {
    /// A store call that failed.
    fn failed(e: anyhow::Error) -> Self {
        Self::Error(ApiError::store_failed(e))
    }
}

/// A redirect location: the request's `redirect_uri` with `pairs`, then `state` (when the request
/// had one) and `iss`, added to its own query.
fn location(params: &Params, issuer: &str, pairs: &[(&str, &str)]) -> String {
    let mut url = url::Url::parse(&params.redirect_uri).expect("a redirect URI parses");
    {
        let mut query = url.query_pairs_mut();
        for (name, value) in pairs {
            query.append_pair(name, value);
        }
        if let Some(state) = &params.state {
            query.append_pair("state", state);
        }
        query.append_pair("iss", issuer);
    }
    url.into()
}

fn error_location(params: &Params, issuer: &str, error: &str, description: &str) -> String {
    location(
        params,
        issuer,
        &[("error", error), ("error_description", description)],
    )
}

/// The client's refusal: logged, and 400 `invalid_client`.
fn client_refused(client_id: &str, refusal: &Refused) -> ApiError {
    tracing::warn!(
        client_id = %client_id,
        reason = refusal.reason,
        detail = %refusal.detail,
        "client refused"
    );
    ApiError::new(
        Code::InvalidClient,
        format!(
            "the app's client_id can't be used ({}): {}",
            refusal.reason, refusal.detail
        ),
    )
}

/// Resolves the request's client: a registered client from the store, or a
/// CIMD client's document, fetched now.
async fn resolve_client(
    state: &AppState,
    s: &Server,
    client_id: &str,
) -> Result<(Resolved, Vec<String>), Result<Refused, anyhow::Error>> {
    match ClientKind::of(client_id) {
        ClientKind::Registered => {
            let id = client_id.to_owned();
            let found = state.db.run(move |st| st.client(&id)).await.map_err(Err)?;
            match found {
                Some(c) if c.kind == ClientKind::Registered => Ok((
                    Resolved {
                        kind: ClientKind::Registered,
                        client_id: c.client_id,
                        name: c.name,
                        refresh: c.refresh,
                        id: Some(c.id),
                    },
                    c.redirect_uris,
                )),
                _ => Err(Ok(Refused {
                    reason: "unknown",
                    detail: format!("no app is registered as {client_id}"),
                })),
            }
        }
        ClientKind::Cimd => {
            if !s.cimd {
                return Err(Ok(Refused {
                    reason: "cimd_disabled",
                    detail: "this server takes no Client ID Metadata Documents".into(),
                }));
            }
            let url = cimd::check_client_id(client_id).map_err(|e| {
                Ok(Refused {
                    reason: "invalid_document",
                    detail: e,
                })
            })?;
            let Some(fetcher) = &s.fetcher else {
                return Err(Ok(Refused {
                    reason: "unreachable",
                    detail: "this server has no egress for Client ID Metadata Documents".into(),
                }));
            };
            let doc = fetcher.document(&url).await.map_err(Ok)?;
            Ok((
                Resolved {
                    kind: ClientKind::Cimd,
                    client_id: client_id.to_owned(),
                    name: doc.client_name,
                    refresh: doc.refresh,
                    id: None,
                },
                doc.redirect_uris,
            ))
        }
    }
}

/// The request's parameters, or the error to redirect with.
fn check_params(params: &Params, resource: &str) -> Result<(), (&'static str, &'static str)> {
    if params.response_type.as_deref() != Some("code") {
        return Err((
            "unsupported_response_type",
            "the only response_type is code",
        ));
    }
    if !params
        .code_challenge
        .as_deref()
        .is_some_and(code::valid_pkce)
    {
        return Err((
            "invalid_request",
            "a code_challenge of 43-128 characters is required (PKCE)",
        ));
    }
    if params.code_challenge_method.as_deref() != Some("S256") {
        return Err(("invalid_request", "code_challenge_method must be S256"));
    }
    if params
        .resource
        .as_deref()
        .is_some_and(|r| !cimd::same_resource(r, resource))
    {
        return Err((
            "invalid_target",
            "the resource isn't this server's MCP endpoint",
        ));
    }
    Ok(())
}

/// Issues a code for `ready` on `grant`: the redirect location.
fn issue_code(s: &Server, user: &str, ready: &Ready, grant: &Grant) -> Result<String, End> {
    let binding = Binding {
        subject: Subject {
            user: user.to_owned(),
            client_id: ready.client.client_id.clone(),
            client: grant.client.clone(),
            grant: grant.id.clone(),
            assurance: ready.assurance,
        },
        redirect_uri: ready.params.redirect_uri.clone(),
        challenge: ready.params.code_challenge.clone().unwrap_or_default(),
        resource: s.resource.clone(),
        refresh: ready.client.refresh,
    };
    let Ok(code) = s.codes.issue(binding) else {
        return Err(End::TooMany("authorization codes"));
    };
    tracing::info!(
        user = %user,
        client_id = %ready.client.client_id,
        grant = %grant.id,
        "code issued"
    );
    Ok(location(
        &ready.params,
        &s.issuer,
        &[("code", code.as_str())],
    ))
}

/// The client's row: a registered client's, or a CIMD client's, made or updated now. Its id.
async fn client_row(state: &AppState, client: &Resolved) -> anyhow::Result<String> {
    if let Some(id) = &client.id {
        return Ok(id.clone());
    }
    let (client_id, name, refresh) = (
        client.client_id.clone(),
        client.name.clone(),
        client.refresh,
    );
    state
        .db
        .run(move |st| st.upsert_cimd_client(&client_id, &name, refresh, store::now()))
        .await
}

/// Reads request `id` as `user`, in order: the request; the client; the redirect
/// URI; then the parameters, a remembered consent, `prompt=none`, and the consent answer. The
/// first read binds the request to `user`, and a second answers the same consent answer; every
/// end but the consent answer drops the request.
pub(crate) async fn read(state: &AppState, user: &str, id: &str) -> Result<Value, End> {
    let s = server(state);
    let Some(held) = s.requests.read(id) else {
        return Err(End::Unknown);
    };
    let params = match &held.value {
        Request::Consent {
            user: bound,
            answer,
            ..
        } if bound == user => {
            return Ok(answer.clone());
        }
        Request::Consent { .. } => return Err(End::Unknown),
        Request::Fresh(params) => params.clone(),
    };
    match consent(state, s, user, params).await {
        Ok((answer, ready)) => {
            let bound = Request::Consent {
                user: user.to_owned(),
                answer: answer.clone(),
                ready: Box::new(ready),
            };
            if s.requests.replace(id, &held, Some(&bound)) {
                return Ok(answer);
            }
            // Another read bound it first, on this node or another: its answer, if it is this
            // user's.
            match s.requests.get(id) {
                Some(Request::Consent {
                    user: bound,
                    answer,
                    ..
                }) if bound == user => Ok(answer),
                _ => Err(End::Unknown),
            }
        }
        Err(end) => {
            s.requests.remove(id);
            Err(end)
        }
    }
}

/// [`read`]'s steps 2–7 on a fresh request for `user`: the consent answer and the request ready
/// for the decision, or its end.
async fn consent(
    state: &AppState,
    s: &Server,
    user: &str,
    params: Params,
) -> Result<(Value, Ready), End> {
    // 2. The client.
    let (client, redirect_uris) = match resolve_client(state, s, &params.client_id).await {
        Ok(resolved) => resolved,
        Err(Ok(refusal)) => return Err(End::Error(client_refused(&params.client_id, &refusal))),
        Err(Err(e)) => return Err(End::failed(e)),
    };
    // 3. The redirect URI is one of the client's.
    if !redirect_uris
        .iter()
        .any(|r| cimd::redirect_matches(r, &params.redirect_uri))
    {
        return Err(End::Error(ApiError::new(
            Code::InvalidRedirectUri,
            "the redirect URI isn't one the app registered",
        )));
    }
    // 4. The parameters: from here an error redirects.
    if let Err((error, description)) = check_params(&params, &s.resource) {
        return Err(End::Redirect(error_location(
            &params,
            &s.issuer,
            error,
            description,
        )));
    }
    let redirect = url::Url::parse(&params.redirect_uri).expect("a checked redirect URI parses");
    let loopback = cimd::is_loopback(&redirect);
    let ready = Ready {
        assurance: Assurance::of(client.kind, loopback),
        client,
        params,
    };
    // 5. A remembered consent: a grant, no prompt but none, and not a loopback redirect.
    let prompt = ready.params.prompt.as_deref();
    if !loopback && matches!(prompt, None | Some("none")) {
        let (u, client_id) = (user.to_owned(), ready.client.client_id.clone());
        let remembered = state
            .db
            .run(move |st| match st.client(&client_id)? {
                Some(c) => st.grant_of(&u, &c.id),
                None => Ok(None),
            })
            .await
            .map_err(End::failed)?;
        if let Some(grant) = remembered {
            client_row(state, &ready.client)
                .await
                .map_err(End::failed)?;
            return Err(match issue_code(s, user, &ready, &grant) {
                Ok(location) => End::Redirect(location),
                Err(end) => end,
            });
        }
    }
    // 6. prompt=none needs a remembered consent.
    if prompt == Some("none") {
        return Err(End::Redirect(error_location(
            &ready.params,
            &s.issuer,
            "consent_required",
            "the user hasn't consented to this app",
        )));
    }
    // 7. The consent answer.
    let (u, p) = (user.to_owned(), Principal::User(user.to_owned()));
    let (found_user, targets) = state
        .db
        .run(move |st| Ok((st.user(&u)?, st.usable_targets(&p)?)))
        .await
        .map_err(End::failed)?;
    let host = match ready.client.kind {
        ClientKind::Cimd => url::Url::parse(&ready.client.client_id)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned)),
        ClientKind::Registered => None,
    };
    let answer = json!({
        "state": "consent",
        "client": {
            "client_id": ready.client.client_id,
            "kind": ready.client.kind.as_str(),
            "name": ready.client.name,
            "host": host,
            "redirect_host": cimd::redirect_host(&redirect),
            "loopback": loopback,
        },
        "assurance": ready.assurance.as_str(),
        "user": {"email": found_user.and_then(|u| u.email)},
        "targets": targets.into_iter().map(|(name, _)| name).collect::<Vec<_>>(),
        "scope": SCOPE,
    });
    Ok((answer, ready))
}

/// A decision: `allow`, with the targets it narrows the grant to (`None` for all), or `deny`.
pub(crate) enum Decision {
    Allow(Option<Vec<String>>),
    Deny,
}

/// The most targets a consent narrows a grant to.
pub(crate) const MAX_CONSENT_TARGETS: usize = 32;

/// `decided` on request `id`, in the consent state for `user`: `allow` makes or keeps the grant,
/// with its targets, and issues a code; `deny` gives `access_denied`. Either ends in the
/// [`End::Redirect`] the page navigates to. A narrowed target the consent answer didn't list
/// leaves the request waiting, so the page can send another decision.
pub(crate) async fn decide_as(state: &AppState, user: &str, id: &str, decided: Decision) -> End {
    let s = server(state);
    let Some(held) = s.requests.read(id) else {
        return End::Unknown;
    };
    let Request::Consent {
        user: bound,
        answer,
        ..
    } = &held.value
    else {
        return End::Unknown;
    };
    if bound != user {
        return End::Unknown;
    }
    // Each narrowed target is one the consent answer listed: the user's.
    if let Decision::Allow(Some(names)) = &decided {
        let offered = answer["targets"].as_array().map_or(&[][..], Vec::as_slice);
        if let Some(bad) = names.iter().find(|n| !offered.iter().any(|o| o == *n)) {
            return End::NotYours(bad.clone());
        }
    }
    // Taken once: of two decisions at once, on one node or two, one goes on.
    if !s.requests.replace(id, &held, None) {
        return End::Unknown;
    }
    let Request::Consent { ready, .. } = held.value else {
        unreachable!("matched above");
    };
    match decided {
        Decision::Allow(targets) => match allowed(state, s, user, &ready, targets).await {
            Ok(location) => End::Redirect(location),
            Err(end) => end,
        },
        Decision::Deny => End::Redirect(error_location(
            &ready.params,
            &s.issuer,
            "access_denied",
            "the user denied the request",
        )),
    }
}

/// An `allow`: the client's row, the grant (made at the first, audited) with `targets`, then a
/// code.
async fn allowed(
    state: &AppState,
    s: &Server,
    user: &str,
    ready: &Ready,
    targets: Option<Vec<String>>,
) -> Result<String, End> {
    let client = client_row(state, &ready.client)
        .await
        .map_err(End::failed)?;
    let (u, assurance) = (user.to_owned(), ready.assurance);
    let (grant, new) = state
        .db
        .run(move |st| st.consent(&u, &client, assurance, targets.as_deref(), store::now()))
        .await
        .map_err(End::failed)?;
    if new {
        tracing::info!(
            user = %user,
            client_id = %grant.client_id,
            assurance = assurance.as_str(),
            "consent granted"
        );
    }
    issue_code(s, user, ready, &grant)
}

// ---------------------------------------------------------------------------------------------
// Grants

/// After a grant was revoked by its user or by a replay: the log line, and the client
/// principal's open agent sessions closed. Their jobs keep running.
pub(crate) fn revoked_grant(state: &AppState, grant: &Grant, reason: Revocation) {
    if reason == Revocation::Replay {
        tracing::warn!(
            grant = %grant.id,
            client_id = %grant.client_id,
            reason = reason.as_str(),
            "grant revoked"
        );
    }
    tracing::info!(
        user = %grant.user_id,
        client_id = %grant.client_id,
        reason = reason.as_str(),
        "consent revoked"
    );
    let closed = state.agents.close_all(&grant.principal());
    if closed > 0 {
        tracing::info!(principal = %grant.principal(), count = closed, "agent sessions closed");
    }
}
