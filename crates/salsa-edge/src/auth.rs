//! Login mode's sign-in: the OIDC start and callback, the
//! session and login cookies, and signing out. Who the browser is, is the API's `me`
//! (`GET /api/v1/me`).
//!
//! - **Without `[oidc]`** the OIDC routes stay, and send the browser to the
//!   app's sign-in with `login_error=login_unavailable`: people sign in with passkeys.
//! - **A user an admin turned off**: the callback updates their row, makes
//!   no session, and fails with `login_disabled`.
//!
//! - **The session cookie:** `__Host-salsa_session=TOKEN; Path=/; Secure; HttpOnly;
//!   SameSite=Strict; Max-Age=TTL`. Strict holds it back from cross-site navigations; the app
//!   learns its state from `GET /api/v1/me`.
//! - **The login cookie:** `__Host-salsa_login=FLOW; …; SameSite=Lax; Max-Age=600`. Lax, because
//!   the IdP's redirect back is a cross-site navigation.
//! - **On plain HTTP** (`--public-url http://localhost…`, a loopback listener alone) the cookies
//!   are `salsa_session`, `salsa_login` and `salsa_return`, without `Secure`: Safari keeps no
//!   `Secure` cookie on `http://localhost`, and no browser reliably keeps a `__Host-` one there
//!   (the quick start's fix). Each mode reads only its own names.
//! - **Logs** say who signed in and why a sign-in failed, never a cookie, a code, a token or a
//!   flow's values.
//! - **Audited**: a sign-in as `login.signed_in` and a sign-out as
//!   `login.ended`, with the store's change (`salsa_control::sessions`); a callback that fails as
//!   `login.failed`, with why and the address, bounded ([`refused`]).

use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use axum::Extension;
use axum::extract::State;
use axum::http::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::oidc::{self, BeginError, Callback, Provider};
use salsa_control::passkey::Passkeys;
use salsa_control::sessions::Method;
use salsa_control::store;
use zeroize::Zeroizing;

use crate::AppState;
use crate::api::{ApiError, Code};

/// The session cookie's name.
pub const SESSION_COOKIE: &str = "__Host-salsa_session";
/// The login (flow) cookie's name.
pub const LOGIN_COOKIE: &str = "__Host-salsa_login";
/// The web application's way back after a sign-in: the path, base64url.
pub const RETURN_COOKIE: &str = "__Host-salsa_return";

/// Which cookies the browser keeps: `Secure` ones with the `__Host-` prefix over HTTPS, or plain
/// ones on a plain-HTTP loopback listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Jar {
    Https,
    PlainHttp,
}

/// Salsa's three cookies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cookie {
    Session,
    Login,
    Return,
}

impl Jar {
    /// The jar of the edge's mode: plain HTTP only in login mode with an `http` public URL.
    pub(crate) fn of(state: &AppState) -> Self {
        if state.plain_http() {
            Self::PlainHttp
        } else {
            Self::Https
        }
    }

    /// `cookie`'s name in this jar.
    pub(crate) fn name(self, cookie: Cookie) -> &'static str {
        match (self, cookie) {
            (Self::Https, Cookie::Session) => SESSION_COOKIE,
            (Self::Https, Cookie::Login) => LOGIN_COOKIE,
            (Self::Https, Cookie::Return) => RETURN_COOKIE,
            (Self::PlainHttp, Cookie::Session) => "salsa_session",
            (Self::PlainHttp, Cookie::Login) => "salsa_login",
            (Self::PlainHttp, Cookie::Return) => "salsa_return",
        }
    }

    /// The value the request's `cookie` has in this jar, if it has one.
    pub(crate) fn get(self, headers: &HeaderMap, cookie: Cookie) -> Option<&str> {
        self::cookie(headers, self.name(cookie))
    }

    /// A `Set-Cookie` value with the cookie's attributes; `Secure` over HTTPS alone.
    pub(crate) fn set(
        self,
        cookie: Cookie,
        value: &str,
        same_site: &str,
        max_age: i64,
    ) -> HeaderValue {
        let name = self.name(cookie);
        let secure = match self {
            Self::Https => " Secure;",
            Self::PlainHttp => "",
        };
        HeaderValue::try_from(format!(
            "{name}={value}; Path=/;{secure} HttpOnly; SameSite={same_site}; Max-Age={max_age}"
        ))
        .expect("cookie values are base64url")
    }
}
/// How long a `return_to` waits for its callback, in seconds.
pub const RETURN_TTL_S: i64 = 3600;
/// The longest `return_to`, in bytes.
pub const MAX_RETURN_TO: usize = 1024;
/// Where a failed sign-in that came from the app lands, with `?login_error=CODE`.
const APP_SIGN_IN: &str = "/app/sign-in";

