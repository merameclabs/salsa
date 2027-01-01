//! `admin_host_fetch` (`POST /api/v1/admin/host-fetch`), what a host presents for
//! its trust, fetched for an admin to check and pin in the target form: an SSH host's key, or an
//! RDP host's certificate. Nothing is stored and nothing is trusted: the admin chooses to pin
//! what they see, and the target's save checks it as any pin.
//!
//! - **How:** the supervisor starts an adapter as for a session (`SpawnFetch`), whose dial
//!   socket is bound to the host and port in the request. The dialer checks the address against
//!   the destination policy, as a target's ([`crate::dialer`]), and the adapter's sandboxed code
//!   does the key exchange or the TLS handshake (`salsa_adapter::fetch`), answers once and exits.
//! - **Audited:** `target.fetched`, as the caller, with `HOST:PORT` as its subject, before the
//!   adapter is asked for.
//! - **Errors:** the destination policy's refusal is 403 `target_denied`; a host that doesn't
//!   answer, or answers with something else than SSH or RDP with NLA, 503 `target_unavailable`
//!   (retryable), with what went wrong in the message.

use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::audit::Event;
use salsa_ipc::{FailCode, FetchKind, FromAdapter, HostIdentity, IpcHello, IpcSocket, ToAdapter};
use serde_json::{Map, Value, json};
use tokio::io::BufReader;
use tokio::net::unix::pipe;
use tracing::Instrument;

use crate::AppState;
use crate::admin_api::json_body;
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{body_error, no_query, unknown_members};
use crate::supervisor::Supervisor;

/// How long a fetch may take once its adapter runs: the adapter's own dial and handshake
/// deadlines (10 s each) are within it.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(25);
/// How long the adapter may take to exit once it has answered, before it is killed.
const EXIT_GRACE: Duration = Duration::from_secs(3);

/// `HostFetchRequest`'s members.
const MEMBERS: [&str; 3] = ["kind", "host", "port"];

/// `HostFetchRequest`, checked: every member's problem at once.
fn request(doc: &Value) -> Result<(FetchKind, String, u16), Vec<FieldError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![body_error("", "must be a HostFetchRequest object")]);
    };
    let mut errors = unknown_members(fields, &MEMBERS, "HostFetchRequest");
    let kind = match fields.get("kind").and_then(Value::as_str) {
        Some("ssh") => Some(FetchKind::Ssh),
        Some("rdp") => Some(FetchKind::Rdp),
        _ => {
            errors.push(body_error("/kind", "must be \"ssh\" or \"rdp\""));
            None
        }
    };
    let host = host_of(fields, &mut errors);
    let port = match fields.get("port").and_then(Value::as_i64) {
        Some(port) => match salsa_control::validate::check_port("port", port) {
            Ok(port) => Some(port),
            Err(e) => {
                errors.push(body_error("/port", e));
                None
            }
        },
        None => {
            errors.push(body_error("/port", "must be an integer from 1 to 65535"));
            None
        }
    };
    match (kind, host, port) {
        (Some(kind), Some(host), Some(port)) if errors.is_empty() => Ok((kind, host, port)),
        _ => Err(errors),
    }
}

/// `host`: 1–253 bytes with no whitespace or control character, as a target's host is dialed.
fn host_of(fields: &Map<String, Value>, errors: &mut Vec<FieldError>) -> Option<String> {
    match fields.get("host").and_then(Value::as_str) {
        Some(h)
            if !h.is_empty()
                && h.len() <= 253
                && !h.chars().any(|c| c.is_whitespace() || c.is_control()) =>
        {
            Some(h.to_owned())
        }
        _ => {
            errors.push(body_error(
                "/host",
                "must be a host name or an IP address of 1–253 bytes, with no space",
            ));
            None
        }
    }
}

