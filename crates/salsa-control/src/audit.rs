//! The audit log: the `audit` table of `salsa.db` (schema version 6), one
//! hash-chained entry per row, anchored with the recordings.
//!
//! - **An entry** is a JSON object stored as compact text, with exactly the keys `seq`, `at`,
//!   `actor`, `action`, `subject`, `detail` and `prev`, in that order ([`Event`] makes the action
//!   and its detail). The row's `hash` is the SHA-256 of the text; `prev` is the previous row's
//!   hash in hex, or 64 zeros for entry 1.
//! - **Appending** ([`append`]) reads the last row and inserts the next inside a `BEGIN IMMEDIATE`
//!   transaction, so SQLite's write lock serializes every appender, the edge's connections and the
//!   CLIs. A CLI's change and its entry commit in the same transaction.
//! - **Verifying** ([`Store::audit_verify`]) checks the chain, and [`check_heads`] the anchored
//!   heads: an edit that fixes every later hash, or a cut of the newest entries, passes the chain
//!   but contradicts an anchor.
//! - **Finding** ([`Store::audit_find`], [`Store::audit_count`]): a filter reads its entries from
//!   an index of the log's keys (`audit_keys`: [`keys`]), kept beside the
//!   chain, which they leave as it is; the log is read by `seq` alone, a page at a time.
//!
//! No entry holds a secret's value, a token, a proof, a key, or anything recorded.

use crate::db::{Connection, OptionalExtension, TransactionBehavior, params};
use anyhow::Result;
use salsa_ipc::hex;
use serde_json::{Map, Value, json};

use crate::Store;

mod keys;
pub use keys::{FILL_BATCH, Filled, NewEntry};

/// The entry's keys, in order.
pub const ENTRY_KEYS: [&str; 7] = ["seq", "at", "actor", "action", "subject", "detail", "prev"];
/// A SHA-256 hash.
pub type Hash = [u8; 32];
/// The `prev` of entry 1, and the head of an empty audit log.
pub const ZERO: Hash = [0; 32];

/// A WebSocket target's part of `target.added`: its URL and its headers'
/// names, as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedWebSocket {
    pub url: String,
    pub headers: Vec<String>,
}

/// `client.enrolled`'s part for a computer a key enrolled: the key's id, the
/// folder it goes in, its shell target (none when the key offers no shell), and whether it waits
/// for an admin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByKey {
    pub key: String,
    pub folder: String,
    pub shell: Option<String>,
    pub waiting: bool,
}

/// A clipboard entry's HMACs: each format's name (`text`, `html`, `image`) and
/// the HMAC-SHA256 of its bytes under the installation's clipboard key, in lowercase hex. The
/// entry's `hmac` is an object of them, or null when the entry has none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipHmacs(pub Vec<(&'static str, String)>);

impl ClipHmacs {
    fn to_value(&self) -> Value {
        if self.0.is_empty() {
            return Value::Null;
        }
        Value::Object(
            self.0
                .iter()
                .map(|(format, hex)| ((*format).to_owned(), Value::String(hex.clone())))
                .collect(),
        )
    }
}

