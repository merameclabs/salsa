//! Sign-ins by Guacamole's encrypted JSON, as `guacamole-auth-json` makes
//! them: an application's backend posts a blob it signed and encrypted under the key it shares
//! with Salsa (`[guacamole_json]`), and sends its user to Salsa with the token it got back.
//!
//! - **`POST /api/tokens`** ([`tokens`]) takes the blob as `data` (form-encoded, as Guacamole
//!   takes it, or in the query), and answers as Guacamole does: `{authToken, username,
//!   dataSource: "json", availableDataSources: ["json"]}`, with `salsa` beside them: the target
//!   each connection opens as, with the notes on what Salsa does differently, and each refused
//!   connection with why.
//! - **The browser** opens `/?token=TOKEN` ([`browser`]), or `/?data=BLOB` as Guacamole's page
//!   takes one: the token is spent, the browser gets Salsa's own session cookie, and lands on the
//!   one connection's workspace, or on the list of several.
//! - **The person** is the sign-in ([`json::new_sign_in_id`], `gj-…`), no account of Salsa's: it
//!   has no role, so it may use its own targets alone (the targets' `owner`), and the operations
//!   [`allows`] lists. A `username` that is a Salsa user's email gets none of that user's access.
//! - **Its connections** are targets owned by the sign-in, ending with it, mapped as `salsa
//!   import guacamole` maps them; their passwords are vault secrets bound to them alone
//!   ([`json::secret_name`]), removed with them ([`purge`]). A connection without its pin, or to
//!   an address `[guacamole_json]`'s `domains` and `cidrs` don't list, is refused by name; the
//!   dialer checks its addresses again at each binding.
//! - **Refused blobs** (no `[guacamole_json]`, an address outside `trusted_networks`, not base64,
//!   a signature that doesn't verify, expired, no `expires`, a token unknown, spent or stale)
//!   answer as Guacamole's failed sign-in (403, `INVALID_CREDENTIALS`), and are `login.failed` in
//!   the audit with their reason, bounded as every refused try is.
//! - **Logs** name the sign-in, its username, its key's id and its counts: never the blob, the
//!   token, the cookie or a parameter.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::guacamole::json::store::{Blob, Connected, METHOD, NoJoin, SignIn, Token};
use salsa_control::guacamole::json::{self, Refused};
use salsa_control::inventory::{Labels, Sandbox, Target, TargetKind};
use salsa_control::store;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::app_api::Op;
use crate::auth::{Authed, Cookie, Jar};
use crate::config::guacamole_json::GuacamoleJson;

/// The largest body `POST /api/tokens` reads: a blob of [`json::MAX_BLOB`], form-encoded.
pub(crate) const MAX_BODY: usize = 3 * json::MAX_BLOB + 1024;

/// What a JSON sign-in may call of the API (its session scheme's operations): who it is, its
/// targets (each of which reads only what the caller may use), an open of one, and its terminal
/// sessions' files. Everything else is `forbidden`.
pub(crate) fn allows(op: &Op) -> bool {
    matches!(
        op,
        Op::Me
            | Op::TargetList
            | Op::TargetGroupList
            | Op::TargetGet(_)
            | Op::RecentTargets
            | Op::LaunchCreate
            | Op::PreferencesGet
            | Op::SessionFileDownload(_)
            | Op::SessionFileUpload(_)
    )
}

/// Why an operation a JSON sign-in may not call is refused.
pub(crate) const NOT_ALLOWED: &str = "a sign-in by Guacamole's encrypted JSON opens the \
                                      connections its JSON lists, and nothing else";

/// A blob's sign-in: its token, its row, and what became of each connection.
struct Made {
    token: Token,
    sign_in: SignIn,
    /// By connection's name: what it opens.
    opened: BTreeMap<String, Opened>,
    refused: BTreeMap<String, String>,
}

/// What a connection the sign-in took opens.
enum Opened {
    /// Its target, and the notes on what Salsa does differently.
    Target(String, Vec<String>),
    /// A watch of the session of the connection with this `id`, under the same key.
    Join(json::Join),
}