/// `HostIdentity`, as answered.
fn answer(kind: FetchKind, host: &str, port: u16, identity: HostIdentity) -> Value {
    let (ssh, rdp) = match identity {
        HostIdentity::SshKey {
            algorithm,
            fingerprint,
        } => (
            json!({"algorithm": algorithm, "fingerprint": fingerprint}),
            Value::Null,
        ),
        HostIdentity::RdpCertificate {
            sha256,
            subject,
            issuer,
            not_before,
            not_after,
        } => (
            Value::Null,
            json!({
                "sha256": sha256,
                "subject": subject,
                "issuer": issuer,
                "not_before": not_before,
                "not_after": not_after,
            }),
        ),
    };
    json!({"kind": kind.as_str(), "host": host, "port": port, "ssh": ssh, "rdp": rdp})
}

/// The fetch's failure as the API's error.
fn failed(code: FailCode, message: String) -> ApiError {
    match code {
        FailCode::TargetDenied => ApiError::new(Code::TargetDenied, message),
        FailCode::Internal => ApiError::new(Code::Internal, message),
        _ => ApiError::new(Code::TargetUnavailable, message),
    }
}

/// `POST /admin/host-fetch`: 200 with `HostIdentity`.
pub(crate) async fn fetch(
    state: &AppState,
    actor: String,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "admin_host_fetch")?;
    let doc = json_body(headers, body).await?;
    let (kind, host, port) = request(&doc).map_err(ApiError::fields)?;
    let event = Event::TargetFetched {
        kind: kind.as_str().to_owned(),
        host: host.clone(),
        port,
    };
    let subject = format!("{host}:{port}");
    let now = salsa_control::store::now();
    state
        .db
        .run(move |s| s.audit_append(&actor, &subject, &event, now).map(|_| ()))
        .await
        .map_err(ApiError::store_failed)?;
    let identity = run(&state.supervisor, kind, &host, port)
        .await
        .map_err(|(code, message)| failed(code, message))?;
    tracing::info!(kind = kind.as_str(), %host, port, "admin: host fetched");
    Ok(axum::Json(answer(kind, &host, port, identity)).into_response())
}

