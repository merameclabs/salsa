//! A fetch of what a host presents for its trust, for an admin to check and pin
//! in the target form. The adapter is started as a session's is (`SpawnFetch`), sandboxed before
//! it dials, and its dial socket is bound to the host and port the admin named, which the dialer
//! checks against the destination policy as it does a target's. It answers `Fetched` or
//! `Failed`, once, and exits.
//!
//! - **SSH:** a key exchange offered what a pinned target's session is offered (no certificate
//!   algorithm, so the host presents its key, and the same key a session will check), which ends
//!   in `check_server_key`: the key is kept and refused, so nothing is authenticated.
//! - **RDP:** the X.224 exchange a session starts with, then a TLS handshake whose verifier keeps
//!   the certificate and refuses it ([`crate::rdp::connect::fetch_certificate`]).
//!
//! Nothing is trusted here: the answer is shown to the admin, who chooses to pin it.

use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use russh::client;
use russh::keys::PublicKeyOrCertificate;
use russh::keys::ssh_key::{HashAlg, PublicKey};
use salsa_ipc::{FailCode, FetchKind, FromAdapter, HostIdentity, InheritedIpc};
use sha2::{Digest, Sha256};

use crate::{CONNECT_TIMEOUT, Failure, fail};

/// Fetches, answers, and returns: the adapter then exits.
pub fn run(
    session: &str,
    ipc: InheritedIpc,
    kind: FetchKind,
    host: &str,
    port: u16,
    dial: OwnedFd,
) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("a runtime for the fetch")?;
    let fetched = runtime.block_on(fetch(kind, host, port, dial));
    runtime.shutdown_timeout(std::time::Duration::from_millis(100));
    let answer = match fetched {
        Ok(identity) => {
            tracing::info!(
                session,
                kind = kind.as_str(),
                host,
                port,
                ?identity,
                "fetched"
            );
            FromAdapter::Fetched(identity)
        }
        Err((code, message)) => {
            tracing::info!(session, kind = kind.as_str(), host, port, code = code.as_str(), %message, "fetch failed");
            FromAdapter::Failed { code, message }
        }
    };
    ipc.send(&answer).context("the fetch's answer")?;
    Ok(())
}

async fn fetch(
    kind: FetchKind,
    host: &str,
    port: u16,
    dial: OwnedFd,
) -> Result<HostIdentity, Failure> {
    let tcp = crate::dial(dial).await?;
    let addr = format!("{host}:{port}");
    let within = |what: &'static str| {
        move |_| {
            fail(
                FailCode::TargetUnreachable,
                format!("{addr}: the {what} timed out"),
            )
        }
    };
    match kind {
        FetchKind::Ssh => crate::pause::timeout(CONNECT_TIMEOUT, ssh_key(tcp, host, port))
            .await
            .map_err(within("SSH key exchange"))?,
        FetchKind::Rdp => {
            let client = tcp
                .local_addr()
                .map_err(|e| fail(FailCode::Internal, format!("the socket's address: {e}")))?;
            let der = crate::pause::timeout(
                CONNECT_TIMEOUT,
                crate::rdp::connect::fetch_certificate(tcp, client, host, port),
            )
            .await
            .map_err(within("RDP TLS handshake"))??;
            certificate(&der)
        }
    }
}

/// Keeps the host's key, and refuses it: the key exchange ends there.
struct Keep(Arc<Mutex<Option<PublicKey>>>);

impl client::Handler for Keep {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key().clone();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
        Ok(false)
    }
}

/// The SSH host's key, from a key exchange offered what a pinned target's session is offered.
pub async fn ssh_key<S>(stream: S, host: &str, port: u16) -> Result<HostIdentity, Failure>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let config = Arc::new(client::Config {
        nodelay: true,
        // As a pinned target's session (`hostkey::Trust::Pin`): no certificate algorithm.
        preferred: russh::Preferred {
            host_key_certificates: std::borrow::Cow::Borrowed(&[]),
            ..russh::Preferred::default()
        },
        ..client::Config::default()
    });
    let kept = Arc::new(Mutex::new(None));
    let exchanged = client::connect_stream(config, stream, Keep(kept.clone())).await;
    let key = kept.lock().unwrap_or_else(|e| e.into_inner()).take();
    match (key, exchanged) {
        (Some(key), _) => Ok(HostIdentity::SshKey {
            algorithm: key.algorithm().as_str().to_owned(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        }),
        (None, Err(e)) => Err(fail(
            FailCode::TargetUnreachable,
            format!("{host}:{port}: SSH handshake: {e}"),
        )),
        (None, Ok(_)) => Err(fail(
            FailCode::Internal,
            format!("{host}:{port}: the key exchange ended with no host key"),
        )),
    }
}

/// What an RDP host's certificate says, for the admin to check: its SHA-256 (the pin), subject,
/// issuer and validity.
pub fn certificate(der: &[u8]) -> Result<HostIdentity, Failure> {
    use x509_cert::der::Decode as _;
    let sha256 = salsa_ipc::hex(&<[u8; 32]>::from(Sha256::digest(der)));
    let cert = x509_cert::Certificate::from_der(der).map_err(|e| {
        fail(
            FailCode::TargetProtocol,
            format!("the RDP server's certificate (SHA-256 {sha256}) doesn't parse: {e}"),
        )
    })?;
    let tbs = cert.tbs_certificate();
    let time = |t: &x509_cert::time::Time| {
        let secs = i64::try_from(t.to_unix_duration().as_secs()).unwrap_or(i64::MAX);
        salsa_ipc::time::rfc3339(secs)
    };
    Ok(HostIdentity::RdpCertificate {
        sha256,
        subject: tbs.subject().to_string(),
        issuer: tbs.issuer().to_string(),
        not_before: time(&tbs.validity().not_before),
        not_after: time(&tbs.validity().not_after),
    })
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
