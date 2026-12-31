//! Agents' sandbox targets: `POST /api/v1/targets` registers one, `DELETE
//! /api/v1/targets/{name}` removes it, and `session_open{ephemeral}` registers one for a session.
//!
//! - A sandbox target is a row with `source` `agent`, an `owner` (the principal's id) and an
//!   `expires_at`, at a `wss://` or `tcp://` address. Only its owner uses it
//!   ([`salsa_control::inventory`]'s `may_use`).
//! - Its header values and VNC password stay in the edge's memory ([`crate::keys::Held`]),
//!   zeroized when the target goes. The row's `ws_headers` has the names alone. They serve only
//!   the registration they came with (its owner and `expires_at`), and an admin's `salsa target
//!   remove`, which deletes the row from another process, is noticed by [`sweep`].
//! - It goes at `expires_at`, at its owner's removal, at the end of the session it was opened for,
//!   or when the server starts; then every agent session its owner has on it ends. An expiry and
//!   a session's end remove exactly the registration they belong to: the name registered again
//!   since, by anyone, stays.
//! - At registration the edge checks what it can without resolving
//!   ([`crate::dialer::policy::Policy::check_registration`]); the dialer checks the addresses at
//!   every binding's first resolution.

use std::time::Duration;

use salsa_control::Principal;
use salsa_control::inventory::{
    Added, HeaderRef, MAX_SANDBOX_TARGETS, RegisterError, Sandbox, SandboxRow, Target, TargetKind,
    WebSocket,
};
use salsa_ipc::{HostTrust, Secret};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::keys::Held;

/// A sandbox target's name: `^sbx-[a-z0-9][a-z0-9-]{0,58}$`.
pub(crate) fn valid_name(name: &str) -> bool {
    name.strip_prefix(salsa_control::inventory::SANDBOX_PREFIX)
        .is_some_and(|rest| {
            (1..=59).contains(&rest.len())
                && rest.as_bytes()[0] != b'-'
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The default TTL, in milliseconds, under the server's `max_ttl_s`.
pub(crate) const DEFAULT_TTL_MS: u64 = 3_600_000;
/// The shortest TTL, in milliseconds.
pub(crate) const MIN_TTL_MS: u64 = 10_000;

/// Where a sandbox target is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Address {
    Wss(salsa_ipc::ws::WsUrl),
    Tcp(String, u16),
}

impl Address {
    pub(crate) fn host(&self) -> &str {
        match self {
            Self::Wss(u) => &u.host,
            Self::Tcp(h, _) => h,
        }
    }

    pub(crate) fn port(&self) -> u16 {
        match self {
            Self::Wss(u) => u.port,
            Self::Tcp(_, p) => *p,
        }
    }
}

/// A registration, checked.
pub(crate) struct Registration {
    pub(crate) name: String,
    pub(crate) kind: TargetKind,
    /// As given, for the answer.
    pub(crate) url: String,
    pub(crate) address: Address,
    pub(crate) user: Option<String>,
    pub(crate) host_key_sha256: Option<String>,
    pub(crate) cert_sha256: Option<String>,
    pub(crate) headers: Vec<(String, Secret)>,
    pub(crate) password: Option<Secret>,
    pub(crate) ttl_ms: u64,
}

impl std::fmt::Debug for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registration")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("url", &self.url)
            .field("headers", &self.headers.len())
            .field("password", &self.password.is_some())
            .field("ttl_ms", &self.ttl_ms)
            .finish_non_exhaustive()
    }
}

/// The fields `body` may have: `TargetRegisterRequest`'s, or `session_open`'s `ephemeral`'s
/// (no headers and no password).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Rest,
    Ephemeral,
}

