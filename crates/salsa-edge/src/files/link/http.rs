//! `/f/CODE`: the requests that come with a code, from a computer that is nobody Salsa knows.
//!
//! - `GET /f/CODE`: the page, or its text for what doesn't ask for HTML (curl, wget, PowerShell).
//! - `GET /f/CODE/get`: the file offered, or all of them as one ZIP; `/get/all` the ZIP, and
//!   `/get/OFFER-FILE` one file, with `Range`.
//! - `PUT /f/CODE/NAME`: a file to send back, in one request (`curl -T`). `POST /f/CODE`: a form's
//!   files, the same way.
//! - `POST /f/CODE/send`, then `GET` and `POST /f/CODE/send/ID`: files in parts, for the page's
//!   script ([`super::sent`]). `GET /f/CODE/list` waits for a change of what is offered.
//!
//! Every answer to a code that is wrong, over, closed or of a session that ended is the same 404.
//! The node that is asked finds the code in the store, and carries the request to the session's
//! node if that is another. Each request reads the target again as the person may use it now.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{Request, State};
use axum::http::header::{
    ACCEPT, ACCEPT_RANGES, ALLOW, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE,
    COOKIE, ETAG, HOST, IF_RANGE, LOCATION, RANGE, RETRY_AFTER, SET_COOKIE, USER_AGENT,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use salsa_control::shared::Shared;
use salsa_control::store::now;
use salsa_ipc::CopiedFile;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::download::{Wanted, range};
use super::super::push::BODY_IDLE;
use super::super::{disposition, zip::safe_path};
use super::form::Form;
use super::page::{self, Shown};
use super::read::Offered;
use super::sent::Sent;
use super::{Caller, KIND, Link, Refused, Row, Use, id_of, read_code, shown};
use crate::api::{ApiError, Code};
use crate::{AppState, Peer, app_api, relay};

const COOKIE_NAME: &str = "salsa-link";
/// How long a request waits for something to change, less than any proxy waits for an answer.
const LONG_POLL: Duration = Duration::from_secs(20);
/// The largest list of files to send, and the most files in it.
const MAX_LIST: usize = 1024 * 1024;
const MAX_SENT: usize = 1000;

/// The public path of a code, with what follows it: `/f/CODE/REST`.
fn parts(uri: &Uri) -> Option<(&str, &str)> {
    let rest = uri.path().strip_prefix("/f/")?;
    Some(rest.split_once('/').unwrap_or((rest, "")))
}

fn header(headers: &HeaderMap, name: impl Into<HeaderName>) -> &str {
    (headers.get(name.into()))
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// A browser's look ahead at an address nobody has opened yet.
fn looks_ahead(headers: &HeaderMap) -> bool {
    ["sec-purpose", "purpose", "x-moz"].iter().any(|name| {
        let value = header(headers, HeaderName::from_static(name));
        value.contains("prefetch") || value.contains("prerender") || value.contains("preview")
    })
}

fn caller(headers: &HeaderMap) -> Caller {
    let cookie = (headers.get_all(COOKIE).iter())
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value.to_owned());
    Caller {
        ip: Peer::current().map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |p| p.ip()),
        // The page's own requests come with the cookie.
        browser: header(headers, ACCEPT).contains("text/html") || cookie.is_some(),
        cookie,
    }
}

fn missing(browser: bool) -> Response {
    page::say(
        StatusCode::NOT_FOUND,
        browser,
        "This address isn't good",
        "It may be mistyped, or over: an address lives a short while, and ends with its session. \
         Ask in Salsa for a new one.",
    )
}

fn refused(browser: bool, error: &ApiError) -> Response {
    let status = match error.code {
        Code::Busy => StatusCode::SERVICE_UNAVAILABLE,
        Code::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        _ => StatusCode::BAD_REQUEST,
    };
    let mut response = page::say(status, browser, "That didn't work", &error.message);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        (response.headers_mut()).insert(RETRY_AFTER, HeaderValue::from_static("5"));
    }
    response
}