/// Login mode's settings, its OIDC provider, its passkeys' relying party and first run's code.
pub(crate) struct Login {
    /// The URL browsers use, without a trailing slash: `https://localhost:8444`.
    pub(crate) public_url: String,
    /// Its authority, lowercase, and whether its port is the scheme's own, 443 or 80 (then `Host`
    /// may omit it).
    authority: String,
    host: String,
    default_port: bool,
    /// Whether the public URL is `http://localhost…`: plain HTTP on a loopback listener.
    pub(crate) plain_http: bool,
    /// `[oidc]`'s provider: `None` without an identity provider.
    pub(crate) provider: Option<Provider>,
    /// The relying party (its ID is the public URL's host) and the passkey ceremonies.
    pub(crate) passkeys: Arc<Passkeys>,
    /// `[login] session_ttl_s`.
    pub(crate) ttl_s: i64,
    /// First run's code, made at each start and kept here alone.
    pub(crate) first_run: salsa_control::first_run::Code,
    /// The login sessions that stepped up with a passkey.
    pub(crate) step_ups: crate::step_up::StepUps,
}

impl Login {
    /// Login mode for `public_url`, with `[oidc]`'s provider when it has one.
    pub(crate) fn new(
        public_url: &str,
        settings: Option<Arc<oidc::Settings>>,
        ttl_s: i64,
        version: &str,
    ) -> Result<Self> {
        let oidc = settings
            .map(|settings| -> Result<_> {
                let http = oidc::http::HyperClient::new(&settings.extra_roots, version)?;
                Ok((settings, Box::new(http) as Box<dyn oidc::http::Http>))
            })
            .transpose()?;
        Self::with_http(public_url, oidc, ttl_s)
    }

    /// [`Self::new`], with the OIDC client's HTTP: a fake IdP's in tests.
    pub(crate) fn with_http(
        public_url: &str,
        oidc: Option<(Arc<oidc::Settings>, Box<dyn oidc::http::Http>)>,
        ttl_s: i64,
    ) -> Result<Self> {
        let url = url::Url::parse(public_url).context("the public URL")?;
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("the public URL {public_url} has no host"))?
            .to_ascii_lowercase();
        let plain_http = match url.scheme() {
            "https" => false,
            "http" if host == "localhost" => true,
            _ => bail!("the public URL {public_url} must be https, or http://localhost"),
        };
        let port = url.port_or_known_default().unwrap_or(443);
        let public_url = public_url.trim_end_matches('/').to_owned();
        let passkeys = Arc::new(Passkeys::new(&public_url, Arc::new(oidc::SystemClock))?);
        let provider = oidc.map(|(settings, http)| {
            Provider::new(
                settings,
                format!("{public_url}/auth/oidc/callback"),
                http,
                Arc::new(oidc::SystemClock),
            )
        });
        Ok(Self {
            authority: format!("{host}:{port}"),
            host,
            default_port: url.port().is_none(),
            plain_http,
            public_url,
            provider,
            passkeys,
            ttl_s,
            first_run: salsa_control::first_run::Code::generate(),
            step_ups: Default::default(),
        })
    }

    /// Its sign-ins in progress (OIDC flows, passkey ceremonies) and step-ups held in `shared`:
    /// one node begins, another finishes.
    pub(crate) fn on(mut self, shared: Arc<dyn salsa_control::shared::Shared>) -> Self {
        self.provider = self.provider.map(|p| p.shared(shared.clone()));
        let passkeys = Arc::into_inner(self.passkeys).expect("the passkeys aren't shared yet");
        self.passkeys = Arc::new(passkeys.shared(shared.clone(), Arc::new(oidc::SystemClock)));
        self.step_ups = crate::step_up::StepUps::on(shared);
        self
    }

    /// The public URL's host, lowercase.
    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    /// The public URL's authority as a browser writes it: without `:443` (or `:80`).
    pub(crate) fn browser_authority(&self) -> &str {
        if self.default_port {
            &self.host
        } else {
            &self.authority
        }
    }

    /// Whether `Host` names the public URL's authority: ASCII case-insensitive, with the port
    /// optional when it is the scheme's own.
    pub(crate) fn host_ok(&self, headers: &HeaderMap) -> bool {
        let Some(Ok(host)) = headers.get(axum::http::header::HOST).map(|h| h.to_str()) else {
            return false;
        };
        host.eq_ignore_ascii_case(&self.authority)
            || self.default_port && host.eq_ignore_ascii_case(&self.host)
    }

    /// Whether `Origin` is the public origin.
    pub(crate) fn origin_ok(&self, headers: &HeaderMap) -> bool {
        headers
            .get(axum::http::header::ORIGIN)
            .and_then(|o| o.to_str().ok())
            .is_some_and(|o| o.eq_ignore_ascii_case(&self.public_url))
    }
}

