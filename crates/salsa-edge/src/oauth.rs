//! Service principals at the edge: the token endpoint, the
//! one check every agent request goes through, and `--dev`'s dev principal.
//!
//! - **`POST /oauth/token`** ([`token`]): the client credentials grant, with a `private_key_jwt`
//!   client assertion and a DPoP proof. It mints an access token only after both pass, bound to
//!   the proof's key.
//! - **Agent requests** ([`authenticate`]): `/api/v1`, `/mcp` and the dev probe each call it
//!   after their `Origin` check: the access token (checks 1–7), then the proof for this
//!   request and this token, then in login mode the principal in the store (check 8).
//! - **The dev principal** ([`write_dev_principal`]): a key made at every `--dev` start, written
//!   with `dev-agent.json` to the state directory, where the CLIs find them.
//! - **Logs:** `token issued`, `token refused` and `request refused`, with the check and the
//!   reason. Never a token, an assertion, a proof or a key: `jti`s and thumbprints aren't secrets.
//!
//! Login mode is also the MCP authorization server for hosted clients: [`server`]
//! (discovery, `/oauth/authorize`, the consent and grants APIs), [`grants`] (the token
//! endpoint's `authorization_code` and `refresh_token`), [`cimd`] (fetching Client ID Metadata
//! Documents through the dialer's egress), and [`authenticate_mcp`], `/mcp`'s Bearer path.

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{ALLOW, AUTHORIZATION, HOST};
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::oauth::client::{AgentFile, ClientKey, pkcs8_pem};
use salsa_control::oauth::{ACCESS_TOKEN_TTL_S, access, assertion, client_token, connector, dpop};
use salsa_control::ticket::Jwk;
use serde_json::json;

use crate::AppState;
use crate::api::{ApiError, Code};

#[cfg(test)]
mod admin_views_tests;
pub(crate) mod cimd;
#[cfg(test)]
mod cluster_tests;
#[cfg(test)]
mod connector_tests;
pub(crate) mod connectors;
#[cfg(test)]
mod consent_tests;
pub(crate) mod grants;
#[cfg(test)]
mod hosted_tests;
#[cfg(test)]
mod mine_tests;
#[cfg(test)]
mod older_tests;
pub(crate) mod server;
#[cfg(test)]
mod tests;

/// The largest token request body.
pub const MAX_TOKEN_BODY: usize = 8 * 1024;

/// `--dev`'s agent file, in the state directory.
pub const DEV_AGENT_FILE: &str = "dev-agent.json";
/// `--dev`'s dev principal's key, in the state directory.
pub const DEV_AGENT_KEY_FILE: &str = "dev-agent-key.pem";
/// The dev token's old file: deleted at start when an earlier build left one.
pub const OLD_DEV_API_FILE: &str = "dev-api.json";

/// The dev principal's name, and its tokens' `sub`.
pub const DEV_PRINCIPAL: &str = "dev";

const DPOP: HeaderName = HeaderName::from_static("dpop");

/// `https://` (`http://` on a plain-HTTP loopback edge) + the request's `Host` + `path`: the URL a
/// proof's `htu` and an assertion's `aud` name. In login mode `request_checks` has refused any
/// Host but the public URL's.
fn request_url(state: &AppState, headers: &HeaderMap, path: &str) -> String {
    let host = headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    format!("{}://{host}{path}", state.http_scheme())
}

/// Every value of the header `name`.
fn values(headers: &HeaderMap, name: impl axum::http::header::AsHeaderName) -> Vec<&[u8]> {
    headers.get_all(name).iter().map(|v| v.as_bytes()).collect()
}

// ---------------------------------------------------------------------------------------------
// The token endpoint

/// An OAuth error answer (RFC 6749 §5.2): `{"error", "error_description"}`.
pub(crate) fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    (
        status,
        Json(json!({"error": error, "error_description": description})),
    )
        .into_response()
}