/// What an entry records: its `action`, and the `detail` that goes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A session opened (when the adapter said `Opened`). `kind` is `terminal` or `agent`;
    /// `handle` is an agent session's `sh-…`.
    SessionOpened {
        kind: &'static str,
        target: String,
        ssh_user: String,
        handle: Option<String>,
        /// An embed session's user, as its ticket named them; absent
        /// from the detail of every other session.
        user: Option<String>,
    },
    /// A session ended: why.
    SessionClosed {
        kind: &'static str,
        reason: String,
    },
    /// A recording played through the API.
    RecordingPlayed {
        format: &'static str,
    },
    /// A recording exported by `salsa recording export`.
    RecordingExported {
        format: &'static str,
    },
    /// `salsa target add`, with whether `--replace` replaced one.
    TargetAdded {
        replaced: bool,
        host: String,
        port: u16,
        user: String,
        roles: Vec<String>,
        /// Its tags.
        tags: Vec<String>,
        /// A vnc or rdp target's clipboard policy.
        clipboard: Option<salsa_ipc::ClipboardPolicy>,
        /// An rdp target's login.
        rdp: Option<crate::rdp_login::RdpLogin>,
        /// A WebSocket target's URL and header names (never a value).
        websocket: Option<AddedWebSocket>,
        /// A sandbox target's owner and expiry (unix seconds).
        sandbox: Option<(String, i64)>,
        /// The folder it is in, absent from the detail when none.
        group: Option<String>,
        /// The ssh target whose SFTP moves a desktop's files, absent from the detail when none.
        files_via: Option<String>,
    },
    /// A sandbox target's removal says why: `removed`, `expired`,
    /// `session_ended` or `restart`. Every other target's has no reason. The vault's secrets its
    /// removal unbound: `secrets_unbound` (still bound to other targets) and `secrets_removed`
    /// (bound to it alone), each present when not empty.
    TargetRemoved {
        reason: Option<String>,
        secrets: salsa_ipc::keys::Unbound,
    },
    /// `salsa rdp probe`, before it connects: where it connects, and
    /// whether it records the graphics stream.
    TargetProbed {
        host: String,
        port: u16,
        record: bool,
    },
    /// An admin's fetch of what a host presents for its trust (`admin_host_fetch`,
    /// the target form's "Fetch from the host"), before it connects: what was asked for (`ssh` or
    /// `rdp`), and where. The subject is `HOST:PORT`.
    TargetFetched {
        kind: String,
        host: String,
        port: u16,
    },
    /// Test connection: an admin's test of a saved target's connection (`admin_target_test`, the
    /// target form's "Test connection"), before it connects: the target's kind. The subject is
    /// the target's name.
    TargetTested {
        kind: String,
    },
    /// A target put in a folder (`admin_target_group_set`), or in none.
    TargetMoved {
        group: Option<String>,
    },
    /// A target given a new name (`admin_target_rename`); the subject is the name
    /// it had. The vault secrets bound to its new name in its place, sorted.
    TargetRenamed {
        to: String,
        secrets: Vec<String>,
    },
    /// A folder made (`replaced` false) or its roles set; the subject is its path.
    TargetGroupSet {
        replaced: bool,
        roles: Vec<String>,
    },
    /// A folder moved or renamed, with what it held, to `to`.
    TargetGroupMoved {
        to: String,
    },
    /// A folder removed, with how many targets and folders it held at any depth
    /// (its targets were put in its parent).
    TargetGroupRemoved {
        targets: u64,
        groups: u64,
    },
    /// `salsa user grant`: the roles named.
    RoleGranted {
        roles: Vec<String>,
    },
    /// `salsa user revoke`: the roles named.
    RoleRevoked {
        roles: Vec<String>,
    },
    /// First run completed: the first admin's email and the role it got.
    SetupCompleted {
        email: String,
        role: String,
    },
    /// An admin turned a user off: their email, if they have one.
    UserDisabled {
        email: Option<String>,
    },
    /// An admin turned a user on again.
    UserEnabled {
        email: Option<String>,
    },
    /// An admin removed a user (admin roles): their email, if they have one, and how many
    /// passkeys, connected apps and connector tokens went with the account. Their email's roles
    /// are a `role.revoked` before it, and each of their login sessions a `login.ended` after it.
    UserRemoved {
        email: Option<String>,
        passkeys: i64,
        apps: i64,
        tokens: i64,
    },
    /// An admin invited a person to a local account: its email, name and the
    /// roles it grants when used. The subject is the invitation's id; its code is never audited.
    InvitationCreated {
        email: String,
        name: String,
        roles: Vec<String>,
    },
    /// `salsa user link` made a link that adds a passkey to a local account: its email. The
    /// subject is the account; the link's code is never audited.
    SignInLinkCreated {
        email: String,
    },
    /// An admin made an enrolment code for a Salsa client target: when it
    /// ends. The subject is the target; the code is never audited.
    ClientCode {
        expires_at: i64,
    },
    /// A Salsa client enrolled with a code: the computer's host name. The subject is the target,
    /// and the actor `client:TARGET`; its token is never audited. Enrolled with a key:
    /// the key, its folder, the computer's shell target and whether it waits
    /// for an admin.
    ClientEnrolled {
        hostname: String,
        by_key: Option<ByKey>,
    },
    /// An admin made an enrolment key. The subject is the key's id; the key is
    /// never audited.
    ClientKeyMade {
        folder: String,
        offers: String,
        shell_user: String,
        admit: bool,
        cap: i64,
        per_minute: i64,
        expires_at: i64,
    },
    /// An admin revoked an enrolment key: no computer enrols with it from then on. The subject is
    /// the key's id.
    ClientKeyRevoked,
    /// An admin admitted a computer a key enrolled that waited: it is put in the
    /// folder. The subject is its client target.
    ClientAdmitted {
        folder: Option<String>,
    },
    /// An admin refused a computer a key enrolled that waited: its targets are removed, and its
    /// client stops. The subject is its client target.
    ClientRefused {
        shell: Option<String>,
    },
    /// An admin chose whether the Salsa clients take the builds their server offers:
    /// `off`, `on` or a share, `10%`. The subject is `client_updates`.
    ClientUpdatesSet {
        mode: String,
    },
    /// A computer's Salsa client couldn't take the build its server offered:
    /// it didn't link, or its signature didn't hold. No client is offered that build from then on.
    /// The subject is its client target.
    ClientUpdateFailed {
        build: String,
        message: String,
    },
    /// An admin withdrew an invitation before it was used.
    InvitationWithdrawn {
        email: String,
    },
    /// The invited person added a passkey: the local account is made. The actor is its new id.
    InvitationAccepted {
        email: String,
    },
    PrincipalAdded {
        name: String,
        roles: Vec<String>,
        jkt: String,
    },
    PrincipalRemoved {
        name: String,
    },
    /// An admin replaced a principal's roles (Agents' access): its name, and its roles now.
    PrincipalChanged {
        name: String,
        roles: Vec<String>,
    },
    /// `salsa secret set`: the secret's targets, and whether it replaced one. Never its value.
    SecretSet {
        targets: Vec<String>,
        replaced: bool,
    },
    SecretRemoved,
    /// An admin registered a target's field template,
    /// the entry's subject the target: its name, the approval it was made from, and whether it
    /// replaced one. Never a hash.
    FieldTemplateSet {
        name: String,
        approval: String,
        replaced: bool,
    },
    /// An admin removed a target's field template, by name.
    FieldTemplateRemoved {
        name: String,
    },
    /// An admin wrote an LLM provider (Agents in the app): its settings, and whether its key was written
    /// (never the key).
    ProviderSet {
        kind: String,
        model: String,
        base_url: String,
        roles: Vec<String>,
        /// The SHA-256 of each CA certificate it trusts beside the web PKI's, in hex.
        ca_sha256: Vec<String>,
        key: bool,
    },
    /// An admin asked an LLM provider for one short answer (`admin_provider_test`), before it is
    /// sent. The subject is the provider's name.
    ProviderTested,
    /// An admin removed an LLM provider, and its key.
    ProviderRemoved,
    /// An admin set the mail server in the app: its
    /// settings, and whether its password was written (never the password).
    MailSet {
        host: String,
        port: u16,
        security: String,
        user: Option<String>,
        from: String,
        password: bool,
    },
    /// An admin removed the app's mail server, and its password.
    MailRemoved,
    /// An admin chose the provider that transcribes speech, and its model;
    /// both `None`: speech is off.
    SpeechSet {
        provider: Option<String>,
        model: Option<String>,
    },
    /// A person wrote a skill: its owner, its version, the targets it may use, its
    /// inputs' names and the roles it is shared with. Never its instructions.
    SkillSet {
        owner: String,
        version: u64,
        targets: Vec<String>,
        inputs: Vec<String>,
        roles: Vec<String>,
    },
    /// A person removed a skill: the version it had.
    SkillRemoved {
        version: u64,
    },
    /// A person started an agent run (Agents in the app): its target and provider. The task is the run's,
    /// never the log's.
    RunStarted {
        target: String,
        /// Its other targets: said only when there are some.
        also: Vec<String>,
        provider: String,
        model: String,
        /// The skill it was started from, and its version: said only for one.
        skill: Option<(String, u64)>,
    },
    /// An agent run ended: how (`done`, `failed`, `stopped`, `budget`, `killed`), and the tokens
    /// it used.
    RunEnded {
        state: String,
        tokens: u64,
    },
    /// Nobody answered in time for an action an agent run held (`approval`): it didn't run.
    RunLapsed {
        approval: String,
    },
    /// The person answered an agent run's action that nobody had confirmed in time (`approval`,
    /// which stays expired): `ask_again` or `decline`.
    RunLapseAnswered {
        approval: String,
        answer: String,
    },
    /// A person's message to their agent run: its length in characters,
    /// never its words.
    RunMessage {
        chars: u64,
    },
    /// A run's message to a person, sent once its user confirmed it: who it went
    /// to (their principal, or the email of someone `[teams] other_recipients` allows), through
    /// which chat, and its length in characters, never its words.
    PersonMessaged {
        to: String,
        chat: &'static str,
        chars: u64,
    },
    /// A person linked a chat account to theirs: from then on, they can confirm
    /// their runs' held actions there.
    ChatLinked {
        chat: &'static str,
    },
    /// A person's chat account was unlinked.
    ChatUnlinked {
        chat: &'static str,
    },
    /// `salsa client add`: the redirect URIs in the admin's order.
    ClientAdded {
        client_id: String,
        name: String,
        redirect_uris: Vec<String>,
    },
    /// An admin's replace of a registered client: its name and
    /// redirect URIs now.
    ClientChanged {
        client_id: String,
        name: String,
        redirect_uris: Vec<String>,
    },
    /// `salsa client remove`, or an admin's: how many grants it revoked.
    ClientRemoved {
        client_id: String,
        grants: u64,
    },
    /// A user's first consent to a hosted MCP client: the client's `mc-…` id.
    ConsentGranted {
        client: String,
        client_id: String,
        assurance: &'static str,
    },
    /// A grant revoked by its user (`user`) or by a replayed code or refresh token (`replay`).
    ConsentRevoked {
        client: String,
        client_id: String,
        reason: &'static str,
    },
    /// A user minted a connector token: its tools in the tools' order, its
    /// targets sorted, and when it expires (RFC 3339).
    ConnectorTokenCreated {
        name: String,
        tools: Vec<String>,
        targets: Vec<String>,
        expires_at: String,
    },
    /// A user revoked a connector token, closing `sessions` open sessions.
    ConnectorTokenRevoked {
        name: String,
        sessions: u64,
    },
    /// `salsa policy set`: the new version, its hash, and the hash of the
    /// policy in force before it (the built-in's for version 1).
    PolicySet {
        version: i64,
        sha256: String,
        previous: String,
    },
    /// A decision on an agent's call: the action, the session's handle
    /// (none for `session.open`), the decision, the policy's hash, the determining policies, the
    /// call's arguments hash, and its approval. Never the command, the path or the
    /// justification: the agent's recording holds the call, and `args` links to it.
    PolicyDecided {
        action: &'static str,
        handle: Option<String>,
        decision: &'static str,
        policy: String,
        policies: Vec<String>,
        args: String,
        approval: Option<String>,
    },
    /// An approval confirmed or declined, `via` the page or the client.
    ApprovalDecided {
        decision: &'static str,
        via: &'static str,
        action: &'static str,
        target: String,
        policy: String,
    },
    /// An agent killed: the kill's number and its reason (`""` for none).
    AgentKilled {
        kill: i64,
        reason: String,
    },
    /// An agent's kill lifted: the lifted kill's number.
    AgentLifted {
        kill: i64,
    },
    /// An agent of a person's (a hosted client's or a connector token's) stopped because an admin
    /// turned the person off or removed them: `because` is that change's action (`user.disabled`
    /// or `user.removed`), then, as a kill's outcome says, the sessions it ended, the jobs
    /// stopped on its targets, and the targets that didn't answer.
    AgentStopped {
        because: &'static str,
        sessions: u64,
        jobs: u64,
        unreached: Vec<String>,
    },
    /// Clipboard text the edge forwarded in a desktop session:
    /// `to_remote` or `from_remote`, and its UTF-8 bytes. Never the text. Since the rich
    /// clipboard, the formats that crossed (`text`, `text,html`, `image`…), and `bytes` is
    /// theirs in all. `hmac` is each format's HMAC-SHA256 under the installation's key
    /// ([`ClipHmacs`]): an investigator holding a leaked text matches it to the entry.
    ClipboardTransferred {
        direction: &'static str,
        bytes: u64,
        formats: String,
        hmac: ClipHmacs,
    },
    /// A change of an agent session's input lease: the session's handle,
    /// the op (`pause`, `take_over`, `hand_back` or `released`), the lease's state and epoch after
    /// it, the watched tty job a `take_over` came from, and the embedder's user an embed view's
    /// `take_over` was for. Never a key or a character.
    SessionLease {
        handle: String,
        op: &'static str,
        state: &'static str,
        epoch: u64,
        job: Option<String>,
        user: Option<String>,
    },
    /// An agent asked for a person: the session's handle, the request's
    /// id, kind and reason (the agent's words), and how long it waits.
    SessionHumanRequest {
        handle: String,
        request: String,
        kind: &'static str,
        reason: String,
        timeout_ms: u64,
    },
    /// An admin ended another's live session from the live sessions' list (Live sessions and the audit log): whose it
    /// was, and its target. Its `session.closed` follows, with `ended_by_admin`.
    SessionEnded {
        owner: String,
        target: String,
    },
    /// An admin joined another's live session as a watcher (Live sessions and the audit log), or
    /// a user it was shared with: whose it is, and its target.
    SessionWatched {
        owner: String,
        target: String,
    },
    /// An admin joined another's live session unlisted (invisible monitoring): kept out of its
    /// participant list, as the server's `[admin] unlisted_watch` allows. Whose it is, and its
    /// target.
    SessionWatchedUnlisted {
        owner: String,
        target: String,
    },
    /// A person shared their live session: another user who may use its
    /// target may join it by its link, to watch. Whose it is, and its target.
    SessionShared {
        owner: String,
        target: String,
    },
    /// The audit log exported as JSON Lines (Live sessions and the audit log): how many entries, and the filters as
    /// given (each null when not).
    AuditExported {
        entries: u64,
        action: Option<String>,
        actor: Option<String>,
        subject: Option<String>,
        since: Option<String>,
        until: Option<String>,
    },
    /// A clipboard transfer refused: by the edge (`policy`, `size`, `rate`) with the text's
    /// bytes, or by the adapter (`unsupported`, `size`, `policy`) with none, as no text was
    /// read.
    /// The formats it held, as offered, beside the bytes (the rich clipboard), and each one's
    /// HMAC as [`Self::ClipboardTransferred`]'s (none for an adapter's: no text was read). The
    /// edge's DLP webhook's refusal is `dlp`.
    ClipboardBlocked {
        direction: &'static str,
        bytes: Option<u64>,
        formats: Option<String>,
        reason: &'static str,
        hmac: ClipHmacs,
    },
    /// A person's file transfer in a terminal session, at its end: `upload`
    /// or `download`, the path (absolute once the target resolved it; as asked when it was
    /// refused first), the bytes moved, and the outcome: `done`, `cancelled`, `failed` or
    /// `refused`, with the reason of the last two (an API error code: `forbidden` when the
    /// target's setting refused it). Never the content; the SHA-256 of a done one. An embed
    /// session's transfer (embed-terminal-files) names its user too, as its `session.opened`
    /// does; `user` is absent from the detail of every other.
    FileTransferred {
        direction: &'static str,
        /// How it went (`folder`, `clipboard`, `drive` or `link`); absent from the detail of the
        /// operations that move one file in one request.
        way: Option<&'static str>,
        path: String,
        bytes: u64,
        outcome: &'static str,
        reason: Option<String>,
        sha256: Option<String>,
        user: Option<String>,
    },
    /// A person made an address that the session's remote computer moves files by without a
    /// sign-in, and until when it waits to be opened. Never the address. The one before it ended.
    FileLinkMade {
        expires_at: String,
    },
    /// Such an address was opened for the first time: from where, and by what (`browser` or
    /// `command`). Nothing else gets through it from then on.
    FileLinkOpened {
        address: String,
        by: &'static str,
    },
    /// A person signed in: how (`oidc` or `passkey`), and the address
    /// the request came from. The actor is the person; the subject is the login session's id
    /// (`ls-…`, [`crate::sessions::login_session_id`]), which its `login.ended` names too.
    LoginSignedIn {
        method: &'static str,
        address: String,
    },
    /// A sign-in by Guacamole's encrypted JSON, `login.signed_in` with
    /// method `guacamole_json`: from where, the JSON's username, the key's id (`gk-…`), the
    /// target each of its connections opens as, by the connection's name, each of its joins with
    /// what it watches and how (a watcher, even where Guacamole would let it type), and each it
    /// refused, with why. The actor and the subject are the sign-in's id (`gj-…`), its principal.
    GuacamoleJsonSignedIn {
        address: String,
        username: String,
        key: String,
        connections: std::collections::BTreeMap<String, String>,
        joins: std::collections::BTreeMap<String, String>,
        refused: std::collections::BTreeMap<String, String>,
    },
    /// A sign-in refused: how it was tried, from where, why, and how many tries the entry stands
    /// for (the edge writes the first of a run of like tries at once, and the rest of the run as one
    /// entry with their count). The actor is the person when the try named one (an account an
    /// admin turned off), else `anonymous`: no sign-in of Salsa's takes a typed name. The subject
    /// is the address.
    LoginFailed {
        method: &'static str,
        address: String,
        reason: String,
        tries: u64,
    },
    /// A login session ended: why (`signed_out`, `expired`, `replaced` by a new sign-in in the
    /// same browser, `turned_off`, `removed`), how it was made, and the address it signed in from
    /// (null for a session made before it was kept). The actor is its person, or the admin who
    /// turned them off or removed them, with `owner` then naming the person. The subject is the
    /// login session's id.
    LoginEnded {
        reason: &'static str,
        method: String,
        address: Option<String>,
        owner: Option<String>,
    },
    /// A person added a passkey to their account: from where. The subject is the passkey's id.
    PasskeyAdded {
        address: String,
    },
    /// A person removed one of their passkeys: from where. The subject is the passkey's id.
    PasskeyRemoved {
        address: String,
    },
    /// A person confirmed it's them with a passkey for an admin's risky change (step-up): from
    /// where. The subject is the passkey's id.
    StepUpConfirmed {
        address: String,
    },
    /// A step-up refused: why, from where, and how many tries (bounded as `login.failed`). The
    /// actor is the person; the subject is the address.
    StepUpFailed {
        reason: String,
        address: String,
        tries: u64,
    },
    /// An agent's credential refused: at the token endpoint its client assertion (`client`) or its
    /// DPoP proof (`dpop`), or at a call its access token, connector token or hosted client's
    /// token (`token`) or its proof (`dpop`); why, from where, and how many tries (bounded as
    /// `login.failed`). The actor is the principal the credential named, when it named one, else
    /// `anonymous`; the subject is the address. An access token that merely expired isn't one.
    CredentialRefused {
        check: &'static str,
        reason: String,
        address: String,
        tries: u64,
    },
    /// A test's entry on a `--dev` server (the measure of several nodes appending at
    /// once, `POST /api/dev/audit`): the `n`th of the run whose subject it has. Never in login
    /// mode.
    DevMarked {
        n: u64,
    },
}