/// Checks a registration's fields (a registration's, or `ephemeral`'s): every
/// refusal is `invalid_request`. `max_ttl_s` is `[sandboxes] max_ttl_s`. `default_name` makes
/// the name when the body has none (`ephemeral`'s).
pub(crate) fn parse(
    mut body: Map<String, Value>,
    form: Form,
    max_ttl_s: u32,
    default_name: impl FnOnce() -> String,
) -> Result<Registration, ApiError> {
    let invalid = |m: String| ApiError::invalid(m);
    let allowed: &[&str] = match form {
        Form::Rest => &[
            "name",
            "kind",
            "url",
            "user",
            "host_key_sha256",
            "cert_sha256",
            "headers",
            "password",
            "ttl_ms",
        ],
        Form::Ephemeral => &[
            "name",
            "kind",
            "url",
            "user",
            "host_key_sha256",
            "cert_sha256",
            "ttl_ms",
        ],
    };
    if let Some(key) = body.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(invalid(format!("unknown field {key:?}")));
    }
    let string = |body: &mut Map<String, Value>, key: &str| -> Result<Option<String>, ApiError> {
        match body.remove(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(ApiError::invalid(format!("{key} must be a string"))),
        }
    };
    let name = match (string(&mut body, "name")?, form) {
        (Some(name), _) => name,
        (None, Form::Ephemeral) => default_name(),
        (None, Form::Rest) => return Err(invalid("name is required".into())),
    };
    if !valid_name(&name) {
        return Err(invalid(format!(
            "name {name:?} must match ^sbx-[a-z0-9][a-z0-9-]{{0,58}}$"
        )));
    }
    let kind = match string(&mut body, "kind")?.as_deref() {
        Some("ssh") => TargetKind::Ssh,
        Some("vnc") => TargetKind::Vnc,
        Some(other) => return Err(invalid(format!("kind must be ssh or vnc, not {other:?}"))),
        None => return Err(invalid("kind is required".into())),
    };
    let url = string(&mut body, "url")?.ok_or_else(|| invalid("url is required".into()))?;
    if url.len() > salsa_ipc::ws::MAX_URL {
        return Err(invalid(format!(
            "url is more than {} bytes",
            salsa_ipc::ws::MAX_URL
        )));
    }
    let address = if url.starts_with("tcp://") {
        let (host, port) = salsa_ipc::ws::parse_tcp(&url).map_err(invalid)?;
        Address::Tcp(host, port)
    } else {
        let url = salsa_ipc::ws::parse_wss(&url).map_err(invalid)?;
        salsa_ipc::ws::ProxmoxConsole::of_target(&url).map_err(invalid)?;
        Address::Wss(url)
    };
    let wss = matches!(address, Address::Wss(_));
    let user = string(&mut body, "user")?;
    let host_key_sha256 = string(&mut body, "host_key_sha256")?;
    match kind {
        TargetKind::Ssh => {
            let user = user
                .as_deref()
                .ok_or_else(|| invalid("an ssh sandbox needs user".into()))?;
            salsa_control::validate::check_ssh_user("user", user).map_err(invalid)?;
            let pin = host_key_sha256
                .as_deref()
                .ok_or_else(|| invalid("an ssh sandbox needs host_key_sha256".into()))?;
            if !salsa_control::validate::valid_sha256_fingerprint(pin) {
                return Err(invalid(
                    "host_key_sha256 must match ^SHA256:[A-Za-z0-9+/]{43}$".into(),
                ));
            }
        }
        _ => {
            for (given, key) in [
                (user.is_some(), "user"),
                (host_key_sha256.is_some(), "host_key_sha256"),
            ] {
                if given {
                    return Err(invalid(format!("{key} is for ssh sandboxes")));
                }
            }
        }
    }
    let cert_sha256 = string(&mut body, "cert_sha256")?;
    if let Some(pin) = &cert_sha256 {
        if !wss {
            return Err(invalid("cert_sha256 is for a wss:// url".into()));
        }
        if pin.len() != 64
            || !pin
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid("cert_sha256 must match ^[0-9a-f]{64}$".into()));
        }
    }
    let headers = match body.remove("headers") {
        None => Vec::new(),
        Some(_) if !wss => return Err(invalid("headers are for a wss:// url".into())),
        Some(Value::Object(map)) => {
            salsa_ipc::ws::check_header_names("headers", map.keys().map(String::as_str))
                .map_err(invalid)?;
            let mut headers = Vec::with_capacity(map.len());
            for (name, value) in map {
                let Value::String(value) = value else {
                    return Err(invalid(format!("headers: {name}'s value must be a string")));
                };
                if !salsa_ipc::ws::valid_header_value(value.as_bytes()) {
                    return Err(invalid(format!(
                        "headers: {name}'s value must be 1 to 1024 bytes of printable ASCII"
                    )));
                }
                headers.push((name, Secret::new(value.into_bytes())));
            }
            headers
        }
        Some(_) => return Err(invalid("headers must be an object".into())),
    };
    let password = match body.remove("password") {
        None => None,
        Some(_) if kind != TargetKind::Vnc => {
            return Err(invalid("password is for vnc sandboxes".into()));
        }
        Some(Value::String(p)) if salsa_ipc::ws::valid_header_value(p.as_bytes()) => {
            Some(Secret::new(p.into_bytes()))
        }
        Some(_) => {
            return Err(invalid(
                "password must be 1 to 1024 bytes of printable ASCII".into(),
            ));
        }
    };
    let max_ms = u64::from(max_ttl_s) * 1000;
    let ttl_ms = match body.remove("ttl_ms") {
        None => DEFAULT_TTL_MS.min(max_ms),
        Some(v) => match v.as_u64() {
            Some(n) if (MIN_TTL_MS..=max_ms).contains(&n) => n,
            _ => {
                return Err(invalid(format!(
                    "ttl_ms must be an integer from {MIN_TTL_MS} to {max_ms}"
                )));
            }
        },
    };
    Ok(Registration {
        name,
        kind,
        url,
        address,
        user,
        host_key_sha256,
        cert_sha256,
        headers,
        password,
        ttl_ms,
    })
}