/// A refusal of the token request itself, before the assertion: logged with check `request`.
fn bad_request(status: StatusCode, error: &str, description: &str) -> Response {
    tracing::warn!(
        check = "request",
        reason = "request",
        error,
        "token refused"
    );
    oauth_error(status, error, description)
}

/// An agent's credential refused, for the audit log, bounded as every
/// refused try is (`crate::audit`): which check, why, and the principal it named once its
/// signature verified. A token that is missing or merely expired isn't audited: a client's first
/// call, which learns from the refusal how to get one, and an agent's next after its token's hour.
pub(crate) fn audit_refused(
    state: &AppState,
    check: &'static str,
    reason: &'static str,
    principal: Option<&str>,
) {
    if matches!(reason, "missing" | "expired") && check != "dpop" {
        return;
    }
    state.audit.refused(crate::audit::Attempt {
        kind: crate::audit::Refused::Credential(check),
        actor: principal.unwrap_or(crate::audit::ANONYMOUS).to_owned(),
        address: crate::Peer::address(),
        reason: reason.to_owned(),
    });
}

/// A store call that failed: logged, and 500 `server_error`; or, when the store is away or was
/// busy past its timeout, 503 `temporarily_unavailable`.
fn store_failed(e: anyhow::Error) -> Response {
    if salsa_control::store::is_passing(&e) {
        tracing::warn!(error = %format!("{e:#}"), "a store call failed: the store is busy or away");
        return store_unavailable(true);
    }
    tracing::error!(error = %format!("{e:#}"), "a store call failed");
    store_unavailable(false)
}

/// The token endpoint's answer when the store couldn't do its part (read a principal, record an
/// assertion's or a proof's use): 503 `temporarily_unavailable` while it is away, which the same
/// request may pass once it is back, else 500 `server_error`. Not a refusal of the client's
/// credentials, so neither logged nor audited as one: the store's own log line says it.
fn store_unavailable(away: bool) -> Response {
    if away {
        return oauth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "temporarily_unavailable",
            crate::api::STORE_AWAY,
        );
    }
    oauth_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "server_error",
        "the store failed",
    )
}

/// Any method but POST at `/oauth/token`.
pub(crate) async fn token_method_not_allowed() -> Response {
    let mut response = oauth_error(
        StatusCode::METHOD_NOT_ALLOWED,
        "invalid_request",
        "the token endpoint takes only POST",
    );
    response
        .headers_mut()
        .insert(ALLOW, axum::http::HeaderValue::from_static("POST"));
    response
}

/// The form's parameters, each sent at most once: the name of one sent twice is the error.
fn form(body: &[u8]) -> Result<std::collections::HashMap<String, String>, String> {
    let mut params = std::collections::HashMap::new();
    for (name, value) in url::form_urlencoded::parse(body) {
        if params
            .insert(name.clone().into_owned(), value.into_owned())
            .is_some()
        {
            return Err(name.into_owned());
        }
    }
    Ok(params)
}