/// Sorted, once each.
fn set(items: &[String]) -> Vec<String> {
    let mut items = items.to_vec();
    items.sort();
    items.dedup();
    items
}

impl Event {
    /// The entry's `action`.
    pub fn action(&self) -> &'static str {
        match self {
            Self::SessionOpened { .. } => "session.opened",
            Self::SessionClosed { .. } => "session.closed",
            Self::RecordingPlayed { .. } => "recording.played",
            Self::RecordingExported { .. } => "recording.exported",
            Self::TargetAdded { .. } => "target.added",
            Self::TargetRemoved { .. } => "target.removed",
            Self::TargetProbed { .. } => "target.probed",
            Self::TargetFetched { .. } => "target.fetched",
            Self::TargetTested { .. } => "target.tested",
            Self::TargetMoved { .. } => "target.moved",
            Self::TargetRenamed { .. } => "target.renamed",
            Self::TargetGroupSet { .. } => "target_group.set",
            Self::TargetGroupMoved { .. } => "target_group.moved",
            Self::TargetGroupRemoved { .. } => "target_group.removed",
            Self::RoleGranted { .. } => "role.granted",
            Self::RoleRevoked { .. } => "role.revoked",
            Self::SetupCompleted { .. } => "setup.completed",
            Self::UserDisabled { .. } => "user.disabled",
            Self::UserEnabled { .. } => "user.enabled",
            Self::UserRemoved { .. } => "user.removed",
            Self::InvitationCreated { .. } => "invitation.created",
            Self::ClientCode { .. } => "client.code",
            Self::ClientEnrolled { .. } => "client.enrolled",
            Self::ClientKeyMade { .. } => "client_key.made",
            Self::ClientKeyRevoked => "client_key.revoked",
            Self::ClientAdmitted { .. } => "client.admitted",
            Self::ClientRefused { .. } => "client.refused",
            Self::ClientUpdatesSet { .. } => "client_updates.set",
            Self::ClientUpdateFailed { .. } => "client.update_failed",
            Self::InvitationWithdrawn { .. } => "invitation.withdrawn",
            Self::SignInLinkCreated { .. } => "sign_in_link.created",
            Self::InvitationAccepted { .. } => "invitation.accepted",
            Self::PrincipalAdded { .. } => "principal.added",
            Self::PrincipalRemoved { .. } => "principal.removed",
            Self::PrincipalChanged { .. } => "principal.changed",
            Self::SecretSet { .. } => "secret.set",
            Self::SecretRemoved => "secret.removed",
            Self::FieldTemplateSet { .. } => "field_template.set",
            Self::FieldTemplateRemoved { .. } => "field_template.removed",
            Self::ProviderSet { .. } => "provider.set",
            Self::ProviderTested => "provider.tested",
            Self::ProviderRemoved => "provider.removed",
            Self::MailSet { .. } => "mail.set",
            Self::MailRemoved => "mail.removed",
            Self::SpeechSet { .. } => "speech.set",
            Self::SkillSet { .. } => "skill.set",
            Self::SkillRemoved { .. } => "skill.removed",
            Self::RunStarted { .. } => "run.started",
            Self::RunEnded { .. } => "run.ended",
            Self::RunLapsed { .. } => "run.lapsed",
            Self::RunLapseAnswered { .. } => "run.lapse_answered",
            Self::RunMessage { .. } => "run.message",
            Self::PersonMessaged { .. } => "person.messaged",
            Self::ChatLinked { .. } => "chat.linked",
            Self::ChatUnlinked { .. } => "chat.unlinked",
            Self::ClientAdded { .. } => "client.added",
            Self::ClientChanged { .. } => "client.changed",
            Self::ClientRemoved { .. } => "client.removed",
            Self::ConsentGranted { .. } => "consent.granted",
            Self::ConsentRevoked { .. } => "consent.revoked",
            Self::ConnectorTokenCreated { .. } => "connector_token.created",
            Self::ConnectorTokenRevoked { .. } => "connector_token.revoked",
            Self::PolicySet { .. } => "policy.set",
            Self::PolicyDecided { .. } => "policy.decided",
            Self::ApprovalDecided { .. } => "approval.decided",
            Self::AgentKilled { .. } => "agent.killed",
            Self::AgentLifted { .. } => "agent.lifted",
            Self::AgentStopped { .. } => "agent.stopped",
            Self::ClipboardTransferred { .. } => "clipboard.transferred",
            Self::ClipboardBlocked { .. } => "clipboard.blocked",
            Self::FileTransferred { .. } => "file.transferred",
            Self::FileLinkMade { .. } => "file.link_made",
            Self::FileLinkOpened { .. } => "file.link_opened",
            Self::SessionLease { .. } => "session.lease",
            Self::SessionHumanRequest { .. } => "session.human_request",
            Self::SessionEnded { .. } => "session.ended",
            Self::SessionWatched { .. } => "session.watched",
            Self::SessionWatchedUnlisted { .. } => "session.watched_unlisted",
            Self::SessionShared { .. } => "session.shared",
            Self::AuditExported { .. } => "audit.exported",
            Self::LoginSignedIn { .. } | Self::GuacamoleJsonSignedIn { .. } => "login.signed_in",
            Self::LoginFailed { .. } => "login.failed",
            Self::LoginEnded { .. } => "login.ended",
            Self::PasskeyAdded { .. } => "passkey.added",
            Self::PasskeyRemoved { .. } => "passkey.removed",
            Self::StepUpConfirmed { .. } => "step_up.confirmed",
            Self::StepUpFailed { .. } => "step_up.failed",
            Self::CredentialRefused { .. } => "credential.refused",
            Self::DevMarked { .. } => "dev.marked",
        }
    }

    /// The entry's `detail`: exactly the action's keys, in order, lists sorted.
    pub fn detail(&self) -> Value {
        match self {
            Self::SessionOpened {
                kind,
                target,
                ssh_user,
                handle,
                user,
            } => {
                let mut detail =
                    json!({"kind": kind, "target": target, "ssh_user": ssh_user, "handle": handle});
                if let Some(user) = user {
                    detail["user"] = json!(user);
                }
                detail
            }
            Self::SessionClosed { kind, reason } => json!({"kind": kind, "reason": reason}),
            Self::RecordingPlayed { format } | Self::RecordingExported { format } => {
                json!({"format": format})
            }
            Self::TargetAdded {
                replaced,
                host,
                port,
                user,
                roles,
                tags,
                clipboard,
                rdp,
                websocket,
                sandbox,
                group,
                files_via,
            } => {
                let mut detail = json!({
                    "replaced": replaced, "host": host, "port": port, "user": user,
                    "roles": set(roles), "tags": set(tags),
                });
                if let Some(policy) = clipboard {
                    detail["clipboard"] = json!(policy.mode());
                    detail["clipboard_max_bytes"] = json!(policy.max_bytes);
                    // The rich clipboard's.
                    detail["clipboard_formats"] = json!(policy.formats());
                    detail["clipboard_max_image_bytes"] = json!(policy.max_image_bytes);
                }
                if let Some(login) = rdp {
                    detail["rdp"] = login.json();
                }
                if let Some(ws) = websocket {
                    detail["url"] = json!(ws.url);
                    detail["headers"] = json!(ws.headers);
                }
                if let Some((owner, expires_at)) = sandbox {
                    detail["owner"] = json!(owner);
                    detail["expires_at"] = json!(crate::store::rfc3339(*expires_at));
                }
                if let Some(group) = group {
                    detail["group"] = json!(group);
                }
                if let Some(via) = files_via {
                    detail["files_via"] = json!(via);
                }
                detail
            }
            Self::TargetRemoved { reason, secrets } => {
                let mut detail = json!({});
                if let Some(reason) = reason {
                    detail["reason"] = json!(reason);
                }
                if !secrets.unbound.is_empty() {
                    detail["secrets_unbound"] = json!(secrets.unbound);
                }
                if !secrets.removed.is_empty() {
                    detail["secrets_removed"] = json!(secrets.removed);
                }
                detail
            }
            Self::SecretRemoved
            | Self::ProviderRemoved
            | Self::ProviderTested
            | Self::MailRemoved
            | Self::ClientKeyRevoked => json!({}),
            Self::MailSet {
                host,
                port,
                security,
                user,
                from,
                password,
            } => json!({
                "host": host,
                "port": port,
                "security": security,
                "user": user,
                "from": from,
                "password": password,
            }),
            Self::SpeechSet { provider, model } => json!({"provider": provider, "model": model}),
            Self::ProviderSet {
                kind,
                model,
                base_url,
                roles,
                ca_sha256,
                key,
            } => json!({
                "kind": kind,
                "model": model,
                "base_url": base_url,
                "roles": set(roles),
                "ca_sha256": ca_sha256,
                "key": key,
            }),
            Self::SkillSet {
                owner,
                version,
                targets,
                inputs,
                roles,
            } => json!({
                "owner": owner,
                "version": version,
                "targets": targets,
                "inputs": inputs,
                "roles": set(roles),
            }),
            Self::SkillRemoved { version } => json!({"version": version}),
            Self::RunStarted {
                target,
                also,
                provider,
                model,
                skill,
            } => {
                let mut detail = json!({"target": target, "provider": provider, "model": model});
                if !also.is_empty() {
                    detail["also"] = json!(also);
                }
                if let Some((name, version)) = skill {
                    detail["skill"] = json!({"name": name, "version": version});
                }
                detail
            }
            Self::RunEnded { state, tokens } => json!({"state": state, "tokens": tokens}),
            Self::RunLapsed { approval } => json!({"approval": approval}),
            Self::RunLapseAnswered { approval, answer } => {
                json!({"approval": approval, "answer": answer})
            }
            Self::RunMessage { chars } => json!({"chars": chars}),
            Self::PersonMessaged { to, chat, chars } => {
                json!({"to": to, "chat": chat, "chars": chars})
            }
            Self::ChatLinked { chat } | Self::ChatUnlinked { chat } => json!({"chat": chat}),
            Self::TargetProbed { host, port, record } => {
                json!({"host": host, "port": port, "record": record})
            }
            Self::TargetFetched { kind, host, port } => {
                json!({"kind": kind, "host": host, "port": port})
            }
            Self::TargetTested { kind } => json!({"kind": kind}),
            Self::RoleGranted { roles } | Self::RoleRevoked { roles } => {
                json!({"roles": set(roles)})
            }
            Self::TargetGroupSet { replaced, roles } => {
                json!({"replaced": replaced, "roles": set(roles)})
            }
            Self::TargetGroupMoved { to } => json!({"to": to}),
            Self::TargetMoved { group } => json!({"group": group}),
            Self::TargetRenamed { to, secrets } => json!({"to": to, "secrets": secrets}),
            Self::TargetGroupRemoved { targets, groups } => {
                json!({"targets": targets, "groups": groups})
            }
            Self::SetupCompleted { email, role } => json!({"email": email, "role": role}),
            Self::UserDisabled { email } | Self::UserEnabled { email } => json!({"email": email}),
            Self::UserRemoved {
                email,
                passkeys,
                apps,
                tokens,
            } => json!({"email": email, "passkeys": passkeys, "apps": apps, "tokens": tokens}),
            Self::InvitationCreated { email, name, roles } => {
                json!({"email": email, "name": name, "roles": set(roles)})
            }
            Self::ClientCode { expires_at } => {
                json!({"expires_at": crate::store::rfc3339(*expires_at)})
            }
            Self::ClientEnrolled {
                hostname,
                by_key: None,
            } => json!({"hostname": hostname}),
            Self::ClientEnrolled {
                hostname,
                by_key: Some(by),
            } => json!({
                "hostname": hostname,
                "key": by.key,
                "folder": by.folder,
                "shell": by.shell,
                "waiting": by.waiting,
            }),
            Self::ClientKeyMade {
                folder,
                offers,
                shell_user,
                admit,
                cap,
                per_minute,
                expires_at,
            } => json!({
                "folder": folder,
                "offers": offers,
                "shell_user": shell_user,
                "admit": admit,
                "cap": cap,
                "per_minute": per_minute,
                "expires_at": crate::store::rfc3339(*expires_at),
            }),
            Self::ClientAdmitted { folder } => json!({"folder": folder}),
            Self::ClientRefused { shell } => json!({"shell": shell}),
            Self::ClientUpdatesSet { mode } => json!({"mode": mode}),
            Self::ClientUpdateFailed { build, message } => {
                json!({"build": build, "message": message})
            }
            Self::InvitationWithdrawn { email }
            | Self::InvitationAccepted { email }
            | Self::SignInLinkCreated { email } => {
                json!({"email": email})
            }
            Self::PrincipalAdded { name, roles, jkt } => {
                json!({"name": name, "roles": set(roles), "jkt": jkt})
            }
            Self::PrincipalRemoved { name } => json!({"name": name}),
            Self::PrincipalChanged { name, roles } => json!({"name": name, "roles": set(roles)}),
            Self::SecretSet { targets, replaced } => {
                json!({"targets": set(targets), "replaced": replaced})
            }
            Self::FieldTemplateSet {
                name,
                approval,
                replaced,
            } => json!({"name": name, "approval": approval, "replaced": replaced}),
            Self::FieldTemplateRemoved { name } => json!({"name": name}),
            Self::ClientAdded {
                client_id,
                name,
                redirect_uris,
            } => json!({"client_id": client_id, "name": name, "redirect_uris": redirect_uris}),
            Self::ClientChanged {
                client_id,
                name,
                redirect_uris,
            } => json!({"client_id": client_id, "name": name, "redirect_uris": redirect_uris}),
            Self::ClientRemoved { client_id, grants } => {
                json!({"client_id": client_id, "grants": grants})
            }
            Self::ConsentGranted {
                client,
                client_id,
                assurance,
            } => json!({"client": client, "client_id": client_id, "assurance": assurance}),
            Self::ConsentRevoked {
                client,
                client_id,
                reason,
            } => json!({"client": client, "client_id": client_id, "reason": reason}),
            Self::ConnectorTokenCreated {
                name,
                tools,
                targets,
                expires_at,
            } => json!({
                "name": name, "tools": tools, "targets": set(targets), "expires_at": expires_at,
            }),
            Self::ConnectorTokenRevoked { name, sessions } => {
                json!({"name": name, "sessions": sessions})
            }
            Self::PolicySet {
                version,
                sha256,
                previous,
            } => json!({"version": version, "sha256": sha256, "previous": previous}),
            Self::PolicyDecided {
                action,
                handle,
                decision,
                policy,
                policies,
                args,
                approval,
            } => json!({
                "action": action, "handle": handle, "decision": decision, "policy": policy,
                "policies": set(policies), "args": args, "approval": approval,
            }),
            Self::ApprovalDecided {
                decision,
                via,
                action,
                target,
                policy,
            } => json!({
                "decision": decision, "via": via, "action": action, "target": target,
                "policy": policy,
            }),
            Self::AgentKilled { kill, reason } => json!({"kill": kill, "reason": reason}),
            Self::AgentLifted { kill } => json!({"kill": kill}),
            Self::AgentStopped {
                because,
                sessions,
                jobs,
                unreached,
            } => json!({
                "because": because, "sessions": sessions, "jobs": jobs, "unreached": unreached,
            }),
            Self::ClipboardTransferred {
                direction,
                bytes,
                formats,
                hmac,
            } => json!({
                "direction": direction, "bytes": bytes, "formats": formats,
                "hmac": hmac.to_value(),
            }),
            Self::ClipboardBlocked {
                direction,
                bytes,
                formats,
                reason,
                hmac,
            } => json!({
                "direction": direction, "bytes": bytes, "formats": formats, "reason": reason,
                "hmac": hmac.to_value(),
            }),
            Self::FileTransferred {
                direction,
                way,
                path,
                bytes,
                outcome,
                reason,
                sha256,
                user,
            } => {
                let mut detail = json!({
                    "direction": direction, "path": path, "bytes": bytes, "outcome": outcome,
                    "reason": reason, "sha256": sha256,
                });
                if let Some(way) = way {
                    detail["way"] = json!(way);
                }
                if let Some(user) = user {
                    detail["user"] = json!(user);
                }
                detail
            }
            Self::FileLinkMade { expires_at } => json!({"expires_at": expires_at}),
            Self::FileLinkOpened { address, by } => json!({"address": address, "by": by}),
            Self::SessionLease {
                handle,
                op,
                state,
                epoch,
                job,
                user,
            } => {
                let mut detail =
                    json!({"handle": handle, "op": op, "state": state, "epoch": epoch, "job": job});
                // An embedder's user, for whom its principal took the session over.
                if let Some(user) = user {
                    detail["user"] = user.as_str().into();
                }
                detail
            }
            Self::SessionHumanRequest {
                handle,
                request,
                kind,
                reason,
                timeout_ms,
            } => json!({"handle": handle, "request": request, "kind": kind, "reason": reason,
                "timeout_ms": timeout_ms}),
            Self::SessionEnded { owner, target }
            | Self::SessionWatched { owner, target }
            | Self::SessionWatchedUnlisted { owner, target }
            | Self::SessionShared { owner, target } => {
                json!({"owner": owner, "target": target})
            }
            Self::AuditExported {
                entries,
                action,
                actor,
                subject,
                since,
                until,
            } => json!({"entries": entries, "action": action, "actor": actor,
                "subject": subject, "since": since, "until": until}),
            Self::LoginSignedIn { method, address } => {
                json!({"method": method, "address": address})
            }
            Self::GuacamoleJsonSignedIn {
                address,
                username,
                key,
                connections,
                joins,
                refused,
            } => json!({
                "method": crate::guacamole::json::store::METHOD,
                "address": address,
                "username": username,
                "key": key,
                "connections": connections,
                "joins": joins,
                "refused": refused,
            }),
            Self::LoginFailed {
                method,
                address,
                reason,
                tries,
            } => json!({"method": method, "address": address, "reason": reason, "tries": tries}),
            Self::LoginEnded {
                reason,
                method,
                address,
                owner,
            } => {
                let mut detail = json!({"reason": reason, "method": method, "address": address});
                if let Some(owner) = owner {
                    detail["owner"] = json!(owner);
                }
                detail
            }
            Self::PasskeyAdded { address }
            | Self::PasskeyRemoved { address }
            | Self::StepUpConfirmed { address } => json!({"address": address}),
            Self::StepUpFailed {
                reason,
                address,
                tries,
            } => json!({"reason": reason, "address": address, "tries": tries}),
            Self::CredentialRefused {
                check,
                reason,
                address,
                tries,
            } => json!({"check": check, "reason": reason, "address": address, "tries": tries}),
            Self::DevMarked { n } => json!({"n": n}),
        }
    }
}