fn not_allowed(methods: &'static str) -> Response {
    let mut response = page::say(
        StatusCode::METHOD_NOT_ALLOWED,
        false,
        "This address doesn't take that",
        methods,
    );
    (response.headers_mut()).insert(ALLOW, HeaderValue::from_static(methods));
    response
}

fn told(value: &Value) -> Response {
    page::answer(StatusCode::OK, "application/json", value.to_string())
}

/// Every request below `/f/`.
pub(crate) async fn serve(State(state): State<AppState>, request: Request) -> Response {
    let (head, body) = request.into_parts();
    let caller = caller(&head.headers);
    let browser = header(&head.headers, ACCEPT).contains("text/html");
    let Some((typed, rest)) = parts(&head.uri) else {
        return missing(browser);
    };
    if !state.config.targets.files.links {
        return missing(browser);
    }
    let capped = !(state.config.targets.pre_auth.uncapped).contains(&caller.ip.to_canonical());
    let may_try = state.link_guesses.take(caller.ip, capped);
    let code = read_code(typed);
    let row = match &code {
        None => None,
        Some(code) => match state.db.peek(KIND, &id_of(code)) {
            Ok(found) => found
                .filter(|(_, ends_at)| *ends_at > now())
                .and_then(|(row, _)| serde_json::from_slice::<Row>(&row).ok()),
            Err(e) => {
                tracing::warn!("reading a file link: {e:#}");
                let busy = ApiError::new(Code::Busy, "Salsa can't look that up now: try again");
                return refused(browser, &busy);
            }
        },
    };
    // Without a try left, only who holds the code already gets on with it, and nobody learns
    // whether another code is good.
    let holds = (row.as_ref())
        .and_then(|r| r.holder.as_ref())
        .is_some_and(|h| h.is(&caller));
    if !may_try && !holds {
        let mut response = page::say(
            StatusCode::TOO_MANY_REQUESTS,
            browser,
            "Too many wrong addresses",
            "Wait a minute, then try again.",
        );
        (response.headers_mut()).insert(RETRY_AFTER, HeaderValue::from_static("60"));
        return response;
    }
    let (Some(code), Some(row)) = (code, row) else {
        return missing(browser);
    };
    if may_try {
        state.link_guesses.right(caller.ip, capped);
    }
    let link = (crate::hub::lookup(&state.sessions, &row.session))
        .filter(|hub| !hub.is_closed())
        .and_then(|hub| {
            let link = hub.files.as_ref()?.link.get()?.clone();
            Some((hub, link))
        });
    let Some((hub, link)) = link else {
        if relay::relayed(&head.headers) {
            return missing(browser);
        }
        let Some(node) = relay::session_or_agent_elsewhere(&state, &row.session).await else {
            return missing(browser);
        };
        let carried = relay::carry(&state, &node, &head.method, &head.uri, &head.headers, body);
        return match carried.await {
            Ok(answer) => answer,
            Err(relay::NotCarried::Gone) => missing(browser),
            Err(relay::NotCarried::Unreachable(_)) => {
                let busy = ApiError::new(Code::Busy, "Salsa is busy: try again shortly");
                refused(browser, &busy)
            }
        };
    };
    let (Some(files), Some(who)) = (hub.files.clone(), hub.opener.clone()) else {
        return missing(browser);
    };
    let name = files.whose.target.clone();
    let target = match state.db.run(move |s| s.usable_target(&who, &name)).await {
        Ok(Some(target)) if target.files.uploads() || target.files.downloads() => target,
        Ok(_) => return missing(browser),
        Err(e) => return refused(browser, &ApiError::store_failed(e)),
    };
    let asked = Asked {
        state: &state,
        link: &link,
        base: format!("/f/{}", shown(&code)),
        typed,
        rest,
        method: &head.method,
        uri: &head.uri,
        headers: &head.headers,
        caller,
        browser,
        gives: target.files.uploads(),
        takes: target.files.downloads(),
    };
    asked.serve(&id_of(&code), body).await
}

