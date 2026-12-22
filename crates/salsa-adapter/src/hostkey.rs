//! Host trust: a target trusts an admin's pin, or a host CA. Nothing is
//! trusted on first use. The check runs during the key exchange (`Client::check_server_key`),
//! before any authentication request.
//!
//! - **A pin** passes when the server presented a bare key whose `SHA256:` fingerprint is the pin.
//!   The adapter offers no host certificate algorithm, so the server presents its key.
//! - **A host CA:** the adapter offers the certificate algorithms ahead of plain keys, and the
//!   checks run in this order; the first failure is the reason:
//!
//!   | # | Check | Reason |
//!   |---|---|---|
//!   | 1 | the server presented a certificate, not a bare key | `not_certificate` |
//!   | 2 | it is a host certificate | `cert_type` |
//!   | 3 | it is signed by the target's CA, and the signature verifies | `ca` |
//!   | 4 | `valid_after ≤ now < valid_before`, with no skew | `expired` |
//!   | 5 | its principals include the target's host, ASCII case-insensitively | `principal` |
//!   | 6 | it has no critical option | `options` |

use russh::keys::ssh_key::certificate::CertType;
use russh::keys::ssh_key::{Algorithm, EcdsaCurve, HashAlg, PublicKey};
use russh::keys::{Certificate, PublicKeyOrCertificate};
use salsa_ipc::HostTrust;

/// A target's host trust, parsed.
#[derive(Debug, Clone)]
pub enum Trust {
    /// `SHA256:…`.
    Pin(String),
    /// The host CA's public key.
    Ca(PublicKey),
}

impl Trust {
    /// Parses the edge's `HostTrust`. A host CA that doesn't parse is the edge's bug: the
    /// inventory checked it.
    pub fn parse(trust: &HostTrust) -> Result<Self, String> {
        match trust {
            HostTrust::Pin(pin) => Ok(Self::Pin(pin.clone())),
            HostTrust::Ca(ca) => PublicKey::from_openssh(ca)
                .map(Self::Ca)
                .map_err(|e| format!("the target's host CA doesn't parse: {e}")),
        }
    }

    /// `pin` or `ca`, for the logs.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Pin(_) => "pin",
            Self::Ca(_) => "ca",
        }
    }

    /// The host key algorithms to offer as certificates: none for a pin (the server then presents
    /// the key it pinned), and Ed25519 and ECDSA for a host CA.
    pub fn certificate_algorithms(&self) -> &'static [Algorithm] {
        match self {
            Self::Pin(_) => &[],
            Self::Ca(_) => &[
                Algorithm::Ed25519,
                Algorithm::Ecdsa {
                    curve: EcdsaCurve::NistP256,
                },
                Algorithm::Ecdsa {
                    curve: EcdsaCurve::NistP384,
                },
                Algorithm::Ecdsa {
                    curve: EcdsaCurve::NistP521,
                },
            ],
        }
    }
}

/// A host key that passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// `pin` or `ca`.
    pub trust: &'static str,
    /// The presented key's fingerprint, or the certified key's.
    pub fingerprint: String,
}

/// A host key that didn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// `pin`, `not_certificate`, `cert_type`, `ca`, `expired`, `principal` or `options`.
    pub reason: &'static str,
    /// The presented key's fingerprint, or the certified key's.
    pub fingerprint: String,
    /// What was wrong, for the failure's message.
    pub detail: String,
}

/// Checks what the server presented against `trust`, for the target's `host`, at Unix time `now`.
pub fn check(
    trust: &Trust,
    host: &str,
    presented: &PublicKeyOrCertificate,
    now: u64,
) -> Result<Verified, Refused> {
    let fingerprint = presented
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let refuse = |reason: &'static str, detail: String| Refused {
        reason,
        fingerprint: fingerprint.clone(),
        detail,
    };
    let verified = |trust: &Trust| Verified {
        trust: trust.name(),
        fingerprint: fingerprint.clone(),
    };
    match trust {
        Trust::Pin(pin) => match presented {
            PublicKeyOrCertificate::PublicKey { .. } if fingerprint == *pin => Ok(verified(trust)),
            PublicKeyOrCertificate::PublicKey { .. } => Err(refuse(
                "pin",
                format!("its key {fingerprint} isn't the pinned {pin}"),
            )),
            PublicKeyOrCertificate::Certificate(_) => Err(refuse(
                "pin",
                format!("it presented a certificate for {fingerprint}, not the pinned key {pin}"),
            )),
        },
        Trust::Ca(ca) => {
            let PublicKeyOrCertificate::Certificate(cert) = presented else {
                return Err(refuse(
                    "not_certificate",
                    format!("it presented the bare key {fingerprint}, not a host certificate"),
                ));
            };
            check_certificate(ca, host, cert, now)
                .map(|()| verified(trust))
                .map_err(|(reason, detail)| refuse(reason, detail))
        }
    }
}

