//! The session key and its certificates.
//!
//! - **The session key** is an Ed25519 key the adapter makes after its sandbox, from 32 bytes of
//!   `getrandom`. It lives only in this process's memory: no message carries it, it has no `Debug`,
//!   and it is zeroized when dropped. It dies with the adapter.
//! - **Its certificates** come from the edge: `CertificateRequest { public_key }` is answered with
//!   `Certificate { certificate, renew_at }` or `CertificateRefused`. The first must come within
//!   [`CERT_WAIT`]; the session logs in with it.
//! - **Renewal:** at `renew_at` the adapter asks again for the same key. A refusal, or no answer
//!   within [`CERT_WAIT`], is logged and retried every [`CERT_RETRY_S`] seconds for as long as the
//!   session lives, with at most one request in flight ([`Schedule`]). A renewal never touches the
//!   live connection: a connection authenticates once. It keeps a valid certificate in hand for a
//!   later authentication.

use std::sync::Arc;
use std::time::Duration;

use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use russh::keys::{Certificate, PrivateKey};
use salsa_ipc::FromAdapter;
use tokio::sync::mpsc;
use tokio::time::Instant;
use zeroize::Zeroizing;

/// How long a certificate request waits for its answer.
pub const CERT_WAIT: Duration = Duration::from_secs(10);
/// How long after a failed renewal the next request goes.
pub const CERT_RETRY_S: u64 = 10;

/// The session's private key. ssh-key's private keys zeroize their material when the last
/// reference drops; this type implements no `Debug`.
pub(crate) struct SessionKey(Arc<PrivateKey>);

impl zeroize::ZeroizeOnDrop for SessionKey {}

impl SessionKey {
    /// A new key from 32 bytes of `getrandom`.
    pub(crate) fn new() -> Result<Self, String> {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut()).map_err(|e| format!("getrandom: {e}"))?;
        let key = PrivateKey::new(KeypairData::Ed25519(Ed25519Keypair::from_seed(&seed)), "")
            .map_err(|e| format!("making the session key: {e}"))?;
        Ok(Self(Arc::new(key)))
    }

    /// The public half, `ssh-ed25519 BASE64`.
    pub(crate) fn public_line(&self) -> String {
        self.0
            .public_key()
            .to_openssh()
            .map(|s| s.trim_end().to_owned())
            .unwrap_or_default()
    }

    /// The key, for russh's authentication.
    pub(crate) fn private(&self) -> Arc<PrivateKey> {
        self.0.clone()
    }
}

/// The edge's answer to a certificate request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Certificate { certificate: String, renew_at: u64 },
    Refused(String),
}

/// The answer a `ToAdapter::Certificate` or `ToAdapter::CertificateRefused` carries.
pub(crate) fn answer_of(message: salsa_ipc::ToAdapter) -> Answer {
    match message {
        salsa_ipc::ToAdapter::Certificate {
            certificate,
            renew_at,
        } => Answer::Certificate {
            certificate,
            renew_at,
        },
        salsa_ipc::ToAdapter::CertificateRefused { message } => Answer::Refused(message),
        other => Answer::Refused(format!("not a certificate: {other:?}")),
    }
}

/// What the renewal schedule says to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Send a request now; it is in flight from now.
    Request,
    /// The request in flight got no answer within [`CERT_WAIT`]: a failure. Poll again.
    TimedOut,
    /// Nothing to do until this time (Unix milliseconds), or an answer.
    Wait(u64),
}

/// The renewal schedule, a pure function of the times it is given (Unix milliseconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Schedule {
    /// When the next request goes.
    due: u64,
    /// When the request in flight went, if one is.
    in_flight: Option<u64>,
}

impl Schedule {
    /// After a certificate whose `renew_at` (Unix seconds) is given.
    pub(crate) fn new(renew_at: u64) -> Self {
        Self {
            due: renew_at.saturating_mul(1000),
            in_flight: None,
        }
    }

    pub(crate) fn poll(&mut self, now: u64) -> Step {
        let wait = CERT_WAIT.as_millis() as u64;
        match self.in_flight {
            Some(sent) if now >= sent + wait => {
                // The next request goes at once: 10 s after the last one.
                self.in_flight = None;
                self.due = sent + wait;
                Step::TimedOut
            }
            Some(sent) => Step::Wait(sent + wait),
            None if now >= self.due => {
                self.in_flight = Some(now);
                Step::Request
            }
            None => Step::Wait(self.due),
        }
    }

    /// An answer arrived at `now`. A refusal with no request in flight changes nothing.
    pub(crate) fn answered(&mut self, now: u64, answer: &Answer) {
        match answer {
            Answer::Certificate { renew_at, .. } => {
                self.in_flight = None;
                self.due = renew_at.saturating_mul(1000);
            }
            Answer::Refused(_) if self.in_flight.is_some() => {
                self.in_flight = None;
                self.due = now + CERT_RETRY_S * 1000;
            }
            Answer::Refused(_) => {}
        }
    }
}

/// The session's certificate exchange with the edge.
pub(crate) struct Exchange {
    key: SessionKey,
    out: std::sync::mpsc::Sender<FromAdapter>,
    answers: mpsc::UnboundedReceiver<Answer>,
}

impl Exchange {
    /// The IPC reader threads send the edge's answers to `answers`.
    pub(crate) fn new(
        key: SessionKey,
        out: std::sync::mpsc::Sender<FromAdapter>,
        answers: mpsc::UnboundedReceiver<Answer>,
    ) -> Self {
        Self { key, out, answers }
    }

