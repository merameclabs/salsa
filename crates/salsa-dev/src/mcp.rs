//! `salsa-dev mcp`: MCP calls from the shell, as the e2e helpers make them, for building and
//! verifying agent work on a development machine.
//!
//! - `salsa-dev mcp call`: `server/discover` (MCP 2026-07-28 is stateless: its handshake is a
//!   discovery, with the version and the client's capabilities in every request's `_meta`), then
//!   one `tools/call` on the same connection, and prints its result. Three ways in: `--dev`
//!   (`dev-agent.json` in `salsa serve --dev`'s state directory), `--agent-file FILE` (a service
//!   principal's: a token and a DPoP proof for each request) and `--token TOKEN` (a person's
//!   connector token, as a bearer). `--open TARGET` first opens a session there with a fixed
//!   `open_key`, so the same command made again finds the same session, and so the same held
//!   approval.
//! - `salsa-dev mcp token`: signs in to a login-mode server through its test IdP (`salsa-dev
//!   testenv idp`'s password page), as a person, and makes a connector token of theirs: what
//!   `--token` takes.
//!
//! The client declares no elicitation, so a call the policy holds answers the tool error
//! `approval_required` with its approval, which the person confirms in the app.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};

use crate::agent::{self, AgentFile, Conn, HttpResponse, TokenOptions};
use salsa_edge::mcp::{VERSION, encode_header, header_text};

/// The `clientInfo` name the calls declare.
pub const CLIENT: &str = "salsa-dev-mcp";

/// Who a call is made as.
#[derive(Debug, Clone)]
pub enum Auth {
    /// An agent file's principal: a token from `/oauth/token`, and a DPoP proof per request.
    Agent(AgentFile),
    /// A bearer token: a person's connector token.
    Token(String),
}

/// An MCP client of `URL/mcp`, on one connection.
pub struct Client {
    conn: Conn,
    /// The server's URL, without a trailing slash.
    url: String,
    auth: Auth,
    /// An agent's access token, fetched on the first request.
    token: Option<String>,
    next_id: u64,
    /// The trace context its requests carry, when it has one ([`Client::trace`]).
    traceparent: Option<String>,
}

/// The agent file `--dev` means: `dev-agent.json` in `state_dir`, else in $SALSA_STATE_DIR, else
/// in the state directory `just dev-ssh` uses (`${XDG_STATE_HOME:-~/.local/state}/salsa`, with
/// `-slotN` in a parallel checkout, SALSA_SLOT).
pub fn dev_agent_file(state_dir: Option<&Path>) -> Result<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let dir = match (state_dir, env("SALSA_STATE_DIR")) {
        (Some(dir), _) => dir.to_path_buf(),
        (None, Some(dir)) => PathBuf::from(dir),
        (None, None) => {
            let base = match env("XDG_STATE_HOME") {
                Some(base) => PathBuf::from(base),
                None => {
                    PathBuf::from(env("HOME").context("neither XDG_STATE_HOME nor HOME is set")?)
                        .join(".local/state")
                }
            };
            let slot = env("SALSA_SLOT")
                .map(|s| format!("-slot{}", s.to_string_lossy()))
                .unwrap_or_default();
            base.join(format!("salsa{slot}"))
        }
    };
    let file = dir.join("dev-agent.json");
    if !file.exists() {
        bail!(
            "{} doesn't exist: is salsa serve --dev (just dev-ssh) running with that state directory? \
             (--state-dir or SALSA_STATE_DIR names another)",
            file.display()
        );
    }
    Ok(file)
}

/// A JSON-RPC request's params, with the `_meta` every MCP 2026-07-28 request carries, and the
/// caller's trace context when it has one, where MCP carries it (`_meta.traceparent`).
fn with_meta(mut params: Map<String, Value>, traceparent: Option<&str>) -> Value {
    let mut meta = json!({
        "io.modelcontextprotocol/protocolVersion": VERSION,
        "io.modelcontextprotocol/clientCapabilities": {},
        "salsa/structuredContent": true,
        "io.modelcontextprotocol/clientInfo": {"name": CLIENT, "version": env!("CARGO_PKG_VERSION")},
    });
    if let Some(traceparent) = traceparent {
        meta["traceparent"] = traceparent.into();
    }
    params.insert("_meta".into(), meta);
    Value::Object(params)
}

