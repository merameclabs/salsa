//! The edge's end of the keys channel: its fd 5, to the keys process,
//! which alone holds the SSH user CA and reads the vault. The edge never holds a private key: it
//! asks for certificates. It never opens the vault's files: it asks for a target's secrets,
//! and passes them on to adapters without keeping or logging them. It never
//! reads the recording key: it asks for each recording's data key, which it
//! holds only while it passes it on or reads a recording. It never reads the anchor key: it asks
//! for each anchor's signature.
//!
//! One task owns the channel: it sends requests with new ids and routes each answer to the
//! request with its id. A request waits at most [`KEYS_TIMEOUT`] for its answer.
//!
//! Beside the vault, it holds what agents registered with their sandbox targets:
//! header values and VNC passwords, in this process's memory only, zeroized when they go
//! ([`Held`]). A WebSocket target's header values are resolved at each open and resume
//! ([`Keys::websocket`]): a vault ref from the vault, a held value from here.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use salsa_ipc::keys::{
    FromKeys, Precondition, SecretInfo, SecretRefusal, ToKeys, Unbound, UserCertRequest, VaultEntry,
};
use salsa_ipc::{Channel, IpcError, IpcSocket, NamedSecret, Secret};
use tokio::sync::{mpsc, oneshot};

/// How long a request waits for the keys process's answer.
pub const KEYS_TIMEOUT: Duration = Duration::from_secs(10);

/// A signed certificate, as the keys process answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// `ssh-ed25519-cert-v01@openssh.com BASE64`.
    pub certificate: String,
    pub serial: u64,
    pub valid_after: u64,
    pub valid_before: u64,
}

type Answer = oneshot::Sender<FromKeys>;
/// A request, given its id.
type Request = Box<dyn FnOnce(u64) -> ToKeys + Send>;

/// A handle on the keys channel.
#[derive(Clone)]
pub struct Keys {
    tx: mpsc::UnboundedSender<(Request, Answer)>,
    /// The user CA's public key, `ALGO BASE64`, as the keys process gave it at startup.
    user_ca: Arc<str>,
    /// Agents' sandbox targets' held values, by target name, each with
    /// the registration it came with.
    held: Arc<std::sync::Mutex<HashMap<String, Holding>>>,
    /// The count of [`Keys::hold`]s so far: each holding's `seq`.
    holds: Arc<std::sync::atomic::AtomicU64>,
    /// The expiries given to each sandbox target name in this process, from now on: no two
    /// registrations of a name share one ([`Keys::reserve_expiry`]).
    expiries: Arc<std::sync::Mutex<HashMap<String, std::collections::BTreeSet<i64>>>>,
    /// The vault entries this edge's writes changed, which the node puts in the store for the
    /// others (`salsa_edge::cluster::vault_sync`), and the bell that says so.
    changed: Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    changed_bell: Arc<tokio::sync::Notify>,
    /// Each of this edge's writes to the vault holds it shared, from its request until its entry
    /// is noted as changed; the vault's sync holds it alone ([`Keys::syncing`]), so that it puts
    /// every write that went before in the store before it takes the store's entries, and never
    /// writes an older entry over one it hasn't put there yet.
    gate: Arc<tokio::sync::RwLock<()>>,
    /// The turns of the vault's sync that started and that ended; `None` while none runs (a
    /// test's edge). What [`Keys::caught_up`] waits on.
    turns: Arc<tokio::sync::watch::Sender<Option<Turns>>>,
    /// When the last turn that [`Keys::missed`] asked for was asked for.
    missed: Arc<tokio::sync::Mutex<Option<tokio::time::Instant>>>,
}

/// How far apart, at least, are the turns of the vault's sync that misses ask for
/// ([`Keys::missed`]).
pub const MISS_EVERY: Duration = Duration::from_secs(1);

/// How many turns of the vault's sync started, and how many ended.
#[derive(Clone, Copy, Debug, Default)]
pub struct Turns {
    started: u64,
    ended: u64,
}

/// A sandbox target's held values and the registration they belong to: its row's owner and
/// `expires_at`, which a registration again (by its owner) changes. They serve only that row.
struct Holding {
    of: salsa_control::inventory::Sandbox,
    /// Which hold this was: a sweep forgets only what was held before it read the rows.
    seq: u64,
    held: Held,
}

/// What the edge holds for an agent's sandbox target: its headers' values
/// and its VNC password, given at registration. Never in `salsa.db`, the vault, a log, the audit
/// or a recording; each [`Secret`] zeroizes when it drops.
#[derive(Clone, Default)]
pub struct Held {
    /// Header name and value, in the order given.
    pub headers: Vec<(String, Secret)>,
    pub password: Option<Secret>,
}

/// Why a WebSocket target's header values couldn't be resolved: the open's error code
/// (`auth_failed` or `internal`) and its message, which names no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderRefused {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keys")
            .field("user_ca", &self.user_ca)
            .finish_non_exhaustive()
    }
}

