//! The admin API: the operations under `/api/v1/admin/` ([`AdminOp`]), under the API's
//! conventions, with the `dpop` and `session` schemes. [`serve`] makes the admin check and hands
//! each to its module: the targets and the secrets are here, the people, users and roles in
//! [`crate::users_api`], and the rest in the module of what they change.
//!
//! - **The inventory's targets:** `admin_target_list`, `admin_target_get`, `admin_target_put` and
//!   `admin_target_delete`, each target one `TargetSettings` document
//!   ([`salsa_control::settings`]), checked by the CLI's own rules.
//! - **The vault's secrets:** `admin_secret_list`, `admin_secret_put` and `admin_secret_delete`,
//!   written by the keys process at the edge's request ([`crate::keys`]). A value is never read
//!   back, and every write carries one.
//! - **The kinds of admin** (admin roles; [`Admin`]): an admin (`[admin] roles`) has every
//!   operation here; so has a sysadmin (`[admin] sysadmin_roles`), but one that gives or takes
//!   away a role that makes an admin, a sysadmin or an auditor, or turns off or on a person who
//!   holds one, which is 403. What an auditor
//!   reads (the recordings, the audit log, the live sessions) is no operation here, and a
//!   sysadmin has none of it.
//! - **The order**: the API's steps (the operation, `Origin`, the scheme with an
//!   edit's `Sec-Fetch-Site: same-origin`, kills and `[limits]`) run in `app_api`; then here, the
//!   admin check before anything else, then the path and the query, the body, the precondition,
//!   and the state, each answering its first failure.
//! - **Edits by tag**: `If-None-Match: *` creates, `If-Match` replaces or deletes;
//!   neither is 428, and a missing header is never read as `*`. The check and the write are one
//!   store transaction (targets) or one keys request (secrets).

use axum::body::Body;
use axum::http::header::{ETAG, IF_MATCH, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::inventory::{AdminEntry, AdminRefusal, FilesViaRefusal, TargetKind};
use salsa_control::people::{AdminKind, AdminRoles, Reserved};
use salsa_control::salsa_client::ClientState;
use salsa_control::settings;
use salsa_ipc::keys::Precondition;
use salsa_ipc::time::rfc3339;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{self, body_error, no_query, percent_decode};

#[cfg(test)]
pub(crate) mod tests;

/// The admin check's refusal, 403 `forbidden`: what `salsa target` and `salsa
/// secret` over HTTP explain.
pub const NOT_AN_ADMIN: &str = "you aren't an admin of this server";

/// The most bytes of an admin `PUT`'s body.
pub const MAX_BODY: usize = settings::MAX_BODY;

/// One of the admin's operations, found by its method and path under `/api/v1/admin/`.
/// A name is its path segment, still percent-encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdminOp {
    TargetList,
    TargetGet(String),
    TargetPut(String),
    TargetDelete(String),
    /// A target given a new name, by its name (as sent).
    TargetRename(String),
    /// A client target's enrolment code, by its name (as sent).
    TargetClientCode(String),
    SecretList,
    SecretPut(String),
    SecretDelete(String),
    /// people. A user's id is its path segment, as sent.
    UserList,
    UserGet(String),
    UserPut(String),
    /// Admin roles: a user removed. Their id is the path segment, as sent.
    UserDelete(String),
    RoleList,
    /// Live sessions and the audit log: ending a live session. Its id is the path segment, as sent.
    LiveSessionEnd(String),
    /// Agents' access: service principals, by name (the path segment, as sent).
    PrincipalList,
    PrincipalGet(String),
    /// What one still needs to work on a target.
    PrincipalNeeds(String),
    PrincipalPut(String),
    PrincipalDelete(String),
    /// Agents' access: the per-action policy.
    PolicyGet,
    PolicyPut,
    PolicyCheck,
    /// Agents' access: the kill switch. An agent's id is the path segment, as sent (percent-encoded).
    KillList,
    AgentKill(String),
    AgentLift(String),
    /// Hosted MCP clients, by `client_id` (the path segment, as sent).
    ClientList,
    ClientPut(String),
    ClientDelete(String),
    /// Every person's connector tokens, by id (as sent).
    ConnectorTokenList,
    ConnectorTokenRevoke(String),
    /// The server's settings, read-only.
    SettingsGet,
    /// Salsa's SSH user CA, its public key.
    SshUserCaGet,
    /// Agents in the app: model providers, by name (the path segment, as sent).
    ProviderList,
    ProviderPut(String),
    ProviderDelete(String),
    /// A provider asked for one short answer, by its name (as sent).
    ProviderTest(String),
    /// What a host presents for its trust, fetched for a pin.
    HostFetch,
    /// Invitations to a local account (an id is the path segment, as sent),
    /// and roles granted to an email.
    InvitationList,
    InvitationCreate,
    InvitationWithdraw(String),
    EmailGrant,
    /// The mail server notifications go out through,
    /// and a test mail to the caller.
    MailGet,
    MailPut,
    MailDelete,
    MailTest,
    /// The provider that transcribes speech, or none.
    SpeechGet,
    SpeechPut,
    /// The instance's nodes, from the store.
    NodeList,
    /// An admin's operations page: what needs an admin, from the node that answers.
    OperationsGet,
    /// A node drained, and put back to serving, by its name (as sent).
    NodeDrain(String),
    NodeUndrain(String),
    /// The folders, by path (the path segment, as sent: one segment, its `/`s
    /// percent-encoded).
    TargetGroupList,
    TargetGroupGet(String),
    TargetGroupPut(String),
    TargetGroupMove(String),
    TargetGroupDelete(String),
    /// A target's folder, by its name (as sent).
    TargetGroupSet(String),
    /// Enrolment keys (a key's id is the path segment, as sent), the
    /// computers that wait for an admin, and a waiting computer admitted or refused, by its
    /// target's name (as sent).
    ClientKeyList,
    ClientKeyMake,
    ClientKeyRevoke(String),
    ClientWaitingList,
    ClientAdmit(String),
    ClientRefuse(String),
    /// The clients' updates, and the fleet's builds.
    ClientUpdatesGet,
    /// Test connection: a saved target's connection tried, by its name (as sent).
    TargetTest(String),
    /// A target's field templates, by the target's name
    /// and the template's (as sent).
    FieldTemplateList(String),
    FieldTemplatePut(String, String),
    FieldTemplateDelete(String, String),
}