/// Who may register: `dev`, service principals, and hosted MCP clients whose grant
/// names no targets. A hosted client whose grant names targets, a connector token, a person and
/// a run are `forbidden`.
pub(crate) fn may_register(principal: &Principal) -> Result<(), ApiError> {
    let limited = match principal {
        Principal::Dev | Principal::Service(_) => false,
        Principal::Client(_) => principal.target_limit().is_some(),
        Principal::Connector(_) | Principal::User(_) | Principal::Run(_) => true,
    };
    if limited {
        return Err(ApiError::new(
            Code::Forbidden,
            format!("{} opens only the targets its grant names", principal.id()),
        ));
    }
    Ok(())
}

/// The edge's destination check at registration, which resolves nothing: the
/// `[sandboxes]` lists, a literal's six rules (`salsa` included) and the CIDRs, a name's domains
/// when no CIDR is listed. A refusal is `target_denied`.
pub(crate) fn check_destination(state: &AppState, address: &Address) -> Result<(), ApiError> {
    let config = &state.config;
    let loopback = config.dev || config.targets.allow_loopback;
    let policy = crate::dialer::policy::Policy::new(vec![config.listen], loopback)
        .with_sandboxes(config.targets.sandboxes.clone());
    // Behind an unspecified listener, the host's addresses; the dialer reads them again.
    let host = policy.host_addresses().unwrap_or_default();
    policy
        .check_registration(address.host(), address.port(), &host)
        .map_err(|why| ApiError::new(Code::TargetDenied, why))
}

/// The row a registration makes, owned by `owner` and ending at `expires_at`.
pub(crate) fn target_of(r: &Registration, owner: &str, expires_at: i64) -> Target {
    let (host, port) = (r.address.host().to_owned(), r.address.port());
    let websocket = match &r.address {
        Address::Tcp(..) => None,
        Address::Wss(url) => Some(WebSocket {
            url: url.url(),
            headers: r
                .headers
                .iter()
                .map(|(name, _)| HeaderRef {
                    name: name.clone(),
                    secret: None,
                })
                .collect(),
            cert_sha256: r.cert_sha256.clone(),
        }),
    };
    let mut target =
        Target::vnc(r.name.clone(), host, port, None, Vec::new()).with_websocket(websocket);
    if r.kind == TargetKind::Ssh {
        target.kind = TargetKind::Ssh;
        target.ssh.user = r.user.clone().unwrap_or_default();
        target.ssh.host_trust = HostTrust::Pin(r.host_key_sha256.clone().unwrap_or_default());
    }
    target.sandbox = Some(Sandbox {
        owner: owner.to_owned(),
        expires_at,
    });
    target
}