/// `POST /oauth/token`.
pub(crate) async fn token(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // 1. The body: at most 8 KiB, a form.
    let body = match crate::api::read_body(&headers, body, MAX_TOKEN_BODY).await {
        Ok(body) => body,
        Err(e) if e.code == Code::TooLarge => {
            return bad_request(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request",
                &format!("the body exceeds {MAX_TOKEN_BODY} bytes"),
            );
        }
        Err(e) => return bad_request(StatusCode::BAD_REQUEST, "invalid_request", &e.message),
    };
    let Some(params) = std::str::from_utf8(&body)
        .ok()
        .and_then(|b| form(b.as_bytes()).ok())
    else {
        return bad_request(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the body must be a form (application/x-www-form-urlencoded) that sends each parameter once",
        );
    };
    let param = |name: &str| params.get(name).map(String::as_str);
    // 2. The grant.
    match param("grant_type") {
        None => {
            return bad_request(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "grant_type is missing",
            );
        }
        Some("client_credentials") => {}
        // Login mode's grants for hosted MCP clients.
        Some("authorization_code") if state.authz.is_some() => {
            return grants::authorization_code(&state, &headers, &params).await;
        }
        Some("refresh_token") if state.authz.is_some() => {
            return grants::refresh_token(&state, &headers, &params).await;
        }
        Some(_) => {
            return bad_request(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
                if state.authz.is_some() {
                    "grant_type must be client_credentials, authorization_code or refresh_token"
                } else {
                    "the only grant_type is client_credentials"
                },
            );
        }
    }
    // 3. The client assertion.
    let endpoint = request_url(&state, &headers, "/oauth/token");
    let input = assertion::Input {
        assertion_type: param("client_assertion_type"),
        assertion: param("client_assertion"),
        client_id: param("client_id"),
        endpoint: &endpoint,
    };
    let assertions = &state.oauth.assertions;
    // The id of the principal `iss` named, for the audit log's actor: a refusal names it by name.
    let mut named = None;
    let checked = match &state.dev_principal {
        Some(dev) => Ok(assertions.check(&input, |iss| {
            (iss == DEV_PRINCIPAL).then(|| assertion::Client {
                id: DEV_PRINCIPAL.to_owned(),
                jwk: dev.clone(),
                principal: Principal::Dev,
            })
        })),
        None => match assertions.parse(&input) {
            Err(refused) => Ok(Err(refused)),
            Ok(parsed) => {
                let iss = parsed.iss().to_owned();
                state
                    .db
                    .run(move |s| s.principal_named(&iss))
                    .await
                    .map(|found| {
                        named = found.as_ref().map(|p| p.id.clone());
                        let client = found.map(|p| assertion::Client {
                            id: p.id.clone(),
                            jwk: p.jwk,
                            principal: Principal::Service(p.id),
                        });
                        assertions.verify(parsed, &input, client)
                    })
            }
        },
    };
    let verified = match checked {
        Ok(Ok(verified)) => verified,
        Ok(Err(refused))
            if matches!(
                refused.reason,
                assertion::Reason::StoreAway | assertion::Reason::Unrecorded
            ) =>
        {
            return store_unavailable(refused.reason == assertion::Reason::StoreAway);
        }
        Ok(Err(refused)) => {
            tracing::warn!(
                check = "client",
                reason = refused.reason.as_str(),
                principal = refused.principal.as_deref().map(tracing::field::display),
                "token refused"
            );
            // Its signature verified when the refusal names a principal: in `--dev`, `dev`.
            let actor = refused
                .principal
                .as_deref()
                .map(|name| named.as_deref().unwrap_or(name));
            audit_refused(&state, "client", refused.reason.as_str(), actor);
            return oauth_error(
                StatusCode::UNAUTHORIZED,
                "invalid_client",
                &format!(
                    "the client assertion was refused: {}",
                    assertion_description(refused.reason)
                ),
            );
        }
        Err(e) => return store_failed(e),
    };
    // 4. The proof, for this URL, with no token.
    let request = dpop::Request {
        method: "POST",
        url: &endpoint,
        token: None,
    };
    let proven = match state.oauth.proofs.check(&values(&headers, DPOP), &request) {
        Ok(proven) => proven,
        Err(reason @ (dpop::Reason::StoreAway | dpop::Reason::Unrecorded)) => {
            return store_unavailable(reason == dpop::Reason::StoreAway);
        }
        Err(reason) => {
            tracing::warn!(
                check = "dpop",
                reason = reason.as_str(),
                principal = %verified.name,
                "token refused"
            );
            audit_refused(
                &state,
                "dpop",
                reason.as_str(),
                Some(verified.principal.id()),
            );
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_dpop_proof",
                &format!("the DPoP proof was refused: {}", proof_description(reason)),
            );
        }
    };
    // 5. A token for the principal, bound to the proof's key.
    let minted = state
        .oauth
        .tokens
        .mint(verified.principal.id(), &proven.jkt);
    tracing::info!(
        principal = %verified.name,
        jti = %minted.jti,
        jkt = %proven.jkt,
        "token issued"
    );
    (
        StatusCode::OK,
        Json(json!({
            "access_token": minted.token.as_str(),
            "token_type": "DPoP",
            "expires_in": ACCESS_TOKEN_TTL_S,
        })),
    )
        .into_response()
}