/// A request with a live code, on its session's node.
struct Asked<'a> {
    state: &'a AppState,
    link: &'a Arc<Link>,
    /// `/f/CODE`, as the code is shown.
    base: String,
    typed: &'a str,
    rest: &'a str,
    method: &'a Method,
    uri: &'a Uri,
    headers: &'a HeaderMap,
    caller: Caller,
    browser: bool,
    /// Whether the target takes files, and whether it gives them.
    gives: bool,
    takes: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    files: Vec<Listed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listed {
    name: String,
    size: u64,
    modified: Option<i64>,
}

impl Asked<'_> {
    async fn serve(self, id: &[u8; 32], body: Body) -> Response {
        let looks = self.method == Method::GET || self.method == Method::HEAD;
        if looks && looks_ahead(self.headers) {
            // The browser asks again when the person goes there.
            return refused(
                self.browser,
                &ApiError::new(Code::Busy, "This address isn't for a look ahead"),
            );
        }
        if self.browser && looks && format!("/f/{}", self.typed) != self.base {
            // The cookie is good below the address as it is shown.
            let rest = match self.rest {
                "" => String::new(),
                rest => format!("/{rest}"),
            };
            let mut response = page::say(StatusCode::SEE_OTHER, true, "Moved", "");
            if let Ok(v) = HeaderValue::from_str(&format!("{}{rest}", self.base)) {
                response.headers_mut().insert(LOCATION, v);
            }
            return response;
        }
        let takes = self.method != Method::HEAD;
        let brings = self.method == Method::PUT || self.method == Method::POST;
        // Nothing else has a use for a body, and a request that waits would hold it.
        let body = if brings {
            body
        } else {
            drop(body);
            Body::empty()
        };
        let (used, cookie) =
            match self
                .link
                .enter(id, &self.caller, takes, self.rest != "list", brings)
            {
                Ok(entered) => entered,
                Err(Refused::Gone) => return missing(self.browser),
                Err(Refused::Busy) => {
                    let busy = ApiError::new(Code::Busy, "too many requests at once");
                    return refused(self.browser, &busy);
                }
                Err(Refused::Taken) => {
                    return page::say(
                        StatusCode::FORBIDDEN,
                        self.browser,
                        "This address is open elsewhere already",
                        "It works only where it was opened first. If that wasn't you, close it in \
                     Salsa and make a new one.",
                    );
                }
            };
        let (base, plain_http) = (self.base.clone(), self.state.plain_http());
        let mut response = self.route(used, body).await;
        page::dress(&mut response);
        if let Some(secret) = cookie {
            let secure = if plain_http { "" } else { "; Secure" };
            let cookie =
                format!("{COOKIE_NAME}={secret}; Path={base}; HttpOnly; SameSite=Strict{secure}");
            if let Ok(v) = HeaderValue::from_str(&cookie) {
                response.headers_mut().append(SET_COOKIE, v);
            }
        }
        response
    }

    async fn route(&self, used: Use, body: Body) -> Response {
        let looks = self.method == Method::GET || self.method == Method::HEAD;
        if self.method == Method::PUT {
            return self.put(&used, body).await;
        }
        match self.rest.trim_end_matches('/') {
            "" if looks => self.show(),
            "" if self.method == Method::POST => self.form(&used, body).await,
            "" => not_allowed("GET, POST, PUT"),
            "list" if looks => self.list(&used).await,
            "send" if self.method == Method::POST => self.send(body).await,
            rest => {
                if let Some(rest) = rest.strip_prefix("send/") {
                    return self.part(rest, body).await;
                }
                let what = match rest {
                    "get" => None,
                    _ => rest.strip_prefix("get/"),
                };
                match (rest == "get" || what.is_some(), looks) {
                    (true, true) => self.get(what, used),
                    (true, false) => not_allowed("GET"),
                    _ => missing(self.browser),
                }
            }
        }
    }

    fn files(&self) -> Vec<Offered> {
        if self.gives {
            self.link.offered()
        } else {
            Vec::new()
        }
    }

    fn show(&self) -> Response {
        let seen = *self.link.offered.borrow();
        let files = self.files();
        let authority = match &self.state.login {
            Some(login) => login.browser_authority().to_owned(),
            None => header(self.headers, HOST).to_owned(),
        };
        let shown = Shown {
            base: &self.base,
            url: &format!("{}://{authority}{}", self.state.http_scheme(), self.base),
            files: self.gives.then_some((&files[..], seen)),
            takes: self.takes,
            self_signed: super::self_signed(self.state).is_some(),
            windows: header(self.headers, USER_AGENT).contains("Windows"),
        };
        if self.browser {
            page::page(&shown)
        } else {
            page::text(&shown)
        }
    }

    fn only(&self, direction: &str) -> Response {
        page::say(
            StatusCode::FORBIDDEN,
            self.browser,
            "Not allowed",
            &format!("This address doesn't {direction} files: Salsa's administrator set that."),
        )
    }

    /// `/list?seen=N`: the files offered, once they aren't those of the `N`th change. A page that
    /// waits doesn't keep the address alive.
    async fn list(&self, used: &Use) -> Response {
        let seen = query(self.uri, "seen").and_then(|v| v.parse::<u64>().ok());
        let mut offered = self.link.offered.subscribe();
        let changed = offered.wait_for(|now| Some(*now) != seen);
        tokio::select! {
            _ = tokio::time::timeout(LONG_POLL, changed) => {}
            () = used.closed.cancelled() => return missing(false),
        }
        let seen = *self.link.offered.borrow();
        let files: Vec<Value> = (self.files().iter())
            .map(|f| json!({"id": f.id(), "name": page::plain(&f.file.path), "size": f.file.size}))
            .collect();
        told(&json!({"seen": seen, "files": files}))
    }

    fn get(&self, what: Option<&str>, used: Use) -> Response {
        if !self.gives {
            return self.only("give");
        }
        let mut files = self.files();
        let one = match what {
            None if files.len() == 1 => files.pop(),
            None | Some("all") => None,
            Some(id) => match files.iter().position(|f| f.id() == id) {
                Some(at) => Some(files.swap_remove(at)),
                None => return self.nothing(),
            },
        };
        let head = self.method == Method::HEAD;
        let mut headers = HeaderMap::new();
        let Some(of) = one else {
            if files.is_empty() {
                return self.nothing();
            }
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/zip"));
            headers.insert(
                CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"files.zip\""),
            );
            let body = match head {
                true => Body::empty(),
                false => self.link.give_all(files, used),
            };
            return (headers, body).into_response();
        };
        let (size, tag) = (of.file.size, of.tag());
        let held = header(self.headers, IF_RANGE);
        let wanted = match header(self.headers, RANGE) {
            "" => Wanted::Whole,
            asked if held.is_empty() || held == tag => range(asked, size),
            _ => Wanted::Whole,
        };
        let (status, from, end) = match wanted {
            Wanted::Whole => (StatusCode::OK, 0, size),
            Wanted::Part(from, end) => (StatusCode::PARTIAL_CONTENT, from, end),
            Wanted::Outside => {
                let mut response = page::say(
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    self.browser,
                    "The file ends before that",
                    "It is here whole already, or isn't the same file.",
                );
                if let Ok(v) = HeaderValue::from_str(&format!("bytes */{size}")) {
                    response.headers_mut().insert(CONTENT_RANGE, v);
                }
                return response;
            }
        };
        let name = safe_path(&of.file.path);
        let name = name.rsplit('/').next().filter(|n| !n.is_empty());
        for (key, value) in [
            (CONTENT_TYPE, "application/octet-stream".to_owned()),
            (CONTENT_DISPOSITION, disposition(name.unwrap_or("file"))),
            (ACCEPT_RANGES, "bytes".to_owned()),
            (ETAG, tag),
        ] {
            if let Ok(value) = HeaderValue::from_str(&value) {
                headers.insert(key, value);
            }
        }
        headers.insert(CONTENT_LENGTH, HeaderValue::from(end - from));
        if status == StatusCode::PARTIAL_CONTENT
            && let Ok(v) = HeaderValue::from_str(&format!("bytes {from}-{}/{size}", end - 1))
        {
            headers.insert(CONTENT_RANGE, v);
        }
        let body = match head || from == end {
            true => Some(Body::empty()),
            false => self.link.give(&of, (from, end), used),
        };
        match body {
            Some(body) => (status, headers, body).into_response(),
            None => {
                let busy = ApiError::new(Code::Busy, "too many files are read at once");
                refused(self.browser, &busy)
            }
        }
    }

    fn nothing(&self) -> Response {
        page::say(
            StatusCode::NOT_FOUND,
            self.browser,
            "That file isn't offered",
            "Choose it in Salsa first.",
        )
    }

    /// Whether a file of `size` bytes may go.
    fn fits(&self, size: Option<u64>) -> Result<(), ApiError> {
        match (size, self.state.config.targets.files.max_bytes) {
            (Some(size), Some(max)) if size > max => Err(super::super::too_large(size, max)),
            _ => Ok(()),
        }
    }

    /// `curl -T FILE /f/CODE/`.
    async fn put(&self, used: &Use, body: Body) -> Response {
        if !self.takes {
            return self.only("take");
        }
        let size = header(self.headers, CONTENT_LENGTH).parse::<u64>().ok();
        let name = self.rest.rsplit('/').next().unwrap_or_default();
        let name = app_api::percent_decode(name).filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| "file".into());
        let mut body = Source::Body(body.into_data_stream());
        let sent = self.whole(used, name, size, &mut body).await;
        match sent {
            Ok(bytes) => page::answer(
                StatusCode::OK,
                "text/plain; charset=utf-8",
                format!("Taken: {bytes} bytes.\n"),
            ),
            Err(e) => not_taken(false, &e),
        }
    }

    /// A page's form, without its script.
    async fn form(&self, used: &Use, body: Body) -> Response {
        if !self.takes {
            return self.only("take");
        }
        let Some(form) = Form::new(self.headers, body.into_data_stream(), BODY_IDLE) else {
            let e = ApiError::invalid("files are sent by the page's form, or with PUT");
            return refused(self.browser, &e);
        };
        let mut count = 0u32;
        let mut source = Source::Form(form);
        loop {
            let next = match &mut source {
                Source::Form(form) => form.next_file().await,
                Source::Body(_) => Ok(None),
            };
            let name = match next {
                Ok(Some(name)) => name,
                Ok(None) => break,
                Err(_) => return not_taken(self.browser, "the form broke off"),
            };
            if let Err(e) = self.whole(used, name, None, &mut source).await {
                return not_taken(self.browser, &e);
            }
            count += 1;
        }
        let text = match count {
            0 => "No file was chosen. Go back and choose one.".to_owned(),
            1 => "The file was taken. Go back to send more.".to_owned(),
            n => format!("{n} files were taken. Go back to send more."),
        };
        page::say(StatusCode::OK, self.browser, "Move files", &text)
    }

    /// One file as it comes, which can't go back: how many bytes, once the person has them all.
    async fn whole(
        &self,
        used: &Use,
        path: String,
        size: Option<u64>,
        source: &mut Source,
    ) -> Result<u64, String> {
        self.fits(size).map_err(|e| e.message)?;
        let file = CopiedFile {
            path,
            folder: false,
            size,
            modified_at: None,
        };
        let sent = self.link.send(vec![file], false).await;
        let sent = sent.map_err(|e| e.message)?;
        let going = Going(self.link, &sent);
        let _here = sent.here();
        let place = sent.part(0, 0).unwrap_or_default();
        let mut bytes = 0u64;
        loop {
            let data = match source.piece().await {
                Ok(Some(data)) => data,
                Ok(None) if sent.all() => break,
                _ => return Err("the connection broke off".into()),
            };
            bytes += data.len() as u64;
            self.fits(Some(bytes)).map_err(|e| e.message)?;
            tokio::select! {
                put = sent.put(place, data) => if put.is_err() {
                    break;
                },
                () = used.closed.cancelled() => break,
            }
        }
        let over = sent.over().await;
        drop(going);
        over.map(|()| bytes)
    }

    /// `POST /send`: the files the page's script is to send.
    async fn send(&self, body: Body) -> Response {
        if !self.takes {
            return self.only("take");
        }
        let read = axum::body::to_bytes(body, MAX_LIST).await.ok();
        let list = read.and_then(|b| serde_json::from_slice::<List>(&b).ok());
        let refuse = |why: &str| told(&json!({"why": why})).tap(StatusCode::BAD_REQUEST);
        let Some(list) = list else {
            return refuse("that isn't a list of files");
        };
        if !(1..=MAX_SENT).contains(&list.files.len()) {
            return refuse("at most 1,000 files go at once: send a ZIP file of them");
        }
        if let Some(e) = list
            .files
            .iter()
            .find_map(|f| self.fits(Some(f.size)).err())
        {
            return refuse(&e.message);
        }
        let files = (list.files.into_iter())
            .map(|f| CopiedFile {
                path: f.name,
                folder: false,
                size: Some(f.size),
                modified_at: f.modified,
            })
            .collect();
        match self.link.send(files, true).await {
            Ok(sent) => told(&json!({
                "id": sent.offer, "part": self.state.config.targets.files.part_bytes,
            })),
            Err(e) => refuse(&e.message),
        }
    }

    /// `/send/ID`: what is wanted next; and a part of it, posted to `?file=&offset=`.
    async fn part(&self, id: &str, body: Body) -> Response {
        let Some(sent) = id.parse().ok().and_then(|id| self.link.sent(id)) else {
            return missing(false);
        };
        if !self.takes {
            return self.only("take");
        }
        let _here = sent.here();
        if self.method != Method::POST {
            return told(&sent.wants(LONG_POLL).await);
        }
        let number = |name| query(self.uri, name).and_then(|v| v.parse::<u64>().ok());
        let mut body = body.into_data_stream();
        let mut left = self.state.config.targets.files.part_bytes;
        let mut place = match (number("file").map(u32::try_from), number("offset")) {
            (Some(Ok(file)), Some(offset)) => sent.part(file, offset),
            _ => None,
        };
        // What isn't wanted is read all the same, as far as a part goes: its sender hears the
        // answer only then.
        while let Ok(Some(data)) = next(&mut body).await {
            let Some(rest) = left.checked_sub(data.len() as u64) else {
                break;
            };
            left = rest;
            if let Some(at) = place
                && sent.put(at, data).await.is_err()
            {
                place = None;
            }
        }
        told(&sent.wants(Duration::ZERO).await)
    }
}