/// Checks 2–6 of a host certificate, in order.
fn check_certificate(
    ca: &PublicKey,
    host: &str,
    cert: &Certificate,
    now: u64,
) -> Result<(), (&'static str, String)> {
    if cert.cert_type() != CertType::Host {
        return Err((
            "cert_type",
            format!("its certificate {:?} is a user certificate", cert.key_id()),
        ));
    }
    let signer = cert.signature_key().fingerprint(HashAlg::Sha256);
    if cert.signature_key() != ca.key_data() {
        return Err((
            "ca",
            format!(
                "its certificate is signed by {signer}, not the host CA {}",
                ca.fingerprint(HashAlg::Sha256)
            ),
        ));
    }
    if cert.verify_signature().is_err() {
        return Err((
            "ca",
            format!("its certificate's signature by {signer} doesn't verify"),
        ));
    }
    if !(cert.valid_after() <= now && now < cert.valid_before()) {
        return Err((
            "expired",
            format!(
                "its certificate is valid from {} to {} (Unix seconds), not now ({now})",
                cert.valid_after(),
                cert.valid_before()
            ),
        ));
    }
    if !cert
        .valid_principals()
        .iter()
        .any(|p| p.eq_ignore_ascii_case(host))
    {
        return Err((
            "principal",
            format!(
                "its certificate names {:?}, not {host:?}",
                cert.valid_principals()
            ),
        ));
    }
    if let Some((option, _)) = cert.critical_options().iter().next() {
        return Err((
            "options",
            format!("its certificate has the critical option {option:?}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::PrivateKey;
    use russh::keys::ssh_key::certificate::Builder;
    use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};

    const NOW: u64 = 1_800_000_000;

    fn key(seed: u8) -> PrivateKey {
        PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[seed; 32])),
            "",
        )
        .unwrap()
    }

    /// A certificate for `host_key`, signed by `ca`, with the changes `edit` makes.
    fn cert(
        ca: &PrivateKey,
        host_key: &PrivateKey,
        edit: impl FnOnce(&mut Builder),
        window: (u64, u64),
    ) -> PublicKeyOrCertificate {
        let mut builder = Builder::new(
            [5u8; 32],
            host_key.public_key().key_data().clone(),
            window.0,
            window.1,
        )
        .unwrap();
        builder
            .serial(1)
            .unwrap()
            .cert_type(CertType::Host)
            .unwrap()
            .key_id("host")
            .unwrap();
        edit(&mut builder);
        PublicKeyOrCertificate::Certificate(builder.sign(ca).unwrap())
    }

    fn bare(key: &PrivateKey) -> PublicKeyOrCertificate {
        PublicKeyOrCertificate::PublicKey {
            key: key.public_key().clone(),
            hash_alg: None,
        }
    }

    #[test]
    fn host_trust_checks_pins_and_cas() {
        let (host_ca, other_ca, host_key) = (key(1), key(2), key(3));
        let host_fp = host_key.fingerprint(HashAlg::Sha256).to_string();
        let ca_trust =
            Trust::parse(&HostTrust::Ca(host_ca.public_key().to_openssh().unwrap())).unwrap();
        let pin_trust = Trust::parse(&HostTrust::Pin(host_fp.clone())).unwrap();
        let window = (NOW - 300, NOW + 3600);
        fn named(b: &mut Builder) {
            b.valid_principal("127.0.0.1").unwrap();
            b.valid_principal("Target.Example").unwrap();
        }
        let good = cert(&host_ca, &host_key, named, window);

        // A good pin and a good certificate pass, with the presented key's fingerprint.
        assert_eq!(
            check(&pin_trust, "10.0.0.1", &bare(&host_key), NOW),
            Ok(Verified {
                trust: "pin",
                fingerprint: host_fp.clone()
            })
        );
        assert_eq!(
            check(&ca_trust, "127.0.0.1", &good, NOW),
            Ok(Verified {
                trust: "ca",
                fingerprint: host_fp.clone()
            })
        );
        // The host in another case passes.
        check(&ca_trust, "target.example", &good, NOW).unwrap();
        check(&ca_trust, "TARGET.EXAMPLE", &good, NOW).unwrap();
        // valid_after itself passes, and valid_before itself fails.
        check(&ca_trust, "127.0.0.1", &good, window.0).unwrap();
        let reason = |trust: &Trust, host: &str, presented: &PublicKeyOrCertificate, now| {
            check(trust, host, presented, now).unwrap_err().reason
        };
        assert_eq!(reason(&ca_trust, "127.0.0.1", &good, window.1), "expired");
        assert_eq!(
            reason(&ca_trust, "127.0.0.1", &good, window.0 - 1),
            "expired"
        );

        // A pin refuses another key, and a certificate even for its own key.
        let refused = check(&pin_trust, "h", &bare(&key(9)), NOW).unwrap_err();
        assert_eq!(refused.reason, "pin");
        assert_eq!(
            refused.fingerprint,
            key(9).fingerprint(HashAlg::Sha256).to_string()
        );
        assert_eq!(reason(&pin_trust, "127.0.0.1", &good, NOW), "pin");

        // Every reason, each failing only its own check, in order.
        let user_cert = {
            let mut builder = Builder::new(
                [5u8; 32],
                host_key.public_key().key_data().clone(),
                window.0,
                window.1,
            )
            .unwrap();
            builder
                .cert_type(CertType::User)
                .unwrap()
                .valid_principal("127.0.0.1")
                .unwrap();
            PublicKeyOrCertificate::Certificate(builder.sign(&host_ca).unwrap())
        };
        let by_other = cert(&other_ca, &host_key, named, window);
        let tampered = {
            // The certificate's signer claims the host CA, but the signature is another key's.
            let PublicKeyOrCertificate::Certificate(c) = cert(&other_ca, &host_key, named, window)
            else {
                unreachable!()
            };
            let mut bytes = c.to_bytes().unwrap();
            let other = other_ca.public_key().key_data().ed25519().unwrap().0;
            let ours = host_ca.public_key().key_data().ed25519().unwrap().0;
            let at = bytes
                .windows(32)
                .position(|w| w == other)
                .expect("the signature key is in the certificate");
            bytes[at..at + 32].copy_from_slice(&ours);
            PublicKeyOrCertificate::Certificate(Certificate::from_bytes(&bytes).unwrap())
        };
        let expired = cert(&host_ca, &host_key, named, (NOW - 7200, NOW - 3600));
        let elsewhere = cert(
            &host_ca,
            &host_key,
            |b| {
                b.valid_principal("other.example").unwrap();
            },
            window,
        );
        let nobody = cert(
            &host_ca,
            &host_key,
            |b| {
                b.all_principals_valid().unwrap();
            },
            window,
        );
        let optioned = cert(
            &host_ca,
            &host_key,
            |b| {
                named(b);
                b.critical_option("force-command", "true").unwrap();
            },
            window,
        );
        for (presented, want) in [
            (&bare(&host_key), "not_certificate"),
            (&user_cert, "cert_type"),
            (&by_other, "ca"),
            (&tampered, "ca"),
            (&expired, "expired"),
            (&elsewhere, "principal"),
            (&nobody, "principal"),
            (&optioned, "options"),
        ] {
            let refused = check(&ca_trust, "127.0.0.1", presented, NOW).unwrap_err();
            assert_eq!(refused.reason, want, "{}", refused.detail);
            assert_eq!(refused.fingerprint, host_fp, "{want}");
        }
        // The order: a user certificate by another CA, expired, for another name, is cert_type;
        // a host certificate by another CA, expired, is ca; an expired one for another name with
        // options is expired; one for another name with options is principal.
        let mut all_wrong = Builder::new(
            [5u8; 32],
            host_key.public_key().key_data().clone(),
            NOW - 7200,
            NOW - 3600,
        )
        .unwrap();
        all_wrong
            .cert_type(CertType::User)
            .unwrap()
            .valid_principal("other.example")
            .unwrap()
            .critical_option("force-command", "true")
            .unwrap();
        let all_wrong = PublicKeyOrCertificate::Certificate(all_wrong.sign(&other_ca).unwrap());
        assert_eq!(reason(&ca_trust, "127.0.0.1", &all_wrong, NOW), "cert_type");
        let wrong_ca_expired = cert(
            &other_ca,
            &host_key,
            |b| {
                b.valid_principal("other.example").unwrap();
                b.critical_option("force-command", "true").unwrap();
            },
            (NOW - 7200, NOW - 3600),
        );
        assert_eq!(reason(&ca_trust, "127.0.0.1", &wrong_ca_expired, NOW), "ca");
        let expired_elsewhere = cert(
            &host_ca,
            &host_key,
            |b| {
                b.valid_principal("other.example").unwrap();
                b.critical_option("force-command", "true").unwrap();
            },
            (NOW - 7200, NOW - 3600),
        );
        assert_eq!(
            reason(&ca_trust, "127.0.0.1", &expired_elsewhere, NOW),
            "expired"
        );
        let elsewhere_optioned = cert(
            &host_ca,
            &host_key,
            |b| {
                b.valid_principal("other.example").unwrap();
                b.critical_option("force-command", "true").unwrap();
            },
            window,
        );
        assert_eq!(
            reason(&ca_trust, "127.0.0.1", &elsewhere_optioned, NOW),
            "principal"
        );

        // Certificate algorithms are offered for a host CA only.
        assert!(pin_trust.certificate_algorithms().is_empty());
        assert_eq!(ca_trust.certificate_algorithms().len(), 4);
        assert_eq!(ca_trust.certificate_algorithms()[0], Algorithm::Ed25519);
    }
}