impl AdminOp {
    /// The operation `method` and `rest` (the path after `/api/v1/admin/`) name.
    pub(crate) fn find(method: &Method, rest: &str) -> Option<Self> {
        match (method, rest) {
            (&Method::GET, "targets") => return Some(Self::TargetList),
            (&Method::GET, "secrets") => return Some(Self::SecretList),
            (&Method::GET, "users") => return Some(Self::UserList),
            (&Method::GET, "roles") => return Some(Self::RoleList),
            (&Method::GET, "principals") => return Some(Self::PrincipalList),
            (&Method::GET, "policy") => return Some(Self::PolicyGet),
            (&Method::PUT, "policy") => return Some(Self::PolicyPut),
            (&Method::POST, "policy/check") => return Some(Self::PolicyCheck),
            (&Method::POST, "host-fetch") => return Some(Self::HostFetch),
            (&Method::GET, "invitations") => return Some(Self::InvitationList),
            (&Method::POST, "invitations") => return Some(Self::InvitationCreate),
            (&Method::POST, "grants") => return Some(Self::EmailGrant),
            (&Method::GET, "kills") => return Some(Self::KillList),
            (&Method::GET, "clients") => return Some(Self::ClientList),
            (&Method::GET, "connector-tokens") => return Some(Self::ConnectorTokenList),
            (&Method::GET, "settings") => return Some(Self::SettingsGet),
            (&Method::GET, "ssh-user-ca") => return Some(Self::SshUserCaGet),
            (&Method::GET, "providers") => return Some(Self::ProviderList),
            (&Method::GET, "mail") => return Some(Self::MailGet),
            (&Method::PUT, "mail") => return Some(Self::MailPut),
            (&Method::DELETE, "mail") => return Some(Self::MailDelete),
            (&Method::POST, "mail/test") => return Some(Self::MailTest),
            (&Method::GET, "speech") => return Some(Self::SpeechGet),
            (&Method::PUT, "speech") => return Some(Self::SpeechPut),
            (&Method::GET, "nodes") => return Some(Self::NodeList),
            (&Method::GET, "operations") => return Some(Self::OperationsGet),
            (&Method::GET, "target-groups") => return Some(Self::TargetGroupList),
            (&Method::GET, "client-keys") => return Some(Self::ClientKeyList),
            (&Method::POST, "client-keys") => return Some(Self::ClientKeyMake),
            (&Method::GET, "waiting-computers") => return Some(Self::ClientWaitingList),
            (&Method::GET, "client-updates") => return Some(Self::ClientUpdatesGet),
            _ => {}
        }
        if let Some(rest) = rest.strip_prefix("agents/") {
            let (id, action) = rest.rsplit_once('/')?;
            if method != Method::POST || id.is_empty() || id.contains('/') {
                return None;
            }
            return match action {
                "kill" => Some(Self::AgentKill(id.to_owned())),
                "lift" => Some(Self::AgentLift(id.to_owned())),
                _ => None,
            };
        }
        if let Some(name) = rest
            .strip_prefix("targets/")
            .and_then(|r| r.strip_suffix("/client/code"))
        {
            return (method == Method::POST && !name.is_empty() && !name.contains('/'))
                .then(|| Self::TargetClientCode(name.to_owned()));
        }
        if let Some(name) = rest
            .strip_prefix("targets/")
            .and_then(|r| r.strip_suffix("/rename"))
        {
            return (method == Method::POST && !name.is_empty() && !name.contains('/'))
                .then(|| Self::TargetRename(name.to_owned()));
        }
        if let Some(name) = rest
            .strip_prefix("targets/")
            .and_then(|r| r.strip_suffix("/test"))
        {
            return (method == Method::POST && !name.is_empty() && !name.contains('/'))
                .then(|| Self::TargetTest(name.to_owned()));
        }
        if let Some(name) = rest
            .strip_prefix("providers/")
            .and_then(|r| r.strip_suffix("/test"))
        {
            return (method == Method::POST && !name.is_empty() && !name.contains('/'))
                .then(|| Self::ProviderTest(name.to_owned()));
        }
        if let Some((name, template)) = rest
            .strip_prefix("targets/")
            .and_then(|r| r.split_once("/templates"))
            && !name.is_empty()
            && !name.contains('/')
        {
            let name = name.to_owned();
            return match (template.strip_prefix('/'), method) {
                (None, &Method::GET) if template.is_empty() => Some(Self::FieldTemplateList(name)),
                (Some(t), &Method::PUT) if !t.is_empty() && !t.contains('/') => {
                    Some(Self::FieldTemplatePut(name, t.to_owned()))
                }
                (Some(t), &Method::DELETE) if !t.is_empty() && !t.contains('/') => {
                    Some(Self::FieldTemplateDelete(name, t.to_owned()))
                }
                _ => None,
            };
        }
        if let Some(id) = rest
            .strip_prefix("client-keys/")
            .and_then(|r| r.strip_suffix("/revoke"))
        {
            return (method == Method::POST && !id.is_empty() && !id.contains('/'))
                .then(|| Self::ClientKeyRevoke(id.to_owned()));
        }
        if let Some((name, action)) = rest.strip_prefix("targets/").and_then(|r| {
            r.strip_suffix("/client/admit")
                .map(|n| (n, true))
                .or_else(|| r.strip_suffix("/client/refuse").map(|n| (n, false)))
        }) {
            if method != Method::POST || name.is_empty() || name.contains('/') {
                return None;
            }
            let name = name.to_owned();
            return Some(if action {
                Self::ClientAdmit(name)
            } else {
                Self::ClientRefuse(name)
            });
        }
        if let Some(name) = rest
            .strip_prefix("targets/")
            .and_then(|r| r.strip_suffix("/group"))
        {
            return (method == Method::POST && !name.is_empty() && !name.contains('/'))
                .then(|| Self::TargetGroupSet(name.to_owned()));
        }
        if let Some(path) = rest
            .strip_prefix("target-groups/")
            .and_then(|r| r.strip_suffix("/move"))
        {
            return (method == Method::POST && !path.is_empty() && !path.contains('/'))
                .then(|| Self::TargetGroupMove(path.to_owned()));
        }
        if let Some((name, action)) = rest.strip_prefix("nodes/").and_then(|r| r.rsplit_once('/'))
            && method == Method::POST
            && !name.is_empty()
            && !name.contains('/')
        {
            return match action {
                "drain" => Some(Self::NodeDrain(name.to_owned())),
                "undrain" => Some(Self::NodeUndrain(name.to_owned())),
                _ => None,
            };
        }
        if let Some(id) = rest
            .strip_prefix("live-sessions/")
            .and_then(|r| r.strip_suffix("/end"))
        {
            return (method == Method::POST && !id.is_empty() && !id.contains('/'))
                .then(|| Self::LiveSessionEnd(id.to_owned()));
        }
        if let Some(name) = rest
            .strip_prefix("principals/")
            .and_then(|r| r.strip_suffix("/needs"))
        {
            return (method == Method::GET && !name.is_empty() && !name.contains('/'))
                .then(|| Self::PrincipalNeeds(name.to_owned()));
        }
        let (collection, name) = rest.split_once('/')?;
        if name.is_empty() || name.contains('/') {
            return None;
        }
        let name = name.to_owned();
        match (collection, method) {
            ("targets", &Method::GET) => Some(Self::TargetGet(name)),
            ("targets", &Method::PUT) => Some(Self::TargetPut(name)),
            ("targets", &Method::DELETE) => Some(Self::TargetDelete(name)),
            ("secrets", &Method::PUT) => Some(Self::SecretPut(name)),
            ("secrets", &Method::DELETE) => Some(Self::SecretDelete(name)),
            ("users", &Method::GET) => Some(Self::UserGet(name)),
            ("users", &Method::DELETE) => Some(Self::UserDelete(name)),
            ("users", &Method::PUT) => Some(Self::UserPut(name)),
            ("principals", &Method::GET) => Some(Self::PrincipalGet(name)),
            ("principals", &Method::PUT) => Some(Self::PrincipalPut(name)),
            ("principals", &Method::DELETE) => Some(Self::PrincipalDelete(name)),
            ("clients", &Method::PUT) => Some(Self::ClientPut(name)),
            ("clients", &Method::DELETE) => Some(Self::ClientDelete(name)),
            ("connector-tokens", &Method::DELETE) => Some(Self::ConnectorTokenRevoke(name)),
            ("providers", &Method::PUT) => Some(Self::ProviderPut(name)),
            ("providers", &Method::DELETE) => Some(Self::ProviderDelete(name)),
            ("invitations", &Method::DELETE) => Some(Self::InvitationWithdraw(name)),
            ("target-groups", &Method::GET) => Some(Self::TargetGroupGet(name)),
            ("target-groups", &Method::PUT) => Some(Self::TargetGroupPut(name)),
            ("target-groups", &Method::DELETE) => Some(Self::TargetGroupDelete(name)),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::TargetList => "admin_target_list",
            Self::TargetGet(_) => "admin_target_get",
            Self::TargetPut(_) => "admin_target_put",
            Self::TargetDelete(_) => "admin_target_delete",
            Self::TargetRename(_) => "admin_target_rename",
            Self::TargetClientCode(_) => "admin_target_client_code",
            Self::SecretList => "admin_secret_list",
            Self::SecretPut(_) => "admin_secret_put",
            Self::SecretDelete(_) => "admin_secret_delete",
            Self::UserList => "admin_user_list",
            Self::UserGet(_) => "admin_user_get",
            Self::UserPut(_) => "admin_user_put",
            Self::UserDelete(_) => "admin_user_delete",
            Self::RoleList => "admin_role_list",
            Self::LiveSessionEnd(_) => "admin_live_session_end",
            Self::PrincipalList => "admin_principal_list",
            Self::PrincipalGet(_) => "admin_principal_get",
            Self::PrincipalNeeds(_) => "admin_principal_needs",
            Self::PrincipalPut(_) => "admin_principal_put",
            Self::PrincipalDelete(_) => "admin_principal_delete",
            Self::PolicyGet => "admin_policy_get",
            Self::PolicyPut => "admin_policy_put",
            Self::PolicyCheck => "admin_policy_check",
            Self::KillList => "admin_kill_list",
            Self::AgentKill(_) => "admin_agent_kill",
            Self::AgentLift(_) => "admin_agent_lift",
            Self::ClientList => "admin_client_list",
            Self::ClientPut(_) => "admin_client_put",
            Self::ClientDelete(_) => "admin_client_delete",
            Self::ConnectorTokenList => "admin_connector_token_list",
            Self::ConnectorTokenRevoke(_) => "admin_connector_token_revoke",
            Self::SettingsGet => "admin_settings_get",
            Self::SshUserCaGet => "admin_ssh_user_ca_get",
            Self::ProviderList => "admin_provider_list",
            Self::ProviderPut(_) => "admin_provider_put",
            Self::ProviderDelete(_) => "admin_provider_delete",
            Self::ProviderTest(_) => "admin_provider_test",
            Self::HostFetch => "admin_host_fetch",
            Self::InvitationList => "admin_invitation_list",
            Self::InvitationCreate => "admin_invitation_create",
            Self::InvitationWithdraw(_) => "admin_invitation_withdraw",
            Self::EmailGrant => "admin_email_grant",
            Self::MailGet => "admin_mail_get",
            Self::MailPut => "admin_mail_put",
            Self::MailDelete => "admin_mail_delete",
            Self::MailTest => "admin_mail_test",
            Self::SpeechGet => "admin_speech_get",
            Self::SpeechPut => "admin_speech_put",
            Self::NodeList => "admin_node_list",
            Self::OperationsGet => "admin_operations_get",
            Self::NodeDrain(_) => "admin_node_drain",
            Self::NodeUndrain(_) => "admin_node_undrain",
            Self::TargetGroupList => "admin_target_group_list",
            Self::TargetGroupGet(_) => "admin_target_group_get",
            Self::TargetGroupPut(_) => "admin_target_group_put",
            Self::TargetGroupMove(_) => "admin_target_group_move",
            Self::TargetGroupDelete(_) => "admin_target_group_delete",
            Self::TargetGroupSet(_) => "admin_target_group_set",
            Self::ClientKeyList => "admin_client_key_list",
            Self::ClientKeyMake => "admin_client_key_make",
            Self::ClientKeyRevoke(_) => "admin_client_key_revoke",
            Self::ClientWaitingList => "admin_client_waiting_list",
            Self::ClientAdmit(_) => "admin_client_admit",
            Self::ClientRefuse(_) => "admin_client_refuse",
            Self::ClientUpdatesGet => "admin_client_updates_get",
            Self::TargetTest(_) => "admin_target_test",
            Self::FieldTemplateList(_) => "admin_field_template_list",
            Self::FieldTemplatePut(..) => "admin_field_template_put",
            Self::FieldTemplateDelete(..) => "admin_field_template_delete",
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Who is an admin

/// Whether `roles` (a user's or a service principal's) name an admin by `[admin] roles`.
pub(crate) fn names_an_admin(state: &AppState, roles: &[String]) -> bool {
    let admin = &state.config.targets.admin_roles;
    roles.iter().any(|r| admin.contains(r))
}

/// The kinds of admin (admin roles): the config's `[admin] roles`, `[admin] sysadmin_roles` and
/// `[recording] auditor_role`.
pub(crate) fn admin_kinds(state: &AppState) -> AdminRoles {
    let config = &state.config.targets;
    AdminRoles {
        admins: config.admin_roles.clone(),
        sysadmins: config.sysadmin_roles.clone(),
        auditor: config.recording.auditor_role.clone(),
        approvers: config.approver_roles.clone(),
    }
}

/// A caller of the admin API (admin roles): an admin, or a sysadmin, who has every operation
/// here and gives or takes away no role that makes a kind of admin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Admin {
    Full,
    /// With the kinds of admin, which its changes are held to.
    Sysadmin(AdminRoles),
}

impl Admin {
    /// What `roles` make of their holder: an admin, a sysadmin, or neither.
    pub(crate) fn of(state: &AppState, roles: &[String]) -> Option<Self> {
        let kinds = admin_kinds(state);
        if kinds.admin(roles) {
            Some(Self::Full)
        } else if kinds.administers(roles) {
            Some(Self::Sysadmin(kinds))
        } else {
            None
        }
    }

    /// The kinds of admin a sysadmin's change is held to in the store's transaction: `None` for
    /// an admin.
    pub(crate) fn sysadmin(&self) -> Option<&AdminRoles> {
        match self {
            Self::Full => None,
            Self::Sysadmin(kinds) => Some(kinds),
        }
    }

    /// 403 when the caller is a sysadmin and one of `changed`, the roles a change gives or takes
    /// away, makes a kind of admin.
    pub(crate) fn may_change<'a>(
        &self,
        changed: impl IntoIterator<Item = &'a String>,
    ) -> Result<(), ApiError> {
        match self.sysadmin().and_then(|k| k.first_reserved(changed)) {
            Some(r) => Err(reserved(&r)),
            None => Ok(()),
        }
    }
}

/// What a role of `kind` makes of its holder, in a refusal's words.
pub(crate) fn makes(kind: AdminKind) -> &'static str {
    match kind {
        AdminKind::Admin => "an admin",
        AdminKind::Sysadmin => "a sysadmin",
        AdminKind::Auditor => "an auditor",
        AdminKind::Approver => "an approver",
    }
}

