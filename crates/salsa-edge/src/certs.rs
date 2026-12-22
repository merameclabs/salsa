//! Issuing a session's certificates. Each session's adapter makes a key and
//! asks the edge to certify it, at first and to renew. The edge asks the keys process for a
//! certificate from the session's facts, never from the adapter's: its target and user as they
//! were when it opened, its kind, and a key ID naming its principal and its id.
//!
//! - **One key per session:** the first request fixes the key; a request for another is refused.
//! - **`renew_at`** is a third of the certificate's life after it was signed
//!   ([`salsa_ipc::keys::renew_at`]).
//! - **Logs:** `ssh certificate issued` (info) and `ssh certificate refused` (warn).
//!
//! The edge never holds a private key: requests carry the session key's public half.

use base64::Engine;
use salsa_ipc::ToAdapter;
use salsa_ipc::keys::{CertKind, UserCertRequest};
use sha2::Digest;

use crate::keys::Keys;

/// What a session's certificates are for, fixed when it opens.
#[derive(Debug, Clone)]
pub(crate) struct CertPlan {
    pub(crate) keys: Keys,
    /// The target's name: the principal is `TARGET/USER`.
    pub(crate) target: String,
    /// The owner of the target as the edge read it ([`Target::owner`]): a sandbox target's, or
    /// empty. The dialer dials the target only while its row has this owner.
    ///
    /// [`Target::owner`]: salsa_control::inventory::Target::owner
    pub(crate) target_owner: String,
    /// The target's SSH user.
    pub(crate) user: String,
    pub(crate) kind: CertKind,
    /// The id of the session's principal (`Principal::id`): `dev`, `u-…` or `sp-…`.
    pub(crate) principal: String,
    /// `[ssh] cert_ttl_s`.
    pub(crate) ttl_s: u32,
}

/// One session's certificate requests.
#[derive(Debug)]
pub(crate) struct Issuer {
    plan: CertPlan,
    session: String,
    /// The session key, from its first request.
    key: Option<String>,
    /// Whether a certificate has been issued: later ones are renewals.
    issued: bool,
}

impl Issuer {
    pub(crate) fn new(plan: CertPlan, session: &str) -> Self {
        Self {
            plan,
            session: session.to_owned(),
            key: None,
            issued: false,
        }
    }

    /// The request to the keys process for `public_key`.
    fn request(&self, public_key: &str) -> UserCertRequest {
        UserCertRequest {
            public_key: public_key.to_owned(),
            target: self.plan.target.clone(),
            user: self.plan.user.clone(),
            kind: self.plan.kind,
            key_id: salsa_ipc::keys::key_id(self.plan.kind, &self.plan.principal, &self.session),
            valid_for_s: self.plan.ttl_s,
        }
    }

    /// The answer to the adapter's `CertificateRequest { public_key }`.
    pub(crate) async fn answer(&mut self, public_key: String) -> ToAdapter {
        match &self.key {
            Some(first) if *first != public_key => {
                let message = "a session's certificates are for its first key";
                tracing::warn!(
                    session = %self.session,
                    reason = "key",
                    message,
                    "ssh certificate refused"
                );
                return ToAdapter::CertificateRefused {
                    message: message.into(),
                };
            }
            Some(_) => {}
            None => self.key = Some(public_key.clone()),
        }
        let request = self.request(&public_key);
        match self.plan.keys.sign(request.clone()).await {
            Ok(signed) => {
                let renew_at = salsa_ipc::keys::renew_at(signed.valid_after, signed.valid_before);
                tracing::info!(
                    session = %self.session,
                    target = %request.target,
                    kind = request.kind.as_str(),
                    key_id = %request.key_id,
                    principal = %salsa_ipc::keys::principal(&request.target, &request.user),
                    serial = signed.serial,
                    key = %fingerprint(&public_key),
                    valid_before = %salsa_control::store::rfc3339(
                        i64::try_from(signed.valid_before).unwrap_or(i64::MAX)
                    ),
                    renewal = self.issued,
                    "ssh certificate issued"
                );
                self.issued = true;
                ToAdapter::Certificate {
                    certificate: signed.certificate,
                    renew_at,
                }
            }
            Err(message) => {
                tracing::warn!(
                    session = %self.session,
                    reason = "keys",
                    message = %message,
                    "ssh certificate refused"
                );
                ToAdapter::CertificateRefused { message }
            }
        }
    }
}