    pub(crate) fn key(&self) -> &SessionKey {
        &self.key
    }

    /// Sends a request for the session key. False if the edge is gone.
    fn request(&self) -> bool {
        self.out
            .send(FromAdapter::CertificateRequest {
                public_key: self.key.public_line(),
            })
            .is_ok()
    }

    /// Asks for the first certificate, and returns when the request went.
    pub(crate) fn ask(&self) -> Result<Instant, String> {
        if !self.request() {
            return Err("the edge is gone".into());
        }
        Ok(Instant::now())
    }

    /// Waits for the first certificate, asked for at `asked`, until [`CERT_WAIT`] after it: the
    /// certificate and its `renew_at`, or why there is none.
    pub(crate) async fn first(&mut self, asked: Instant) -> Result<(Certificate, u64), String> {
        let answer = tokio::time::timeout_at(asked + CERT_WAIT, self.answers.recv()).await;
        match answer {
            Ok(Some(Answer::Certificate {
                certificate,
                renew_at,
            })) => Certificate::from_openssh(&certificate)
                .map(|c| (c, renew_at))
                .map_err(|e| format!("the certificate doesn't parse: {e}")),
            Ok(Some(Answer::Refused(message))) => Err(message),
            Ok(None) => Err("the edge is gone".into()),
            Err(_) => Err(format!(
                "the edge didn't answer within {}s",
                CERT_WAIT.as_secs()
            )),
        }
    }

    /// Renews the certificate from `renew_at` (Unix seconds) for as long as the session lives.
    pub(crate) async fn renew(mut self, renew_at: u64) {
        let mut schedule = Schedule::new(renew_at);
        loop {
            match schedule.poll(now_ms()) {
                Step::Request => {
                    if !self.request() {
                        return;
                    }
                }
                Step::TimedOut => {
                    tracing::warn!(
                        reason = %format!("no answer within {}s", CERT_WAIT.as_secs()),
                        "certificate renewal failed"
                    );
                }
                Step::Wait(until) => {
                    let wait = Duration::from_millis(until.saturating_sub(now_ms()));
                    let answer = tokio::select! {
                        () = tokio::time::sleep(wait) => continue,
                        answer = self.answers.recv() => answer,
                    };
                    let Some(mut answer) = answer else { return };
                    if let Answer::Certificate { certificate, .. } = &answer {
                        match Certificate::from_openssh(certificate) {
                            Ok(held) => tracing::debug!(
                                serial = held.serial(),
                                valid_before = held.valid_before(),
                                "certificate renewed"
                            ),
                            // Kept as a failure: the next request goes after the retry.
                            Err(e) => {
                                answer =
                                    Answer::Refused(format!("the certificate doesn't parse: {e}"));
                            }
                        }
                    }
                    if let Answer::Refused(reason) = &answer {
                        tracing::warn!(%reason, "certificate renewal failed");
                    }
                    schedule.answered(now_ms(), &answer);
                }
            }
        }
    }
}

/// Unix milliseconds now.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn certificate(renew_at: u64) -> Answer {
        Answer::Certificate {
            certificate: String::new(),
            renew_at,
        }
    }

    #[test]
    fn certificate_renewal_schedule() {
        // A certificate signed at 1000 s, valid for 9 s: renew at 1003 s.
        let mut s = Schedule::new(1003);
        // Nothing before renew_at; the first renewal at it.
        assert_eq!(s.poll(1_000_000), Step::Wait(1_003_000));
        assert_eq!(s.poll(1_002_999), Step::Wait(1_003_000));
        assert_eq!(s.poll(1_003_000), Step::Request);
        // Never two requests in flight: while one waits, polls only wait, until it times out.
        for t in [1_003_000, 1_005_000, 1_012_999] {
            assert_eq!(s.poll(t), Step::Wait(1_013_000), "{t}");
        }
        // A refusal: the retry goes 10 s after it.
        s.answered(1_004_000, &Answer::Refused("no".into()));
        assert_eq!(s.poll(1_004_000), Step::Wait(1_014_000));
        assert_eq!(s.poll(1_013_999), Step::Wait(1_014_000));
        assert_eq!(s.poll(1_014_000), Step::Request);
        // No answer within 10 s: a failure at 10 s, and the retry at once, 10 s after the last.
        assert_eq!(s.poll(1_020_000), Step::Wait(1_024_000));
        assert_eq!(s.poll(1_024_000), Step::TimedOut);
        assert_eq!(s.poll(1_024_000), Step::Request);
        assert_eq!(s.poll(1_025_000), Step::Wait(1_034_000));
        // A new certificate's renew_at takes over.
        s.answered(1_026_000, &certificate(1_029));
        assert_eq!(s.poll(1_026_000), Step::Wait(1_029_000));
        assert_eq!(s.poll(1_029_500), Step::Request);
        s.answered(1_029_600, &certificate(1_032));
        assert_eq!(s.poll(1_029_600), Step::Wait(1_032_000));
        assert_eq!(s.poll(1_032_000), Step::Request);
        // A refusal with nothing in flight (none asked) is ignored.
        s.answered(1_032_100, &certificate(1_100));
        s.answered(1_032_200, &Answer::Refused("unasked".into()));
        assert_eq!(s.poll(1_032_200), Step::Wait(1_100_000));
    }
}