/// A signed-in request's session: who, how they signed in, since when and until when. Set by
/// the request checks.
#[derive(Debug, Clone)]
pub(crate) struct Authed {
    /// The sign-in's id (`ls-…`): a launch it makes carries it to its ticket, and the connection
    /// lasts as long as it does.
    pub(crate) login: String,
    pub(crate) user_id: String,
    /// `oidc`, `passkey`, or `guacamole_json` (a sign-in by Guacamole's encrypted JSON, whose
    /// user is the sign-in, `gj-…`).
    pub(crate) method: String,
    pub(crate) created_at: i64,
    pub(crate) expires_at: i64,
}

/// The live sign-in session the request's cookie names, if any: login mode's `login` routes, and
/// the API's `session` scheme.
pub(crate) async fn signed_in(state: &AppState, headers: &HeaderMap) -> Result<Option<Authed>> {
    let Some(token) = Jar::of(state).get(headers, Cookie::Session) else {
        return Ok(None);
    };
    let token = Zeroizing::new(token.to_owned());
    let found = state
        .db
        .run(move |s| {
            let now = store::now();
            match s.session(&token, now)? {
                Some(session) => Ok(Some(session)),
                // A sign-in by Guacamole's encrypted JSON.
                None => s.guacamole_json_session(&token, now),
            }
        })
        .await?;
    Ok(found.map(|session| Authed {
        login: session.id,
        user_id: session.user_id,
        method: session.method,
        created_at: session.created_at,
        expires_at: session.expires_at,
    }))
}

/// The value of the cookie `name`: the first one sent.
pub(crate) fn cookie<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

fn clear_login(jar: Jar) -> HeaderValue {
    jar.set(Cookie::Login, "", "Lax", 0)
}

fn see_other(location: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(
        LOCATION,
        HeaderValue::try_from(location).expect("a URL is a header value"),
    );
    response
}

pub(crate) fn login(state: &AppState) -> &Login {
    state
        .login
        .as_deref()
        .expect("the auth routes exist in login mode only")
}

/// 503: too many `what` (sign-ins, which are OIDC flows or passkey ceremonies, or launches) are
/// in progress.
pub(crate) fn too_many(what: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(CONTENT_TYPE, "text/plain; charset=utf-8")],
        format!("too many {what} in progress"),
    )
        .into_response()
}

/// Whether `path` is a `return_to` the app may come back to: 1–1,024
/// bytes of 0x21–0x7E but `\`; `/app/` or under it; no `//` and no `#`; and no `.` or `..` path
/// segment, nor one a browser reads as such (`%2e`, `.%2E`, …); and no encoded `/` or `\` (`%2F`,
/// `%5c`, …) before the query, so that no decoding on the way back can make `//` or a `\` of it.
pub fn valid_return_to(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_RETURN_TO
        || !path
            .bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && b != b'\\')
        || !path.starts_with("/app/")
        || path.contains("//")
        || path.contains('#')
    {
        return false;
    }
    let route = path.split_once('?').map_or(path, |(route, _)| route);
    let lower = route.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    route.split('/').all(|segment| {
        let dots = segment.to_ascii_lowercase().replace("%2e", ".");
        dots != "." && dots != ".."
    })
}

