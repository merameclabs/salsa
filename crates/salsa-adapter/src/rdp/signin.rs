//! The person's own account: a target with `credentials = prompt` asks
//! the person who opens it for a user and a password, in one round of the sign-in dialog,
//! before the target is dialed, so that no connection waits on a person.
//!
//! - **The round:** `AuthPrompt { round: 1, name: "", instruction, prompts: [User (echoed),
//!   Password (not)] }`; the instruction names the service host and the realm (Kerberos) or the
//!   host (NTLM).
//! - **The answer:** exactly two, within the target's `timeout_s`; otherwise `auth_timeout`.
//! - **The user:** Kerberos's is `USER` or `USER@REALM` in the target's realm (case aside), and
//!   anything else fails `auth_failed` before any KDC request; NTLM's is `user`,
//!   `DOMAIN\user` or `user@domain`.
//! - One round, no retry: a wrong password ends the open. The answers are never logged.

use std::time::Duration;

use salsa_ipc::rdp_user::{kerberos_user, ntlm_user};
use salsa_ipc::{Answers, AuthPrompt, FailCode, FromAdapter, PromptLine, RdpAuth, RdpTarget};
use tokio::sync::mpsc::UnboundedReceiver;

use super::Event;
use super::credssp::{Account, Password};
use crate::{Failure, fail};

/// The round's prompt for `target`.
pub fn prompt(target: &RdpTarget, auth: &RdpAuth) -> AuthPrompt {
    let instruction = match auth {
        RdpAuth::Kerberos(k) => format!("Your account for {} ({})", k.spn_host, k.realm),
        RdpAuth::Ntlm | RdpAuth::Tls => format!("Your account for {}", target.host),
    };
    AuthPrompt {
        round: 1,
        name: String::new(),
        instruction,
        prompts: vec![
            PromptLine {
                text: "User".into(),
                echo: true,
            },
            PromptLine {
                text: "Password".into(),
                echo: false,
            },
        ],
    }
}

/// The account from the round's answers: its user and domain, which the session's `RdpTarget`
/// takes, and the password.
pub fn account(auth: &RdpAuth, answers: Answers) -> Result<Account, Failure> {
    let mut answers = answers.0.into_iter();
    let (Some(user), Some(password), None) = (answers.next(), answers.next(), answers.next())
    else {
        return Err(fail(
            FailCode::AuthFailed,
            "the sign-in answer must be a user and a password",
        ));
    };
    let user = user
        .into_utf8()
        .ok_or_else(|| fail(FailCode::AuthFailed, "the user isn't UTF-8"))?;
    let (user, domain) = match auth {
        RdpAuth::Kerberos(k) => match kerberos_user(&user, &k.realm) {
            Some(name) => (name.to_owned(), k.realm.clone()),
            None => {
                return Err(fail(
                    FailCode::AuthFailed,
                    format!("the user must be USER or USER@{}", k.realm),
                ));
            }
        },
        RdpAuth::Ntlm | RdpAuth::Tls => ntlm_user(&user).ok_or_else(|| {
            fail(
                FailCode::AuthFailed,
                "the user must be USER, DOMAIN\\USER or USER@DOMAIN",
            )
        })?,
    };
    let password = Password::from_secret(password)
        .ok_or_else(|| fail(FailCode::AuthFailed, "the password isn't UTF-8"))?;
    Ok(Account {
        user,
        domain,
        password,
    })
}

/// How the round ended without an account.
#[derive(Debug)]
pub enum NoAccount {
    Failed(Failure),
    /// The session was stopped while it waited.
    Stopped,
}

/// Sends the round to the edge and waits `timeout_s` for its answer: the account, with the
/// session's target taking its user and domain.
pub async fn ask(
    out: &std::sync::mpsc::Sender<FromAdapter>,
    events: &mut UnboundedReceiver<Event>,
    target: &mut RdpTarget,
    auth: &RdpAuth,
    timeout_s: u32,
) -> Result<Account, NoAccount> {
    let _ = out.send(FromAdapter::AuthPrompt(prompt(target, auth)));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(u64::from(timeout_s));
    let timed_out = || {
        NoAccount::Failed(fail(
            FailCode::AuthTimeout,
            format!(
                "{}:{}: no answer to the sign-in prompt within {timeout_s} s",
                target.host, target.port
            ),
        ))
    };
    loop {
        let event = match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(event)) => event,
            Ok(None) => return Err(NoAccount::Stopped),
            Err(_) => return Err(timed_out()),
        };
        match event {
            Event::AuthAnswer { round: 1, answers } => {
                if answers.0.len() != 2 {
                    return Err(timed_out());
                }
                let account = account(auth, answers).map_err(NoAccount::Failed)?;
                target.user.clone_from(&account.user);
                target.domain.clone_from(&account.domain);
                return Ok(account);
            }
            Event::Stop => return Err(NoAccount::Stopped),
            // Input, acks and other rounds' answers before the session opens: nothing to do.
            _ => {}
        }
    }
}

/// A test's answers.
#[cfg(test)]
pub fn answers(texts: &[&str]) -> Answers {
    Answers(
        texts
            .iter()
            .map(|t| salsa_ipc::Secret::new(t.as_bytes().to_vec()))
            .collect(),
    )
}
