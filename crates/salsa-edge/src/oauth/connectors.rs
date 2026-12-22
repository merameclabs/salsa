//! Connector tokens at the edge, in login mode only:
//! - **after a revoke** ([`revoked`]): the contract's `connector_token_revoke` (`me_agents_api`)
//!   and an admin's revoke (`admin_clients_api`) close its sessions and audit it;
//! - **`/mcp`'s check** of a Bearer token that starts with `salsa_ct_` ([`authenticate`]): its
//!   row read from the store on every request, and the principal `ct-…/for:u-…`.
//!
//! The token appears only in `connector_token_create`'s answer. No log line, audit entry or
//! `Debug` holds it.

use axum::http::{Method, Uri};
use salsa_control::oauth::connector::{self, ConnectorToken};
use salsa_control::{ConnectorPrincipal, Principal, store};

use super::Refusal;
use super::server::Server;
use crate::AppState;
use crate::api::ApiError;

/// After a connector token's row went: its principal's open sessions closed (their jobs keep
/// running), the log line, and the audit entry, as `actor` (the token's user, or an admin).
pub(crate) async fn revoked(
    state: &AppState,
    row: &ConnectorToken,
    actor: &str,
) -> Result<(), ApiError> {
    let sessions = state.agents.close_all(&row.principal()) as u64;
    tracing::info!(
        user = %row.user_id,
        connector = %row.id,
        name = %row.name,
        sessions,
        by = %actor,
        "connector token revoked"
    );
    let audited = row.clone();
    let actor = actor.to_owned();
    if let Err(e) = state
        .db
        .run(move |st| st.audit_connector_token_revoked(&audited, &actor, sessions, store::now()))
        .await
    {
        // The token is revoked and its sessions closed: only the entry is missing.
        tracing::error!(connector = %row.id, error = %format!("{e:#}"), "auditing a revoked connector token failed");
        return Err(ApiError::store_failed(e));
    }
    Ok(())
}

/// Whether a request's one `Authorization` value is a connector token: the scheme `Bearer` in any
/// case, then a token that starts with `salsa_ct_`. Its token.
pub(crate) fn token_of(value: &[u8]) -> Option<&str> {
    // RFC 6750: one or more spaces after the scheme.
    let token = salsa_control::oauth::client_token::bearer(value)?.trim_start_matches(' ');
    token.starts_with(connector::PREFIX).then_some(token)
}

/// `/mcp`'s check of a connector token: its form, its row, its expiry and its
/// audience, the row read now. The principal acts for the row's user, as the token.
pub(crate) async fn authenticate(
    state: &AppState,
    server: &Server,
    token: &str,
    method: &Method,
    uri: &Uri,
) -> Result<Principal, Refusal> {
    let tokens = server.connector_tokens.clone();
    let token = zeroize::Zeroizing::new(token.to_owned());
    let checked = state
        .db
        .run(move |st| tokens.check(st, &token))
        .await
        .map_err(Refusal::Internal)?;
    match checked {
        Ok(row) => Ok(Principal::Connector(Box::new(ConnectorPrincipal::new(row)))),
        Err(refused) => {
            tracing::warn!(
                check = "token",
                reason = refused.reason.as_str(),
                method = %method,
                path = uri.path(),
                connector = refused.id.as_deref().map(tracing::field::display),
                "request refused"
            );
            super::audit_refused(state, "token", refused.reason.as_str(), None);
            Err(Refusal::Connector(refused.reason))
        }
    }
}