/// What a registration answers: `TargetRegistered`.
pub(crate) fn registered_json(state: &AppState, r: &Registration, expires_at: i64) -> Value {
    let ssh = r.kind == TargetKind::Ssh;
    json!({
        "name": r.name,
        "kind": r.kind.as_str(),
        "url": r.url,
        "expires_at": salsa_control::store::rfc3339(expires_at),
        "principal": ssh.then(|| salsa_ipc::keys::principal(&r.name, r.user.as_deref().unwrap_or_default())),
        "user_ca": ssh.then(|| state.keys.user_ca().to_owned()),
    })
}

/// Registers `r` for `principal` (after the body's checks): the principal, the
/// destination, a name another target has, the cap, then the write; the held values, the expiry
/// and the log. Its `expires_at`, and whether it replaced one of the principal's.
pub(crate) async fn register(
    state: &AppState,
    principal: &Principal,
    r: Registration,
) -> Result<(Registration, i64, Added), ApiError> {
    may_register(principal)?;
    check_destination(state, &r.address)?;
    let now_ms = salsa_control::store::now_ms();
    let asked = (now_ms + r.ttl_ms).div_ceil(1000) as i64;
    // A second later if this name was given that expiry before: each registration is its
    // owner and expiry, which an expiry and a session's end remove exactly.
    let expires_at = state
        .keys
        .reserve_expiry(&r.name, asked, now_ms.div_ceil(1000) as i64);
    let owner = principal.id().to_owned();
    let written = target_of(&r, &owner, expires_at);
    let added = state
        .db
        .run(move |s| Ok(s.register_sandbox_target(&written, now_ms as i64 / 1000)))
        .await
        .map_err(|e| internal(&e))?;
    let added = match added {
        Ok(added) => added,
        Err(RegisterError::Exists(name)) => {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                format!("a target named {name} exists"),
            ));
        }
        Err(RegisterError::Cap) => {
            return Err(ApiError::new(
                Code::PreconditionFailed,
                format!(
                    "{owner} already has {MAX_SANDBOX_TARGETS} sandbox targets: remove one first"
                ),
            ));
        }
        Err(RegisterError::Store(e)) => return Err(internal(&e)),
    };
    let registered = Sandbox {
        owner: owner.clone(),
        expires_at,
    };
    state.keys.hold(
        &r.name,
        &registered,
        Held {
            headers: r.headers.clone(),
            password: r.password.clone(),
        },
    );
    tracing::info!(
        name = %r.name,
        owner = %owner,
        kind = %r.kind.as_str(),
        host = %r.address.host(),
        expires_at = %salsa_control::store::rfc3339(expires_at),
        "sandbox target registered"
    );
    expire_later(state, &r.name, registered, now_ms);
    Ok((r, expires_at, added))
}

fn internal(e: &anyhow::Error) -> ApiError {
    ApiError::store_or(e, || {
        tracing::error!(error = %format!("{e:#}"), "the sandbox targets' store failed");
        ApiError::new(Code::Internal, "the target inventory couldn't be changed")
    })
}

/// Why a sandbox target goes: the audit's reason, and its sessions' `session.closed`
/// reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    Removed,
    Expired,
    SessionEnded,
    Restart,
    /// The node it was registered through was given up.
    NodeLost,
}

impl Reason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::Expired => "expired",
            Self::SessionEnded => "session_ended",
            Self::Restart => "restart",
            Self::NodeLost => "node_lost",
        }
    }

    /// What its sessions' `session.closed` says.
    fn session_reason(self) -> &'static str {
        match self {
            Self::Expired => "target_expired",
            _ => "target_removed",
        }
    }
}

