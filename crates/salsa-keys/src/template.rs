//! User certificates: the one template the keys process builds every certificate from,
//! whatever the edge asks. A request outside it is refused, with a reason.
//!
//! | Field | Value |
//! |---|---|
//! | Type | user, `ssh-ed25519-cert-v01@openssh.com` |
//! | Key | the request's `ssh-ed25519` public key |
//! | Nonce | 32 random bytes |
//! | Serial | 8 random bytes, never 0 |
//! | Key ID | `user:ID/s:SESSION` or `agent:ID/s:SESSION` |
//! | Principals | exactly one, `TARGET/USER` |
//! | Valid | from now − [`CERT_BACKDATE_S`] to now + `valid_for_s` (1–[`CERT_MAX_TTL_S`]) |
//! | Critical options | none |
//! | Extensions | `permit-pty` for a terminal session; none for an agent session |
//!
//! No forwarding extension, no `permit-user-rc` and no `source-address`, ever.

use salsa_ipc::control::valid_target_name;
use salsa_ipc::keys::{
    CERT_BACKDATE_S, CERT_MAX_TTL_S, CertKind, UserCertRequest, valid_key_id, valid_ssh_user,
};
use ssh_key::certificate::{Builder, CertType};
use ssh_key::public::KeyData;
use ssh_key::{Algorithm, Certificate, HashAlg, PublicKey, Signature};

use crate::store::KeyStore;

/// The one extension a terminal session's certificate has.
pub const PERMIT_PTY: &str = "permit-pty";

/// Builds and signs the certificate `request` asks for, at Unix time `now`, or says why it breaks
/// the template.
pub fn sign_user(
    store: &dyn KeyStore,
    request: &UserCertRequest,
    now: u64,
) -> Result<Certificate, String> {
    // The algorithm first: a key of one this build doesn't know wouldn't parse.
    let line = request.public_key.trim();
    if line.split_ascii_whitespace().next() != Some("ssh-ed25519") {
        return Err("the session key must be ssh-ed25519".into());
    }
    let key = PublicKey::from_openssh(line)
        .map_err(|_| "the session key isn't an OpenSSH public key".to_owned())?;
    if key.algorithm() != Algorithm::Ed25519 {
        return Err("the session key must be ssh-ed25519".into());
    }
    if !valid_key_id(&request.key_id) {
        return Err(format!(
            "the key ID {:?} must match ^(user|agent):(dev|u-[0-9a-f]{{24}}|sp-[0-9a-f]{{24}})/s:s-[0-9a-f]{{24}}$ (or user:gj-…, a JSON sign-in's)",
            request.key_id
        ));
    }
    if !valid_target_name(&request.target) {
        return Err(format!(
            "the target {:?} must match ^[a-z0-9][a-z0-9-]{{0,62}}$",
            request.target
        ));
    }
    if !valid_ssh_user(&request.user) {
        return Err(format!(
            "the user {:?} must be 1 to 255 bytes, with no whitespace or control character",
            request.user
        ));
    }
    if !(1..=CERT_MAX_TTL_S).contains(&request.valid_for_s) {
        return Err(format!(
            "valid_for_s is {}; it must be from 1 to {CERT_MAX_TTL_S}",
            request.valid_for_s
        ));
    }
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce).map_err(|e| format!("getrandom: {e}"))?;
    let serial = loop {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|e| format!("getrandom: {e}"))?;
        let serial = u64::from_be_bytes(bytes);
        if serial != 0 {
            break serial;
        }
    };
    let valid_after = now.saturating_sub(CERT_BACKDATE_S);
    let valid_before = now + u64::from(request.valid_for_s);
    let built = (|| {
        let mut builder = Builder::new(nonce, key.key_data().clone(), valid_after, valid_before)?;
        builder
            .serial(serial)?
            .cert_type(CertType::User)?
            .key_id(request.key_id.clone())?
            .valid_principal(salsa_ipc::keys::principal(&request.target, &request.user))?;
        if request.kind == CertKind::Terminal {
            builder.extension(PERMIT_PTY, "")?;
        }
        builder.sign(&CaSigner(store))
    })();
    let certificate = built.map_err(|e| format!("signing the certificate: {e}"))?;
    // It validates against the CA it claims, at the time it was signed.
    let ca = store.public_key().fingerprint(HashAlg::Sha256);
    certificate
        .validate_at(now, [&ca])
        .map_err(|e| format!("the signed certificate doesn't validate: {e}"))?;
    Ok(certificate)
}