/// A request's MCP headers: the version, the method, and for `tools/call` its name and, when its
/// arguments have one, its handle.
pub fn mcp_headers(method: &str, params: &Value) -> Vec<(&'static str, String)> {
    let mut h = vec![
        ("MCP-Protocol-Version", VERSION.to_owned()),
        ("Mcp-Method", encode_header(method)),
    ];
    if method == "tools/call" {
        if let Some(name) = params.get("name").and_then(Value::as_str) {
            h.push(("Mcp-Name", encode_header(name)));
        }
        if let Some(handle) = params
            .get("arguments")
            .and_then(|a| a.get("handle"))
            .and_then(header_text)
        {
            h.push(("Mcp-Param-Handle", encode_header(&handle)));
        }
    }
    h
}

/// The JSON-RPC response with `id` in an answer: its JSON body, or in an SSE stream the event
/// that carries it (the others, notifications, are written to stderr).
pub fn response_of(response: &HttpResponse, id: u64) -> Result<Value> {
    let sse = response
        .headers
        .get("content-type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.starts_with("text/event-stream"));
    if !sse {
        return serde_json::from_slice(&response.body).with_context(|| {
            format!(
                "the answer isn't JSON: {}",
                String::from_utf8_lossy(&response.body)
            )
        });
    }
    let text = String::from_utf8_lossy(&response.body);
    let mut found = None;
    for event in text.split("\n\n").flat_map(|e| e.split("\r\n\r\n")) {
        let data: Vec<&str> = event
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|d| d.strip_prefix(' ').unwrap_or(d))
            .collect();
        if data.is_empty() {
            continue;
        }
        let message: Value = serde_json::from_str(&data.join("\n"))
            .with_context(|| format!("an SSE event isn't JSON: {}", data.join("\n")))?;
        if message.get("id") == Some(&json!(id)) {
            found = Some(message);
        } else {
            eprintln!("{message}");
        }
    }
    found.with_context(|| format!("the SSE stream ended without the response to request {id}"))
}

impl Client {
    /// Connects to `url` (`https://HOST:PORT`), trusting `ca_file`'s certificates (else the agent
    /// file's, else the web PKI's), or any with `insecure`.
    pub async fn connect(
        url: &str,
        auth: Auth,
        ca_file: Option<&Path>,
        insecure: bool,
    ) -> Result<Self> {
        let url = url.trim_end_matches('/').to_owned();
        let ca_file = match (&auth, ca_file) {
            (_, Some(ca)) => Some(ca.to_path_buf()),
            (Auth::Agent(agent), None) => agent.ca_file.clone(),
            (Auth::Token(_), None) => None,
        };
        let conn = Conn::open(&url, ca_file.as_deref(), insecure)
            .await
            .map_err(|e| {
                if format!("{e:#}").contains("certificate") {
                    e.context(format!(
                        "{url}'s certificate: a dev server's own needs --ca-file \
                         STATE/tls/cert.pem, or --insecure"
                    ))
                } else {
                    e
                }
            })?;
        Ok(Self {
            conn,
            url,
            auth,
            token: None,
            next_id: 1,
            traceparent: None,
        })
    }