impl Keys {
    /// Exchanges hellos on the keys socket and asks for the user CA, then starts the task that
    /// owns the socket. The error is the reason the edge can't start.
    pub async fn connect(socket: IpcSocket) -> Result<Self, String> {
        let handshake = async {
            let ipc = |e: IpcError| e.to_string();
            socket.hello(Channel::Keys).await.map_err(ipc)?;
            socket.send(&ToKeys::UserCa { id: 0 }).await.map_err(ipc)?;
            match socket.recv::<FromKeys>().await.map_err(ipc)? {
                Some(FromKeys::UserCa { id: 0, public_key }) => Ok(public_key),
                Some(other) => Err(format!("expected the user CA, got {other:?}")),
                None => Err(IpcError::Closed.to_string()),
            }
        };
        let user_ca = match tokio::time::timeout(KEYS_TIMEOUT, handshake).await {
            Ok(Ok(user_ca)) => user_ca,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("the keys process didn't answer".into()),
        };
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(Arc::new(socket), rx));
        Ok(Self {
            tx,
            user_ca: user_ca.into(),
            held: Arc::default(),
            holds: Arc::default(),
            expiries: Arc::default(),
            changed: Arc::default(),
            changed_bell: Arc::default(),
            gate: Arc::default(),
            turns: Arc::new(tokio::sync::watch::Sender::new(None)),
            missed: Arc::default(),
        })
    }

    /// Notes that this edge's write changed the vault entry `name`.
    fn changed(&self, name: String) {
        lock(&self.changed).insert(name);
        self.changed_bell.notify_one();
    }

    /// Notes `name` again: putting it in the store failed.
    pub fn changed_again(&self, name: String) {
        lock(&self.changed).insert(name);
    }

    /// The vault entries this edge's writes changed since the last call.
    pub fn take_changed(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.changed))
            .into_iter()
            .collect()
    }

    /// Waits for this edge's vault writes under way to be noted, and holds off new ones while the
    /// guard lives: the vault's sync's.
    pub async fn syncing(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.gate.clone().write_owned().await
    }

    /// Waits for a write to change a vault entry, or for [`Keys::caught_up`] to ask for a turn.
    pub async fn changed_rung(&self) {
        self.changed_bell.notified().await;
    }

    /// The vault's sync runs from now on (`salsa_edge::cluster::vault_sync`), before its first turn:
    /// [`Keys::caught_up`] waits for its turns from here, not only once one has started.
    pub fn sync_runs(&self) {
        self.turns.send_if_modified(|t| {
            let none = t.is_none();
            t.get_or_insert_default();
            none
        });
    }

    /// A turn of the vault's sync starts (`salsa_edge::cluster::vault_sync`).
    pub fn turn_started(&self) {
        self.turns
            .send_modify(|t| t.get_or_insert_default().started += 1);
    }

    /// The turns of the vault's sync that started so far.
    pub fn turns_started(&self) -> u64 {
        self.turns.borrow().map_or(0, |t| t.started)
    }

    /// A turn of the vault's sync ended, whether it took anything or not.
    pub fn turn_ended(&self) {
        self.turns
            .send_modify(|t| t.get_or_insert_default().ended += 1);
    }

    /// Asks the vault's sync for a turn now, and waits, at most [`KEYS_TIMEOUT`], for one that
    /// started after the call to end: then this edge's vault writes made before
    /// the call are in the store, and the entries the other nodes put there before it are here.
    /// A node that hands out what another node opens (a JSON sign-in's passwords) waits for it,
    /// and one that misses a secret another node just put reads again after it. At once where
    /// no sync runs.
    pub async fn caught_up(&self) {
        let mut turns = self.turns.subscribe();
        let Some(now) = *turns.borrow_and_update() else {
            return;
        };
        self.changed_bell.notify_one();
        let after = now.started;
        let ended = turns.wait_for(|t| t.is_some_and(|t| t.ended > after));
        if tokio::time::timeout(KEYS_TIMEOUT, ended).await.is_err() {
            tracing::warn!("the vault's sync took no turn in time");
        }
    }

    /// What a caller waits for that misses an entry in this node's vault, or finds one it may
    /// not use, before it says so: another node, or its CLI, may have written it a moment ago.
    /// Everything put in the store before the call is here after it, as with
    /// [`Keys::caught_up`]. It costs at most one turn of the sync each [`MISS_EVERY`], however
    /// many miss: the ones that come meanwhile wait for the next, together, so that guessing
    /// names is no way to keep the store busy.
    pub async fn missed(&self) {
        if self.turns.borrow().is_none() {
            return;
        }
        let asked = tokio::time::Instant::now();
        let mut last = self.missed.lock().await;
        if let Some(at) = *last {
            // The turn waited for with the lock was asked for after this call.
            if at > asked {
                return;
            }
            tokio::time::sleep_until(at + MISS_EVERY).await;
        }
        let at = tokio::time::Instant::now();
        self.caught_up().await;
        *last = Some(at);
    }

    /// The vault's entries `names` (every one, with `None`) sealed under the instance key, and
    /// its id: bytes the edge carries to the store and can't open.
    pub async fn vault_export(
        &self,
        names: Option<Vec<String>>,
    ) -> Result<(String, Vec<VaultEntry>), String> {
        match self
            .ask(Box::new(move |id| ToKeys::VaultExport { id, names }))
            .await?
        {
            FromKeys::VaultExported {
                instance, entries, ..
            } => Ok((instance, entries)),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Writes the store's sealed `entries` into the vault: the names whose file changed.
    pub async fn vault_import(&self, entries: Vec<VaultEntry>) -> Result<Vec<String>, String> {
        match self
            .ask(Box::new(move |id| ToKeys::VaultImport { id, entries }))
            .await?
        {
            FromKeys::VaultImported { changed, .. } => Ok(changed),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Holds `held` for the sandbox target `target` as registered `of`, replacing (and
    /// zeroizing) what it held.
    pub fn hold(&self, target: &str, of: &salsa_control::inventory::Sandbox, held: Held) {
        let seq = self.holds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let holding = Holding {
            of: of.clone(),
            seq,
            held,
        };
        lock(&self.held).insert(target.to_owned(), holding);
    }

    /// The expiry for a registration of the sandbox target `target` that asks for `asked` (unix
    /// seconds) at `now`: `asked`, or the next second no registration of that name in this
    /// process was given. Only the edge registers sandbox targets, and none survives a restart,
    /// so a registration's owner and expiry name it alone: what [`SandboxRow::Exactly`] removes.
    ///
    /// [`SandboxRow::Exactly`]: salsa_control::inventory::SandboxRow::Exactly
    pub fn reserve_expiry(&self, target: &str, asked: i64, now: i64) -> i64 {
        let mut expiries = lock(&self.expiries);
        // A past expiry can't be asked again: every TTL is at least ten seconds.
        expiries.retain(|_, given| {
            given.retain(|&at| at >= now);
            !given.is_empty()
        });
        let given = expiries.entry(target.to_owned()).or_default();
        let mut at = asked;
        while !given.insert(at) {
            at += 1;
        }
        at
    }

    /// Forgets the held values of the sandbox target `target` as registered `of`, which
    /// zeroize. Another registration's (the name registered again since) stay.
    pub fn forget(&self, target: &str, of: &salsa_control::inventory::Sandbox) {
        let mut held = lock(&self.held);
        if held.get(target).is_some_and(|h| h.of == *of) {
            held.remove(target);
        }
    }

    /// A copy of what the edge holds for the sandbox target `target`: only while its row is the
    /// registration the values came with. A row removed by an admin and registered again by
    /// someone else never gets the first registration's values.
    pub fn held(&self, target: &salsa_control::inventory::Target) -> Option<Held> {
        let of = target.sandbox.as_ref()?;
        lock(&self.held)
            .get(&target.name)
            .filter(|h| h.of == *of)
            .map(|h| h.held.clone())
    }

    /// Whether the edge holds nothing for any sandbox target.
    pub fn is_empty(&self) -> bool {
        lock(&self.held).is_empty()
    }

    /// Whether the edge holds values under the name `target`, for any registration.
    #[cfg(any(test, feature = "test-support"))]
    pub fn holds(&self, target: &str) -> bool {
        lock(&self.held).contains_key(target)
    }

    /// Where a sweep starts: what is held from here on, it keeps.
    pub fn mark(&self) -> u64 {
        self.holds.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Forgets (zeroizing) what was held before `mark` for a registration that isn't among
    /// `rows`, the sandbox targets' rows read after `mark`: an admin's `salsa target remove`
    /// deletes the row from another process ("zeroized when it goes").
    /// The names forgotten.
    pub fn keep_registered(
        &self,
        rows: &HashMap<String, salsa_control::inventory::Sandbox>,
        mark: u64,
    ) -> Vec<String> {
        let mut gone = Vec::new();
        lock(&self.held).retain(|name, h| {
            let keep = h.seq >= mark || rows.get(name) == Some(&h.of);
            if !keep {
                gone.push(name.clone());
            }
            keep
        });
        gone.sort();
        gone
    }

    /// A WebSocket target's transport with its header values resolved now:
    /// `None` for a target over TCP. A vault ref takes the vault secret of that name bound to
    /// the target, as `password_ref` does; one not bound is `auth_failed`, logged `target header
    /// secret unavailable`. A held value comes from [`Keys::held`]. A value that isn't 1 to 1,024
    /// bytes of 0x20 to 0x7E is `auth_failed`.
    pub async fn websocket(
        &self,
        target: &salsa_control::inventory::Target,
    ) -> Result<Option<salsa_ipc::WebSocketTransport>, HeaderRefused> {
        let Some(ws) = &target.websocket else {
            return Ok(None);
        };
        let refused = |code, message: String| HeaderRefused { code, message };
        let named: Vec<&str> = ws
            .headers
            .iter()
            .filter_map(|h| h.secret.as_deref())
            .collect();
        let vault = if !named.is_empty() {
            match self.secrets_with(&target.name, &named).await {
                Ok(secrets) => secrets,
                Err(reason) => {
                    tracing::warn!(target = %target.name, %reason, "target header secret unavailable");
                    return Err(refused(
                        "internal",
                        format!("the vault can't be read for target {:?}", target.name),
                    ));
                }
            }
        } else {
            Vec::new()
        };
        let held = self.held(target);
        let mut headers = Vec::with_capacity(ws.headers.len());
        for header in &ws.headers {
            let value = match &header.secret {
                Some(secret) => match vault.iter().find(|s| s.name == *secret) {
                    Some(found) => found.value.clone(),
                    None => {
                        tracing::warn!(
                            target = %target.name,
                            header = %header.name,
                            %secret,
                            "target header secret unavailable"
                        );
                        return Err(refused(
                            "auth_failed",
                            format!(
                                "the target's header {} names the vault secret {secret}, which \
                                 isn't bound to it",
                                header.name
                            ),
                        ));
                    }
                },
                None => match held.as_ref().and_then(|h| {
                    h.headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(&header.name))
                }) {
                    Some((_, value)) => value.clone(),
                    None => {
                        return Err(refused(
                            "auth_failed",
                            format!(
                                "the sandbox target {}'s header {} has no value: register it again",
                                target.name, header.name
                            ),
                        ));
                    }
                },
            };
            if !salsa_ipc::ws::valid_header_value(value.expose()) {
                return Err(refused(
                    "auth_failed",
                    format!(
                        "the target's header {}'s value isn't 1 to 1024 bytes of printable ASCII",
                        header.name
                    ),
                ));
            }
            headers.push(salsa_ipc::WsHeader {
                name: header.name.clone(),
                value,
            });
        }
        let cert_sha256 = match &ws.cert_sha256 {
            None => None,
            Some(pin) => Some(salsa_control::validate::cert_sha256_bytes(pin).ok_or_else(
                || {
                    refused(
                        "internal",
                        format!("target {:?}'s cert_sha256 is malformed", target.name),
                    )
                },
            )?),
        };
        Ok(Some(salsa_ipc::WebSocketTransport {
            url: ws.url.clone(),
            headers,
            cert_sha256,
        }))
    }

    /// The user CA's public key, `ALGO BASE64`.
    pub fn user_ca(&self) -> &str {
        &self.user_ca
    }

    /// Asks for a user certificate. The error is the keys process's reason, or that it didn't
    /// answer.
    pub async fn sign(&self, request: UserCertRequest) -> Result<Signed, String> {
        let answer = self
            .ask(Box::new(move |id| ToKeys::SignUser { id, request }))
            .await?;
        match answer {
            FromKeys::Signed {
                certificate,
                serial,
                valid_after,
                valid_before,
                ..
            } => Ok(Signed {
                certificate,
                serial,
                valid_after,
                valid_before,
            }),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Every vault secret bound to `target`, sorted by name. The error is the keys process's
    /// reason (the vault can't be read), or that it didn't answer.
    ///
    /// An agent's sandbox target (its name starts `sbx-`, which no other target may take) has
    /// none: its values are the ones its owner registered, held here. A
    /// vault secret an admin bound to such a name, or one left from an earlier target of that
    /// name, never reaches whichever agent registers the name.
    pub async fn secrets(&self, target: &str) -> Result<Vec<NamedSecret>, String> {
        if target.starts_with(salsa_control::inventory::SANDBOX_PREFIX) {
            return Ok(Vec::new());
        }
        let target = target.to_owned();
        match self
            .ask(Box::new(move |id| ToKeys::Secrets { id, target }))
            .await?
        {
            FromKeys::Secrets { secrets, .. } => Ok(secrets),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// [`Keys::secrets`], read again after [`Keys::missed`] when one of `names` isn't among them.
    pub async fn secrets_with(
        &self,
        target: &str,
        names: &[&str],
    ) -> Result<Vec<NamedSecret>, String> {
        let secrets = self.secrets(target).await?;
        let has = |name: &&str| secrets.iter().any(|s| s.name == **name);
        if names.iter().all(has) || target.starts_with(salsa_control::inventory::SANDBOX_PREFIX) {
            return Ok(secrets);
        }
        self.missed().await;
        self.secrets(target).await
    }

    /// The value of the typeable secret `name` bound to `target`, for a desktop act's
    /// `type_secret`: the vault marks it typed before it
    /// answers, so each value is released once. The inner error is the vault's refusal, which
    /// names the secret and never holds a value; the outer one, that the keys process didn't
    /// answer. An agent's sandbox target has none, as with [`Keys::secrets`]. A refusal is the
    /// vault's after [`Keys::missed`].
    pub async fn type_secret(
        &self,
        target: &str,
        name: &str,
    ) -> Result<Result<Secret, String>, String> {
        if target.starts_with(salsa_control::inventory::SANDBOX_PREFIX) {
            return Ok(Err(format!(
                "no secret named {name} is bound to the target {target}"
            )));
        }
        match self.type_secret_here(target, name).await? {
            Ok(value) => Ok(Ok(value)),
            Err(_) => {
                self.missed().await;
                self.type_secret_here(target, name).await
            }
        }
    }

    /// [`Keys::type_secret`], as this node's vault is now.
    async fn type_secret_here(
        &self,
        target: &str,
        name: &str,
    ) -> Result<Result<Secret, String>, String> {
        let _writing = self.gate.read().await;
        let (target, entry) = (target.to_owned(), format!("secret/{name}"));
        let name = name.to_owned();
        match self
            .ask(Box::new(move |id| ToKeys::TypeSecret { id, target, name }))
            .await?
        {
            FromKeys::ProviderKey { key: Some(key), .. } => {
                // Typed once across the nodes: the mark goes to them too.
                self.changed(entry);
                Ok(Ok(key))
            }
            FromKeys::Refused { reason, .. } => Ok(Err(reason)),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Whether `type_secret` may type the secret `name` into a desktop of `target`, as far as the
    /// vault's listing says, without its value: checked before a
    /// person is asked to confirm it. The inner error is the vault's reason, as
    /// [`Keys::type_secret`]'s, after [`Keys::missed`]; the outer one, that the keys process
    /// didn't answer.
    pub async fn typeable(&self, target: &str, name: &str) -> Result<Result<(), String>, String> {
        let refusal = |listed: &[SecretInfo]| {
            let info = listed.iter().find(|s| s.name == name);
            SecretInfo::typing_refusal(name, target, info)
        };
        if target.starts_with(salsa_control::inventory::SANDBOX_PREFIX) {
            return Ok(refusal(&[]).map_or(Ok(()), Err));
        }
        if refusal(&self.list_secrets().await?).is_none() {
            return Ok(Ok(()));
        }
        self.missed().await;
        Ok(refusal(&self.list_secrets().await?).map_or(Ok(()), Err))
    }

    /// Every vault secret, sorted by name, without its value.
    pub async fn list_secrets(&self) -> Result<Vec<SecretInfo>, String> {
        match self.ask(Box::new(|id| ToKeys::ListSecrets { id })).await? {
            FromKeys::SecretList { secrets, .. } => Ok(secrets),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Writes a secret through the keys process, which checks `precondition` and writes in one
    /// request: what it wrote and whether the name was new, or why not.
    /// The outer error is that it didn't answer.
    pub async fn put_secret(
        &self,
        name: String,
        targets: Vec<String>,
        value: Secret,
        precondition: Precondition,
    ) -> Result<Result<(SecretInfo, bool), SecretRefusal>, String> {
        let _writing = self.gate.read().await;
        let entry = format!("secret/{name}");
        let answer = self
            .ask(Box::new(move |id| ToKeys::PutSecret {
                id,
                name,
                targets,
                value,
                precondition,
            }))
            .await?;
        match answer {
            FromKeys::SecretPut {
                secret, created, ..
            } => {
                self.changed(entry);
                Ok(Ok((secret, created)))
            }
            FromKeys::SecretRefused { why, .. } => Ok(Err(why)),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Removes a secret through the keys process, under `precondition`.
    pub async fn remove_secret(
        &self,
        name: String,
        precondition: Precondition,
    ) -> Result<Result<(), SecretRefusal>, String> {
        let _writing = self.gate.read().await;
        let entry = format!("secret/{name}");
        let answer = self
            .ask(Box::new(move |id| ToKeys::RemoveSecret {
                id,
                name,
                precondition,
            }))
            .await?;
        match answer {
            FromKeys::SecretRemoved { .. } => {
                self.changed(entry);
                Ok(Ok(()))
            }
            FromKeys::SecretRefused { why, .. } => Ok(Err(why)),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Unbinds every secret from the target `target`, which is being removed:
    /// what the vault did. The error is the keys
    /// process's reason, or that it didn't answer.
    pub async fn unbind_target(&self, target: String) -> Result<Unbound, String> {
        let _writing = self.gate.read().await;
        match self
            .ask(Box::new(move |id| ToKeys::UnbindTarget { id, target }))
            .await?
        {
            FromKeys::TargetUnbound { unbound, .. } => {
                for name in unbound.names() {
                    self.changed(format!("secret/{name}"));
                }
                Ok(unbound)
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Binds every secret bound to the target `target` to `to` in its place, the target being
    /// renamed: the secrets it bound. The error is the keys process's reason, or
    /// that it didn't answer.
    pub async fn rename_target(&self, target: String, to: String) -> Result<Vec<String>, String> {
        let _writing = self.gate.read().await;
        match self
            .ask(Box::new(move |id| ToKeys::RenameTarget { id, target, to }))
            .await?
        {
            FromKeys::TargetRenamed { secrets, .. } => {
                for name in &secrets {
                    self.changed(format!("secret/{name}"));
                }
                Ok(secrets)
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The API key of the LLM provider `name` (Agents in the app), or `None` when none is set. The error is
    /// the keys process's reason, or that it didn't answer; neither holds a key.
    pub async fn provider_key(&self, name: &str) -> Result<Option<Secret>, String> {
        let name = name.to_owned();
        match self
            .ask(Box::new(move |id| ToKeys::ProviderKey { id, name }))
            .await?
        {
            FromKeys::ProviderKey { key, .. } => Ok(key),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Writes the API key of the provider `name`, replacing any.
    pub async fn put_provider_key(&self, name: &str, value: Secret) -> Result<(), String> {
        let _writing = self.gate.read().await;
        let entry = format!("provider/{name}");
        let name = name.to_owned();
        match self
            .ask(Box::new(move |id| ToKeys::PutProviderKey {
                id,
                name,
                value,
            }))
            .await?
        {
            FromKeys::ProviderKeySet { .. } => {
                self.changed(entry);
                Ok(())
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Removes the API key of the provider `name`: whether there was one.
    pub async fn remove_provider_key(&self, name: &str) -> Result<bool, String> {
        let _writing = self.gate.read().await;
        let entry = format!("provider/{name}");
        let name = name.to_owned();
        match self
            .ask(Box::new(move |id| ToKeys::RemoveProviderKey { id, name }))
            .await?
        {
            FromKeys::ProviderKeyRemoved { existed, .. } => {
                self.changed(entry);
                Ok(existed)
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The client build key's public key, and its signature that names the certificate whose
    /// SHA-256 is `sha256` to the Salsa clients.
    pub async fn sign_client_certificate(&self, sha256: &str) -> Result<(String, String), String> {
        let sha256 = sha256.to_owned();
        match self
            .ask(Box::new(move |id| ToKeys::SignClientCertificate {
                id,
                sha256,
            }))
            .await?
        {
            FromKeys::ClientCertificateSigned { key, signature, .. } => Ok((key, signature)),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The client build key's public key, and its signature of the Salsa client's build `file`
    /// whose SHA-256 is `sha256`: refused unless it came with this salsa.
    pub async fn sign_client_build(
        &self,
        file: &str,
        sha256: &str,
    ) -> Result<(String, String), String> {
        let (file, sha256) = (file.to_owned(), sha256.to_owned());
        match self
            .ask(Box::new(move |id| ToKeys::SignClientBuild {
                id,
                file,
                sha256,
            }))
            .await?
        {
            FromKeys::ClientCertificateSigned { key, signature, .. } => Ok((key, signature)),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The edge's sealing key: the same on every node of the instance.
    pub async fn edge_key(&self) -> Result<Secret, String> {
        match self.ask(Box::new(|id| ToKeys::EdgeKey { id })).await? {
            FromKeys::ProviderKey { key: Some(key), .. } => Ok(key),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The password of the mail server an admin set in the app,
    /// or `None` when none is set. The error is the
    /// keys process's reason, or that it didn't answer; neither holds a password.
    pub async fn mail_password(&self) -> Result<Option<Secret>, String> {
        match self.ask(Box::new(|id| ToKeys::MailPassword { id })).await? {
            FromKeys::ProviderKey { key, .. } => Ok(key),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Writes the mail server's password, replacing any.
    pub async fn put_mail_password(&self, value: Secret) -> Result<(), String> {
        let _writing = self.gate.read().await;
        match self
            .ask(Box::new(move |id| ToKeys::PutMailPassword { id, value }))
            .await?
        {
            FromKeys::ProviderKeySet { .. } => {
                self.changed("mail".into());
                Ok(())
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Removes the mail server's password: whether there was one.
    pub async fn remove_mail_password(&self) -> Result<bool, String> {
        let _writing = self.gate.read().await;
        match self
            .ask(Box::new(|id| ToKeys::RemoveMailPassword { id }))
            .await?
        {
            FromKeys::ProviderKeyRemoved { existed, .. } => {
                self.changed("mail".into());
                Ok(existed)
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// A new data key for the recording `recording`: the key, the recording key's id (`kek`), and
    /// the key wrapped by it. The error is the keys process's reason, or that it didn't answer.
    pub async fn new_recording_key(
        &self,
        recording: &str,
    ) -> Result<(Secret, String, Vec<u8>), String> {
        let recording = recording.to_owned();
        let answer = self
            .ask(Box::new(move |id| ToKeys::NewRecordingKey {
                id,
                recording,
            }))
            .await?;
        recording_key(answer)
    }

    /// Opens the recording `recording`'s data key, `wrapped` by the recording key `kek`.
    pub async fn open_recording_key(
        &self,
        recording: &str,
        kek: &str,
        wrapped: Vec<u8>,
    ) -> Result<Secret, String> {
        let (recording, kek) = (recording.to_owned(), kek.to_owned());
        let answer = self
            .ask(Box::new(move |id| ToKeys::OpenRecordingKey {
                id,
                recording,
                kek,
                wrapped,
            }))
            .await?;
        recording_key(answer).map(|(key, ..)| key)
    }

    /// Signs an anchor's message with the anchor key: its id (`kid`) and the 64-byte signature.
    /// The error is the keys process's reason (`not an anchor message`), or that it didn't answer.
    pub async fn sign_anchor(&self, message: Vec<u8>) -> Result<(String, Vec<u8>), String> {
        match self
            .ask(Box::new(move |id| ToKeys::SignAnchor { id, message }))
            .await?
        {
            FromKeys::AnchorSigned { kid, signature, .. } if signature.len() == 64 => {
                Ok((kid, signature))
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The node key's id and its Ed25519 public key, which the node's start
    /// writes in the store.
    pub async fn node_key(&self) -> Result<salsa_control::nodes::PublicKey, String> {
        match self.ask(Box::new(|id| ToKeys::NodeKey { id })).await? {
            FromKeys::NodeKey {
                kid, public_key, ..
            } if public_key.len() == 32 => Ok(salsa_control::nodes::PublicKey { kid, public_key }),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// The anchor key's Ed25519 public key, which checks this node's anchor
    /// log: another node's `salsa recording` is given it with the log.
    pub async fn anchor_key(&self) -> Result<[u8; 32], String> {
        match self.ask(Box::new(|id| ToKeys::AnchorKey { id })).await? {
            FromKeys::AnchorKey { public_key, .. } => public_key
                .try_into()
                .map_err(|_| "the anchor key's public key isn't 32 bytes".to_owned()),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Signs a node's hello with the node key: the 64-byte signature. The
    /// error is the keys process's reason (`not a hello message`), or that it didn't answer.
    pub async fn sign_hello(&self, hello: &salsa_ipc::keys::NodeHello) -> Result<Vec<u8>, String> {
        let message = hello.message();
        match self
            .ask(Box::new(move |id| ToKeys::SignHello { id, message }))
            .await?
        {
            FromKeys::HelloSigned { signature, .. } if signature.len() == 64 => Ok(signature),
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Signs a VAPID token's signing input with the push key: the push key's public
    /// key (65 bytes) and the ES256 signature (64). The error is the keys process's reason, or that
    /// it didn't answer.
    pub async fn sign_push(&self, message: Vec<u8>) -> Result<(Vec<u8>, Vec<u8>), String> {
        let _writing = self.gate.read().await;
        match self
            .ask(Box::new(move |id| ToKeys::SignPush { id, message }))
            .await?
        {
            FromKeys::PushSigned {
                public_key,
                signature,
                ..
            } if public_key.len() == 65 && signature.len() == 64 => {
                // The first signature makes the push key: the first node's is every node's.
                self.changed("push".into());
                Ok((public_key, signature))
            }
            FromKeys::Refused { reason, .. } => Err(reason),
            other => Err(format!("the keys process answered {other:?}")),
        }
    }

    /// Sends a request and waits at most [`KEYS_TIMEOUT`] for its answer.
    async fn ask(&self, request: Request) -> Result<FromKeys, String> {
        let (answer, answered) = oneshot::channel();
        let no_answer = || "the keys process didn't answer".to_owned();
        if self.tx.send((request, answer)).is_err() {
            return Err(no_answer());
        }
        match tokio::time::timeout(KEYS_TIMEOUT, answered).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) | Err(_) => Err(no_answer()),
        }
    }
}

fn recording_key(answer: FromKeys) -> Result<(Secret, String, Vec<u8>), String> {
    match answer {
        FromKeys::RecordingKey {
            kek, key, wrapped, ..
        } if key.expose().len() == 32 => Ok((key, kek, wrapped)),
        FromKeys::Refused { reason, .. } => Err(reason),
        other => Err(format!("the keys process answered {other:?}")),
    }
}

/// Why a session can't have its target's secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSecrets {
    /// No secret named by the target's `password_ref` is bound to it: `auth_failed`.
    NoPassword,
    /// The vault can't be read, or the keys process didn't answer: `internal`.
    Unreadable,
}

/// A session's secrets from the vault: every secret bound to `target`, and the one its
/// `password_ref` names. A refusal logs `target password unavailable`, whose `reason` never holds
/// a value.
pub async fn session_secrets(
    keys: &Keys,
    target: &salsa_control::inventory::Target,
) -> Result<(Vec<NamedSecret>, Option<NamedSecret>), NoSecrets> {
    let password_ref = target.password_ref.as_deref().unwrap_or_default();
    let refused = |reason: &str, why: NoSecrets| {
        tracing::warn!(target = %target.name, %password_ref, %reason, "target password unavailable");
        why
    };
    // Another node may have put the password a moment ago (a JSON sign-in's target, opened at
    // once through this node): the store is read before it is missing.
    let named: Vec<&str> = target.password_ref.as_deref().into_iter().collect();
    let secrets = match keys.secrets_with(&target.name, &named).await {
        Ok(secrets) => secrets,
        Err(reason) => return Err(refused(&reason, NoSecrets::Unreadable)),
    };
    let Some(name) = &target.password_ref else {
        return Ok((secrets, None));
    };
    match secrets.iter().find(|s| s.name == *name).cloned() {
        Some(password) => Ok((secrets, Some(password))),
        None => Err(refused(
            &format!("no vault secret named {name} is bound to {}", target.name),
            NoSecrets::NoPassword,
        )),
    }
}

/// Why an agent's exec session on `target` can't take its secrets, if one is too short to mask
/// in its jobs' output ([`salsa_ipc::control::MASKED_SECRET_MIN`]): a vnc or rdp target's
/// password may be shorter, but not one an agent runs jobs beside. Never holds a value.
pub fn unmaskable(target: &str, secrets: &[NamedSecret]) -> Option<String> {
    use salsa_ipc::control::MASKED_SECRET_MIN;
    let short = secrets
        .iter()
        .find(|s| s.value.expose().len() < MASKED_SECRET_MIN)?;
    tracing::warn!(target = %target, secret = %short.name, "a secret bound to the target is too short to mask");
    Some(format!(
        "the vault secret {:?} bound to target {target:?} is shorter than {MASKED_SECRET_MIN} \
         bytes, and an agent's jobs on it mask it in their output, which needs \
         {MASKED_SECRET_MIN} or more: give it a longer value, or bind it only to vnc and rdp \
         targets",
        short.name
    ))
}

/// A terminal session's password: none without a `password_ref`, which
/// asks the vault nothing; otherwise the vault's. The error is the `Open`'s SWP error code.
pub async fn terminal_password(
    keys: &Keys,
    target: &salsa_control::inventory::Target,
) -> Result<Option<NamedSecret>, &'static str> {
    // An agent's vnc sandbox's password is the one it registered, held here. A JSON
    // sign-in's target has an owner too, and its password in the vault.
    if target
        .sandbox
        .as_ref()
        .is_some_and(|s| !salsa_control::guacamole::json::is_sign_in(&s.owner))
    {
        return Ok(keys
            .held(target)
            .and_then(|held| held.password)
            .map(|value| NamedSecret {
                name: "registered".into(),
                value,
            }));
    }
    if target.password_ref.is_none() {
        return Ok(None);
    }
    match session_secrets(keys, target).await {
        // The other secrets bound to the target drop here: a terminal session gets only its
        // password.
        Ok((_, password)) => Ok(password),
        Err(NoSecrets::NoPassword) => Err("auth_failed"),
        Err(NoSecrets::Unreadable) => Err("internal"),
    }
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The task that owns the channel: requests out with new ids, answers back to their requests.
async fn run(socket: Arc<IpcSocket>, mut requests: mpsc::UnboundedReceiver<(Request, Answer)>) {
    let mut answers = socket.clone().spawn_reader::<FromKeys>();
    let mut pending: HashMap<u64, Answer> = HashMap::new();
    let mut next_id: u64 = 1;
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some((request, answer)) = request else { break };
                let id = next_id;
                next_id += 1;
                // Requests that waited past their timeout are no longer asked about.
                pending.retain(|_, a| !a.is_closed());
                pending.insert(id, answer);
                if let Err(e) = socket.send(&request(id)).await {
                    tracing::error!("the keys channel broke: {e}");
                    break;
                }
            }
            answer = answers.recv() => match answer {
                Some(Ok((answer, _))) => {
                    let id = match &answer {
                        FromKeys::UserCa { id, .. }
                        | FromKeys::Signed { id, .. }
                        | FromKeys::Refused { id, .. }
                        | FromKeys::Secrets { id, .. }
                        | FromKeys::RecordingKey { id, .. }
                        | FromKeys::AnchorSigned { id, .. }
                        | FromKeys::SecretList { id, .. }
                        | FromKeys::SecretPut { id, .. }
                        | FromKeys::SecretRemoved { id }
                        | FromKeys::SecretRefused { id, .. }
                        | FromKeys::ProviderKey { id, .. }
                        | FromKeys::ProviderKeySet { id }
                        | FromKeys::ProviderKeyRemoved { id, .. }
                        | FromKeys::PushSigned { id, .. }
                        | FromKeys::VaultExported { id, .. }
                        | FromKeys::VaultImported { id, .. }
                        | FromKeys::NodeKey { id, .. }
                        | FromKeys::HelloSigned { id, .. }
                        | FromKeys::AnchorKey { id, .. }
                        | FromKeys::ClientCertificateSigned { id, .. }
                        | FromKeys::TargetUnbound { id, .. }
                        | FromKeys::TargetRenamed { id, .. } => *id,
                    };
                    if let Some(waiting) = pending.remove(&id) {
                        let _ = waiting.send(answer);
                    }
                }
                Some(Err(e)) => {
                    tracing::error!("the keys channel broke: {e}");
                    break;
                }
                None => {
                    tracing::error!("the keys process closed its channel");
                    break;
                }
            }
        }
    }
    // Waiting requests hear that no answer is coming as their senders drop.
}

/// A keys service in this process, with a CA of its own and an empty vault: for the edge's
/// in-process tests.
#[cfg(any(test, feature = "test-support"))]
pub async fn in_process() -> Keys {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    in_process_at(DIR.get_or_init(|| tempfile::tempdir().unwrap()).path()).await
}

/// A keys service in this process, with the CA and the vault in `state_dir`'s `keys/`.
#[cfg(any(test, feature = "test-support"))]
pub async fn in_process_at(state_dir: &std::path::Path) -> Keys {
    Keys::connect(salsa_keys::in_process(state_dir).unwrap())
        .await
        .unwrap()
}

#[cfg(test)]
mod header_tests {
    use std::path::Path;

    use salsa_control::inventory::{HeaderRef, Sandbox, Target};
    use salsa_ipc::Secret;

    use super::*;

    fn value(t: &salsa_ipc::WebSocketTransport, i: usize) -> String {
        String::from_utf8(t.headers[i].value.expose().to_vec()).unwrap()
    }

    /// A WebSocket target's header values at the open: vault refs bound to
    /// the target, an unbound ref `auth_failed` with its log line, held values for a sandbox
    /// target, a bad value; no value in any log line.
    #[tokio::test(flavor = "current_thread")]
    async fn header_values_come_from_the_vault_or_the_registration() {
        let (logs, _guard) = crate::testlog::Logs::capture();
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let vault = salsa_keys::FileSecretStore::open(&state_dir).unwrap();
        let set = |name: &str, targets: &[&str], value: &str| {
            let targets: Vec<String> = targets.iter().map(|&t| t.to_owned()).collect();
            vault
                .set(
                    name,
                    &targets,
                    &Secret::new(value.as_bytes().to_vec()),
                    false,
                    1_793_880_000,
                )
                .unwrap();
        };
        set("ws-token", &["ws"], "tok-vault-xyzzy");
        set("other-token", &["elsewhere"], "tok-other-xyzzy");
        set("bad-token", &["bad"], "tok\tbad-xyzzy");
        let keys = in_process_at(&state_dir).await;
        let table = |name: &str, headers: &str| {
            format!(
                "[[target]]\nname = \"{name}\"\nkind = \"vnc\"\nurl = \"wss://h:9443/w\"\n\
                 cert_sha256 = \"{}\"\nheaders = {{ {headers} }}\n\n",
                "ab".repeat(32)
            )
        };
        let config = salsa_config::config::Config::parse(
            &[
                table("ws", "\"e2b-traffic-access-token\" = \"ws-token\""),
                table("elsewhere", "\"e2b-traffic-access-token\" = \"ws-token\""),
                table("bad", "x = \"bad-token\""),
                "[[target]]\nname = \"tcp\"\nkind = \"vnc\"\nhost = \"h\"\nport = 1\n".into(),
            ]
            .concat(),
            Path::new("."),
        )
        .unwrap();
        let target = |name: &str| config.target(name).unwrap().clone();

        // A vault ref bound to the target: its value, the url and the pin.
        let t = keys.websocket(&target("ws")).await.unwrap().unwrap();
        assert_eq!(t.url, "wss://h:9443/w");
        assert_eq!(t.cert_sha256, Some([0xab; 32]));
        assert_eq!(t.headers[0].name, "e2b-traffic-access-token");
        assert_eq!(value(&t, 0), "tok-vault-xyzzy");
        // A target over TCP has none, and asks the vault nothing.
        assert!(keys.websocket(&target("tcp")).await.unwrap().is_none());
        // A ref that isn't bound to the target (it is another's): auth_failed, logged.
        let refused = keys.websocket(&target("elsewhere")).await.unwrap_err();
        assert_eq!(
            refused,
            HeaderRefused {
                code: "auth_failed",
                message: "the target's header e2b-traffic-access-token names the vault secret \
                          ws-token, which isn't bound to it"
                    .into()
            }
        );
        let line = logs.lines("target header secret unavailable");
        assert_eq!(line.len(), 1, "{}", logs.text());
        for field in [
            "target=elsewhere",
            "header=e2b-traffic-access-token",
            "secret=ws-token",
        ] {
            assert!(line[0].contains(field), "{}", line[0]);
        }
        // A value that isn't printable ASCII: auth_failed.
        assert_eq!(
            keys.websocket(&target("bad")).await.unwrap_err().code,
            "auth_failed"
        );

        // A sandbox target's held values, resolved at each open; forgotten, it has none.
        let mut sbx: Target = target("ws");
        sbx.name = "sbx-held".into();
        sbx.websocket.as_mut().unwrap().headers = vec![HeaderRef {
            name: "e2b-traffic-access-token".into(),
            secret: None,
        }];
        let first = Sandbox {
            owner: "dev".into(),
            expires_at: 1_000,
        };
        sbx.sandbox = Some(first.clone());
        let held = |v: &str| Held {
            headers: vec![(
                "e2b-traffic-access-token".into(),
                Secret::new(v.as_bytes().to_vec()),
            )],
            password: None,
        };
        keys.hold("sbx-held", &first, held("tok-held-xyzzy-1"));
        let t = keys.websocket(&sbx).await.unwrap().unwrap();
        assert_eq!(value(&t, 0), "tok-held-xyzzy-1");
        // Registered again by its owner: the next open takes the new value, and the old
        // registration's forgetting leaves it.
        let again = Sandbox {
            owner: "dev".into(),
            expires_at: 2_000,
        };
        sbx.sandbox = Some(again.clone());
        keys.hold("sbx-held", &again, held("tok-held-xyzzy-2"));
        let t = keys.websocket(&sbx).await.unwrap().unwrap();
        assert_eq!(value(&t, 0), "tok-held-xyzzy-2");
        keys.forget("sbx-held", &first);
        assert!(keys.holds("sbx-held"));
        // A row of that name that isn't the registration (an admin removed it, and another
        // principal registered the name): the values aren't its.
        let mut other = sbx.clone();
        other.sandbox = Some(Sandbox {
            owner: "sp-other".into(),
            expires_at: 2_000,
        });
        assert!(keys.held(&other).is_none());
        assert_eq!(
            keys.websocket(&other).await.unwrap_err().code,
            "auth_failed"
        );
        keys.forget("sbx-held", &again);
        assert!(!keys.holds("sbx-held"));
        assert_eq!(keys.websocket(&sbx).await.unwrap_err().code, "auth_failed");
        // A held value that isn't printable ASCII.
        keys.hold("sbx-held", &again, held("a\nb"));
        assert_eq!(keys.websocket(&sbx).await.unwrap_err().code, "auth_failed");

        // A sweep forgets what was held before it read the rows, for a registration that isn't
        // a row any more; it keeps what is still a row, and what was held after its mark.
        let mark = keys.mark();
        let rows = HashMap::from([("sbx-held".to_owned(), again.clone())]);
        assert!(keys.keep_registered(&rows, mark).is_empty());
        assert_eq!(keys.keep_registered(&HashMap::new(), mark), ["sbx-held"]);
        assert!(!keys.holds("sbx-held"));
        let mark = keys.mark();
        keys.hold("sbx-held", &again, held("tok-held-xyzzy-3"));
        assert!(keys.keep_registered(&HashMap::new(), mark).is_empty());
        assert!(keys.holds("sbx-held"));
        // The vault has nothing for a sandbox target's name, even a secret bound to it.
        set("sbx-token", &["sbx-held"], "tok-sbx-vault-xyzzy");
        assert!(keys.secrets("sbx-held").await.unwrap().is_empty());

        // No value reached a log line, and the transport's Debug shows none.
        let text = logs.text();
        assert!(!text.contains("xyzzy"), "{text}");
        assert!(!format!("{t:?}").contains("xyzzy"));
    }
}