/// `POST /api/tokens` (and `/guacamole/api/tokens`): the blob's sign-in, or Guacamole's failed
/// sign-in. With `token` and no `data`, as Guacamole's own page posts the token in its address,
/// the token is spent ([`redeem`]) and the answer's `authToken` is the sign-in's session, which
/// the iframe page ([`crate::embed::frame`]) holds where a browser holds Salsa's cookie, and
/// sends as `Authorization: Guacamole SESSION` ([`authenticate`]).
pub(crate) async fn tokens(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let body = match crate::api::read_body(&headers, body, MAX_BODY).await {
        Ok(body) => body,
        Err(_) => return refuse(&state, &Refused::Malformed("the body is too long")),
    };
    let query = uri.query().unwrap_or("").as_bytes();
    let data = param(&body, "data").or_else(|| param(query, "data"));
    let token = param(&body, "token").or_else(|| param(query, "token"));
    // No blob at all isn't a sign-in tried: Guacamole's other providers would take a username
    // and a password, which Salsa doesn't, so it is a bad request.
    let Some(data) = data else {
        return match token {
            Some(token) => spent(&state, Zeroizing::new(token)).await,
            None => crate::api::ApiError::invalid(
                "the request has no data: post Guacamole's encrypted JSON as data, form-encoded",
            )
            .into_response(),
        };
    };
    let made = match sign_in(&state, &data).await {
        Ok(made) => made,
        Err(refused) => return refuse(&state, &refused),
    };
    let connections: serde_json::Map<String, Value> = made
        .opened
        .iter()
        .map(|(name, opened)| {
            let answer = match opened {
                Opened::Target(target, notes) => json!({"target": target, "notes": notes}),
                Opened::Join(join) => json!({"join": join.id, "notes": [join.note()]}),
            };
            (name.clone(), answer)
        })
        .collect();
    Json(json!({
        "authToken": made.token.expose(),
        "username": made.sign_in.username,
        "dataSource": "json",
        "availableDataSources": ["json"],
        "salsa": {"connections": connections, "refused": made.refused},
    }))
    .into_response()
}

/// A token posted to `/api/tokens`: spent, and answered with its sign-in's session as the
/// `authToken`, and each connection's target and kind.
async fn spent(state: &AppState, token: Zeroizing<String>) -> Response {
    let (cookie, sign_in, targets, _) = match redeem(state, token, None).await {
        Ok(redeemed) => redeemed,
        Err(refused) => return refuse(state, &refused),
    };
    tracing::info!(sign_in = %sign_in.id, username = %sign_in.username, key = %sign_in.key_id, "guacamole json: signed in a page");
    let connections: serde_json::Map<String, Value> = targets
        .into_iter()
        .map(|(connection, (target, kind))| {
            (connection, json!({"target": target, "kind": kind.as_str()}))
        })
        .collect();
    Json(json!({
        "authToken": cookie.expose(),
        "username": sign_in.username,
        "dataSource": "json",
        "availableDataSources": ["json"],
        "salsa": {"connections": connections},
    }))
    .into_response()
}

/// By connection's name: its target and the target's kind.
type Connections = BTreeMap<String, (String, TargetKind)>;

/// Spends `token`: its sign-in's session (the cookie's value, or the page's `authToken`), the
/// sign-in and its connections, and the time. The sign-in `presented` (a browser's cookie, which
/// the new one replaces) ends, and its targets' passwords go.
async fn redeem(
    state: &AppState,
    token: Zeroizing<String>,
    presented: Option<Zeroizing<String>>,
) -> Result<(Token, SignIn, Connections, i64), Refused> {
    let redeemed = state
        .db
        .run(move |s| {
            let now = store::now();
            let (cookie, sign_in) = match s.guacamole_json_redeem(&token, now)? {
                Ok(redeemed) => redeemed,
                Err(why) => return Ok(Err(why)),
            };
            let mut ended = Vec::new();
            if let Some(old) = presented
                && !s.sign_out(&old, now)?
            {
                ended = s.guacamole_json_sign_out(&old, now)?.unwrap_or_default();
            }
            let mut connections = Connections::new();
            for (target, connection) in s.guacamole_json_connections(&sign_in.id)? {
                if let Some(row) = s.target(&target)? {
                    connections.insert(connection, (target, row.kind));
                }
            }
            Ok(Ok((cookie, sign_in, connections, ended, now)))
        })
        .await;
    match redeemed {
        Ok(Ok((cookie, sign_in, connections, ended, now))) => {
            forget(state, ended).await;
            Ok((cookie, sign_in, connections, now))
        }
        Ok(Err(why)) => Err(Refused::Token(why)),
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "guacamole json: redeeming a token failed");
            Err(Refused::Malformed("the store failed"))
        }
    }
}