/// Removes the sandbox target `name` if it is `which`: its row (audited as its owner, with
/// `reason`), its held values, and every agent session its owner has on it. Whether there was
/// one.
pub(crate) async fn remove(
    state: &AppState,
    name: &str,
    which: SandboxRow,
    reason: Reason,
) -> Result<bool, ApiError> {
    remove_from(&state.db, &state.keys, &state.agents, name, which, reason).await
}

/// [`remove`], given the store, the keys (the held values) and the agent sessions.
pub(crate) async fn remove_from(
    db: &crate::db::Db,
    keys: &crate::keys::Keys,
    agents: &crate::agent::Agents,
    name: &str,
    which: SandboxRow,
    reason: Reason,
) -> Result<bool, ApiError> {
    let n = name.to_owned();
    let removed = db
        .run(move |s| {
            s.remove_sandbox_target(&n, &which, reason.as_str(), salsa_control::store::now())
        })
        .await
        .map_err(|e| internal(&e))?;
    let Some(removed) = removed else {
        return Ok(false);
    };
    keys.forget(name, &removed);
    let ended = agents.end_on_target(name, &removed.owner, reason.session_reason());
    tracing::info!(name = %name, owner = %removed.owner, reason = %reason.as_str(), sessions = ended, "sandbox target removed");
    Ok(true)
}

/// How often [`sweep`] reads the sandbox targets' rows while the edge holds values.
pub(crate) const SWEEP_MS: u64 = 1000;

/// Forgets (zeroizing) the held values of sandbox targets whose rows went without the edge's
/// knowing, until shutdown: an admin's `salsa target remove` deletes the row from the CLI's
/// process (its sessions go on; the values go). Reads the rows
/// every [`SWEEP_MS`] while anything is held. Logs `held values forgotten` (`name`).
pub(crate) async fn sweep(state: AppState) {
    // What a sweep reads only a commit changes: where commits are seen as they land, it
    // sweeps then, and every ten periods besides ([`crate::db::Db::looks`]).
    let mut looks = state.db.looks(Duration::from_millis(SWEEP_MS));
    loop {
        tokio::select! {
            () = looks.next() => {}
            () = state.shutdown.cancelled() => return,
        }
        sweep_once(&state.db, &state.keys).await;
    }
}

/// One pass of [`sweep`]: the names forgotten.
pub(crate) async fn sweep_once(db: &crate::db::Db, keys: &crate::keys::Keys) -> Vec<String> {
    if keys.is_empty() {
        return Vec::new();
    }
    // What is held from here on was registered after the rows below were read, or as they were.
    let mark = keys.mark();
    let rows = match db.run(|s| s.sandbox_targets()).await {
        Ok(rows) => rows.into_iter().collect(),
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "reading the sandbox targets for their held values");
            return Vec::new();
        }
    };
    let gone = keys.keep_registered(&rows, mark);
    for name in &gone {
        tracing::info!(name = %name, "held values forgotten: the sandbox target's row went");
    }
    gone
}

/// Removes `name` at its `expires_at`, if it is still the registration `registered`: not
/// registered again (for longer, or by another principal after an admin removed it), nor gone.
fn expire_later(state: &AppState, name: &str, registered: Sandbox, now_ms: u64) {
    let wait = Duration::from_millis((registered.expires_at as u64 * 1000).saturating_sub(now_ms));
    let (state, name) = (state.clone(), name.to_owned());
    let shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = shutdown.cancelled() => return,
        }
        let expired = SandboxRow::Exactly(registered);
        if let Err(e) = remove(&state, &name, expired, Reason::Expired).await {
            tracing::warn!(name, "a sandbox target's expiry: {}", e.message);
        }
    });
}