/// Where a file's bytes come from.
enum Source {
    Body(BodyDataStream),
    Form(Form),
}

impl Source {
    async fn piece(&mut self) -> Result<Option<Bytes>, ()> {
        match self {
            Self::Body(body) => next(body).await,
            Self::Form(form) => form.piece().await.map_err(|_| ()),
        }
    }
}

/// Ends a send whose request is gone.
struct Going<'a>(&'a Link, &'a Sent);

impl Drop for Going<'_> {
    fn drop(&mut self) {
        self.0
            .end(self.1, Err("the remote computer broke off".into()));
    }
}

trait Tap {
    fn tap(self, status: StatusCode) -> Response;
}

impl Tap for Response {
    fn tap(mut self, status: StatusCode) -> Response {
        *self.status_mut() = status;
        self
    }
}

fn not_taken(browser: bool, why: &str) -> Response {
    page::say(StatusCode::CONFLICT, browser, "The file wasn't taken", why)
}

/// A body's next bytes; `None` at its end.
async fn next(body: &mut BodyDataStream) -> Result<Option<Bytes>, ()> {
    match tokio::time::timeout(BODY_IDLE, body.next()).await {
        Ok(Some(Ok(data))) => Ok(Some(data)),
        Ok(None) => Ok(None),
        _ => Err(()),
    }
}

fn query(uri: &Uri, name: &str) -> Option<String> {
    url::form_urlencoded::parse(uri.query()?.as_bytes())
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.into_owned())
}