/// The actor of a change made through a CLI run by the real uid `uid`: `cli:UID`.
pub fn cli_actor(uid: u32) -> String {
    format!("cli:{uid}")
}

/// One entry, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub seq: u64,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub subject: String,
    pub detail: Value,
}

impl Entry {
    /// `{"seq", "at", "actor", "action", "subject", "detail"}`.
    pub fn to_value(&self) -> Value {
        json!({
            "seq": self.seq,
            "at": self.at,
            "actor": self.actor,
            "action": self.action,
            "subject": self.subject,
            "detail": self.detail,
        })
    }
}

/// What [`Store::audit_find`] keeps (Live sessions and the audit log): each filter given narrows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// An action (`session.opened`), or a family of them: its name (`session`), with a dot
    /// (`session.`) or with `.*` (`session.*`).
    pub action: Option<String>,
    /// Actors, any of them: an entry's actor is one, or is a hosted client's or connector
    /// token's acting for one (`…/for:ACTOR`).
    pub actors: Vec<String>,
    /// The entries about this subject, exactly; or, for a session's code
    /// ([`salsa_ipc::session_code_prefix`]), about each session whose id starts with it.
    pub subject: Option<String>,
    /// The names the target `subject` had before it was renamed, whose entries
    /// are its too: [`Store::audit_find`] and [`Store::audit_count`] read them from the store.
    pub formerly: Vec<String>,
    /// Unix seconds: entries at or after it.
    pub since: Option<i64>,
    /// Unix seconds: entries before it.
    pub until: Option<i64>,
    /// Entries up to this `seq`: an export's, the head when it began.
    pub max_seq: Option<u64>,
}

impl AuditFilter {
    /// Whether it narrows the entries by more than their `seq`: then the log's keys find them.
    fn keyed(&self) -> bool {
        self.action.is_some()
            || !self.actors.is_empty()
            || self.subject.is_some()
            || self.since.is_some()
            || self.until.is_some()
    }

    /// The filter as SQL conditions on the `audit` table, each ` AND …`, and their arguments in
    /// order (`?1`, `?2`, …).
    fn clause(&self) -> (String, Vec<crate::db::types::Value>) {
        let mut sql = String::new();
        let mut args: Vec<crate::db::types::Value> = Vec::new();
        let mut arg = |sql: &mut String, clause: &str, value: crate::db::types::Value| {
            args.push(value);
            sql.push_str(&clause.replace('?', &format!("?{}", args.len())));
        };
        if let Some(action) = &self.action {
            if let Some(prefix) = action
                .strip_suffix(".*")
                .or_else(|| action.strip_suffix('.'))
            {
                // A family of actions: `session.` (or `session.*`) finds `session.opened`,
                // `session.closed`, ….
                let pattern = format!("{}.%", like_escape(prefix));
                arg(&mut sql, ACTION_LIKE, pattern.into());
            } else if !action.contains('.') {
                // A name with no dot is a family's (`session`), or an action of that name.
                sql.push_str(" AND (FALSE");
                arg(
                    &mut sql,
                    " OR json_extract(entry, '$.action') = ?",
                    action.clone().into(),
                );
                let pattern = format!("{}.%", like_escape(action));
                arg(
                    &mut sql,
                    &ACTION_LIKE.replacen(" AND", " OR", 1),
                    pattern.into(),
                );
                sql.push(')');
            } else {
                arg(
                    &mut sql,
                    " AND json_extract(entry, '$.action') = ?",
                    action.clone().into(),
                );
            }
        }
        if !self.actors.is_empty() {
            sql.push_str(" AND (FALSE");
            for actor in &self.actors {
                arg(
                    &mut sql,
                    " OR json_extract(entry, '$.actor') = ?",
                    actor.clone().into(),
                );
                // A hosted client's or a connector token's acts for its user: `…/for:USER`.
                let composite = format!("%/for:{}", like_escape(actor));
                arg(&mut sql, ACTOR_LIKE, composite.into());
            }
            sql.push(')');
        }
        if let Some(code) = self
            .subject
            .as_deref()
            .and_then(salsa_ipc::session_code_prefix)
        {
            // A session's code: the start of its id, compared as bytes on both stores.
            arg(
                &mut sql,
                &format!(
                    " AND substr(json_extract(entry, '$.subject'), 1, {}) = ?",
                    code.len()
                ),
                code.into(),
            );
        } else if let Some(subject) = &self.subject {
            sql.push_str(" AND json_extract(entry, '$.subject') IN (");
            arg(&mut sql, "?", subject.clone().into());
            for name in &self.formerly {
                arg(&mut sql, ", ?", name.clone().into());
            }
            sql.push(')');
        }
        // `at` is RFC 3339 in whole seconds, UTC, of one width: its text orders as its time.
        if let Some(since) = self.since {
            arg(
                &mut sql,
                " AND json_extract(entry, '$.at') >= ?",
                crate::store::rfc3339(since).into(),
            );
        }
        if let Some(until) = self.until {
            arg(
                &mut sql,
                " AND json_extract(entry, '$.at') < ?",
                crate::store::rfc3339(until).into(),
            );
        }
        if let Some(seq) = self.max_seq {
            arg(&mut sql, " AND seq <= ?", sql_int(seq));
        }
        (sql, args)
    }
}