/// The certificate in OpenSSH form: `ssh-ed25519-cert-v01@openssh.com BASE64`.
pub fn openssh(certificate: &Certificate) -> Result<String, String> {
    certificate
        .to_openssh()
        .map(|s| s.trim_end().to_owned())
        .map_err(|e| format!("encoding the certificate: {e}"))
}

/// A public key in OpenSSH form without its comment: `ALGO BASE64`.
pub fn public_line(key: &PublicKey) -> String {
    PublicKey::new(key.key_data().clone(), "")
        .to_openssh()
        .map(|s| s.trim_end().to_owned())
        .unwrap_or_default()
}

/// The store, as the signer ssh-key's builder takes.
struct CaSigner<'a>(&'a dyn KeyStore);

impl signature::Signer<Signature> for CaSigner<'_> {
    fn try_sign(&self, message: &[u8]) -> Result<Signature, signature::Error> {
        self.0.sign(message).map_err(|_| signature::Error::new())
    }
}

impl From<&CaSigner<'_>> for KeyData {
    fn from(signer: &CaSigner<'_>) -> Self {
        signer.0.public_key().key_data().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileKeyStore;
    use ssh_key::PrivateKey;
    use ssh_key::private::{Ed25519Keypair, KeypairData};

    const NOW: u64 = 1_800_000_000;
    const SESSION: &str = "s-0123456789abcdef01234567";

    fn session_key(seed: u8) -> String {
        let key = PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[seed; 32])),
            "",
        )
        .unwrap();
        public_line(key.public_key())
    }

    fn request(kind: CertKind) -> UserCertRequest {
        let who = match kind {
            CertKind::Terminal => "user:dev",
            CertKind::Agent => "agent:sp-0123456789abcdef01234567",
        };
        UserCertRequest {
            public_key: session_key(7),
            target: "dev-ssh".into(),
            user: "alice".into(),
            kind,
            key_id: format!("{who}/s:{SESSION}"),
            valid_for_s: 3600,
        }
    }

    #[test]
    fn user_certificates_follow_the_template() {
        let state = tempfile::tempdir().unwrap();
        let (store, _) = FileKeyStore::open(state.path()).unwrap();
        let ca = store.public_key().fingerprint(HashAlg::Sha256);
        for kind in [CertKind::Terminal, CertKind::Agent] {
            let req = request(kind);
            let cert = sign_user(&store, &req, NOW).unwrap();
            assert_eq!(cert.algorithm(), Algorithm::Ed25519);
            assert_eq!(cert.cert_type(), CertType::User);
            assert_eq!(
                cert.public_key(),
                PublicKey::from_openssh(&req.public_key).unwrap().key_data()
            );
            assert_eq!(cert.nonce().len(), 32);
            assert_ne!(cert.serial(), 0);
            assert_eq!(cert.key_id(), req.key_id);
            assert_eq!(cert.valid_principals(), ["dev-ssh/alice"]);
            assert_eq!(cert.valid_after(), NOW - 60);
            assert_eq!(cert.valid_before(), NOW + 3600);
            assert!(cert.critical_options().is_empty());
            let extensions: Vec<(&str, &str)> = cert
                .extensions()
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            match kind {
                CertKind::Terminal => assert_eq!(extensions, [("permit-pty", "")]),
                CertKind::Agent => assert!(extensions.is_empty()),
            }
            assert_eq!(cert.signature_key(), store.public_key().key_data());
            // The signature validates against the CA's fingerprint, inside the window only.
            cert.validate_at(NOW, [&ca]).unwrap();
            cert.validate_at(NOW - 60, [&ca]).unwrap();
            cert.validate_at(NOW + 3600, [&ca]).unwrap_err();
            let other = FileKeyStore::open(tempfile::tempdir().unwrap().path())
                .unwrap()
                .0
                .public_key()
                .fingerprint(HashAlg::Sha256);
            cert.validate_at(NOW, [&other]).unwrap_err();
            // Its OpenSSH form parses back to the same certificate.
            let text = openssh(&cert).unwrap();
            assert!(
                text.starts_with("ssh-ed25519-cert-v01@openssh.com ")
                    && !text.contains('\n')
                    && text.split(' ').count() == 2,
                "{text}"
            );
            assert_eq!(Certificate::from_openssh(&text).unwrap(), cert);
        }

        // Two certificates differ in serial and nonce.
        let a = sign_user(&store, &request(CertKind::Agent), NOW).unwrap();
        let b = sign_user(&store, &request(CertKind::Agent), NOW).unwrap();
        assert_ne!(a.serial(), b.serial());
        assert_ne!(a.nonce(), b.nonce());

        // The shortest and the longest lifetimes.
        for s in [1, 3600] {
            let mut req = request(CertKind::Terminal);
            req.valid_for_s = s;
            let cert = sign_user(&store, &req, NOW).unwrap();
            assert_eq!(cert.valid_before() - cert.valid_after(), u64::from(s) + 60);
        }

        // Refusals.
        let ecdsa = {
            let out = tempfile::tempdir().unwrap();
            let path = out.path().join("k");
            assert!(
                std::process::Command::new("ssh-keygen")
                    .args(["-q", "-t", "ecdsa", "-N", "", "-f"])
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success()
            );
            std::fs::read_to_string(path.with_extension("pub")).unwrap()
        };
        let hex = "0123456789abcdef01234567";
        type Change = Box<dyn Fn(&mut UserCertRequest)>;
        let cases: Vec<(&str, Change)> = vec![
            (
                "must be ssh-ed25519",
                Box::new(move |r| r.public_key = ecdsa.clone()),
            ),
            (
                "isn't an OpenSSH public key",
                Box::new(|r| r.public_key = "ssh-ed25519 !!!".into()),
            ),
            (
                "must be ssh-ed25519",
                Box::new(|r| r.public_key = String::new()),
            ),
            (
                "isn't an OpenSSH public key",
                Box::new(|r| r.public_key = "ssh-ed25519".into()),
            ),
            ("the target", Box::new(|r| r.target = "Dev".into())),
            ("the target", Box::new(|r| r.target = "a/b".into())),
            ("the target", Box::new(|r| r.target = String::new())),
            ("the user", Box::new(|r| r.user = String::new())),
            ("the user", Box::new(|r| r.user = "al ice".into())),
            ("the user", Box::new(|r| r.user = "al\tice".into())),
            ("the user", Box::new(|r| r.user = "al\u{1}ice".into())),
            ("the user", Box::new(|r| r.user = "a".repeat(256))),
            (
                "the key ID",
                Box::new(|r| r.key_id = format!("root:dev/s:{SESSION}")),
            ),
            (
                "the key ID",
                Box::new(|r| r.key_id = format!("user:bob/s:{SESSION}")),
            ),
            (
                "the key ID",
                Box::new(move |r| r.key_id = format!("user:u-{}/s:{SESSION}", &hex[2..])),
            ),
            (
                "the key ID",
                Box::new(|r| r.key_id = "user:dev/s:s-xyz".into()),
            ),
            (
                "the key ID",
                Box::new(|r| r.key_id = format!("user:dev/{SESSION}")),
            ),
            (
                "the key ID",
                Box::new(|r| r.key_id = format!("agent:dev/s:{SESSION},user:dev")),
            ),
            ("the key ID", Box::new(|r| r.key_id = String::new())),
            ("valid_for_s", Box::new(|r| r.valid_for_s = 0)),
            ("valid_for_s", Box::new(|r| r.valid_for_s = 3601)),
        ];
        for (why, change) in cases {
            let mut req = request(CertKind::Terminal);
            change(&mut req);
            let e = sign_user(&store, &req, NOW).expect_err(why);
            assert!(e.contains(why), "{why}: {e}");
        }
    }
}