/// Removes this node's sandbox targets before the edge serves: agents' sandbox
/// targets don't survive a restart, and their held values never did. Each is audited `restart`.
/// Another node's live on with its agents; those of no node, registered before
/// the store knew its nodes, go too.
pub(crate) async fn remove_at_start(db: &crate::db::Db, node: &str) -> anyhow::Result<usize> {
    let node = node.to_owned();
    let gone = db
        .run(move |s| {
            let mut gone = Vec::new();
            for (name, _) in s.sandbox_targets_of(&node)? {
                if let Some(removed) = s.remove_sandbox_target(
                    &name,
                    &SandboxRow::Any,
                    Reason::Restart.as_str(),
                    salsa_control::store::now(),
                )? {
                    gone.push((name, removed.owner));
                }
            }
            Ok(gone)
        })
        .await?;
    for (name, owner) in &gone {
        tracing::info!(name = %name, owner = %owner, reason = %Reason::Restart.as_str(), "sandbox target removed");
    }
    Ok(gone.len())
}

/// Removes the sandbox targets registered through the node `node`, which this node gave up,
/// each as [`remove`] removes one (its row audited `node_lost`, its held
/// values, its owner's sessions on it): how many.
pub(crate) async fn remove_on(state: &AppState, node: &str) -> anyhow::Result<usize> {
    let node = node.to_owned();
    let names = state.db.run(move |s| s.sandbox_targets_on(&node)).await?;
    let mut removed = 0;
    for name in names {
        match remove(state, &name, SandboxRow::Any, Reason::NodeLost).await {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(name, "removing a sandbox target: {}", e.message),
        }
    }
    Ok(removed)
}

/// A session's ephemeral sandbox: its target, what it was opened as (for a retry's
/// comparison), its registration (its owner and end), and whether this call registered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ephemeral {
    pub(crate) target: String,
    /// The principal that registered it.
    pub(crate) owner: String,
    pub(crate) kind: TargetKind,
    /// The URL as stored: `wss://…`, or `tcp://HOST:PORT`.
    pub(crate) url: String,
    pub(crate) expires_at: i64,
    /// An ssh sandbox's user, for the login hint.
    pub(crate) user: Option<String>,
    /// This call registered it; a retry's names the session's own.
    pub(crate) new: bool,
}

impl Ephemeral {
    /// The registration the session made: what its end removes, and nothing registered since.
    pub(crate) fn registration(&self) -> Sandbox {
        Sandbox {
            owner: self.owner.clone(),
            expires_at: self.expires_at,
        }
    }
}

/// `session_open{ephemeral}`, before the open: a retry of an open with the same
/// `open_key` in `run` gets its session's sandbox when it was opened with an `ephemeral` of the
/// same kind and URL (`precondition_failed` otherwise); else the sandbox is registered as
/// a registration is, named `sbx-` and 16 random hex digits unless it names itself.
pub(crate) async fn ephemeral(
    state: &AppState,
    principal: &Principal,
    run: &str,
    open: &crate::api::OpenRequest,
    body: Map<String, Value>,
) -> Result<Ephemeral, ApiError> {
    let r = parse(
        body,
        Form::Ephemeral,
        state.config.targets.sandboxes.max_ttl_s,
        || crate::random_id::<8>("sbx-"),
    )?;
    may_register(principal)?;
    let url = match &r.address {
        Address::Wss(u) => u.url(),
        Address::Tcp(host, port) => format!("tcp://{}:{port}", salsa_ipc::ws::bracket(host)),
    };
    if let Some(agent) = state
        .agents
        .reusable(principal.id(), run, open.open_key.as_deref())
    {
        return match state.agents.ephemeral_of(&agent.handle) {
            Some(e) if e.kind == r.kind && e.url == url => Ok(Ephemeral { new: false, ..e }),
            _ => Err(ApiError::new(
                Code::PreconditionFailed,
                format!(
                    "open_key {:?} belongs to session {} on another target",
                    open.open_key.as_deref().unwrap_or_default(),
                    agent.handle
                ),
            )),
        };
    }
    let (r, expires_at, _) = register(state, principal, r).await?;
    Ok(Ephemeral {
        target: r.name,
        owner: principal.id().to_owned(),
        kind: r.kind,
        url,
        expires_at,
        user: r.user,
        new: true,
    })
}