/// Starts the fetch's adapter, asks it, and waits for its answer within [`FETCH_TIMEOUT`]. The
/// adapter is killed if it hasn't exited [`EXIT_GRACE`] after. A failure is the adapter's, with
/// its code; no answer in time is `target_unreachable`. Test connection's too, for an rdp target
/// whose person types their account (`crate::target_test`).
pub(crate) async fn run(
    supervisor: &Supervisor,
    kind: FetchKind,
    host: &str,
    port: u16,
) -> Result<HostIdentity, (FailCode, String)> {
    let internal = |what: &str, e: String| (FailCode::Internal, format!("{what}: {e}"));
    let id = crate::session::session_id();
    let span = tracing::info_span!("session", session = %id);
    let spawned = supervisor
        .spawn_fetch(&id, host, port)
        .await
        .map_err(|e| internal("starting the fetch's adapter", e))?;
    let mut exited = spawned.exited;
    {
        let supervisor = supervisor.clone();
        let id = id.clone();
        // Whatever the answer, the adapter ends: on its own, or killed.
        tokio::spawn(
            async move {
                let answered = tokio::time::sleep(FETCH_TIMEOUT + EXIT_GRACE);
                tokio::select! {
                    _ = &mut exited => return,
                    () = answered => {}
                }
                tracing::warn!("the fetch's adapter didn't exit; killing it");
                supervisor.kill(&id);
                let _ = exited.await;
            }
            .instrument(span.clone()),
        );
    }
    match pipe::Receiver::from_owned_fd(spawned.stderr) {
        Ok(stderr) => {
            tokio::spawn(
                crate::session::forward_stderr(BufReader::new(stderr)).instrument(span.clone()),
            );
        }
        Err(e) => tracing::warn!(session = %id, "the fetch's stderr: {e}"),
    }
    let ipc = IpcSocket::from_owned(spawned.ipc)
        .map_err(|e| internal("the fetch's IPC socket", e.to_string()))?;
    let open = ToAdapter::Fetch {
        kind,
        host: host.to_owned(),
        port,
    };
    let asked = tokio::time::timeout(FETCH_TIMEOUT, async {
        let hello = IpcHello {
            ipc_version: salsa_ipc::IPC_VERSION,
        };
        ipc.send(&hello).await?;
        ipc.send(&open).await?;
        ipc.recv_hello(salsa_ipc::IPC_VERSION).await?;
        loop {
            match ipc.recv::<FromAdapter>().await? {
                Some(FromAdapter::Fetched(identity)) => {
                    return Ok::<_, salsa_ipc::IpcError>(Ok(identity));
                }
                Some(FromAdapter::Failed { code, message }) => return Ok(Err((code, message))),
                Some(other) => tracing::warn!(session = %id, "ignoring {other:?} from a fetch"),
                None => {
                    return Ok(Err((
                        FailCode::Internal,
                        "the fetch's adapter ended with no answer".into(),
                    )));
                }
            }
        }
    })
    .instrument(span)
    .await;
    match asked {
        Ok(Ok(Ok(identity))) => Ok(identity),
        Ok(Ok(Err(failure))) => Err(failure),
        Ok(Err(e)) => {
            supervisor.kill(&id);
            Err(internal("the fetch's IPC", e.to_string()))
        }
        Err(_) => {
            supervisor.kill(&id);
            Err((
                FailCode::TargetUnreachable,
                format!(
                    "{host}:{port} didn't answer within {} s",
                    FETCH_TIMEOUT.as_secs()
                ),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_fetch_request_is_checked() {
        let ok = json!({"kind": "ssh", "host": "db.example", "port": 22});
        assert_eq!(
            request(&ok).unwrap(),
            (FetchKind::Ssh, "db.example".into(), 22)
        );
        let rdp = json!({"kind": "rdp", "host": "10.0.0.5", "port": 3389});
        assert_eq!(request(&rdp).unwrap().0, FetchKind::Rdp);
        let bad = json!({"kind": "vnc", "host": "a b", "port": 0, "extra": 1});
        let pointers: Vec<String> = request(&bad)
            .unwrap_err()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(pointers, ["/extra", "/kind", "/host", "/port"]);
        let missing: Vec<String> = request(&json!({}))
            .unwrap_err()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(missing, ["/kind", "/host", "/port"]);
        assert_eq!(request(&json!([])).unwrap_err()[0].name, "");
        let long = "a".repeat(254);
        assert!(request(&json!({"kind": "ssh", "host": long, "port": 22})).is_err());
    }

    #[test]
    fn host_identity_answers() {
        let ssh = HostIdentity::SshKey {
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:abc".into(),
        };
        assert_eq!(
            answer(FetchKind::Ssh, "h", 22, ssh),
            json!({"kind": "ssh", "host": "h", "port": 22, "rdp": null,
                   "ssh": {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:abc"}})
        );
        let rdp = HostIdentity::RdpCertificate {
            sha256: "ab".into(),
            subject: "CN=win".into(),
            issuer: "CN=ca".into(),
            not_before: "2026-01-01T00:00:00Z".into(),
            not_after: "2027-01-01T00:00:00Z".into(),
        };
        assert_eq!(
            answer(FetchKind::Rdp, "w", 3389, rdp),
            json!({"kind": "rdp", "host": "w", "port": 3389, "ssh": null,
                   "rdp": {"sha256": "ab", "subject": "CN=win", "issuer": "CN=ca",
                           "not_before": "2026-01-01T00:00:00Z",
                           "not_after": "2027-01-01T00:00:00Z"}})
        );
        let denied = failed(FailCode::TargetDenied, "no".into());
        assert_eq!(denied.code, Code::TargetDenied);
        assert_eq!(
            failed(FailCode::TargetProtocol, "x".into()).code,
            Code::TargetUnavailable
        );
    }
}