/// `GET /?token=TOKEN` or `/?data=BLOB` ([`crate::http`]'s root): the browser signed in with
/// Salsa's own session cookie, sent to its one connection's workspace or to the list of
/// several; a refusal to the app's sign-in with `login_error=login_failed`.
pub(crate) async fn browser(
    state: &AppState,
    headers: &HeaderMap,
    token: Option<String>,
    data: Option<String>,
) -> Response {
    let failed = |state: &AppState, refused: &Refused| {
        audit_refused(state, refused);
        see_other("/app/sign-in?login_error=login_failed")
    };
    let token = match (token, data) {
        (Some(token), _) => Zeroizing::new(token),
        (None, Some(data)) => match sign_in(state, &data).await {
            Ok(made) => Zeroizing::new(made.token.expose().to_owned()),
            Err(refused) => return failed(state, &refused),
        },
        (None, None) => return see_other("/app/"),
    };
    let jar = Jar::of(state);
    // The browser's earlier sign-in, if it had one, ends: its cookie is replaced.
    let presented = jar
        .get(headers, Cookie::Session)
        .map(|c| Zeroizing::new(c.to_owned()));
    let (cookie, sign_in, targets, now) = match redeem(state, token, presented).await {
        Ok(redeemed) => redeemed,
        Err(refused) => return failed(state, &refused),
    };
    tracing::info!(sign_in = %sign_in.id, username = %sign_in.username, key = %sign_in.key_id, "guacamole json: signed in a browser");
    // One connection opens at once, as Guacamole opens a single connection: a join, the session
    // it watches, or refused with why when none is open.
    let to = match targets.values().next() {
        Some((target, _)) if targets.len() == 1 => {
            format!("/app/targets/{}", crate::http::path_segment(target))
        }
        None => match joined(state, &sign_in).await {
            // The app's join of it, as a join link has it.
            Some(Ok((session, kind))) => format!(
                "/app/sessions/{}?kind={kind}",
                crate::http::path_segment(&session)
            ),
            Some(Err(why)) => {
                tracing::info!(sign_in = %sign_in.id, why = %why, "guacamole json: a join opened nothing");
                crate::auth::refused(state, METHOD, None, why.as_str());
                let ended = state
                    .db
                    .run(move |s| s.guacamole_json_sign_out(cookie.expose(), store::now()))
                    .await;
                if let Err(e) = ended {
                    tracing::warn!(error = %format!("{e:#}"), "guacamole json: ending a sign-in whose join opened nothing failed");
                }
                return see_other(&format!("/app/sign-in?login_error={}", why.as_str()));
            }
            None => "/app/".to_owned(),
        },
        _ => "/app/".to_owned(),
    };
    let mut response = see_other(&to);
    response.headers_mut().append(
        SET_COOKIE,
        jar.set(
            Cookie::Session,
            cookie.expose(),
            "Strict",
            (sign_in.expires_at - now).max(0),
        ),
    );
    response
}

/// The session the one connection of `sign_in` joins, when it has one connection and that is a
/// join: the session and its kind, or why it opens nothing.
async fn joined(state: &AppState, sign_in: &SignIn) -> Option<Result<(String, String), NoJoin>> {
    let id = sign_in.id.clone();
    let found = state
        .db
        .run(move |s| {
            let joins = s.guacamole_json_joins_of(&id)?;
            match joins.as_slice() {
                [(connection, _)] => s.guacamole_json_join(&id, connection, store::now()),
                _ => Ok(None),
            }
        })
        .await;
    found.unwrap_or_else(|e| {
        tracing::error!(error = %format!("{e:#}"), "guacamole json: reading a join failed");
        None
    })
}

/// Whether `principal`, a JSON sign-in, joins `hub` by one of its joins: the session is on the
/// target of a live sign-in of the same key, whose connection has the `id` the join names
/// ([`crate::live_api::joins`], which lets it in as a watcher).
pub(crate) async fn joins(state: &AppState, principal: &Principal, hub: &crate::hub::Hub) -> bool {
    let joiner = principal.id();
    if !json::is_sign_in(joiner) || hub.is_closed() {
        return false;
    }
    let (joiner, target, owner) = (
        joiner.to_owned(),
        hub.info.target.clone(),
        hub.owner().to_owned(),
    );
    state
        .db
        .run(move |s| s.guacamole_json_joins(&joiner, &target, &owner, store::now()))
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %format!("{e:#}"), "guacamole json: reading a join failed");
            false
        })
}