/// 403 for a sysadmin's change of a role that makes a kind of admin.
pub(crate) fn reserved(r: &Reserved) -> ApiError {
    ApiError::new(
        Code::Forbidden,
        format!(
            "only an admin gives or takes away the role {}, which makes {}: you are a sysadmin",
            r.role,
            makes(r.kind)
        ),
    )
}

/// The roles `principal` holds now, read from the store: none for `--dev`'s, a hosted client, a
/// connector token and a run.
async fn roles_now(state: &AppState, principal: &Principal) -> Result<Vec<String>, ApiError> {
    match principal {
        Principal::Dev | Principal::Client(_) | Principal::Connector(_) | Principal::Run(_) => {
            Ok(Vec::new())
        }
        Principal::User(id) => {
            let id = id.clone();
            state.db.run(move |s| s.roles_of(&id)).await
        }
        Principal::Service(id) => {
            let id = id.clone();
            state.db.run(move |s| s.principal_roles(&id)).await
        }
    }
    .map_err(ApiError::store_failed)
}

/// The admin check: `--dev`'s principals are admins; a user or a service principal is one
/// when one of its roles is listed, read from the store now; a hosted client or a connector token
/// never is. A sysadmin isn't: this is who watches another's session.
pub(crate) async fn is_admin(state: &AppState, principal: &Principal) -> Result<bool, ApiError> {
    Ok(admin_of(state, principal).await? == Some(Admin::Full))
}