/// What an assertion's refusal says, naming the check.
fn assertion_description(reason: assertion::Reason) -> &'static str {
    use assertion::Reason::*;
    match reason {
        Missing => {
            "send client_assertion_type urn:ietf:params:oauth:client-assertion-type:jwt-bearer and a client_assertion"
        }
        Malformed => "client_assertion must be a compact JWS signed with ES256, with no crit",
        Client => "its iss names no service principal of this server",
        Signature => "its signature isn't by the principal's key",
        Claims => {
            "its claims must be iss and sub the principal, aud, an integer exp at most 300 s ahead, a jti of 1-128 bytes, and iat and nbf, if sent, at most 60 s ahead; client_id, if sent, must equal iss"
        }
        Audience => "its aud isn't this token endpoint's URL",
        Expired => "it has expired",
        Replayed => "its jti was used before",
        StoreAway | Unrecorded => "its use couldn't be recorded",
    }
}

/// What a proof's refusal says, naming the check.
fn proof_description(reason: dpop::Reason) -> &'static str {
    use dpop::Reason::*;
    match reason {
        Missing => "send exactly one DPoP header",
        Malformed => "the DPoP header must be a compact JWS of at most 8,192 bytes",
        Header => {
            "its header must have typ dpop+jwt, alg ES256 and jwk a P-256 public key, and no crit"
        }
        Signature => "its signature isn't by its jwk",
        Claims => {
            "its claims must be a jti of 1-128 bytes, htm, htu, an integer iat, and at a resource ath"
        }
        Htm => "its htm isn't the request's method",
        Htu => "its htu isn't the request's URL",
        Iat => "its iat is more than 60 s from now",
        Ath => "its ath isn't the access token's hash",
        Key => "its key isn't the one the access token is bound to",
        Replayed => "it was used before",
        StoreAway | Unrecorded => "its use couldn't be recorded",
    }
}

// ---------------------------------------------------------------------------------------------
// Agent requests

/// Why an agent request was refused, or `/mcp`'s Bearer token.
#[derive(Debug)]
pub(crate) enum Refusal {
    Token(access::Reason),
    Proof(dpop::Reason),
    /// A hosted client's Bearer token, at `/mcp` in login mode.
    Bearer(client_token::Reason),
    /// A connector token, at `/mcp` in login mode.
    Connector(connector::Reason),
    /// The store failed.
    Internal(anyhow::Error),
    /// The store is away, so the proof's use couldn't be recorded,
    /// or the token was signed by a key of another node's this one couldn't read: not a refusal
    /// of the credentials, and the same call may pass once it is back.
    StoreAway,
}