/// The `return_to` of `/auth/oidc/start`'s query: none, a valid path, or one refused.
fn return_to(uri: &Uri) -> Result<Option<String>, ()> {
    let query = uri.query().unwrap_or("");
    match url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == "return_to") {
        None => Ok(None),
        Some((_, v)) if valid_return_to(&v) => Ok(Some(v.into_owned())),
        Some(_) => Err(()),
    }
}

/// The return cookie's path, if the request has one that is still valid.
fn returning(jar: Jar, headers: &HeaderMap) -> Option<String> {
    let value = jar.get(headers, Cookie::Return)?;
    let bytes =
        base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, value).ok()?;
    String::from_utf8(bytes)
        .ok()
        .filter(|path| valid_return_to(path))
}

fn clear_return(jar: Jar) -> HeaderValue {
    jar.set(Cookie::Return, "", "Lax", 0)
}

/// `GET /auth/oidc/start`: a new flow in the login cookie, and a 303 to the IdP. With a
/// `return_to`, the return cookie too, and a failure goes to the app.
pub(crate) async fn start(State(state): State<AppState>, uri: Uri) -> Response {
    let Ok(back) = return_to(&uri) else {
        return (
            StatusCode::BAD_REQUEST,
            [(CONTENT_TYPE, "text/plain; charset=utf-8")],
            "return_to must be a path under /app/",
        )
            .into_response();
    };
    let Some(provider) = &login(&state).provider else {
        // No identity provider.
        let mut to = format!("{APP_SIGN_IN}?login_error=login_unavailable");
        if let Some(path) = back {
            to.push_str("&return_to=");
            to.extend(url::form_urlencoded::byte_serialize(path.as_bytes()));
        }
        return see_other(&to);
    };
    match provider.begin().await {
        Ok(begin) => {
            let jar = Jar::of(&state);
            let mut response = see_other(&begin.location);
            let headers = response.headers_mut();
            headers.insert(
                SET_COOKIE,
                jar.set(Cookie::Login, &begin.flow_id, "Lax", oidc::FLOW_TTL_S),
            );
            if let Some(path) = back {
                let value = base64::Engine::encode(
                    &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                    path.as_bytes(),
                );
                headers.append(
                    SET_COOKIE,
                    jar.set(Cookie::Return, &value, "Lax", RETURN_TTL_S),
                );
            }
            response
        }
        Err(BeginError::TooMany) => too_many("sign-ins"),
        Err(BeginError::Discovery(reason)) => {
            tracing::warn!(code = "login_failed", reason = %reason, "sign-in failed");
            see_other(&login_error_at(back.is_some(), "login_failed"))
        }
    }
}

/// A sign-in refused, for the audit log: `how` (`oidc` or `passkey`), whom it named (`None` for
/// no one), and why; from the request's address, bounded as every refused try is.
pub(crate) fn refused(state: &AppState, how: &'static str, who: Option<&str>, why: &str) {
    state.audit.refused(crate::audit::Attempt {
        kind: crate::audit::Refused::Login(how),
        actor: who.unwrap_or(crate::audit::ANONYMOUS).to_owned(),
        address: crate::Peer::address(),
        reason: why.to_owned(),
    });
}

/// Where a failed sign-in goes: the app's sign-in view when the browser came from the app,
/// else the server's root, which sends it there too.
fn login_error_at(to_app: bool, code: &str) -> String {
    if to_app {
        format!("{APP_SIGN_IN}?login_error={code}")
    } else {
        format!("/?login_error={code}")
    }
}

/// The callback's query: `state`, `code`, `error` and `iss`.
fn callback_params(uri: &Uri) -> Callback {
    let mut callback = Callback::default();
    for (k, v) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
        let slot = match k.as_ref() {
            "state" => &mut callback.state,
            "error" => &mut callback.error,
            "iss" => &mut callback.iss,
            "code" => {
                callback
                    .code
                    .get_or_insert_with(|| Zeroizing::new(v.into_owned()));
                continue;
            }
            _ => continue,
        };
        slot.get_or_insert_with(|| v.into_owned());
    }
    callback
}