/// Whether `principal` approves (approver role): decides the calls a policy holds for an
/// approver, but their own agents'. `--dev`'s principals do, as admins; a user by a role of
/// `[admin] approver_roles` or `[admin] roles`, read from the store now; nothing else does.
pub(crate) async fn approves(state: &AppState, principal: &Principal) -> Result<bool, ApiError> {
    Ok(match principal {
        Principal::Dev => true,
        Principal::User(_) => admin_kinds(state).approves(&roles_now(state, principal).await?),
        _ => false,
    })
}

/// What `principal` is to the admin API (admin roles): `--dev`'s principals are admins; a user or
/// a service principal is an admin or a sysadmin by its roles, read from the store now; a hosted
/// client, a connector token or a run never is.
pub(crate) async fn admin_of(
    state: &AppState,
    principal: &Principal,
) -> Result<Option<Admin>, ApiError> {
    if matches!(principal, Principal::Dev) {
        return Ok(Some(Admin::Full));
    }
    Ok(Admin::of(state, &roles_now(state, principal).await?))
}

/// One of them, for its caller, after `app_api`'s steps.
pub(crate) async fn serve(
    state: &AppState,
    op: &AdminOp,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let Some(admin) = admin_of(state, &principal).await? else {
        return Err(ApiError::new(Code::Forbidden, NOT_AN_ADMIN));
    };
    // A person's risky change needs a recent passkey.
    crate::step_up::check(state, op, &principal, headers).await?;
    let actor = principal.id().to_owned();
    match op {
        AdminOp::TargetList => target_list(state, uri).await,
        AdminOp::TargetGet(raw) => target_get(state, raw, uri).await,
        AdminOp::TargetPut(raw) => target_put(state, raw, uri, headers, body, actor).await,
        AdminOp::TargetDelete(raw) => target_delete(state, raw, uri, headers, actor).await,
        AdminOp::TargetRename(raw) => target_rename(state, raw, uri, headers, body, actor).await,
        AdminOp::TargetClientCode(raw) => target_client_code(state, raw, uri, actor).await,
        AdminOp::SecretList => crate::admin_secrets::list(state, uri).await,
        AdminOp::SecretPut(raw) => {
            crate::admin_secrets::put(state, raw, uri, headers, body, actor).await
        }
        AdminOp::SecretDelete(raw) => {
            crate::admin_secrets::delete(state, raw, uri, headers, actor).await
        }
        AdminOp::UserList => crate::users_api::list(state, uri).await,
        AdminOp::UserGet(raw) => crate::users_api::get(state, raw, uri).await,
        AdminOp::UserPut(raw) => {
            crate::users_api::put(state, raw, &principal, admin, uri, headers, body).await
        }
        AdminOp::UserDelete(raw) => {
            crate::users_api::delete(state, raw, &principal, admin, uri, headers).await
        }
        AdminOp::RoleList => crate::users_api::roles(state, uri).await,
        AdminOp::LiveSessionEnd(raw) => crate::live_api::end(state, raw, &actor, uri).await,
        AdminOp::PrincipalList => crate::principals_api::list(state, uri).await,
        AdminOp::PrincipalGet(raw) => crate::principals_api::get(state, raw, uri).await,
        AdminOp::PrincipalNeeds(raw) => crate::principals_api::needs(state, raw, uri).await,
        AdminOp::PrincipalPut(raw) => {
            crate::principals_api::put(state, raw, actor, admin, uri, headers, body).await
        }
        AdminOp::PrincipalDelete(raw) => {
            crate::principals_api::delete(state, raw, actor, admin, uri, headers).await
        }
        AdminOp::PolicyGet => crate::policy_api::get(state, uri).await,
        AdminOp::PolicyPut => crate::policy_api::put(state, actor, uri, headers, body).await,
        AdminOp::PolicyCheck => crate::policy_api::check(uri, headers, body).await,
        AdminOp::KillList => crate::kills_api::list(state, uri).await,
        AdminOp::AgentKill(raw) => {
            crate::kills_api::kill(state, raw, &actor, uri, headers, body).await
        }
        AdminOp::AgentLift(raw) => crate::kills_api::lift(state, raw, &actor, uri).await,
        AdminOp::ClientList => crate::admin_clients_api::list(state, uri).await,
        AdminOp::ClientPut(raw) => {
            crate::admin_clients_api::put(state, raw, actor, uri, headers, body).await
        }
        AdminOp::ClientDelete(raw) => {
            crate::admin_clients_api::delete(state, raw, actor, uri, headers).await
        }
        AdminOp::ConnectorTokenList => crate::admin_clients_api::token_list(state, uri).await,
        AdminOp::ConnectorTokenRevoke(raw) => {
            crate::admin_clients_api::token_revoke(state, raw, actor, uri, headers).await
        }
        AdminOp::SettingsGet => crate::settings_api::get(state, uri).await,
        AdminOp::SshUserCaGet => ssh_user_ca_get(state, uri),
        AdminOp::ProviderList => crate::providers_api::list(state, uri).await,
        AdminOp::ProviderPut(raw) => {
            crate::providers_api::put(state, raw, actor, uri, headers, body).await
        }
        AdminOp::ProviderTest(raw) => crate::providers_api::test(state, raw, actor, uri).await,
        AdminOp::ProviderDelete(raw) => {
            crate::providers_api::delete(state, raw, actor, uri, headers).await
        }
        AdminOp::HostFetch => crate::host_fetch::fetch(state, actor, uri, headers, body).await,
        AdminOp::InvitationList => crate::invites_api::list(state, uri).await,
        AdminOp::InvitationCreate => {
            crate::invites_api::create(state, actor, admin, uri, headers, body).await
        }
        AdminOp::InvitationWithdraw(raw) => {
            crate::invites_api::withdraw(state, raw, actor, uri, headers).await
        }
        AdminOp::EmailGrant => {
            crate::invites_api::grant(state, actor, admin, uri, headers, body).await
        }
        AdminOp::MailGet => crate::mail_api::get(state, uri).await,
        AdminOp::MailPut => crate::mail_api::put(state, actor, uri, headers, body).await,
        AdminOp::MailDelete => crate::mail_api::delete(state, actor, uri, headers).await,
        AdminOp::MailTest => crate::mail_api::test(state, &principal, uri).await,
        AdminOp::SpeechGet => crate::speech_api::get(state, uri).await,
        AdminOp::SpeechPut => crate::speech_api::put(state, actor, uri, headers, body).await,
        AdminOp::NodeList => crate::cluster::list(state, uri).await,
        AdminOp::OperationsGet => crate::operations_api::get(state, uri).await,
        AdminOp::NodeDrain(raw) => {
            crate::cluster::drain(state, raw, actor, uri, headers, body).await
        }
        AdminOp::NodeUndrain(raw) => crate::cluster::undrain(state, raw, actor, uri).await,
        AdminOp::TargetGroupList => crate::groups_api::list(state, uri).await,
        AdminOp::TargetGroupGet(raw) => crate::groups_api::get(state, raw, uri).await,
        AdminOp::TargetGroupPut(raw) => {
            crate::groups_api::put(state, raw, actor, uri, headers, body).await
        }
        AdminOp::TargetGroupMove(raw) => {
            crate::groups_api::move_to(state, raw, actor, uri, headers, body).await
        }
        AdminOp::TargetGroupDelete(raw) => {
            crate::groups_api::delete(state, raw, actor, uri, headers).await
        }
        AdminOp::TargetGroupSet(raw) => {
            crate::groups_api::target_set(state, raw, actor, uri, headers, body).await
        }
        AdminOp::ClientKeyList => crate::client_keys_api::list(state, uri).await,
        AdminOp::ClientKeyMake => {
            crate::client_keys_api::make(state, actor, uri, headers, body).await
        }
        AdminOp::ClientKeyRevoke(raw) => {
            crate::client_keys_api::revoke(state, raw, actor, uri).await
        }
        AdminOp::ClientWaitingList => crate::client_keys_api::waiting_list(state, uri).await,
        AdminOp::ClientAdmit(raw) => crate::client_keys_api::admit(state, raw, actor, uri).await,
        AdminOp::ClientRefuse(raw) => crate::client_keys_api::refuse(state, raw, actor, uri).await,
        AdminOp::ClientUpdatesGet => crate::client_updates::admin_get(state, uri).await,
        AdminOp::TargetTest(raw) => crate::target_test::test(state, raw, uri, actor).await,
        AdminOp::FieldTemplateList(raw) => {
            crate::admin_field_templates::list(state, raw, uri).await
        }
        AdminOp::FieldTemplatePut(raw, template) => {
            crate::admin_field_templates::put(state, raw, template, uri, headers, body, actor).await
        }
        AdminOp::FieldTemplateDelete(raw, template) => {
            crate::admin_field_templates::delete(state, raw, template, uri, headers, actor).await
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The shared steps

/// A resource's name from its path segment, for a `GET` or a `DELETE`: one that breaks `valid`
/// is 404, as `target_get`'s is.
pub(crate) fn name_or_404(
    raw: &str,
    valid: impl Fn(&str) -> bool,
    what: &str,
) -> Result<String, ApiError> {
    percent_decode(raw).filter(|n| valid(n)).ok_or_else(|| {
        ApiError::new(
            Code::NotFound,
            format!(
                "no {what} {}",
                raw.get(..app_api::MAX_NAME).unwrap_or("of that name")
            ),
        )
    })
}

/// A resource's name from its path segment, for a `PUT`: one that breaks `valid` is 400 naming
/// the path's `name`.
pub(crate) fn name_or_400(
    raw: &str,
    valid: impl Fn(&str) -> bool,
    rule: &str,
) -> Result<String, ApiError> {
    segment_or_400(raw, "name", valid, rule)
}

/// [`name_or_400`], for a path's parameter that isn't `name`: the 400 names `param`.
pub(crate) fn segment_or_400(
    raw: &str,
    param: &str,
    valid: impl Fn(&str) -> bool,
    rule: &str,
) -> Result<String, ApiError> {
    percent_decode(raw).filter(|n| valid(n)).ok_or_else(|| {
        ApiError::fields(vec![FieldError {
            place: "path",
            name: param.into(),
            detail: rule.to_owned(),
        }])
    })
}

/// A target's name for the admin's paths: `^[a-z0-9][a-z0-9-]{0,62}$`, and not an agent's
/// sandbox name.
pub(crate) fn admin_target_name(name: &str) -> bool {
    salsa_control::validate::valid_name(name)
        && !name.starts_with(salsa_control::inventory::SANDBOX_PREFIX)
}

/// The body, at most [`MAX_BODY`] bytes (else 413), as JSON (else 400).
pub(crate) async fn json_body(headers: &HeaderMap, body: Body) -> Result<Value, ApiError> {
    json_body_within(headers, body, MAX_BODY).await
}

/// [`json_body`], within `limit` bytes.
pub(crate) async fn json_body_within(
    headers: &HeaderMap,
    body: Body,
    limit: usize,
) -> Result<Value, ApiError> {
    let bytes = crate::api::read_body(headers, body, limit).await?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ApiError::fields(vec![body_error("", format!("the body must be JSON: {e}"))]))
}

/// The edit's precondition, from `If-Match`, else `If-None-Match: *`;
/// 428 for neither. `creates`: the operation can create, so `If-None-Match: *` counts, and the
/// 428's message offers it. `If-Match` counts when both come, and an `If-None-Match` other than
/// `*` is ignored. A weak tag or a list is kept
/// as given, and matches no tag.
pub(crate) fn precondition(headers: &HeaderMap, creates: bool) -> Result<Precondition, ApiError> {
    let joined = |name| {
        let values: Vec<String> = headers
            .get_all(name)
            .iter()
            .map(|v: &HeaderValue| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
            .collect();
        (!values.is_empty()).then(|| values.join(", "))
    };
    if let Some(tag) = joined(IF_MATCH) {
        return Ok(if tag == "*" {
            Precondition::Exists
        } else {
            Precondition::Etag(tag)
        });
    }
    if creates && joined(IF_NONE_MATCH).as_deref() == Some("*") {
        return Ok(Precondition::Absent);
    }
    Err(ApiError::new(
        Code::PreconditionRequired,
        if creates {
            "send If-None-Match: * to create, or If-Match with the ETag you read to replace"
        } else {
            "send If-Match with the ETag you read"
        },
    ))
}

/// A JSON answer with `status`, and the representation's tag as its `ETag`.
pub(crate) fn tagged(status: StatusCode, body: Value) -> Response {
    let tag = body["etag"].as_str().unwrap_or_default().to_owned();
    let mut response = (status, axum::Json(body)).into_response();
    if let Ok(v) = HeaderValue::from_str(&tag) {
        response.headers_mut().insert(ETAG, v);
    }
    response
}

// ---------------------------------------------------------------------------------------------
// The SSH user CA

/// `GET /admin/ssh-user-ca`: `SshUserCa`, `{public_key, fingerprint}`, as `salsa ca show --json`
/// prints it, from the key the keys process gave at its handshake.
fn ssh_user_ca_get(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    no_query(uri, "admin_ssh_user_ca_get")?;
    let line = state.keys.user_ca();
    let mut fields = line.split_whitespace();
    let parsed = fields.next().zip(fields.next());
    let Some((kind, blob, fingerprint)) =
        parsed.and_then(|(kind, blob)| Some((kind, blob, sha256_fingerprint(blob)?)))
    else {
        tracing::error!(
            line,
            "the keys process's user CA isn't an OpenSSH public key"
        );
        return Err(ApiError::new(
            Code::Internal,
            "the SSH user CA can't be read",
        ));
    };
    // The keys process gives the key alone; its file and `salsa ca show` name it `salsa-user-ca`,
    // which says whose it is in a host's file (a test holds the two lines equal).
    Ok(axum::Json(json!({
        "public_key": format!("{kind} {blob} salsa-user-ca"),
        "fingerprint": fingerprint,
    }))
    .into_response())
}

/// An OpenSSH public key's SHA-256 fingerprint, as `ssh-keygen -lf` prints it, from its Base64
/// blob (a public key line's second field): `SHA256:` and the digest's unpadded Base64.
fn sha256_fingerprint(blob: &str) -> Option<String> {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    use sha2::Digest as _;
    let bytes = STANDARD.decode(blob).ok()?;
    Some(format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(sha2::Sha256::digest(&bytes))
    ))
}

// ---------------------------------------------------------------------------------------------
// Targets

/// `AdminTarget`: `{settings, source, principal, updated_at, etag, client, group}`; `client` is a
/// client target's enrolment, and null for any other target; `group` its
/// folder, or null.
pub(crate) fn admin_target(
    state: &AppState,
    a: &AdminEntry,
    client: Option<&ClientState>,
) -> Value {
    let settings = settings::document(&a.entry);
    let etag = settings::etag(&settings);
    let t = &a.entry.target;
    // A Proxmox console's terminal has no SSH user, and so no principal.
    let principal = (t.kind == TargetKind::Ssh && !t.ssh.user.is_empty())
        .then(|| salsa_ipc::keys::principal(&t.name, &t.ssh.user));
    json!({
        "settings": settings,
        "source": a.entry.source.as_str(),
        "principal": principal,
        "updated_at": rfc3339(a.updated_at),
        "etag": etag,
        "client": client_of(state, &t.name, client),
        "group": a.entry.group,
    })
}

/// `ClientStatus`: the computer enrolled, whether its client's link is open,
/// and the end of a code not yet used; the key that enrolled it and whether it waits for an admin;
/// null for a target that isn't a client's. Its link is open
/// on this node, or on another that is up, as the store says.
fn client_of(state: &AppState, name: &str, client: Option<&ClientState>) -> Value {
    let Some(c) = client else {
        return Value::Null;
    };
    let enrolled = c.enrolled.as_ref();
    let linked = state.salsa_clients.connected(name)
        || c.linked
            .as_deref()
            .is_some_and(|node| node != state.identity.name);
    json!({
        "hostname": enrolled.map(|(hostname, _)| hostname),
        "enrolled_at": enrolled.map(|(_, at)| rfc3339(*at)),
        "connected": enrolled.is_some() && linked,
        "code_expires_at": c.code_expires_at.map(rfc3339),
        "key": c.key,
        "waiting": c.waiting,
        "version": c.build.as_ref().map(|(version, _)| version),
        "build": c.build.as_ref().map(|(_, build)| build),
    })
}

/// The admin entry `name` with its client's state, if it is a client target.
fn with_client(
    s: &salsa_control::store::Store,
    a: Option<AdminEntry>,
    now: i64,
) -> anyhow::Result<Option<(AdminEntry, Option<ClientState>)>> {
    let Some(a) = a else { return Ok(None) };
    let client = if a.entry.target.enrolled_client() {
        s.client_state(&a.entry.target.name, now)?
    } else {
        None
    };
    Ok(Some((a, client)))
}

/// `GET /admin/targets`: every target but agents' sandbox targets, by name, filtered and paged.
async fn target_list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let query = app_api::list_query(uri, "admin_target_list")?;
    let now = salsa_control::store::now();
    let asked = query.clone();
    let (rows, clients) = state
        .db
        .run(move |s| {
            let rows = s.admin_targets_page(&asked.store_query())?;
            // The client states of the page's client targets alone.
            let names: Vec<String> = rows
                .iter()
                .filter(|a| a.entry.target.enrolled_client())
                .map(|a| a.entry.target.name.clone())
                .collect();
            Ok((rows, s.client_states_of(&names, now)?))
        })
        .await
        .map_err(ApiError::store_failed)?;
    let matching: Vec<(String, AdminEntry)> = rows
        .into_iter()
        .map(|a| (a.entry.target.name.clone(), a))
        .collect();
    // The store read the page after the cursor and one row more.
    let answer = app_api::page(
        matching,
        None,
        query.limit,
        |last| query.cursor(last),
        |name, a| admin_target(state, &a, clients.get(&name)),
    );
    Ok(axum::Json(answer).into_response())
}

/// `GET /admin/targets/{name}`.
async fn target_get(state: &AppState, raw: &str, uri: &Uri) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "target")?;
    no_query(uri, "admin_target_get")?;
    let lookup = name.clone();
    let now = salsa_control::store::now();
    let (found, client) = state
        .db
        .run(move |s| with_client(s, s.admin_target(&lookup)?, now))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| ApiError::new(Code::NotFound, format!("no target {name}")))?;
    Ok(tagged(
        StatusCode::OK,
        admin_target(state, &found, client.as_ref()),
    ))
}