impl Refusal {
    /// `WWW-Authenticate`'s value, for a DPoP refusal.
    pub(crate) fn www_authenticate(&self) -> &'static str {
        match self {
            Self::Token(reason) if reason.no_token() => "DPoP algs=\"ES256\"",
            Self::Token(_) => "DPoP error=\"invalid_token\", algs=\"ES256\"",
            Self::Proof(_) => "DPoP error=\"invalid_dpop_proof\", algs=\"ES256\"",
            Self::Bearer(_) | Self::Connector(_) | Self::Internal(_) | Self::StoreAway => "",
        }
    }

    /// `/mcp`'s `WWW-Authenticate` fields, in order. In login mode (`prm`, the protected resource
    /// metadata's URL), a request with no token, two, or another scheme gets the Bearer challenge
    /// then the DPoP one; a bad Bearer token, Bearer's `invalid_token`. A DPoP refusal keeps its
    /// own challenge.
    pub(crate) fn mcp_challenges(&self, prm: Option<&str>) -> Vec<String> {
        match (self, prm) {
            (Self::Bearer(reason), Some(prm)) if reason.no_token() => vec![
                format!(
                    "Bearer resource_metadata=\"{prm}\", scope=\"{}\"",
                    client_token::SCOPE
                ),
                "DPoP algs=\"ES256\"".to_owned(),
            ],
            (Self::Bearer(_) | Self::Connector(_), Some(prm)) => vec![format!(
                "Bearer error=\"invalid_token\", resource_metadata=\"{prm}\""
            )],
            _ => vec![self.www_authenticate().to_owned()],
        }
    }

    /// What the answer says, naming the check.
    pub(crate) fn message(&self, what: &str) -> String {
        match self {
            Self::Token(reason) if reason.no_token() => format!(
                "{what} needs Authorization: DPoP <token> and a DPoP proof (see POST /oauth/token)"
            ),
            Self::Token(access::Reason::Principal) => {
                "the access token's service principal no longer exists".to_owned()
            }
            Self::Token(reason) => format!("the access token was refused ({})", reason.as_str()),
            Self::Proof(reason) => format!(
                "the DPoP proof was refused ({}): {}",
                reason.as_str(),
                proof_description(*reason)
            ),
            Self::Bearer(reason) if reason.no_token() => format!(
                "{what} needs Authorization: Bearer <token> (see the protected resource metadata)"
            ),
            Self::Bearer(client_token::Reason::Grant) => {
                "the token's grant was revoked: authorize the app again".to_owned()
            }
            Self::Bearer(reason) => format!("the token was refused ({})", reason.as_str()),
            Self::Connector(connector::Reason::Unknown) => {
                "the connector token was refused (unknown): it was revoked, or never existed"
                    .to_owned()
            }
            Self::Connector(reason) => {
                format!("the connector token was refused ({})", reason.as_str())
            }
            Self::Internal(_) => "the store failed".to_owned(),
            Self::StoreAway => crate::api::STORE_AWAY.to_owned(),
        }
    }

    /// The store's part, when it is why: 503 `store_away` while it is away, which the same call
    /// may pass once it is back, else 500 `internal` (logged). `None` for refused credentials.
    pub(crate) fn store_error(&self) -> Option<ApiError> {
        match self {
            Self::Internal(e) => Some(ApiError::store_or(e, || {
                tracing::error!(error = %format!("{e:#}"), "a store call failed");
                ApiError::new(Code::Internal, "the store failed")
            })),
            Self::StoreAway => Some(ApiError::new(Code::StoreAway, crate::api::STORE_AWAY)),
            _ => None,
        }
    }

    /// The API's answer: 401 `unauthenticated` with `WWW-Authenticate`, or [`Self::store_error`]'s.
    pub(crate) fn api_response(self) -> Response {
        self.response_as(crate::api::Format::Envelope)
    }

    /// [`Self::api_response`] in `format`: problem details for the operations under the
    /// conventions.
    pub(crate) fn response_as(self, format: crate::api::Format) -> Response {
        if let Some(e) = self.store_error() {
            return e.response_as(format);
        }
        let www = self.www_authenticate();
        let mut response =
            ApiError::new(Code::Unauthenticated, self.message("the request")).response_as(format);
        response.headers_mut().insert(
            axum::http::header::WWW_AUTHENTICATE,
            axum::http::HeaderValue::from_static(www),
        );
        response
    }
}