    /// One JSON-RPC request, `_meta` added to `params`: its result, or an error with the
    /// server's JSON-RPC error or HTTP status.
    pub async fn request(&mut self, method: &str, params: Map<String, Value>) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let params = with_meta(params, self.traceparent.as_deref());
        let body =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let endpoint = format!("{}/mcp", self.url);
        let mut headers: Vec<(&str, String)> = vec![
            ("Content-Type", "application/json".into()),
            ("Accept", "application/json, text/event-stream".into()),
        ];
        headers.extend(mcp_headers(method, &params));
        match &self.auth {
            Auth::Token(token) => headers.push(("Authorization", format!("Bearer {token}"))),
            Auth::Agent(file) => {
                let token = match &self.token {
                    Some(token) => token.clone(),
                    None => {
                        let options = TokenOptions {
                            url: Some(self.url.clone()),
                            ..TokenOptions::default()
                        };
                        let token = agent::token_on(&mut self.conn, file, &options)
                            .await?
                            .access_token()?;
                        self.token = Some(token.clone());
                        token
                    }
                };
                let key = agent::load_key(&file.key_file)?;
                let proof = agent::proof(
                    &key,
                    "POST",
                    &endpoint,
                    agent::now(),
                    &agent::random_jti(),
                    Some(&agent::ath(&token)),
                );
                headers.push(("Authorization", format!("DPoP {token}")));
                headers.push(("DPoP", proof));
            }
        }
        let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let response = self
            .conn
            .request(
                "POST",
                agent::path_of(&endpoint, "/mcp"),
                &headers,
                Some(body.as_bytes()),
            )
            .await
            .with_context(|| format!("POST {endpoint} ({method})"))?;
        if response.status != 200 {
            bail!(
                "POST {endpoint} ({method}) answered HTTP {}: {}",
                response.status,
                response.body_value()
            );
        }
        let message = response_of(&response, id)?;
        if let Some(error) = message.get("error") {
            bail!("{method} answered the JSON-RPC error {error}");
        }
        message
            .get("result")
            .cloned()
            .ok_or_else(|| anyhow!("{method}'s answer has neither result nor error: {message}"))
    }

    /// `server/discover`: an error unless the server speaks [`VERSION`].
    pub async fn discover(&mut self) -> Result<Value> {
        let result = self.request("server/discover", Map::new()).await?;
        let speaks = result
            .get("supportedVersions")
            .and_then(Value::as_array)
            .is_some_and(|v| v.iter().any(|v| v == VERSION));
        if !speaks {
            bail!("the server doesn't speak MCP {VERSION}: server/discover answered {result}");
        }
        Ok(result)
    }

    /// Its requests carry `traceparent`, a W3C trace context, as a traced MCP client's do: each
    /// call's span at the server's collector is then a child of the caller's.
    pub fn trace(&mut self, traceparent: String) {
        self.traceparent = Some(traceparent);
    }

    /// An agent's calls with `token`, an access token it has, instead of a new one.
    pub fn use_access_token(&mut self, token: String) {
        self.token = Some(token);
    }

    /// `tools/call` of `tool` with `arguments`: its result (`isError` true is a result too).
    pub async fn call(&mut self, tool: &str, arguments: Map<String, Value>) -> Result<Value> {
        let mut params = Map::new();
        params.insert("name".into(), tool.into());
        params.insert("arguments".into(), Value::Object(arguments));
        self.request("tools/call", params).await
    }
}

/// The `open_key` `--open TARGET` uses unless one is given: the same for every call on TARGET.
pub fn open_key(target: &str) -> String {
    format!("{CLIENT}:{target}")
}

/// What `salsa-dev mcp call` does: discover, then `--open`'s `session_open` (whose handle
/// goes into the arguments), then the call. Returns the call's result; with `open`, a
/// `session_open` that answers `isError` is that result, and the tool isn't called.
pub async fn call(
    client: &mut Client,
    open: Option<(&str, &str)>,
    tool: &str,
    mut arguments: Map<String, Value>,
) -> Result<CallOutcome> {
    client.discover().await?;
    let mut handle = None;
    if let Some((target, key)) = open {
        let mut args = Map::new();
        args.insert("target".into(), target.into());
        args.insert("open_key".into(), key.into());
        let opened = client.call("session_open", args).await?;
        if opened.get("isError") == Some(&Value::Bool(true)) {
            return Ok(CallOutcome {
                handle: None,
                result: opened,
                opened: false,
            });
        }
        let h = opened
            .get("structuredContent")
            .and_then(|s| s.get("handle"))
            .and_then(Value::as_str)
            .with_context(|| format!("session_open's result has no handle: {opened}"))?
            .to_owned();
        arguments.insert("handle".into(), h.clone().into());
        handle = Some(h);
    }
    let result = client.call(tool, arguments).await?;
    Ok(CallOutcome {
        handle,
        result,
        opened: true,
    })
}