/// `GET /auth/oidc/callback`, in the order of the checks (the provider's `finish`). Success upserts
/// the user, replaces any session the browser presented with a new one, and answers 303 to `/`;
/// every failure answers 303 to `/?login_error=CODE`. Both clear the login cookie. With a valid
/// return cookie, success goes to its path instead, and a failure to
/// `/app/sign-in?login_error=CODE`; a return cookie is always cleared.
pub(crate) async fn callback(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let login = login(&state);
    let Some(provider) = &login.provider else {
        return see_other(&format!("{APP_SIGN_IN}?login_error=login_unavailable"));
    };
    let jar = Jar::of(&state);
    let flow_id = jar.get(&headers, Cookie::Login);
    // The app's way back, validated again; the cookie is cleared either way.
    let had_return = jar.get(&headers, Cookie::Return).is_some();
    let back = returning(jar, &headers);
    let failed = |code: &str| {
        let mut response = see_other(&login_error_at(back.is_some(), code));
        let headers = response.headers_mut();
        headers.insert(SET_COOKIE, clear_login(jar));
        if had_return {
            headers.append(SET_COOKIE, clear_return(jar));
        }
        response
    };
    let identity = match provider.finish(flow_id, callback_params(&uri)).await {
        Ok(identity) => identity,
        Err(failure) => {
            tracing::warn!(code = failure.code.as_str(), reason = %failure.reason, "sign-in failed");
            refused(&state, "oidc", None, &failure.reason);
            return failed(failure.code.as_str());
        }
    };
    let presented = jar
        .get(&headers, Cookie::Session)
        .map(|c| Zeroizing::new(c.to_owned()));
    let ttl_s = login.ttl_s;
    let email = identity.email.clone().unwrap_or_default();
    let address = crate::Peer::address();
    let signed_in = state
        .db
        .run(move |s| {
            let now = store::now();
            let user = s.upsert_user(&identity, now)?;
            // A user turned off gets no session.
            if s.is_disabled(&user)? {
                return Ok(Err(user));
            }
            let token = s.sign_in(
                presented.as_deref().map(|p| p.as_str()),
                &user,
                Method::Oidc,
                ttl_s,
                now,
                &address,
            )?;
            Ok(Ok((user, token)))
        })
        .await;
    let (user, token) = match signed_in {
        Ok(Ok(signed_in)) => signed_in,
        Ok(Err(user)) => {
            tracing::warn!(code = "login_disabled", user = %user, "sign-in failed: an admin turned off this account");
            refused(&state, "oidc", Some(&user), DISABLED);
            return failed("login_disabled");
        }
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "sign-in failed: the store");
            return failed("login_failed");
        }
    };
    tracing::info!(user = %user, email = %email, method = "oidc", "signed in");
    let mut response = see_other(back.as_deref().unwrap_or("/"));
    let headers = response.headers_mut();
    headers.append(
        SET_COOKIE,
        jar.set(Cookie::Session, token.expose(), "Strict", ttl_s),
    );
    headers.append(SET_COOKIE, clear_login(jar));
    if had_return {
        headers.append(SET_COOKIE, clear_return(jar));
    }
    response
}

/// Why a sign-in of a person an admin turned off failed, in its `login.failed`.
pub(crate) const DISABLED: &str = "an admin turned off this account";

/// `POST /auth/logout`: deletes the session, audited, and clears its cookie (204). The SWP
/// connections its launches made detach within a pass of the login sweep (`access::sweep`): their
/// sessions linger for a resume by the same person, signed in again.
pub(crate) async fn logout(
    State(state): State<AppState>,
    Extension(authed): Extension<Authed>,
    headers: HeaderMap,
) -> Response {
    let jar = Jar::of(&state);
    let token = jar
        .get(&headers, Cookie::Session)
        .map(|c| Zeroizing::new(c.to_owned()));
    if let Some(token) = token {
        let ended = state
            .db
            .run(move |s| {
                let now = store::now();
                if s.sign_out(&token, now)? {
                    return Ok(Vec::new());
                }
                // A JSON sign-in's targets end with it.
                Ok(s.guacamole_json_sign_out(&token, now)?.unwrap_or_default())
            })
            .await;
        match ended {
            Ok(targets) => crate::guacamole_json::forget(&state, targets).await,
            Err(e) => return internal(e),
        }
    }
    tracing::info!(user = %authed.user_id, "signed out");
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(SET_COOKIE, jar.set(Cookie::Session, "", "Strict", 0));
    response
}