/// An OpenSSH public key's `SHA256:` fingerprint, as `ssh-keygen -l` prints it; `-` if it isn't
/// one.
pub(crate) fn fingerprint(public_key: &str) -> String {
    let blob = public_key
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok());
    match blob {
        Some(blob) => format!(
            "SHA256:{}",
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha2::Sha256::digest(blob))
        ),
        None => "-".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssh_key::certificate::CertType;
    use ssh_key::private::{Ed25519Keypair, KeypairData};
    use ssh_key::{Certificate, HashAlg, PrivateKey};

    const SESSION: &str = "s-00112233445566778899aabb";

    fn key_line(seed: u8) -> (String, String) {
        let key = PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[seed; 32])),
            "",
        )
        .unwrap();
        let line = key.public_key().to_openssh().unwrap();
        (line, key.fingerprint(HashAlg::Sha256).to_string())
    }

    #[tokio::test]
    async fn certificate_requests_keep_the_session_key() {
        let keys = crate::keys::in_process().await;
        let plan = |kind, principal: &str, user: &str| CertPlan {
            keys: keys.clone(),
            target: "dev-ssh".into(),
            target_owner: String::new(),
            user: user.into(),
            kind,
            principal: principal.into(),
            ttl_s: 3600,
        };
        let (key, fp) = key_line(1);
        assert_eq!(fingerprint(&key), fp, "the fingerprint ssh-keygen prints");
        assert_eq!(fingerprint("ssh-ed25519 !!"), "-");

        // The request: target, user, kind, key ID (each principal kind) and lifetime.
        for (kind, principal, want) in [
            (CertKind::Terminal, "dev", format!("user:dev/s:{SESSION}")),
            (
                CertKind::Terminal,
                "u-0123456789abcdef01234567",
                format!("user:u-0123456789abcdef01234567/s:{SESSION}"),
            ),
            (
                CertKind::Agent,
                "sp-0123456789abcdef01234567",
                format!("agent:sp-0123456789abcdef01234567/s:{SESSION}"),
            ),
            (CertKind::Agent, "dev", format!("agent:dev/s:{SESSION}")),
        ] {
            let mut p = plan(kind, principal, "alice");
            p.ttl_s = 9;
            let issuer = Issuer::new(p, SESSION);
            assert_eq!(
                issuer.request(&key),
                UserCertRequest {
                    public_key: key.clone(),
                    target: "dev-ssh".into(),
                    user: "alice".into(),
                    kind,
                    key_id: want,
                    valid_for_s: 9,
                }
            );
        }

        // Issued: the certificate the keys process signed, renewed at a third of its life.
        let mut issuer = Issuer::new(plan(CertKind::Terminal, "dev", "alice"), SESSION);
        let ToAdapter::Certificate {
            certificate,
            renew_at,
        } = issuer.answer(key.clone()).await
        else {
            panic!("no certificate");
        };
        let cert = Certificate::from_openssh(&certificate).unwrap();
        assert_eq!(cert.cert_type(), CertType::User);
        assert_eq!(cert.key_id(), format!("user:dev/s:{SESSION}"));
        assert_eq!(cert.valid_principals(), ["dev-ssh/alice"]);
        assert_eq!(
            cert.public_key(),
            ssh_key::PublicKey::from_openssh(&key).unwrap().key_data()
        );
        let issued = cert.valid_after() + 60;
        assert_eq!(cert.valid_before() - issued, 3600);
        assert_eq!(renew_at, issued + 1200);
        assert_eq!(
            cert.signature_key(),
            ssh_key::PublicKey::from_openssh(keys.user_ca())
                .unwrap()
                .key_data()
        );

        // A renewal for the same key: a new certificate.
        let ToAdapter::Certificate {
            certificate: renewed,
            ..
        } = issuer.answer(key.clone()).await
        else {
            panic!("no renewal");
        };
        assert_ne!(
            Certificate::from_openssh(&renewed).unwrap().serial(),
            cert.serial()
        );

        // Another key for the same session is refused.
        let (other, _) = key_line(2);
        assert_eq!(
            issuer.answer(other).await,
            ToAdapter::CertificateRefused {
                message: "a session's certificates are for its first key".into()
            }
        );
        // And the first key still works.
        assert!(matches!(
            issuer.answer(key.clone()).await,
            ToAdapter::Certificate { .. }
        ));

        // A refusal from the keys process becomes CertificateRefused.
        let mut refused = Issuer::new(plan(CertKind::Agent, "dev", "al ice"), SESSION);
        match refused.answer(key.clone()).await {
            ToAdapter::CertificateRefused { message } => {
                assert!(message.contains("the user"), "{message}");
            }
            other => panic!("{other:?}"),
        }
    }
}
