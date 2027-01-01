//! The control plane: a library in the edge process over the store, one SQLite file in the
//! state directory or a Postgres database ([`store`]). It holds the target inventory, users,
//! role grants, login sessions and passkeys, the OIDC client ([`oidc`]), and the passkeys'
//! relying party ([`passkey`]). It mints and checks SWP tickets ([`ticket`]). It holds service
//! principals ([`principals`]), and checks their assertions, DPoP proofs and access tokens
//! ([`oauth`]). It keeps the hash-chained audit log ([`audit`]), and the kill
//! log ([`kills`]).
//!
//! Its users:
//! - the edge: inventory reads and dev provisioning in both modes; sign-in, sessions and
//!   authorization in login mode;
//! - the CLIs: `salsa target`, `salsa user` and `salsa principal`, and the agent CLIs' client
//!   side of OAuth ([`oauth::client`]);
//! - the dialer: read-only target reads.
//!
//! The supervisor and the adapters never depend on it (the gate's `control.deps`).

pub mod agent_limits;
pub mod approvals;
pub mod audit;
pub mod chats;
pub mod client_keys;
pub mod client_updates;
pub mod db;
pub mod embed_events;
pub mod field_templates;
pub mod first_run;
pub mod groups;
pub mod guacamole;
pub mod instance;
pub mod inventory;
pub mod invitations;
pub mod jobs;
pub mod keyring;
pub mod kills;
pub mod leases;
pub mod mail;
pub mod needs;
pub mod nodes;
pub mod oauth;
pub mod oidc;
pub mod passkey;
pub mod pending;
pub mod people;
pub mod policy;
pub mod preferences;
pub mod principals;
pub mod providers;
pub mod push;
pub mod rdp_login;
pub mod rdp_readiness;
pub mod rdp_session_hosts;
pub mod recordings;
mod replay;
pub mod runs;
pub mod salsa_client;
pub mod sessions;
pub mod settings;
pub mod shared;
pub mod skills;
pub mod speech;
pub mod store;
pub mod teams;
pub mod ticket;
pub mod trust;
pub mod users;
pub mod validate;

pub use store::Store;

/// Who a request or an SWP connection acts for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Principal {
    /// `--dev`'s browser: no sign-in, every target.
    Dev,
    /// A signed-in user, by id.
    User(String),
    /// A service principal, by id (`sp-…`): an agent with a DPoP-bound access token.
    Service(String),
    /// A hosted MCP client acting for a user, with a client token.
    Client(Box<ClientPrincipal>),
    /// A connector token acting for its user.
    Connector(Box<ConnectorPrincipal>),
    /// An agent run Salsa started for its user (Agents in the app): its runner's calls.
    Run(Box<RunPrincipal>),
}

impl Principal {
    /// The id a session records as its owner: the user's or the service principal's, a hosted
    /// client's composite `mc-…/for:u-…`, a connector token's `ct-…/for:u-…`, or `dev`.
    pub fn id(&self) -> &str {
        match self {
            Self::Dev => "dev",
            Self::User(id) | Self::Service(id) => id,
            Self::Client(client) => &client.id,
            Self::Connector(connector) => &connector.id,
            Self::Run(run) => &run.id,
        }
    }

    /// Whether it acts for a user as a hosted actor: a hosted client or a connector token. These
    /// may not send `sudo_secret_ref`.
    pub fn hosted(&self) -> bool {
        matches!(self, Self::Client(_) | Self::Connector(_) | Self::Run(_))
    }

    /// The targets its grant or token narrows it to: `None` for no limit
    /// beyond its roles'.
    pub fn target_limit(&self) -> Option<&[String]> {
        match self {
            Self::Client(client) => client.targets.as_deref(),
            Self::Connector(connector) => Some(&connector.targets),
            Self::Run(run) => Some(&run.targets),
            Self::Dev | Self::User(_) | Self::Service(_) => None,
        }
    }

    /// Whether it may call `tool`: a connector token only its tools, and `session_open` and
    /// `session_close`; everyone else every tool.
    pub fn may_call(&self, tool: &str) -> bool {
        match self {
            Self::Connector(connector) => {
                oauth::connector::ALWAYS.contains(&tool)
                    || connector.tools.iter().any(|t| t == tool)
            }
            _ => true,
        }
    }
}

/// A hosted MCP client acting for a user: the subject is the user, the
/// actor the client, taken only from its token's `act`. Its rights are the user's, read on every
/// request, narrowed to its grant's targets, less the cap on
/// `sudo_secret_ref`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientPrincipal {
    /// `mc-…/for:u-…`.
    id: String,
    /// The user's, the client's and the grant's ids, the actor's `client_id` (a URL or a name),
    /// and the assurance.
    pub subject: oauth::client_token::Subject,
    /// The grant's targets, read with it: `None` for every target the user may use.
    pub targets: Option<Vec<String>>,
}

impl ClientPrincipal {
    pub fn new(subject: oauth::client_token::Subject, targets: Option<Vec<String>>) -> Self {
        Self {
            id: oauth::clients::composite(&subject.client, &subject.user),
            subject,
            targets,
        }
    }
}

/// A connector token acting for its user: the subject is the user and the
/// actor the token, both taken only from its row. Its rights are the user's targets, read on
/// every request, narrowed to its targets, and only its tools, less the cap on
/// `sudo_secret_ref`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConnectorPrincipal {
    /// `ct-…/for:u-…`.
    id: String,
    /// The user's `u-…` id.
    pub user: String,
    /// The token's `ct-…` id.
    pub token: String,
    /// The token's name.
    pub name: String,
    /// In the tools' order.
    pub tools: Vec<String>,
    /// Sorted.
    pub targets: Vec<String>,
}

impl ConnectorPrincipal {
    pub fn new(row: oauth::connector::ConnectorToken) -> Self {
        Self {
            id: row.principal(),
            user: row.user_id,
            token: row.id,
            name: row.name,
            tools: row.tools,
            targets: row.targets,
        }
    }
}

/// An agent run Salsa started for a user (Agents in the app): the subject is the user (`u-…`, or `dev` in
/// `--dev`), the actor the run (`ru-…`), both taken from the run the edge made, never from a
/// request. Its rights are its user's on the run's targets (one or more),
/// every tool of the agent surface, less the cap on `sudo_secret_ref`; its confirmations are its
/// user's.
///
/// An embedder's backend (the embed kit) starts runs as its service principal: the subject is
/// then the principal (`sp-…`), whose roles the run has, and who decides its confirmations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunPrincipal {
    /// `ru-…/for:u-…`, `ru-…/for:sp-…` (an embedder's run), or `ru-…/for:dev`.
    id: String,
    /// The run's `ru-…` id.
    pub run: String,
    /// The user's `u-…` id, a service principal's `sp-…`, or `dev`.
    pub user: String,
    /// The targets the run works on: at least one, its first the one it was started on.
    pub targets: Vec<String>,
}

impl RunPrincipal {
    pub fn new(run: &str, user: &str, targets: &[String]) -> Self {
        Self {
            id: format!("{run}/for:{user}"),
            run: run.to_owned(),
            user: user.to_owned(),
            targets: targets.to_vec(),
        }
    }

    /// Whether the run's subject is a service principal (an embedder's backend), not a person.
    pub fn for_service(&self) -> bool {
        is_id(&self.user, "sp-")
    }
}

/// `prefix` + 24 lowercase hex: a user's id (`u-`) or a service principal's (`sp-`).
pub fn is_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|hex| {
        hex.len() == 24 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}