/// A JSON sign-in's open of its target `target` (a launch): a `singleUse` connection opens once,
/// and spends its blob as it does. Any other target's open is let through.
pub(crate) async fn opens(state: &AppState, target: &str) -> Result<(), ApiError> {
    let name = target.to_owned();
    match state
        .db
        .run(move |s| s.guacamole_json_open(&name, store::now()))
        .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(why)) => {
            tracing::info!(target = %target, why = %why, "guacamole json: a single-use connection opened again");
            Err(ApiError::new(Code::Forbidden, why.to_string()))
        }
        Err(e) => Err(ApiError::store_failed(e)),
    }
}

/// The session an `Authorization: Guacamole SESSION` header sends, if it does.
pub(crate) fn sent(headers: &HeaderMap) -> Option<&str> {
    crate::embed::playback::sent_as(headers, SCHEME)
}

/// The scheme of the header the iframe page sends its sign-in's session in.
const SCHEME: &str = "Guacamole";

/// A request that sends a JSON sign-in's session in its `Authorization` header, as the iframe page
/// does, which has no cookie: `launch_create` alone takes it, and only a live JSON sign-in's.
pub(crate) async fn authenticate(
    state: &AppState,
    op: &Op,
    session: &str,
) -> Result<Authed, ApiError> {
    if !matches!(op, Op::LaunchCreate) {
        return Err(ApiError::new(
            Code::Unauthenticated,
            format!(
                "{} takes no Guacamole sign-in: only launch_create does",
                op.id()
            ),
        ));
    }
    let session = Zeroizing::new(session.to_owned());
    let found = state
        .db
        .run(move |s| s.guacamole_json_session(&session, store::now()))
        .await
        .map_err(ApiError::store_failed)?;
    let Some(session) = found else {
        return Err(ApiError::new(
            Code::Unauthenticated,
            "the Guacamole sign-in has ended, or never was: its application signs the person in \
             again",
        ));
    };
    Ok(Authed {
        login: session.id,
        user_id: session.user_id,
        method: session.method,
        created_at: session.created_at,
        expires_at: session.expires_at,
    })
}