/// The one check of every agent request: the access token, then the
/// proof for this request and this token, then in login mode the principal. The principal it
/// acts for: the dev principal in `--dev`, else the token's service principal.
pub(crate) async fn authenticate(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Principal, Refusal> {
    let refused = |check: &'static str, reason: &'static str, sub: Option<&str>| {
        tracing::warn!(
            check,
            reason,
            principal = sub,
            method = %method,
            path = uri.path(),
            "request refused"
        );
        audit_refused(state, check, reason, sub);
    };
    // 3. The access token, checks 1–7.
    let authorization = values(headers, AUTHORIZATION);
    let token = state.oauth.tokens.check(&authorization).map_err(|r| {
        // Another node's key couldn't be read: no fault of the agent's, so not audited.
        if r.reason == access::Reason::StoreAway {
            return Refusal::StoreAway;
        }
        refused("token", r.reason.as_str(), r.sub.as_deref());
        Refusal::Token(r.reason)
    })?;
    // 4. The proof, for this request and this token.
    let url = request_url(state, headers, uri.path());
    let request = dpop::Request {
        method: method.as_str(),
        url: &url,
        token: Some(dpop::Bound {
            token: token.token,
            jkt: &token.jkt,
        }),
    };
    match state.oauth.proofs.check(&values(headers, DPOP), &request) {
        Ok(_) => {}
        // The store couldn't record the proof's use: no fault of the agent's, so not audited.
        Err(dpop::Reason::StoreAway) => return Err(Refusal::StoreAway),
        Err(dpop::Reason::Unrecorded) => {
            return Err(Refusal::Internal(anyhow::anyhow!(
                "a DPoP proof's use couldn't be recorded"
            )));
        }
        Err(reason) => {
            refused("dpop", reason.as_str(), Some(&token.sub));
            return Err(Refusal::Proof(reason));
        }
    }
    // 5. The principal still exists: login mode reads the store on every request.
    if state.dev_principal.is_some() {
        return Ok(Principal::Dev);
    }
    let sub = token.sub.clone();
    match state.db.run(move |s| s.principal_name(&sub)).await {
        Ok(Some(_)) => Ok(Principal::Service(token.sub)),
        Ok(None) => {
            refused(
                "token",
                access::Reason::Principal.as_str(),
                Some(&token.sub),
            );
            Err(Refusal::Token(access::Reason::Principal))
        }
        Err(e) => Err(Refusal::Internal(e)),
    }
}

/// `/mcp`'s check. In login mode, a request with exactly one
/// `Authorization` header whose scheme is `DPoP` goes to [`authenticate`]; one whose scheme is
/// `Bearer` and whose token starts with `salsa_ct_` is checked as a connector token
/// ([`connectors::authenticate`]); any other is checked as a hosted client's Bearer
/// token: checks 1–7, then its grant in the store, of its user and its client, whose `client_id`
/// is the token's actor (8). The principal acts for the user, as the client the token's `act`
/// names or the connector token's row, and nothing else does. In `--dev`, [`authenticate`].
pub(crate) async fn authenticate_mcp(
    state: &AppState,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Principal, Refusal> {
    let Some(server) = &state.authz else {
        return authenticate(state, method, uri, headers).await;
    };
    let authorization = values(headers, AUTHORIZATION);
    if let [value] = authorization[..]
        && value
            .split(|&b| b == b' ')
            .next()
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case(access::SCHEME.as_bytes()))
    {
        return authenticate(state, method, uri, headers).await;
    }
    if let [value] = authorization[..]
        && let Some(token) = connectors::token_of(value)
    {
        return connectors::authenticate(state, server, token, method, uri).await;
    }
    let refused = |reason: client_token::Reason| {
        // Another node's key couldn't be read: no fault of the client's, so not audited.
        if reason == client_token::Reason::StoreAway {
            return Refusal::StoreAway;
        }
        tracing::warn!(
            check = "token",
            reason = reason.as_str(),
            method = %method,
            path = uri.path(),
            "request refused"
        );
        audit_refused(state, "token", reason.as_str(), None);
        Refusal::Bearer(reason)
    };
    // 1–7. The token.
    let checked = server
        .client_tokens
        .check(&authorization)
        .map_err(refused)?;
    // 8. Its grant, read now.
    let subject = checked.subject;
    let (grant, user, client) = (
        subject.grant.clone(),
        subject.user.clone(),
        subject.client.clone(),
    );
    let live = state
        .db
        .run(move |s| s.live_grant(&grant, &user, &client))
        .await
        .map_err(Refusal::Internal)?;
    match live {
        Some(grant) if grant.client_id == subject.client_id => Ok(Principal::Client(Box::new(
            salsa_control::ClientPrincipal::new(subject, grant.targets),
        ))),
        _ => Err(refused(client_token::Reason::Grant)),
    }
}

// ---------------------------------------------------------------------------------------------
// The dev principal

/// Makes `--dev`'s dev principal: a new P-256 key, written to `<state>/dev-agent-key.pem` with
/// `<state>/dev-agent.json` naming `url` (each 0600, by a rename). `ca_file` is the dev
/// certificate, or null when `[tls]` names one. Its public key.
pub(crate) fn write_dev_principal(
    state_dir: &std::path::Path,
    url: &str,
    dev_cert: bool,
) -> anyhow::Result<Jwk> {
    std::fs::create_dir_all(state_dir)?;
    let der = ClientKey::generate_pkcs8();
    let key = ClientKey::from_pkcs8(&der).map_err(|e| anyhow::anyhow!(e))?;
    crate::tls::write_atomically(
        &state_dir.join(DEV_AGENT_KEY_FILE),
        pkcs8_pem(&der).as_bytes(),
        0o600,
    )?;
    let file = AgentFile {
        url: url.to_owned(),
        principal: DEV_PRINCIPAL.to_owned(),
        key_file: DEV_AGENT_KEY_FILE.to_owned(),
        // Relative to the state directory.
        ca_file: dev_cert.then(|| {
            let paths = crate::tls::DevCertPaths::new(std::path::Path::new(""));
            paths.cert.to_string_lossy().into_owned()
        }),
    };
    let mut json = serde_json::to_vec(&file)?;
    json.push(b'\n');
    let agent_file = state_dir.join(DEV_AGENT_FILE);
    crate::tls::write_atomically(&agent_file, &json, 0o600)?;
    let jwk = key.jwk().clone();
    tracing::info!(
        jkt = %jwk.thumbprint(),
        agent_file = %agent_file.display(),
        "dev principal ready"
    );
    Ok(jwk)
}

/// Deletes a `dev-api.json` an earlier build left in the state directory.
pub(crate) fn delete_old_dev_api_file(state_dir: &std::path::Path) {
    let old = state_dir.join(OLD_DEV_API_FILE);
    match std::fs::remove_file(&old) {
        Ok(()) => tracing::info!(file = %old.display(), "deleted the old dev token's file"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            tracing::warn!(file = %old.display(), error = %e, "couldn't delete the old dev token's file")
        }
    }
}

/// In-process tests' service principals: a key, a token for it, and each request's headers.
#[cfg(test)]
pub(crate) mod testing {
    use salsa_control::oauth::client::ClientKey;

    use crate::AppState;

    /// A principal's key and an access token bound to it.
    pub(crate) struct TestAgent {
        pub(crate) key: ClientKey,
        pub(crate) token: String,
    }

    impl TestAgent {
        /// A token minted for `sub` by `state`'s access keys, bound to a new key.
        pub(crate) fn new(state: &AppState, sub: &str) -> Self {
            let key = ClientKey::from_pkcs8(&ClientKey::generate_pkcs8()).unwrap();
            let token = state
                .oauth
                .tokens
                .mint(sub, &key.jwk().thumbprint())
                .token
                .to_string();
            Self { key, token }
        }

        /// `--dev`'s dev principal, with a new key in `state`.
        pub(crate) fn dev(state: &mut AppState) -> Self {
            let agent = Self::new(state, super::DEV_PRINCIPAL);
            state.dev_principal = Some(agent.key.jwk().clone());
            agent
        }

        /// A request's `Authorization` and `DPoP` headers, for `method` and `https://` + `host` +
        /// `path`.
        pub(crate) fn headers(
            &self,
            method: &str,
            host: &str,
            path: &str,
        ) -> [(&'static str, String); 2] {
            let path = path.split('?').next().unwrap_or(path);
            let proof = self.key.proof(
                method,
                &format!("https://{host}{path}"),
                Some(&self.token),
                salsa_control::store::now(),
            );
            [
                ("authorization", format!("DPoP {}", self.token)),
                ("dpop", proof.to_string()),
            ]
        }
    }
}