const ACTION_LIKE: &str = r" AND json_extract(entry, '$.action') LIKE ? ESCAPE '\'";
const ACTOR_LIKE: &str = r" OR json_extract(entry, '$.actor') LIKE ? ESCAPE '\'";

fn sql_int(n: u64) -> crate::db::types::Value {
    crate::db::types::Value::Integer(n.min(i64::MAX as u64) as i64)
}

/// `text` for a `LIKE` pattern escaped by a backslash: its `%`, `_` and backslashes match themselves.
pub(crate) fn like_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// An entry from its stored text.
fn parse_entry(text: &str) -> Result<Entry> {
    let v: Value = serde_json::from_str(text)?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    Ok(Entry {
        seq: v["seq"].as_u64().unwrap_or_default(),
        at: s("at"),
        actor: s("actor"),
        action: s("action"),
        subject: s("subject"),
        detail: v["detail"].clone(),
    })
}

fn sha256(bytes: &[u8]) -> Hash {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

/// The entry's text: compact JSON, its keys in order.
fn entry_text(
    seq: u64,
    at: &str,
    actor: &str,
    subject: &str,
    event: &Event,
    prev: &Hash,
) -> String {
    json!({
        "seq": seq,
        "at": at,
        "actor": actor,
        "action": event.action(),
        "subject": subject,
        "detail": event.detail(),
        "prev": hex(prev),
    })
    .to_string()
}

/// The newest entry's `seq` and hash: `(0, ZERO)` for an empty audit log.
pub fn head(conn: &Connection) -> Result<(u64, Hash)> {
    let row: Option<(i64, Vec<u8>)> = conn
        .query_row(
            "SELECT seq, hash FROM audit ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        None => (0, ZERO),
        Some((seq, hash)) => (
            seq as u64,
            hash.try_into()
                .map_err(|_| anyhow::anyhow!("audit entry {seq}'s hash isn't 32 bytes"))?,
        ),
    })
}

/// Appends an entry for `event` by `actor` about `subject`, at Unix seconds `now`, on a connection
/// that is inside a write (`BEGIN IMMEDIATE`) transaction: the caller's change and the entry
/// commit together. Returns the entry's `seq`.
pub fn append(
    conn: &Connection,
    actor: &str,
    subject: &str,
    event: &Event,
    now: i64,
) -> Result<u64> {
    let (last, prev, keys) = head_and_keys(conn)?;
    let seq = last + 1;
    let text = entry_text(
        seq,
        &crate::store::rfc3339(now),
        actor,
        subject,
        event,
        &prev,
    );
    conn.execute(
        "INSERT INTO audit (seq, entry, hash) VALUES (?1, ?2, ?3)",
        params![seq as i64, text, sha256(text.as_bytes()).to_vec()],
    )?;
    keys::after_append(conn, seq, &text, keys)?;
    Ok(seq)
}

/// [`head`], and the newest entry's `at_max` and `late_max` when `audit_keys` holds them: one
/// statement for [`append`]'s two reads.
fn head_and_keys(conn: &Connection) -> Result<(u64, Hash, Option<keys::Highs>)> {
    type Row = (i64, Vec<u8>, Option<i64>, Option<i64>);
    let row: Option<Row> = conn
        .query_row(
            "SELECT a.seq, a.hash, k.at_max, k.late_max FROM audit a \
             LEFT JOIN audit_keys k ON k.seq = a.seq ORDER BY a.seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(match row {
        None => (0, ZERO, None),
        Some((seq, hash, at_max, late_max)) => (
            seq as u64,
            hash.try_into()
                .map_err(|_| anyhow::anyhow!("audit entry {seq}'s hash isn't 32 bytes"))?,
            at_max.zip(late_max),
        ),
    })
}

/// [`append`]s the entry when the store's changes are audited (`actor` is
/// [`Store::audited_as`]'s), and does nothing when they aren't.
pub(crate) fn append_as(
    actor: Option<&str>,
    conn: &Connection,
    subject: &str,
    event: &Event,
    now: i64,
) -> Result<()> {
    if let Some(actor) = actor {
        append(conn, actor, subject, event, now)?;
    }
    Ok(())
}

/// `session.closed`'s reason for a session an unclean shutdown left open.
pub const UNCLEAN_SHUTDOWN: &str = "unclean_shutdown";

/// The reason of the `session.closed` of a session whose node the cluster gave up:
/// its node stopped answering, and another node closed it.
pub const NODE_LOST: &str = "node_lost";

/// A session whose `session.opened` the log holds and whose `session.closed` it doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSession {
    pub session: String,
    /// Its owner: the open's actor.
    pub actor: String,
    /// The open's `kind`: `terminal`, `desktop` or `agent`.
    pub kind: String,
}

/// A session's kind as `session.opened` wrote it, as [`Event::SessionClosed`] holds it.
fn session_kind(kind: &str) -> &'static str {
    match kind {
        "terminal" => "terminal",
        "desktop" => "desktop",
        "agent" => "agent",
        _ => "unknown",
    }
}