/// The sign-in a blob makes: checked as Guacamole checks it (the address, the signature, then
/// the JSON and its expiry), its connections mapped, their passwords put in the vault, and the
/// whole recorded in the store.
async fn sign_in(state: &AppState, data: &str) -> Result<Made, Refused> {
    let Some(config) = state.config.targets.guacamole_json.as_ref() else {
        return Err(Refused::Malformed("this server has no [guacamole_json]"));
    };
    let Some(key) = config.key.as_ref() else {
        return Err(Refused::Malformed(
            "this server has no [guacamole_json] key",
        ));
    };
    // As Guacamole's json-trusted-networks: none listed trusts every address.
    let from = crate::Peer::current().map(|p| p.ip().to_canonical());
    let trusted = config.trusted_networks.is_empty() || from.is_some_and(|ip| config.trusts(ip));
    if !trusted {
        return Err(Refused::Untrusted);
    }
    let opened = json::open(&key.0, data)?;
    let blob = json::parse(&opened.json)?;
    let mark = opened.spent_mark();
    drop(opened);
    let now_ms = i64::try_from(store::now_ms()).unwrap_or(i64::MAX);
    match blob.expires {
        Some(expires) if now_ms > expires => return Err(Refused::Expired),
        Some(_) => {}
        // As Guacamole's denylist: a singleUse blob needs its expires, until which it is kept.
        None if config.allow_no_expiry && !blob.single_use => {}
        None => return Err(Refused::NoExpiry),
    }
    let spent = state
        .db
        .run(move |s| s.guacamole_json_spent(&mark, store::now()))
        .await;
    match spent {
        Ok(false) => {}
        Ok(true) => return Err(Refused::Spent),
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "guacamole json: reading spent blobs failed");
            return Err(Refused::Malformed("the store failed"));
        }
    }
    let ttl_s = state
        .login
        .as_ref()
        .map_or(salsa_control::sessions::DEFAULT_SESSION_TTL_S, |l| l.ttl_s);
    let now = store::now();
    let id = json::new_sign_in_id();
    let sign_in = SignIn {
        id: id.clone(),
        username: blob.username.clone(),
        key_id: key.0.id(),
        address: crate::Peer::address(),
        created_at: now,
        expires_at: now + ttl_s,
    };
    let spends = Blob {
        mark,
        // Unix seconds, rounded up: the blob is kept spent as long as Guacamole keeps it.
        expires_at: blob
            .expires
            .map(|ms| ms.saturating_add(999).div_euclid(1000)),
        single_use: blob.single_use,
    };
    let names = json::target_names(&id, blob.connections.iter().map(|c| c.name.as_str()));
    let mut opened = BTreeMap::new();
    let mut refused = BTreeMap::new();
    let mut joins = Vec::new();
    let mut targets = Vec::new();
    let mut secrets = Vec::new();
    for listed in blob.connections {
        let name = names[&listed.name].clone();
        let (connection, join_id, single_use) = match listed.connection {
            Ok(json::Ask::Join(join)) => {
                opened.insert(listed.name.clone(), Opened::Join(join.clone()));
                joins.push((listed.name, join));
                continue;
            }
            Ok(json::Ask::Open {
                connection,
                id: join_id,
                single_use,
            }) => (connection, join_id, single_use),
            Err(why) => {
                refused.insert(listed.name, why);
                continue;
            }
        };
        if single_use && spends.expires_at.is_none() {
            refused.insert(
                listed.name,
                "it is singleUse, and the data has no expires: a singleUse connection spends \
                 its data until it expires"
                    .to_owned(),
            );
            continue;
        }
        let made = json::target(&connection, &name).and_then(
            |json::Mapped {
                 mut input,
                 password,
                 notes,
             }| {
                // Checked under a name of the kind any target may take: `gj-` is these
                // targets' alone.
                input.name = "connection".to_owned();
                let entry = input.check_as(&Labels::API).map_err(|r| r.message)?;
                let mut target = entry.target;
                target.name.clone_from(&name);
                destination(state, config, &target)?;
                target.sandbox = Some(Sandbox {
                    owner: id.clone(),
                    expires_at: sign_in.expires_at,
                });
                Ok((target, password, notes))
            },
        );
        match made {
            Ok((target, password, mut notes)) => {
                if let Some(password) = password {
                    secrets.push((name.clone(), password));
                }
                if single_use {
                    notes.push(
                        "single use: it opens once, and its data is refused after, until it \
                         expires"
                            .to_owned(),
                    );
                }
                opened.insert(listed.name.clone(), Opened::Target(name, notes));
                targets.push(Connected {
                    connection: listed.name,
                    target,
                    id: join_id,
                    single_use,
                });
            }
            Err(why) => {
                refused.insert(listed.name, why);
            }
        }
    }
    // The passwords first: a target never names a secret that isn't there.
    let mut kept = Vec::new();
    for (target, password) in secrets {
        let value = salsa_ipc::Secret::new(password.as_bytes().to_vec());
        let put = state
            .keys
            .put_secret(
                json::secret_name(&target),
                vec![target.clone()],
                value,
                salsa_ipc::keys::Precondition::Absent,
            )
            .await;
        match put {
            Ok(Ok(_)) => kept.push(target),
            Ok(Err(why)) => {
                tracing::warn!(target = %target, why = ?why, "guacamole json: keeping a password failed");
                drop_target(&mut targets, &mut opened, &mut refused, &target);
            }
            Err(e) => {
                tracing::warn!(target = %target, error = %e, "guacamole json: keeping a password failed");
                drop_target(&mut targets, &mut opened, &mut refused, &target);
            }
        }
    }
    // In the store before the token is: the browser may open a connection through another
    // node at once.
    if !kept.is_empty() {
        state.keys.caught_up().await;
    }
    let recorded = {
        let (sign_in, refused) = (sign_in.clone(), refused.clone());
        state
            .db
            .run(move |s| {
                s.guacamole_json_sign_in(&sign_in, &spends, &targets, &joins, &refused, now)
            })
            .await
    };
    let token = match recorded {
        Ok(Ok(token)) => token,
        // Spent by another post of it since it was read, on this node or another.
        Ok(Err(refused)) => {
            forget(state, kept).await;
            return Err(refused);
        }
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "guacamole json: recording a sign-in failed");
            forget(state, kept).await;
            return Err(Refused::Malformed("the store failed"));
        }
    };
    tracing::info!(
        sign_in = %sign_in.id,
        username = %sign_in.username,
        key = %sign_in.key_id,
        connections = opened.len(),
        refused = refused.len(),
        "guacamole json: signed in"
    );
    Ok(Made {
        token,
        sign_in,
        opened,
        refused,
    })
}

