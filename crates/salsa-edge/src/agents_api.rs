//! A person's agents: which agents act
//! for a principal, and their live sessions as a page lists them. The contract's operations serve
//! them (`me_agents_api`'s kill switch and lease, `me_approvals_api`'s `agent_session_list`); the
//! old page's `/api/agents…` routes went with the old page.
//!
//! - **The caller's agents:** in `--dev`, `dev`; in login mode, the apps the user granted (newest
//!   first), then their live connector tokens (newest first); then the runs Salsa started for
//!   them that are going. Any other id is someone else's, as if it didn't exist.

use std::sync::Arc;

use salsa_control::Principal;
use salsa_control::store::{now, rfc3339};
use serde_json::{Value, json};

use crate::AppState;
use crate::agent::Agent;
use crate::api::{ApiError, Code};

/// One of the caller's agents: its id and name.
pub(crate) struct Mine {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// Whether any page shows the sessions `agent` owns, as [`mine`] lists them: `--dev`'s page
/// its dev agent's, and a user's page those of their apps and connector tokens. A service
/// principal acts for no user, so no person's own page lists its sessions: an admin watches and
/// leases them from the live sessions (watching in depth), but no one is told of a pause, so what
/// only a page can end, such as the live view's pause, isn't started for them.
pub(crate) fn has_page(agent: &Principal) -> bool {
    matches!(
        agent,
        Principal::Dev | Principal::Client(_) | Principal::Connector(_) | Principal::Run(_)
    )
}

/// The agents that act for `principal`, in the API's order.
pub(crate) async fn mine(state: &AppState, principal: &Principal) -> Result<Vec<Mine>, ApiError> {
    // Agents in the app: the runs Salsa started for the person, which they watch, lease and kill as their
    // other agents, while they are going. A run that ended has no session and makes no call:
    // it is in their runs (`run_list`), and not among the agents they have.
    let runs = state
        .runs
        .of(principal.id())
        .into_iter()
        .filter(|r| !r.state().ended())
        .map(|r| run_agent(&r.id, principal.id()))
        .collect();
    mine_with(state, principal, runs).await
}

/// The agent of the run `run`, which `owner` started: as [`mine`] lists it.
pub(crate) fn run_agent(run: &str, owner: &str) -> Mine {
    Mine {
        id: Principal::Run(Box::new(salsa_control::RunPrincipal::new(run, owner, &[])))
            .id()
            .to_owned(),
        name: format!("Agent run {run}"),
    }
}

/// The agents that act for `principal`, in the API's order, `runs` the agents of their runs going
/// (on this node, or on any).
pub(crate) async fn mine_with(
    state: &AppState,
    principal: &Principal,
    runs: Vec<Mine>,
) -> Result<Vec<Mine>, ApiError> {
    let user = match principal {
        Principal::Dev => {
            let mut mine = vec![Mine {
                id: "dev".into(),
                name: "dev".into(),
            }];
            mine.extend(runs);
            return Ok(mine);
        }
        Principal::User(user) => user.clone(),
        _ => return Ok(Vec::new()),
    };
    let (grants, tokens) = state
        .db
        .run(move |s| Ok((s.user_grants(&user)?, s.connector_tokens(&user, now())?)))
        .await
        .map_err(|e| {
            ApiError::store_or(&e, || {
                tracing::error!(error = %format!("{e:#}"), "reading the user's agents failed");
                ApiError::new(Code::Internal, "reading your agents failed")
            })
        })?;
    let apps = grants.into_iter().map(|g| Mine {
        id: g.principal(),
        name: g.name,
    });
    let connectors = tokens.into_iter().map(|t| Mine {
        id: t.principal(),
        name: t.name,
    });
    Ok(apps.chain(connectors).chain(runs).collect())
}

// ---------------------------------------------------------------------------------------------
// Live sessions and the input lease

/// The open agent session with `handle`, if `principal` may watch and lease it
/// (watching in depth): one of `principal`'s agents owns it, or `principal` is an admin, who
/// watches any agent's, a service principal's included. Another's is as if it didn't exist.
pub(crate) async fn watchable(
    state: &AppState,
    principal: &Principal,
    handle: &str,
) -> Result<Option<Watchable>, ApiError> {
    let Some(agent) = state.agents.by_handle(handle) else {
        return Ok(None);
    };
    let admin = if mine(state, principal)
        .await?
        .iter()
        .any(|m| m.id == agent.principal)
    {
        false
    } else if crate::admin_api::is_admin(state, principal).await? {
        true
    } else {
        return Ok(None);
    };
    Ok(Some(Watchable { agent, admin }))
}

/// An agent session a principal may watch and lease ([`watchable`]).
pub(crate) struct Watchable {
    pub(crate) agent: Arc<Agent>,
    /// Whether the caller has it as an admin only: the agent doesn't act for them.
    pub(crate) admin: bool,
}

/// SESSION: exactly `{"handle", "agent", "agent_name", "target", "kind", "created", "lease",
/// "watch", "jobs", "request", "suspended", "suspended_reason"}`: its [`card`], with the agent's id
/// and name.
pub(crate) fn session(agent: &Agent, mine: &Mine) -> Value {
    named(card(agent), mine)
}

/// A session's card, as its node keeps it in the store, with the agent's id and name: SESSION,
/// its members in SESSION's order.
pub(crate) fn named(card: Value, mine: &Mine) -> Value {
    let Value::Object(card) = card else {
        return card;
    };
    let mut named = serde_json::Map::with_capacity(card.len() + 2);
    named.insert(
        "handle".into(),
        card.get("handle").cloned().unwrap_or(Value::Null),
    );
    named.insert("agent".into(), Value::from(mine.id.as_str()));
    named.insert("agent_name".into(), Value::from(mine.name.as_str()));
    named.extend(card.into_iter().filter(|(key, _)| key != "handle"));
    Value::Object(named)
}

/// What a person's list shows of a session, less the agent's id and name, which a list reads
/// where it lists it: what its node keeps in the store as it changes, for every node's lists.
pub(crate) fn card(agent: &Agent) -> Value {
    let desktop = agent.is_desktop();
    let jobs: Vec<Value> = if desktop {
        Vec::new()
    } else {
        // Those whose shells still run: one that ended has nothing to watch.
        agent
            .tty_jobs()
            .into_iter()
            .filter(|j| !j.ended)
            .map(|j| {
                json!({
                    "job": j.job,
                    "command": j.command,
                    "cols": j.cols,
                    "rows": j.rows,
                    "created": rfc3339(j.created),
                    "watch": format!("{}/{}", agent.handle, j.job),
                })
            })
            .collect()
    };
    let suspended = agent.suspended_reason();
    json!({
        "handle": agent.handle,
        "target": agent.target,
        "kind": agent.kind,
        "created": rfc3339(agent.created),
        "lease": agent.lease.view().json(),
        "watch": desktop.then(|| agent.handle.clone()),
        "jobs": jobs,
        // The open request for a person.
        "request": agent.lease.open_request().map(|r| r.json()),
        // Idle, its adapter stopped: a Watch, a Join or the agent's next
        // call reconnects it first.
        "suspended": suspended.is_some(),
        // Why: `idle`, or `lost`, its connection to the target closed.
        "suspended_reason": suspended,
    })
}

/// The longest `viewer` of a `take_over`, in bytes.
pub(crate) const MAX_VIEWER: usize = 128;