/// Keeps `open_sessions` in step with a session's entries, in their transaction: an open made
/// through `node`'s connection is that node's. A person's own open (a terminal
/// or a desktop) is its actor's most recent of its target in `recent_targets`.
/// An open on a Guacamole JSON sign-in's target is that target's session, which a join of its
/// connection's `id` watches ([`crate::guacamole::json::store`]).
fn track_session(
    conn: &Connection,
    node: Option<&str>,
    actor: &str,
    subject: &str,
    event: &Event,
    (seq, now): (u64, i64),
) -> Result<()> {
    match event {
        Event::SessionOpened { kind, target, .. } => {
            if matches!(*kind, "terminal" | "desktop") {
                conn.execute(
                    "INSERT INTO recent_targets (actor, target, at, seq) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT (actor, target) DO UPDATE SET at = excluded.at, \
                       seq = excluded.seq",
                    params![actor, target, crate::store::rfc3339(now), seq as i64],
                )?;
            }
            if target.starts_with(crate::guacamole::json::TARGET_PREFIX) {
                conn.execute(
                    "UPDATE guacamole_json_target_uses SET session = ?1 WHERE target = ?2",
                    params![subject, target],
                )?;
            }
            conn.execute(
                "INSERT INTO open_sessions (session, actor, kind, opened_seq) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT (session) DO UPDATE SET actor = excluded.actor, \
                   kind = excluded.kind, opened_seq = excluded.opened_seq",
                params![subject, actor, kind, seq as i64],
            )?;
            if let Some(node) = node {
                conn.execute(
                    "INSERT INTO session_nodes (session, node) VALUES (?1, ?2) \
                     ON CONFLICT (session) DO UPDATE SET node = excluded.node",
                    params![subject, node],
                )?;
            }
        }
        Event::SessionClosed { .. } => {
            conn.execute(
                "DELETE FROM open_sessions WHERE session = ?1",
                params![subject],
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// Closes through `tx` every open session of the node `node` alone (not those
/// of no node) with a `session.closed` of `reason`, its owner as actor, at Unix seconds `now`, in
/// the order they opened: the sessions closed.
pub(crate) fn close_sessions_on(
    tx: &Connection,
    node: &str,
    reason: &str,
    now: i64,
) -> Result<Vec<OpenSession>> {
    let open: Vec<OpenSession> = tx
        .prepare(
            "SELECT o.session, o.actor, o.kind FROM open_sessions o \
             JOIN session_nodes n ON n.session = o.session \
             WHERE n.node = ?1 ORDER BY o.opened_seq",
        )?
        .query_map([node], |r| {
            Ok(OpenSession {
                session: r.get(0)?,
                actor: r.get(1)?,
                kind: r.get(2)?,
            })
        })?
        .collect::<crate::db::Result<_>>()?;
    for s in &open {
        let event = Event::SessionClosed {
            kind: session_kind(&s.kind),
            reason: reason.to_owned(),
        };
        let seq = append(tx, &s.actor, &s.session, &event, now)?;
        track_session(tx, None, &s.actor, &s.session, &event, (seq, now))?;
    }
    Ok(open)
}

/// The rows of `open_sessions`, oldest open first.
fn open_sessions(conn: &Connection) -> Result<Vec<OpenSession>> {
    let mut stmt =
        conn.prepare("SELECT session, actor, kind FROM open_sessions ORDER BY opened_seq")?;
    let rows = stmt.query_map([], |r| {
        Ok(OpenSession {
            session: r.get(0)?,
            actor: r.get(1)?,
            kind: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<crate::db::Result<_>>()?)
}

/// The rows of `open_sessions` that are `node`'s, or no node's (opened before a store knew its
/// nodes), oldest open first.
fn open_sessions_of(conn: &Connection, node: &str) -> Result<Vec<OpenSession>> {
    let mut stmt = conn.prepare(
        "SELECT o.session, o.actor, o.kind FROM open_sessions o \
         LEFT JOIN session_nodes n ON n.session = o.session \
         WHERE n.node IS NULL OR n.node = ?1 ORDER BY o.opened_seq",
    )?;
    let rows = stmt.query_map([node], |r| {
        Ok(OpenSession {
            session: r.get(0)?,
            actor: r.get(1)?,
            kind: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<crate::db::Result<_>>()?)
}

/// What [`Store::audit_verify`] found in a chain that holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chain {
    /// Each entry's hash, entry 1 first.
    pub hashes: Vec<Hash>,
}

impl Chain {
    /// The newest entry's `seq`, 0 when the log is empty.
    pub fn last_seq(&self) -> u64 {
        self.hashes.len() as u64
    }
}

/// Checks one row's text against the entry's own rules.
fn check_entry(seq: u64, text: &str, prev: &Hash) -> Result<(), String> {
    let not = |reason: String| format!("audit entry {seq}: not an entry ({reason})");
    let value: Value =
        serde_json::from_str(text).map_err(|e| not(format!("it isn't JSON: {e}")))?;
    let map: &Map<String, Value> = value
        .as_object()
        .ok_or_else(|| not("it isn't a JSON object".into()))?;
    if !map.keys().map(String::as_str).eq(ENTRY_KEYS) {
        return Err(not(format!(
            "its keys must be exactly {}, in that order",
            ENTRY_KEYS.join(", ")
        )));
    }
    if map["seq"].as_u64() != Some(seq) {
        return Err(not(format!("its seq is {}", map["seq"])));
    }
    for key in ["at", "actor", "action", "subject", "prev"] {
        if !map[key].is_string() {
            return Err(not(format!("{key} isn't a string")));
        }
    }
    if !map["detail"].is_object() {
        return Err(not("detail isn't an object".into()));
    }
    if map["prev"].as_str() != Some(hex(prev).as_str()) {
        return Err(if seq == 1 {
            "audit entry 1: prev isn't 64 zeros".to_owned()
        } else {
            format!("audit entry {seq}: prev isn't entry {}'s hash", seq - 1)
        });
    }
    Ok(())
}

impl Store {
    /// Appends an entry in a transaction of its own (the edge's entries). A `session.opened`
    /// adds its session to `open_sessions`, and a `session.closed` removes it, in the same
    /// transaction.
    pub fn audit_append(
        &mut self,
        actor: &str,
        subject: &str,
        event: &Event,
        now: i64,
    ) -> Result<u64> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = append(&tx, actor, subject, event, now)?;
        track_session(&tx, self.node.as_deref(), actor, subject, event, (seq, now))?;
        tx.commit()?;
        Ok(seq)
    }

    /// [`Store::audit_append`] of each of `entries` (actor, subject, event, Unix seconds), in
    /// order, in one transaction: what the edge's audit writer has queued, or `salsa-dev seed`'s
    /// thousands of sessions at once.
    pub fn audit_append_all(&mut self, entries: &[(String, String, Event, i64)]) -> Result<()> {
        // Whole: any failure is the batch's, which the edge's writer appends again one by one.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?
            .whole();
        for (actor, subject, event, now) in entries {
            let seq = append(&tx, actor, subject, event, *now)?;
            track_session(
                &tx,
                self.node.as_deref(),
                actor,
                subject,
                event,
                (seq, *now),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The sessions the audit log shows opened and not closed, oldest open first: at the edge's
    /// start, those an unclean shutdown left open.
    pub fn open_sessions(&self) -> Result<Vec<OpenSession>> {
        open_sessions(&self.conn)
    }

    /// [`Store::close_unclean_sessions_but`], with none adopted.
    #[cfg(test)]
    pub(crate) fn close_unclean_sessions(&mut self, now: i64) -> Result<Vec<OpenSession>> {
        self.close_unclean_sessions_but(now, &[])
    }

    /// Closes every session [`Store::open_sessions`] lists with a `session.closed` of `reason`
    /// `unclean_shutdown`, its owner as actor, at Unix seconds `now`, in the order they opened,
    /// in one transaction: a second call closes none. Returns the sessions closed. The sessions
    /// in `adopted` live on: an edge started in a dead one's place adopted them. Through a
    /// node's connection ([`Store::on_node`]) it closes only that node's sessions, and those of
    /// no node: another node's go on.
    pub fn close_unclean_sessions_but(
        &mut self,
        now: i64,
        adopted: &[String],
    ) -> Result<Vec<OpenSession>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut open = match &self.node {
            None => open_sessions(&tx)?,
            Some(node) => open_sessions_of(&tx, node)?,
        };
        open.retain(|s| !adopted.contains(&s.session));
        for s in &open {
            let event = Event::SessionClosed {
                kind: session_kind(&s.kind),
                reason: UNCLEAN_SHUTDOWN.to_owned(),
            };
            let seq = append(&tx, &s.actor, &s.session, &event, now)?;
            track_session(&tx, None, &s.actor, &s.session, &event, (seq, now))?;
        }
        tx.commit()?;
        Ok(open)
    }

    /// The targets `actor` opened last: the target of each of its
    /// `session.opened` entries of kind `terminal` or `desktop` (a person's own sessions, not an
    /// agent's), newest first, each target once at its newest open, with that entry's `at`.
    /// Only the targets `keep` admits count, and it stops at `limit` of them. It reads the
    /// actor's rows of `recent_targets`, newest first, never the log. The API reads them with the
    /// targets' condition in one statement (`Store::recent_usable_targets`): this is its tests'.
    #[cfg(test)]
    pub(crate) fn recent_targets(
        &self,
        actor: &str,
        keep: impl Fn(&str) -> bool,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        let mut out: Vec<(String, String)> = Vec::new();
        if limit == 0 {
            return Ok(out);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT target, at FROM recent_targets WHERE actor = ?1 ORDER BY seq DESC",
        )?;
        let mut rows = stmt.query([actor])?;
        while let Some(row) = rows.next()? {
            let target: String = row.get(0)?;
            if !keep(&target) {
                continue;
            }
            out.push((target, row.get(1)?));
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    }

    /// The newest entry's `seq` and hash: `(0, ZERO)` for an empty log.
    pub fn audit_head(&self) -> Result<(u64, Hash)> {
        head(&self.conn)
    }

    /// `filter` with the names its subject had before, when it is a target that was renamed.
    fn with_formerly(&self, filter: &AuditFilter) -> Result<AuditFilter> {
        let mut filter = filter.clone();
        if let Some(subject) = &filter.subject
            && filter.formerly.is_empty()
            && salsa_ipc::session_code_prefix(subject).is_none()
        {
            filter.formerly = crate::inventory::former_names(&self.conn, subject)?.split_off(1);
        }
        Ok(filter)
    }

    /// The entries `filter` keeps, at most `limit`: newest first after the cursor `from` (the
    /// entries with a smaller `seq`), or oldest first after it (a greater `seq`) when
    /// `oldest_first` (the audit log's list and export).
    pub fn audit_find(
        &self,
        filter: &AuditFilter,
        from: Option<u64>,
        oldest_first: bool,
        limit: u64,
    ) -> Result<Vec<Entry>> {
        let filter = &self.with_formerly(filter)?;
        let (sql, args) = if filter.keyed() && keys::ready(&self.conn)? {
            // From an index of the keys.
            match keys::Query::plan(&self.conn, filter, from, oldest_first)? {
                Some(query) => query.find_sql(oldest_first, limit),
                None => return Ok(Vec::new()),
            }
        } else {
            // No filter but `seq`'s (the SIEM's export, the list's first page), or until the keys
            // hold the whole log: from the log itself.
            let (mut sql, mut args) = filter.clause();
            if let Some(seq) = from {
                args.push(sql_int(seq));
                let op = if oldest_first { ">" } else { "<" };
                sql.push_str(&format!(" AND seq {op} ?{}", args.len()));
            }
            args.push(sql_int(limit));
            let order = if oldest_first { "" } else { " DESC" };
            let sql = format!(
                "SELECT entry FROM audit WHERE TRUE{sql} ORDER BY seq{order} LIMIT ?{}",
                args.len()
            );
            (sql, args)
        };
        let texts: Vec<String> = self
            .conn
            .prepare(&sql)?
            .query_map(crate::db::params_from_iter(args), |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?;
        texts.iter().map(|text| parse_entry(text)).collect()
    }

    /// How many entries `filter` keeps.
    pub fn audit_count(&self, filter: &AuditFilter) -> Result<u64> {
        let filter = &self.with_formerly(filter)?;
        let (sql, args) = if filter.keyed() && keys::ready(&self.conn)? {
            match keys::Query::plan(&self.conn, filter, None, false)? {
                Some(query) => query.count_sql(),
                None => return Ok(0),
            }
        } else {
            let (sql, args) = filter.clause();
            (format!("SELECT count(*) FROM audit WHERE TRUE{sql}"), args)
        };
        let n: i64 = self
            .conn
            .query_row(&sql, crate::db::params_from_iter(args), |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// The statement [`Store::audit_find`] runs for a filter once the keys hold the log: for the
    /// tests that read its plan. `None` when the filter keeps no entry.
    #[cfg(test)]
    pub(crate) fn audit_find_sql(
        &self,
        filter: &AuditFilter,
        from: Option<u64>,
        limit: u64,
    ) -> Result<Option<(String, Vec<crate::db::Value>)>> {
        assert!(keys::ready(&self.conn)?, "the keys hold the log");
        Ok(keys::Query::plan(&self.conn, filter, from, false)?.map(|q| q.find_sql(false, limit)))
    }

    /// The newest `limit` entries (all for 0), oldest first.
    pub fn audit_entries(&self, limit: u64) -> Result<Vec<Entry>> {
        let limit = if limit == 0 { -1 } else { limit as i64 };
        let mut stmt = self.conn.prepare(
            "SELECT entry FROM (SELECT seq, entry FROM audit ORDER BY seq DESC LIMIT ?1) \
             ORDER BY seq",
        )?;
        let texts: Vec<String> = stmt
            .query_map([limit], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?;
        texts.iter().map(|text| parse_entry(text)).collect()
    }

    /// Checks the chain: rows run 1, 2, … with no gap; each row's text is an entry
    /// with exactly the keys, its `seq` the row's and its `prev` the previous row's hash; and the
    /// row's hash is the SHA-256 of its text. The inner error names the first entry that breaks.
    pub fn audit_verify(&self) -> Result<std::result::Result<Chain, String>> {
        let mut chain = Chain::default();
        let mut prev = ZERO;
        // A page at a time: Postgres hands over a statement's rows whole.
        let mut after = i64::MIN;
        loop {
            let mut stmt = self.conn.prepare_cached(
                "SELECT seq, entry, hash FROM audit WHERE seq > ?1 ORDER BY seq LIMIT ?2",
            )?;
            let mut rows = stmt.query(params![after, VERIFY_PAGE])?;
            let mut read = 0;
            while let Some(row) = rows.next()? {
                read += 1;
                let seq: i64 = row.get(0)?;
                after = seq;
                let want = chain.last_seq() + 1;
                if seq != want as i64 {
                    return Ok(Err(format!(
                        "audit entries skip from {} to {seq}",
                        want - 1
                    )));
                }
                let seq = want;
                let text: String = match row.get(1) {
                    Ok(text) => text,
                    Err(_) => {
                        return Ok(Err(format!(
                            "audit entry {seq}: not an entry (it isn't text)"
                        )));
                    }
                };
                if let Err(e) = check_entry(seq, &text, &prev) {
                    return Ok(Err(e));
                }
                let hash: Vec<u8> = row.get(2).unwrap_or_default();
                prev = sha256(text.as_bytes());
                if hash != prev {
                    return Ok(Err(format!(
                        "audit entry {seq}: its hash isn't the SHA-256 of its text"
                    )));
                }
                chain.hashes.push(prev);
            }
            if read < VERIFY_PAGE {
                return Ok(Ok(chain));
            }
        }
    }
}

/// The entries [`Store::audit_verify`] reads at a time.
const VERIFY_PAGE: i64 = 10_000;

/// An anchor's audit head: the anchor's `seq`, and its `audit_seq` and `audit_hash`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnchoredHead {
    pub anchor: u64,
    pub audit_seq: u64,
    pub audit_hash: Hash,
}

/// Checks a chain that holds against each anchor's audit head, oldest first:
/// entry M must exist and hash to `audit_hash`. Returns the newest anchored entry and the first
/// anchor that holds it, or `None` when no anchor holds an entry.
pub fn check_heads(
    chain: &Chain,
    heads: &[AnchoredHead],
) -> std::result::Result<Option<(u64, u64)>, String> {
    let mut anchored: Option<(u64, u64)> = None;
    for h in heads.iter().filter(|h| h.audit_seq > 0) {
        match chain.hashes.get(h.audit_seq as usize - 1) {
            None => {
                return Err(format!(
                    "the audit log ends at entry {}, but anchor {} holds entry {}",
                    chain.last_seq(),
                    h.anchor,
                    h.audit_seq
                ));
            }
            Some(hash) if *hash != h.audit_hash => {
                return Err(format!(
                    "audit entry {} isn't the one anchor {} holds",
                    h.audit_seq, h.anchor
                ));
            }
            Some(_) => {}
        }
        if anchored.is_none_or(|(seq, _)| h.audit_seq > seq) {
            anchored = Some((h.audit_seq, h.anchor));
        }
    }
    Ok(anchored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(target: &str) -> Event {
        Event::SessionOpened {
            kind: "terminal",
            target: target.into(),
            ssh_user: "dev".into(),
            handle: None,
            user: None,
        }
    }

    /// Runs `sql` on the database in `dir` behind the store's back, as someone with the file (or
    /// the database's password) would.
    fn tamper(dir: &std::path::Path, sql: &str) {
        Store::test_connection(dir).execute_batch(sql).unwrap();
    }

    fn verify(dir: &std::path::Path) -> std::result::Result<Chain, String> {
        Store::open(dir).unwrap().audit_verify().unwrap()
    }

    #[test]
    fn recent_targets_are_the_actors_own_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let (u, other) = ("u-0123456789abcdef01234567", "u-89abcdef0123456789abcdef");
        let open = |store: &mut Store, actor: &str, kind: &'static str, target: &str, at: i64| {
            let event = Event::SessionOpened {
                kind,
                target: target.into(),
                ssh_user: "dev".into(),
                handle: None,
                user: None,
            };
            store.audit_append(actor, "s-0", &event, at).unwrap();
        };
        assert!(store.recent_targets(u, |_| true, 6).unwrap().is_empty());
        open(&mut store, u, "terminal", "a", 1_000);
        open(&mut store, u, "desktop", "b", 2_000);
        open(&mut store, other, "terminal", "c", 3_000);
        open(&mut store, u, "agent", "d", 4_000);
        open(&mut store, u, "terminal", "a", 5_000);
        store
            .audit_append(
                u,
                "s-0",
                &Event::SessionClosed {
                    kind: "terminal",
                    reason: "x".into(),
                },
                6_000,
            )
            .unwrap();
        open(&mut store, u, "terminal", "e", 7_000);
        let names = |v: Vec<(String, String)>| v.into_iter().map(|(t, _)| t).collect::<Vec<_>>();
        // Newest first, each once at its newest open; another's and an agent's aren't there.
        let all = store.recent_targets(u, |_| true, 6).unwrap();
        assert_eq!(
            all,
            [
                ("e".to_owned(), salsa_ipc::time::rfc3339(7_000)),
                ("a".to_owned(), salsa_ipc::time::rfc3339(5_000)),
                ("b".to_owned(), salsa_ipc::time::rfc3339(2_000)),
            ]
        );
        // At most `limit`, of those `keep` admits.
        assert_eq!(
            names(store.recent_targets(u, |_| true, 2).unwrap()),
            ["e", "a"]
        );
        assert_eq!(
            names(store.recent_targets(u, |t| t != "a", 6).unwrap()),
            ["e", "b"]
        );
        assert!(store.recent_targets(u, |_| true, 0).unwrap().is_empty());
        assert_eq!(
            names(store.recent_targets(other, |_| true, 6).unwrap()),
            ["c"]
        );
    }

    /// The audit log's filters (the API's list, count and export) keep the same entries on both
    /// stores: a family of actions, actors (and a token acting for one), a subject, a time span,
    /// an export's head.
    #[test]
    fn audit_filters_find_and_count_the_same_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let before = store.audit_head().unwrap().0;
        let opened = Event::SessionOpened {
            kind: "terminal",
            target: "a".into(),
            ssh_user: "dev".into(),
            handle: None,
            user: None,
        };
        let closed = Event::SessionClosed {
            kind: "terminal",
            reason: "x".into(),
        };
        let granted = Event::RoleGranted {
            roles: vec!["viewer".into()],
        };
        for (actor, subject, event, at) in [
            ("alice", "s-1", &opened, 1_000),
            ("alice", "s-1", &closed, 2_000),
            ("oauth:c1/for:bob", "s-2", &opened, 3_000),
            ("frank", "bob@example.test", &granted, 4_000),
            ("bob_x", "s-3", &opened, 5_000),
        ] {
            store.audit_append(actor, subject, event, at).unwrap();
        }
        // The entries a filter keeps, by their place (1 to 5), oldest first; and its count.
        let kept = |filter: AuditFilter| -> (Vec<u64>, u64) {
            let found = store.audit_find(&filter, None, true, 100).unwrap();
            let count = store.audit_count(&filter).unwrap();
            (found.iter().map(|e| e.seq - before).collect(), count)
        };
        let action = |a: &str| AuditFilter {
            action: Some(a.into()),
            ..AuditFilter::default()
        };
        let actors = |a: &[&str]| AuditFilter {
            actors: a.iter().map(|s| s.to_string()).collect(),
            ..AuditFilter::default()
        };
        assert_eq!(kept(AuditFilter::default()), (vec![1, 2, 3, 4, 5], 5));
        assert_eq!(kept(action("session")), (vec![1, 2, 3, 5], 4));
        assert_eq!(kept(action("session.*")), (vec![1, 2, 3, 5], 4));
        assert_eq!(kept(action("role.granted")), (vec![4], 1));
        assert_eq!(kept(action("ses")), (vec![], 0));
        // A token acting for bob is bob's; `bob_x` isn't (`_` matches itself).
        assert_eq!(kept(actors(&["bob"])), (vec![3], 1));
        assert_eq!(kept(actors(&["alice", "frank"])), (vec![1, 2, 4], 3));
        let subject = AuditFilter {
            subject: Some("s-1".into()),
            ..AuditFilter::default()
        };
        assert_eq!(kept(subject), (vec![1, 2], 2));
        let span = AuditFilter {
            since: Some(2_000),
            until: Some(4_000),
            ..AuditFilter::default()
        };
        assert_eq!(kept(span), (vec![2, 3], 2));
        let head = AuditFilter {
            max_seq: Some(before + 3),
            ..AuditFilter::default()
        };
        assert_eq!(kept(head), (vec![1, 2, 3], 3));
        // Newest first, after a cursor, at most a page.
        let page = store
            .audit_find(&action("session"), Some(before + 5), false, 2)
            .unwrap();
        assert_eq!(
            page.iter().map(|e| e.seq - before).collect::<Vec<_>>(),
            [3, 2]
        );
    }

    /// `audit_verify` reads the log a page at a time, and still names a break
    /// past its first page: a gap where a page ends, and an edit inside the second.
    #[test]
    fn audit_verify_names_a_break_past_its_first_page() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let mut store = Store::open(state).unwrap();
        let n = 2 * VERIFY_PAGE as usize + 500;
        let entries: Vec<NewEntry> = (0..n)
            .map(|i| {
                let event = opened(&format!("t-{i}"));
                ("u-1".to_owned(), format!("s-{i}"), event, 1_000 + i as i64)
            })
            .collect();
        assert_eq!(store.audit_append_many(&entries).unwrap(), n as u64);
        drop(store);
        assert_eq!(verify(state).unwrap().last_seq(), n as u64);
        let page = VERIFY_PAGE;
        tamper(
            state,
            &format!("DELETE FROM audit WHERE seq = {}", 2 * page),
        );
        assert_eq!(
            verify(state).unwrap_err(),
            format!(
                "audit entries skip from {} to {}",
                2 * page - 1,
                2 * page + 1
            )
        );
        let edited = page + 5;
        tamper(
            state,
            &format!(
                "UPDATE audit SET entry = replace(entry, '\"t-{0}\"', '\"t-X\"') WHERE seq = {1}",
                edited - 1,
                edited
            ),
        );
        assert_eq!(
            verify(state).unwrap_err(),
            format!("audit entry {edited}: its hash isn't the SHA-256 of its text")
        );
    }

    #[test]
    fn audit_entries_chain_and_verify() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let mut store = Store::open(state).unwrap();
        assert_eq!(store.audit_head().unwrap(), (0, ZERO));
        assert_eq!(store.audit_verify().unwrap().unwrap().last_seq(), 0);

        // The entry's exact text and hash.
        let seq = store
            .audit_append(
                "u-0123456789abcdef01234567",
                "s-0123456789abcdef01234567",
                &opened("dev-ssh"),
                1_793_880_000,
            )
            .unwrap();
        assert_eq!(seq, 1);
        let (text, hash): (String, Vec<u8>) = store
            .conn
            .query_row("SELECT entry, hash FROM audit WHERE seq = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(
            text,
            format!(
                r#"{{"seq":1,"at":"2026-11-05T12:00:00Z","actor":"u-0123456789abcdef01234567","action":"session.opened","subject":"s-0123456789abcdef01234567","detail":{{"kind":"terminal","target":"dev-ssh","ssh_user":"dev","handle":null}},"prev":"{}"}}"#,
                "0".repeat(64)
            )
        );
        assert_eq!(hash, sha256(text.as_bytes()));
        assert_eq!(store.audit_head().unwrap(), (1, sha256(text.as_bytes())));
        // The next entry's prev is its hash; details sort their lists, once each.
        let granted = Event::RoleGranted {
            roles: vec!["ops".into(), "lab".into(), "ops".into()],
        };
        store
            .audit_append(
                &cli_actor(1000),
                "pat@example.test",
                &granted,
                1_793_880_001,
            )
            .unwrap();
        let second = store.audit_entries(1).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(
            second[0].to_value(),
            json!({"seq": 2, "at": "2026-11-05T12:00:01Z", "actor": "cli:1000",
                   "action": "role.granted", "subject": "pat@example.test",
                   "detail": {"roles": ["lab", "ops"]}})
        );
        let text2: String = store
            .conn
            .query_row("SELECT entry FROM audit WHERE seq = 2", [], |r| r.get(0))
            .unwrap();
        assert!(text2.ends_with(&format!(r#""prev":"{}"}}"#, hex(&sha256(text.as_bytes())))));

        // Appends from two connections at once stay one chain, with no gap or repeat.
        let threads: Vec<_> = (0..2)
            .map(|t| {
                let state = state.to_owned();
                std::thread::spawn(move || {
                    let mut store = Store::open(&state).unwrap();
                    for i in 0..40 {
                        let subject = format!("t{t}-{i}");
                        store
                            .audit_append(
                                "dev",
                                &subject,
                                &Event::TargetRemoved {
                                    reason: None,
                                    secrets: Default::default(),
                                },
                                1_793_880_002,
                            )
                            .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let chain = store.audit_verify().unwrap().unwrap();
        assert_eq!(chain.last_seq(), 82);
        let all = store.audit_entries(0).unwrap();
        assert_eq!(
            all.iter().map(|e| e.seq).collect::<Vec<_>>(),
            (1..=82).collect::<Vec<_>>()
        );
        let tail = store.audit_entries(3).unwrap();
        assert_eq!(tail.iter().map(|e| e.seq).collect::<Vec<_>>(), [80, 81, 82]);
        drop(store);

        // Against anchored heads: agreeing, the newest anchored entry and the first anchor holding it.
        let heads = |chain: &Chain| {
            vec![
                AnchoredHead {
                    anchor: 1,
                    audit_seq: 0,
                    audit_hash: ZERO,
                },
                AnchoredHead {
                    anchor: 2,
                    audit_seq: 2,
                    audit_hash: chain.hashes[1],
                },
                AnchoredHead {
                    anchor: 3,
                    audit_seq: 60,
                    audit_hash: chain.hashes[59],
                },
                AnchoredHead {
                    anchor: 4,
                    audit_seq: 60,
                    audit_hash: chain.hashes[59],
                },
            ]
        };
        let anchored = heads(&chain);
        assert_eq!(check_heads(&chain, &anchored), Ok(Some((60, 3))));
        assert_eq!(check_heads(&chain, &anchored[..1]), Ok(None));
        assert_eq!(check_heads(&chain, &[]), Ok(None));

        // A copy of the log, put back after each tamper (a table, which both stores have, not
        // the SQLite file's bytes).
        tamper(state, "CREATE TABLE audit_backup AS SELECT * FROM audit");
        let restore = || {
            tamper(
                state,
                "DELETE FROM audit; INSERT INTO audit SELECT * FROM audit_backup",
            );
        };

        // An edit, its hash kept: the chain names it.
        tamper(
            state,
            "UPDATE audit SET entry = replace(entry, 't0-3\"', 't0-X\"') WHERE seq > 2",
        );
        let err = verify(state).unwrap_err();
        assert!(
            err.ends_with(": its hash isn't the SHA-256 of its text"),
            "{err}"
        );
        assert!(err.starts_with("audit entry "), "{err}");
        restore();
        // An edit that isn't an entry any more.
        tamper(state, "UPDATE audit SET entry = '[]' WHERE seq = 5");
        assert_eq!(
            verify(state).unwrap_err(),
            "audit entry 5: not an entry (it isn't a JSON object)"
        );
        restore();
        tamper(
            state,
            "UPDATE audit SET entry = replace(entry, '\"seq\":7,', '\"seq\":8,') WHERE seq = 7",
        );
        assert_eq!(
            verify(state).unwrap_err(),
            "audit entry 7: not an entry (its seq is 8)"
        );
        restore();
        // A row removed: a gap.
        tamper(state, "DELETE FROM audit WHERE seq = 30");
        assert_eq!(
            verify(state).unwrap_err(),
            "audit entries skip from 29 to 31"
        );
        restore();

        // A rewrite that fixes every later hash, as an attacker who knows the rules would: the
        // chain holds, and the anchored head names it.
        {
            let conn = Store::test_connection(state);
            let rows: Vec<(i64, String)> = conn
                .prepare("SELECT seq, entry FROM audit WHERE seq >= 2 ORDER BY seq")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            let mut prev: Option<Hash> = None;
            for (seq, text) in rows {
                let mut v: Value = serde_json::from_str(&text).unwrap();
                if seq == 2 {
                    v["subject"] = json!("mallory@example.test");
                }
                if let Some(p) = prev {
                    v["prev"] = json!(hex(&p));
                }
                let text = v.to_string();
                let h = sha256(text.as_bytes());
                conn.execute(
                    "UPDATE audit SET entry = ?1, hash = ?2 WHERE seq = ?3",
                    params![text, h.to_vec(), seq],
                )
                .unwrap();
                prev = Some(h);
            }
        }
        let rewritten = verify(state).unwrap();
        assert_eq!(rewritten.last_seq(), 82);
        assert_eq!(
            check_heads(&rewritten, &anchored).unwrap_err(),
            "audit entry 2 isn't the one anchor 2 holds"
        );
        restore();

        // A cut of the newest entries: the chain holds, and an anchor holds an entry it lacks.
        tamper(state, "DELETE FROM audit WHERE seq > 40");
        let cut = verify(state).unwrap();
        assert_eq!(
            check_heads(&cut, &anchored).unwrap_err(),
            "the audit log ends at entry 40, but anchor 3 holds entry 60"
        );
        restore();
        assert_eq!(
            check_heads(&verify(state).unwrap(), &anchored),
            Ok(Some((60, 3)))
        );

        // A version 5 store migrates to 6, its audit log empty, then to 7, 8
        // 9, 10, 11, 12 and 13: the tamper takes
        // version 7's to 13's tables
        // and columns too, so the store is version 5's again.
        let v5 = dir.path().join("v5");
        Store::open_sqlite(&v5).unwrap();
        tamper(
            &v5,
            "DROP TABLE open_sessions; \
             ALTER TABLE targets DROP COLUMN ws_url; ALTER TABLE targets DROP COLUMN ws_headers; \
             ALTER TABLE targets DROP COLUMN ws_cert_sha256; ALTER TABLE targets DROP COLUMN owner; \
             ALTER TABLE targets DROP COLUMN expires_at; \
             ALTER TABLE targets DROP COLUMN rdp_logon; ALTER TABLE targets DROP COLUMN rdp_credentials; \
             ALTER TABLE targets DROP COLUMN rdp_spn_host; ALTER TABLE targets DROP COLUMN rdp_realm; \
             ALTER TABLE targets DROP COLUMN rdp_kdc_cert_sha256; ALTER TABLE targets DROP COLUMN rdp_kdc; \
             ALTER TABLE targets DROP COLUMN rdp_auth; \
             ALTER TABLE targets DROP COLUMN clipboard_max_bytes; \
             ALTER TABLE targets DROP COLUMN clipboard; \
             DROP TABLE kills; DROP TABLE policies; ALTER TABLE targets DROP COLUMN tags; \
             DROP TABLE connector_tokens; DROP TABLE jobs; \
             DROP TABLE oauth_refresh_tokens; DROP TABLE oauth_grants; DROP TABLE oauth_clients; \
             DROP TABLE audit; PRAGMA user_version = 5;",
        );
        let store = Store::open(&v5).unwrap();
        assert_eq!(store.audit_head().unwrap(), (0, ZERO));
        assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
    }

    /// Version 14: each session entry keeps `open_sessions` in step, and the
    /// upgrade from version 13 fills it from the log: the subjects whose newest `session.opened`
    /// came after their newest `session.closed`.
    #[test]
    fn open_sessions_follow_the_log_and_the_upgrade_fills_them() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let closed = || Event::SessionClosed {
            kind: "terminal",
            reason: "exited".into(),
        };
        let names = |store: &Store| -> Vec<String> {
            store
                .open_sessions()
                .unwrap()
                .into_iter()
                .map(|s| format!("{} {} {}", s.session, s.actor, s.kind))
                .collect()
        };
        // On SQLite whatever store the run is on: the upgrade from version 13 is SQLite's (the
        // test below is the rest of this one, on the run's store).
        let mut store = Store::open_sqlite(state).unwrap();
        store.audit_append("u-a", "s-1", &opened("t"), 1).unwrap();
        store.audit_append("u-b", "s-2", &opened("t"), 2).unwrap();
        store.audit_append("u-a", "s-1", &closed(), 3).unwrap();
        assert_eq!(names(&store), ["s-2 u-b terminal"]);
        // Entries of a version 13 database, which kept no table: written without it.
        tamper(state, "DELETE FROM open_sessions");
        for (actor, subject, event) in [
            ("u-c", "s-3", opened("t")),
            ("u-c", "s-3", closed()),
            // Opened again after it closed: open.
            ("u-c", "s-3", opened("t")),
            (
                "dev",
                "s-4",
                Event::SessionOpened {
                    kind: "agent",
                    target: "t".into(),
                    ssh_user: "dev".into(),
                    handle: Some("sh-1".into()),
                    user: None,
                },
            ),
            ("u-d", "s-5", opened("t")),
            ("u-d", "s-5", closed()),
        ] {
            append(&store.conn, actor, subject, &event, 4).unwrap();
        }
        drop(store);
        tamper(state, "DROP TABLE open_sessions; PRAGMA user_version = 13;");
        let mut store = Store::open(state).unwrap();
        assert_eq!(store.version().unwrap(), crate::store::SCHEMA_VERSION);
        assert_eq!(
            names(&store),
            ["s-2 u-b terminal", "s-3 u-c terminal", "s-4 dev agent"]
        );
        // Closed at a start: once, in the order they opened, and none the second time. An edge
        // started in a dead one's place leaves open the sessions it adopted.
        let closed: Vec<String> = store
            .close_unclean_sessions_but(5, &["s-3".to_owned()])
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(closed, ["s-2", "s-4"]);
        assert_eq!(names(&store), ["s-3 u-c terminal"]);
        let closed: Vec<String> = store
            .close_unclean_sessions(5)
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(closed, ["s-3"]);
        assert!(store.close_unclean_sessions(6).unwrap().is_empty());
        let entries = store.audit_entries(3).unwrap();
        assert!(
            entries
                .iter()
                .all(|e| e.action == "session.closed" && e.detail["reason"] == UNCLEAN_SHUTDOWN)
        );
        assert_eq!(entries[1].detail["kind"], "agent");
        assert_eq!(entries[1].actor, "dev");
        assert!(store.audit_verify().unwrap().is_ok());
    }

    /// Several nodes write one log. Four connections, each a thread's own as a node's is, append
    /// a thousand entries each at once: every entry gets a sequence number of its own and the
    /// hash of the one before it, so the chain verifies, each writer's entries are all there in
    /// the order it wrote them, and `open_sessions` holds each session once. SQLite lets one
    /// writer in at a time; on Postgres the seam's writer lock does. Halfway, each writer waits
    /// for the others, so the four were writing at once whichever way the store hands its write
    /// lock over: SQLite's busy handler is not fair, and a writer can find it free only after
    /// the other three have written all they had.
    #[test]
    fn four_connections_appending_at_once_leave_a_chain_that_verifies() {
        const WRITERS: usize = 4;
        const EACH: usize = 1000;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        Store::open(state).unwrap();
        let start = std::sync::Barrier::new(WRITERS);
        let halfway = std::sync::Barrier::new(WRITERS);
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let (start, halfway) = (&start, &halfway);
                scope.spawn(move || {
                    let mut store = Store::open(state).unwrap();
                    start.wait();
                    for n in 0..EACH {
                        if n == EACH / 2 {
                            halfway.wait();
                        }
                        store
                            .audit_append(
                                &format!("u-{writer}"),
                                &format!("s-{writer}-{n}"),
                                &opened("t"),
                                n as i64,
                            )
                            .unwrap();
                    }
                });
            }
        });
        let chain = verify(state).unwrap();
        assert_eq!(chain.last_seq(), (WRITERS * EACH) as u64);
        let store = Store::open(state).unwrap();
        let entries = store.audit_entries(0).unwrap();
        assert_eq!(entries.len(), WRITERS * EACH);
        for writer in 0..WRITERS {
            let actor = format!("u-{writer}");
            let subjects: Vec<&str> = entries
                .iter()
                .filter(|e| e.actor == actor)
                .map(|e| e.subject.as_str())
                .collect();
            let want: Vec<String> = (0..EACH).map(|n| format!("s-{writer}-{n}")).collect();
            assert_eq!(subjects, want, "writer {writer}'s entries, in its order");
        }
        // None wrote its thousand alone: every writer's first half is in the log's first half,
        // and its second half in the second.
        let half = WRITERS * EACH / 2;
        for (at, entry) in entries.iter().enumerate() {
            let n: usize = entry.subject.rsplit('-').next().unwrap().parse().unwrap();
            assert_eq!(n < EACH / 2, at < half, "{} at {at}", entry.subject);
        }
        assert_eq!(store.open_sessions().unwrap().len(), WRITERS * EACH);
    }

    /// What the test above shows on a store that was never at version 13, a Postgres one too:
    /// `open_sessions` follows each session entry, and an unclean start closes what is open,
    /// once, in the order it opened.
    #[test]
    fn open_sessions_follow_each_entry_and_an_unclean_start_closes_them_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let closed = || Event::SessionClosed {
            kind: "terminal",
            reason: "exited".into(),
        };
        let names = |store: &Store| -> Vec<String> {
            store
                .open_sessions()
                .unwrap()
                .into_iter()
                .map(|s| format!("{} {} {}", s.session, s.actor, s.kind))
                .collect()
        };
        for (actor, subject, event) in [
            ("u-a", "s-1", opened("t")),
            ("u-b", "s-2", opened("t")),
            ("u-a", "s-1", closed()),
            ("u-c", "s-3", opened("t")),
            ("u-c", "s-3", closed()),
            // Opened again after it closed: open.
            ("u-c", "s-3", opened("t")),
            ("dev", "s-4", opened("t")),
            ("u-d", "s-5", opened("t")),
            ("u-d", "s-5", closed()),
        ] {
            store.audit_append(actor, subject, &event, 4).unwrap();
        }
        assert_eq!(
            names(&store),
            ["s-2 u-b terminal", "s-3 u-c terminal", "s-4 dev terminal"]
        );
        // Another connection reads the same rows: they are the store's, not this connection's.
        assert_eq!(names(&Store::open(dir.path()).unwrap()).len(), 3);
        let closed: Vec<String> = store
            .close_unclean_sessions_but(5, &["s-3".to_owned()])
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(closed, ["s-2", "s-4"]);
        assert_eq!(names(&store), ["s-3 u-c terminal"]);
        let closed: Vec<String> = store
            .close_unclean_sessions(5)
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(closed, ["s-3"]);
        assert!(store.close_unclean_sessions(6).unwrap().is_empty());
        assert!(
            store
                .audit_entries(3)
                .unwrap()
                .iter()
                .all(|e| e.action == "session.closed" && e.detail["reason"] == UNCLEAN_SHUTDOWN)
        );
    }
}