/// A call's outcome.
#[derive(Debug, Clone)]
pub struct CallOutcome {
    /// `--open`'s session.
    pub handle: Option<String>,
    /// The result printed: the tool's, or a refused `session_open`'s.
    pub result: Value,
    /// False when `session_open` answered `isError` (and the tool wasn't called).
    pub opened: bool,
}

// ---------------------------------------------------------------------------------------------
// mcp token

/// Cookies by authority (`HOST:PORT`): name to value.
#[derive(Debug, Default)]
struct Jar(BTreeMap<String, BTreeMap<String, String>>);

impl Jar {
    fn take(&mut self, authority: &str, response: &HttpResponse) {
        let cookies = self.0.entry(authority.to_owned()).or_default();
        for line in &response.set_cookies {
            let mut parts = line.split(';');
            let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else {
                continue;
            };
            let gone = parts.any(|a| {
                let a = a.trim().to_ascii_lowercase();
                a == "max-age=0" || a.starts_with("max-age=-")
            });
            if gone || value.trim().is_empty() {
                cookies.remove(name.trim());
            } else {
                cookies.insert(name.trim().to_owned(), value.trim().to_owned());
            }
        }
    }

    fn header(&self, authority: &str) -> Option<String> {
        let cookies = self.0.get(authority).filter(|c| !c.is_empty())?;
        Some(
            cookies
                .iter()
                .map(|(n, v)| format!("{n}={v}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }
}

/// One request on a connection of its own, with the jar's cookies for its authority, taking
/// the ones it sets.
async fn fetch(
    jar: &mut Jar,
    method: &str,
    url: &url::Url,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpResponse> {
    let authority = format!(
        "{}:{}",
        url.host_str().context("a URL without a host")?,
        url.port_or_known_default().unwrap_or(443)
    );
    let base = format!("https://{authority}");
    let mut conn = Conn::open(&base, None, true).await?;
    let mut all: Vec<(&str, &str)> = headers.to_vec();
    let cookie = jar.header(&authority);
    if let Some(cookie) = &cookie {
        all.push(("Cookie", cookie));
    }
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let response = conn
        .request(method, &path, &all, body)
        .await
        .with_context(|| format!("{method} {url}"))?;
    jar.take(&authority, &response);
    Ok(response)
}

/// A redirect's target, against the URL that answered it.
fn location(response: &HttpResponse, at: &url::Url) -> Result<Option<url::Url>> {
    if !(300..400).contains(&response.status) {
        return Ok(None);
    }
    let to = response
        .headers
        .get("location")
        .and_then(Value::as_str)
        .with_context(|| format!("{at} redirected without a Location"))?;
    Ok(Some(
        at.join(to)
            .with_context(|| format!("{at} redirected to {to:?}"))?,
    ))
}

/// The first `<form>`'s `action` in an HTML page, its `&amp;`s decoded.
fn form_action(html: &str) -> Option<String> {
    let form = html.find("<form")?;
    let rest = &html[form..];
    let start = rest.find("action=\"")? + "action=\"".len();
    let end = rest[start..].find('"')?;
    Some(rest[start..start + end].replace("&amp;", "&"))
}

/// `salsa-dev mcp token`'s request.
#[derive(Debug, Clone)]
pub struct TokenRequest {
    /// The login-mode server's public URL.
    pub url: String,
    pub email: String,
    pub password: String,
    pub name: String,
    pub tools: Vec<String>,
    pub targets: Vec<String>,
    pub ttl_s: u64,
}

/// Signs in as `request.email` (the server's `/auth/oidc/start`, the IdP's password page, the
/// callback), then `POST /api/v1/me/connector-tokens`: the answer's body (`token`, `agent`, …).
/// Any certificate is accepted: this is a development login server and test IdP.
pub async fn connector_token(request: &TokenRequest) -> Result<Value> {
    let base = url::Url::parse(request.url.trim_end_matches('/'))
        .with_context(|| format!("{} isn't a URL", request.url))?;
    let origin = base.origin().ascii_serialization();
    let callback = format!("{origin}/auth/oidc/callback");
    let mut jar = Jar::default();

    // The server's start: a redirect to the IdP.
    let start = base.join("/auth/oidc/start")?;
    let answer = fetch(
        &mut jar,
        "GET",
        &start,
        &[("Sec-Fetch-Site", "same-origin")],
        None,
    )
    .await?;
    let mut at = location(&answer, &start)?.with_context(|| {
        format!(
            "GET {start} answered HTTP {}, not a redirect to the IdP: is {origin} a login-mode \
             server (just dev-login)? {}",
            answer.status,
            answer.body_value()
        )
    })?;

    // The IdP, to its password form.
    let mut page = None;
    for _ in 0..10 {
        let answer = fetch(&mut jar, "GET", &at, &[], None).await?;
        match location(&answer, &at)? {
            Some(next) => at = next,
            None if answer.status == 200 => {
                page = Some(String::from_utf8_lossy(&answer.body).into_owned());
                break;
            }
            None => bail!("the IdP answered {at} with HTTP {}", answer.status),
        }
    }
    let page = page.context("the IdP redirected more than 10 times")?;
    let action =
        form_action(&page).with_context(|| format!("the IdP's page at {at} has no form"))?;
    let post = at.join(&action)?;
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("login", &request.email)
        .append_pair("password", &request.password)
        .finish();
    let answer = fetch(
        &mut jar,
        "POST",
        &post,
        &[("Content-Type", "application/x-www-form-urlencoded")],
        Some(form.as_bytes()),
    )
    .await?;
    let mut next = location(&answer, &post)?.with_context(|| {
        format!(
            "the IdP refused {} (HTTP {}): its users are salsa-dev testenv idp's, with the password `password`",
            request.email, answer.status
        )
    })?;

    // Its redirects, to the server's callback.
    for _ in 0..10 {
        if next.as_str().starts_with(&callback) {
            break;
        }
        let answer = fetch(&mut jar, "GET", &next, &[], None).await?;
        next = location(&answer, &next)?.with_context(|| {
            format!(
                "the IdP answered {next} with HTTP {} before the callback",
                answer.status
            )
        })?;
    }
    if !next.as_str().starts_with(&callback) {
        bail!("the IdP never redirected to {callback} (last: {next})");
    }
    let answer = fetch(
        &mut jar,
        "GET",
        &next,
        &[("Sec-Fetch-Site", "cross-site")],
        None,
    )
    .await?;
    if !(300..400).contains(&answer.status) {
        bail!(
            "the callback answered HTTP {}: {}",
            answer.status,
            answer.body_value()
        );
    }

    // The token.
    let mint = base.join("/api/v1/me/connector-tokens")?;
    let body = json!({
        "name": request.name,
        "tools": request.tools,
        "targets": request.targets,
        "ttl_s": request.ttl_s,
    })
    .to_string();
    let answer = fetch(
        &mut jar,
        "POST",
        &mint,
        &[
            ("Content-Type", "application/json"),
            ("Sec-Fetch-Site", "same-origin"),
            ("Origin", &origin),
        ],
        Some(body.as_bytes()),
    )
    .await?;
    if answer.status != 201 {
        bail!(
            "POST {mint} as {} answered HTTP {}: {}",
            request.email,
            answer.status,
            answer.body_value()
        );
    }
    Ok(answer.body_value())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(content_type: &str, body: &str, set_cookies: &[&str]) -> HttpResponse {
        let mut headers = Map::new();
        headers.insert("content-type".into(), content_type.into());
        HttpResponse {
            status: 200,
            headers,
            set_cookies: set_cookies.iter().map(|s| (*s).to_owned()).collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn headers_name_the_call_and_its_handle() {
        let params = json!({"name": "shell_run", "arguments": {"handle": "sh-1", "cmd": "date"}});
        assert_eq!(
            mcp_headers("tools/call", &params),
            vec![
                ("MCP-Protocol-Version", VERSION.to_owned()),
                ("Mcp-Method", "tools/call".to_owned()),
                ("Mcp-Name", "shell_run".to_owned()),
                ("Mcp-Param-Handle", "sh-1".to_owned()),
            ]
        );
        assert_eq!(
            mcp_headers("server/discover", &json!({})),
            vec![
                ("MCP-Protocol-Version", VERSION.to_owned()),
                ("Mcp-Method", "server/discover".to_owned()),
            ]
        );
        let meta = with_meta(Map::new(), None);
        assert_eq!(
            meta["_meta"]["io.modelcontextprotocol/protocolVersion"],
            VERSION
        );
        assert_eq!(meta["_meta"].get("traceparent"), None);
        assert_eq!(
            with_meta(Map::new(), Some("00-a-b-01"))["_meta"]["traceparent"],
            "00-a-b-01"
        );
        assert_eq!(
            meta["_meta"]["io.modelcontextprotocol/clientCapabilities"],
            json!({})
        );
        // Its callers read a result's structuredContent, which only who asks gets.
        assert_eq!(meta["_meta"]["salsa/structuredContent"], true);
    }

    #[test]
    fn an_sse_answer_gives_its_response_event() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n\
                    event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"isError\":false}}\n\n";
        let r = response_of(&response("text/event-stream", body, &[]), 3).unwrap();
        assert_eq!(r["result"]["isError"], false);
        assert!(response_of(&response("text/event-stream", body, &[]), 4).is_err());
        let r = response_of(
            &response("application/json", r#"{"id":1,"result":{}}"#, &[]),
            1,
        );
        assert_eq!(r.unwrap()["result"], json!({}));
    }

    #[test]
    fn the_jar_keeps_cookies_by_authority_and_forgets_cleared_ones() {
        let mut jar = Jar::default();
        jar.take(
            "localhost:8544",
            &response("text/html", "", &["a=1; Path=/; HttpOnly", "b=2; Secure"]),
        );
        assert_eq!(jar.header("localhost:8544").as_deref(), Some("a=1; b=2"));
        assert_eq!(jar.header("127.0.0.1:5556"), None);
        jar.take(
            "localhost:8544",
            &response("text/html", "", &["a=; Max-Age=0"]),
        );
        assert_eq!(jar.header("localhost:8544").as_deref(), Some("b=2"));
    }

    #[test]
    fn the_form_action_is_decoded() {
        let html = r#"<html><form method="post" action="/dex/auth/local/login?back=&amp;state=x">"#;
        assert_eq!(
            form_action(html).as_deref(),
            Some("/dex/auth/local/login?back=&state=x")
        );
        assert_eq!(form_action("<p>no form</p>"), None);
    }

    #[test]
    fn dev_agent_file_names_the_state_directory_it_looked_in() {
        let dir = tempfile::tempdir().unwrap();
        let e = dev_agent_file(Some(dir.path())).unwrap_err().to_string();
        assert!(e.contains(&dir.path().display().to_string()), "{e}");
        std::fs::write(dir.path().join("dev-agent.json"), "{}").unwrap();
        assert_eq!(
            dev_agent_file(Some(dir.path())).unwrap(),
            dir.path().join("dev-agent.json")
        );
    }
}