/// A target's refusal, as problem details.
fn refused(name: &str, refusal: AdminRefusal) -> ApiError {
    match refusal {
        AdminRefusal::Exists => ApiError::new(
            Code::Exists,
            format!("a target named {name} exists: send If-Match with its ETag to replace it"),
        ),
        AdminRefusal::NotFound => ApiError::new(Code::NotFound, format!("no target {name}")),
        AdminRefusal::Config => ApiError::new(
            Code::Forbidden,
            format!("{name} comes from --dev's config file: change it there"),
        ),
        AdminRefusal::Stale => ApiError::new(
            Code::Stale,
            format!("{name} changed since its ETag was read: read it again"),
        ),
        AdminRefusal::NoComputer(no) => ApiError::fields(vec![body_error(
            "/address/computer",
            format!("/address/computer: {no}"),
        )]),
        AdminRefusal::FilesVia(FilesViaRefusal::NotSsh(via)) => ApiError::fields(vec![body_error(
            "/files_via",
            format!("/files_via: {}", FilesViaRefusal::NotSsh(via)),
        )]),
        AdminRefusal::FilesVia(used) => ApiError::new(Code::Forbidden, used.to_string()),
        AdminRefusal::Computer => ApiError::new(
            Code::Forbidden,
            format!(
                "{name} is a computer's Salsa client, which knows it by its name: it can't be renamed"
            ),
        ),
        AdminRefusal::Store(e) => ApiError::store_failed(e),
    }
}