/// A connection whose password the vault didn't keep: refused, by name.
fn drop_target(
    targets: &mut Vec<Connected>,
    opened: &mut BTreeMap<String, Opened>,
    refused: &mut BTreeMap<String, String>,
    target: &str,
) {
    targets.retain(|c| {
        if c.target.name == target {
            opened.remove(&c.connection);
            refused.insert(
                c.connection.clone(),
                "the vault didn't keep its password".to_owned(),
            );
            false
        } else {
            true
        }
    });
}

/// Whether `[guacamole_json]`'s `domains` and `cidrs` list the target's address, as far as can
/// be told without resolving it ([`crate::dialer::policy::Policy::check_registration`]): the
/// dialer checks every address again when it dials.
fn destination(state: &AppState, config: &GuacamoleJson, target: &Target) -> Result<(), String> {
    if !config.destinations.allows_any() {
        return Err(
            "this server's [guacamole_json] lists no domains or cidrs, so its \
                    connections may go nowhere"
                .to_owned(),
        );
    }
    let edge = &state.config;
    let loopback = edge.dev || edge.targets.allow_loopback;
    let policy = crate::dialer::policy::Policy::new(vec![edge.listen], loopback)
        .with_sandboxes(config.destinations.clone());
    let host = policy.host_addresses().unwrap_or_default();
    policy
        .check_registration(&target.ssh.host, target.ssh.port, &host)
        .map_err(|why| format!("{why}: [guacamole_json] domains and cidrs don't list its address"))
}

/// Removes the vault secrets of `targets`, which went (a sign-in's end): a target with no
/// password has none, and that is no error.
pub(crate) async fn forget(state: &AppState, targets: Vec<String>) {
    for target in targets {
        let name = json::secret_name(&target);
        match state
            .keys
            .remove_secret(name.clone(), salsa_ipc::keys::Precondition::Exists)
            .await
        {
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(secret = %name, error = %e, "guacamole json: removing a password failed")
            }
        }
    }
}

/// Ends the JSON sign-ins that expired, or whose token went unspent ([`json::store`]), and
/// removes their targets' passwords: how many targets went.
pub(crate) async fn purge(state: &AppState) -> anyhow::Result<usize> {
    let gone = state
        .db
        .run(|s| s.guacamole_json_purge(store::now()))
        .await?;
    let count = gone.len();
    forget(state, gone).await;
    Ok(count)
}

/// Guacamole's answer to a failed sign-in, after the refusal is audited and logged.
fn refuse(state: &AppState, refused: &Refused) -> Response {
    audit_refused(state, refused);
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "message": "Invalid login.",
            "translatableMessage": {
                "key": "APP.TEXT_UNTRANSLATED",
                "variables": {"MESSAGE": "Invalid login."},
            },
            "statusCode": null,
            "expected": [
                {"name": "username", "type": "USERNAME"},
                {"name": "password", "type": "PASSWORD"},
            ],
            "type": "INVALID_CREDENTIALS",
        })),
    )
        .into_response()
}

fn audit_refused(state: &AppState, refused: &Refused) {
    tracing::warn!(reason = refused.as_str(), why = %refused, "guacamole json: sign-in refused");
    crate::auth::refused(state, METHOD, None, refused.as_str());
}

/// The first non-empty `name` of a form-encoded `body`.
fn param(body: &[u8], name: &str) -> Option<String> {
    url::form_urlencoded::parse(body)
        .find(|(k, v)| k == name && !v.is_empty())
        .map(|(_, v)| v.into_owned())
}

fn see_other(location: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(
        LOCATION,
        HeaderValue::try_from(location).expect("a path is a header value"),
    );
    response
}

#[cfg(test)]
mod tests;