/// An ephemeral open that failed: the sandbox it registered goes (`session_ended`), and the call
/// fails with the open's error; an ssh login the sandbox refused says what its sshd must trust.
pub(crate) async fn open_failed(
    state: &AppState,
    e: &Ephemeral,
    stop: crate::mcp::confirm::Stop,
) -> crate::mcp::confirm::Stop {
    if e.new
        && let Err(failed) = remove(
            state,
            &e.target,
            SandboxRow::Exactly(e.registration()),
            Reason::SessionEnded,
        )
        .await
    {
        tracing::warn!(target = %e.target, "removing a sandbox whose open failed: {}", failed.message);
    }
    match stop {
        crate::mcp::confirm::Stop::Api(mut error)
            if error.code == Code::AuthFailed && e.kind == TargetKind::Ssh =>
        {
            error.message = format!(
                "{}; the sandbox's sshd must trust Salsa's user CA ({}) for the principal {}",
                error.message.trim_end_matches('.'),
                state.keys.user_ca(),
                salsa_ipc::keys::principal(&e.target, e.user.as_deref().unwrap_or_default()),
            );
            crate::mcp::confirm::Stop::Api(error)
        }
        other => other,
    }
}

/// A session its agent closed: its ephemeral sandbox target goes now, before the close's answer,
/// rather than as the session's task ends: the registration it made alone.
pub(crate) async fn session_closed(state: &AppState, handle: &str) {
    if let Some(e) = state.agents.take_ephemeral(handle)
        && let Err(failed) = remove(
            state,
            &e.target,
            SandboxRow::Exactly(e.registration()),
            Reason::SessionEnded,
        )
        .await
    {
        tracing::warn!(target = %e.target, "removing a closed session's sandbox: {}", failed.message);
    }
}

/// `POST /api/v1/targets`: 201 new, 200 replaced, with `TargetRegistered`.
pub(crate) async fn post(
    state: &AppState,
    principal: &Principal,
    body: Map<String, Value>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    let r = parse(
        body,
        Form::Rest,
        state.config.targets.sandboxes.max_ttl_s,
        String::new,
    )?;
    let (r, expires_at, added) = register(state, principal, r).await?;
    let status = match added {
        Added::Added => axum::http::StatusCode::CREATED,
        Added::Replaced => axum::http::StatusCode::OK,
    };
    Ok((status, axum::Json(registered_json(state, &r, expires_at))).into_response())
}

/// `DELETE /api/v1/targets/{name}`: 204, or 404 for a name that isn't the caller's
/// sandbox target.
pub(crate) async fn delete(
    state: &AppState,
    principal: &Principal,
    name: &str,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    if remove(
        state,
        name,
        SandboxRow::Owners(principal.id().to_owned()),
        Reason::Removed,
    )
    .await?
    {
        Ok(axum::http::StatusCode::NO_CONTENT.into_response())
    } else {
        Err(ApiError::new(
            Code::NotFound,
            format!("no sandbox target of yours is named {name}"),
        ))
    }
}

#[cfg(test)]
#[path = "sandbox_tests.rs"]
mod tests;

/// Tests' sandbox rows.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Writes `e`'s row, a vnc sandbox target of `dev`'s, as `session_open{ephemeral}` does.
    pub(crate) async fn register(state: &AppState, e: &Ephemeral) {
        let (host, port) = e
            .url
            .strip_prefix("tcp://")
            .and_then(|a| a.rsplit_once(':'))
            .expect("a tcp:// url");
        let mut target = Target::vnc(
            e.target.clone(),
            host.into(),
            port.parse().unwrap(),
            None,
            Vec::new(),
        );
        target.sandbox = Some(e.registration());
        state
            .db
            .run(move |s| Ok(s.register_sandbox_target(&target, salsa_control::store::now())))
            .await
            .unwrap()
            .unwrap();
    }

    /// The row of the target `name`, if it has one.
    pub(crate) async fn row(state: &AppState, name: &str) -> Option<Target> {
        let name = name.to_owned();
        state.db.run(move |s| s.target(&name)).await.unwrap()
    }
}