pub(crate) fn unauthenticated() -> Response {
    ApiError::new(Code::Unauthenticated, "sign in first").into_response()
}

pub(crate) fn forbidden() -> Response {
    ApiError::new(Code::Forbidden, "a cross-site request").into_response()
}

pub(crate) fn internal(e: anyhow::Error) -> Response {
    ApiError::store_failed(e).into_response()
}

#[cfg(test)]
#[path = "auth_return_tests.rs"]
mod return_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_parse() {
        let mut h = HeaderMap::new();
        h.append(
            COOKIE,
            HeaderValue::from_static("a=1; __Host-salsa_session=tok; b=2"),
        );
        h.append(
            COOKIE,
            HeaderValue::from_static("__Host-salsa_session=later"),
        );
        assert_eq!(cookie(&h, SESSION_COOKIE), Some("tok"));
        assert_eq!(cookie(&h, "b"), Some("2"));
        assert_eq!(cookie(&h, LOGIN_COOKIE), None);
        assert_eq!(
            Jar::Https.set(Cookie::Session, "v", "Strict", 5),
            "__Host-salsa_session=v; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=5"
        );
    }

    /// Plain HTTP's jar: no prefix and no `Secure`, which Safari drops on http://localhost; and
    /// each jar reads only its own names, so an HTTPS edge never takes a cookie an http page set.
    #[test]
    fn plain_http_cookies_have_no_prefix_and_no_secure() {
        assert_eq!(
            Jar::PlainHttp.set(Cookie::Session, "v", "Strict", 5),
            "salsa_session=v; Path=/; HttpOnly; SameSite=Strict; Max-Age=5"
        );
        assert_eq!(
            Jar::PlainHttp.set(Cookie::Login, "f", "Lax", 600),
            "salsa_login=f; Path=/; HttpOnly; SameSite=Lax; Max-Age=600"
        );
        assert_eq!(
            Jar::PlainHttp.set(Cookie::Return, "", "Lax", 0),
            "salsa_return=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"
        );
        let mut h = HeaderMap::new();
        h.append(
            COOKIE,
            HeaderValue::from_static("salsa_session=plain; __Host-salsa_login=secure"),
        );
        assert_eq!(Jar::PlainHttp.get(&h, Cookie::Session), Some("plain"));
        assert_eq!(Jar::Https.get(&h, Cookie::Session), None);
        assert_eq!(Jar::PlainHttp.get(&h, Cookie::Login), None);
        assert_eq!(Jar::Https.get(&h, Cookie::Login), Some("secure"));
    }

    #[test]
    fn the_public_url_says_the_scheme() {
        let plain = Login::with_http("http://localhost:8443", None, 60).unwrap();
        assert!(plain.plain_http);
        assert_eq!(plain.browser_authority(), "localhost:8443");
        let on_80 = Login::with_http("http://localhost", None, 60).unwrap();
        assert_eq!(on_80.browser_authority(), "localhost");
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("localhost:80"),
        );
        assert!(on_80.host_ok(&h));
        h.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("localhost:443"),
        );
        assert!(!on_80.host_ok(&h));
        assert!(
            !Login::with_http("https://localhost:8443", None, 60)
                .unwrap()
                .plain_http
        );
        for url in ["http://salsa.test:8443", "ws://localhost:8443"] {
            assert!(Login::with_http(url, None, 60).is_err(), "{url}");
        }
    }

    #[test]
    fn callback_query() {
        let uri: Uri = "/auth/oidc/callback?code=c%2B1&state=s&iss=https%3A%2F%2Fi&x=y&state=t"
            .parse()
            .unwrap();
        let cb = callback_params(&uri);
        assert_eq!(cb.code.as_deref().map(|c| c.as_str()), Some("c+1"));
        assert_eq!(cb.state.as_deref(), Some("s"), "the first value");
        assert_eq!(cb.iss.as_deref(), Some("https://i"));
        assert!(cb.error.is_none());
    }
}