/// `PUT /admin/targets/{name}`: creates (201) or replaces (200) the target, by its precondition.
async fn target_put(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_400(
        raw,
        admin_target_name,
        "must match ^[a-z0-9][a-z0-9-]{0,62}$ and not start sbx-, which agents' sandbox targets take",
    )?;
    no_query(uri, "admin_target_put")?;
    let mut doc = json_body(headers, body).await?;
    // Read before the write's own transaction, whose `If-Match` holds for what was read.
    if settings::leaves_files_out(&doc) {
        let lookup = name.clone();
        let held = state.db.run(move |s| s.admin_target(&lookup)).await;
        if let Some(held) = held.map_err(ApiError::store_failed)? {
            settings::keep_files(&mut doc, &held.entry);
        }
    }
    let entry = settings::check(&doc, &name)
        .map_err(|p| ApiError::fields(vec![body_error(&p.pointer, p.message)]))?;
    let precondition = precondition(headers, true)?;
    let now = salsa_control::store::now();
    let (added, written, client) = state
        .db
        .run(move |s| {
            Ok(match s.put_target_if(&entry, &precondition, &actor, now) {
                Ok((added, written)) => {
                    let client = if written.entry.target.enrolled_client() {
                        s.client_state(&written.entry.target.name, now)?
                    } else {
                        None
                    };
                    Ok((added, written, client))
                }
                Err(r) => Err(r),
            })
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| refused(&name, r))?;
    tracing::info!(target = %name, ?added, "admin: target written");
    // A target given an address is no longer its client's.
    if !written.entry.target.enrolled_client() {
        state.salsa_clients.revoke(&name);
    }
    let status = match added {
        salsa_control::inventory::Added::Added => StatusCode::CREATED,
        salsa_control::inventory::Added::Replaced => StatusCode::OK,
    };
    Ok(tagged(
        status,
        admin_target(state, &written, client.as_ref()),
    ))
}

/// `DELETE /admin/targets/{name}`: 204. Sessions open on it here end at once, `target_removed`
/// ([`crate::access::end_removed`]), before a client target's link ends with them; those on
/// other nodes at their access sweep's next pass.
async fn target_delete(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "target")?;
    no_query(uri, "admin_target_delete")?;
    let precondition = precondition(headers, false)?;
    let now = salsa_control::store::now();
    let lookup = name.clone();
    let keys = state.keys.clone();
    // Its secrets are unbound inside the store's
    // transaction, once the precondition holds, so that the target and its secrets go together
    // and a new target of its name gets none of them. The store call runs on a blocking thread,
    // where the keys process's answer is waited for.
    let unbound = state
        .db
        .run(move |s| {
            let unbind = || {
                let handle = tokio::runtime::Handle::current();
                handle
                    .block_on(keys.unbind_target(lookup.clone()))
                    .map_err(|e| anyhow::anyhow!("unbinding its secrets in the vault: {e}"))
            };
            Ok(s.delete_target_if(&lookup, &precondition, &actor, now, unbind))
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| refused(&name, r))?;
    tracing::info!(
        target = %name,
        secrets_unbound = %unbound.unbound.join(","),
        secrets_removed = %unbound.removed.join(","),
        "admin: target deleted"
    );
    // Its sessions are told it was removed, first: a client target's would hear its link's end
    // (`target_closed`) otherwise.
    crate::access::end_removed(state, &name).await;
    // Its client's link and streams end now, not at the link's next check.
    state.salsa_clients.revoke(&name);
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /admin/targets/{name}/rename`: `{"name": NEW}`, the target given that
/// name with what names it ([`salsa_control::Store::rename_target`]). 200, the target
/// by its new name. Its vault secrets are bound to the new name inside the
/// store's transaction, once the checks pass, as a delete unbinds them. Sessions open on it end as
/// a removed target's do (`target_removed`): here at once, on the other nodes at their access
/// sweep's next pass. The next opens by its new name.
async fn target_rename(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "target")?;
    no_query(uri, "admin_target_rename")?;
    let doc = json_body(headers, body).await?;
    let Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"name\"}",
        )]));
    };
    let mut errors = app_api::unknown_members(fields, &["name"], "TargetRename");
    let to = match fields.get("name") {
        Some(Value::String(to)) => match salsa_control::validate::check_name(to)
            .and_then(|()| salsa_control::inventory::check_not_sandbox_name(to))
        {
            Ok(()) if *to == name => {
                errors.push(body_error("/name", "is the target's name already"));
                None
            }
            Ok(()) => Some(to.clone()),
            Err(why) => {
                errors.push(body_error("/name", why));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/name", "must be a string"));
            None
        }
        None => {
            errors.push(body_error("/name", "is required"));
            None
        }
    };
    let (Some(to), true) = (to, errors.is_empty()) else {
        return Err(ApiError::fields(errors));
    };
    let now = salsa_control::store::now();
    let (lookup, new) = (name.clone(), to.clone());
    let keys = state.keys.clone();
    let sealer = state.sealer.clone();
    let (written, client) = state
        .db
        .run(move |s| {
            // Its field templates are sealed for their target's name: sealed again for the new.
            let reseal = |template: &str, sealed: &[u8]| {
                crate::field_templates::reseal(&sealer, &lookup, &new, template, sealed)
            };
            let rebind = || {
                tokio::runtime::Handle::current()
                    .block_on(keys.rename_target(lookup.clone(), new.clone()))
                    .map_err(|e| anyhow::anyhow!("binding its secrets in the vault: {e}"))
            };
            Ok(
                match s.rename_target(&lookup, &new, &actor, now, rebind, reseal) {
                    Ok(written) => {
                        with_client(s, Some(written), now)?.ok_or(AdminRefusal::NotFound)
                    }
                    Err(r) => Err(r),
                },
            )
        })
        .await
        .map_err(ApiError::store_failed)?
        .map_err(|r| match r {
            AdminRefusal::Exists => {
                ApiError::new(Code::Exists, format!("a target named {to} exists"))
            }
            other => refused(&name, other),
        })?;
    tracing::info!(target = %name, to = %to, "admin: target renamed");
    crate::access::end_removed(state, &name).await;
    Ok(tagged(
        StatusCode::OK,
        admin_target(state, &written, client.as_ref()),
    ))
}

/// `POST /admin/targets/{name}/client/code`: a new enrolment code for the
/// client target `name`, replacing its last, with what its computer needs to enrol: the server's
/// URL, its certificate's pin and the client builds it offers. 201; 404 for a target that isn't a
/// client's.
async fn target_client_code(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "target")?;
    no_query(uri, "admin_target_client_code")?;
    let now = salsa_control::store::now();
    let lookup = name.clone();
    let made = state
        .db
        .run(move |s| s.client_code(&lookup, &actor, now))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| {
            ApiError::new(
                Code::NotFound,
                format!(
                    "no client target {name}: a code enrols a vnc target whose address is the \
                     Salsa client"
                ),
            )
        })?;
    tracing::info!(target = %name, "admin: a client enrolment code made");
    let answer = json!({
        "code": made.code.display().as_str(),
        "expires_at": rfc3339(made.expires_at),
        "url": state.public_url(),
        "pin": state.serving_cert.get().map(|served| served.info().sha256),
        "downloads": crate::salsa_client::downloads(&state.config.targets),
    });
    Ok((StatusCode::CREATED, axum::Json(answer)).into_response())
}
