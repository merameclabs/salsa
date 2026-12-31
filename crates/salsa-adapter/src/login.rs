//! Logging in: after the host check, the session tries these methods
//! in order, each at most once per connection, moving on to the next one the server allows:
//! 1. `publickey`, with the session's certificate;
//! 2. `password`, with the target's vaulted password, when the session has one;
//! 3. `keyboard-interactive`, in terminal sessions only: each round of the target's prompts is
//!    sanitized, bounded, and relayed to the session's controller ([`Relay`]), whose answers go
//!    back to the target. Agent sessions never start it.
//!
//! [`Chain`] decides the order from the server's answers alone. Passwords and answers stay
//! [`salsa_ipc::Secret`]s; the `String`s russh needs are made just before each call and zeroized after it.

use std::time::Duration;

use russh::MethodSet;
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse, Prompt};
use salsa_ipc::{
    Answers, AuthPrompt, FailCode, FromAdapter, MAX_AUTH_INSTRUCTION_BYTES, MAX_AUTH_NAME_BYTES,
    MAX_AUTH_PROMPTS, MAX_AUTH_ROUNDS, MAX_PROMPT_BYTES, NamedSecret, PromptLine,
};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::{Client, Failure, fail};

/// What a session may log in with beyond its certificate.
pub(crate) struct Login {
    /// The target's vaulted password.
    pub(crate) password: Option<NamedSecret>,
    /// Terminal sessions relay keyboard-interactive prompts; agent sessions have none.
    pub(crate) prompts: Option<Relay>,
}

/// The way to the controller and back, for keyboard-interactive prompts.
pub(crate) struct Relay {
    out: std::sync::mpsc::Sender<FromAdapter>,
    /// `ToAdapter::AuthAnswer`s, as the IPC reader receives them: the round and the answers.
    answers: mpsc::UnboundedReceiver<(u32, Answers)>,
    /// How long a prompt waits for its answer.
    timeout: Duration,
    /// The rounds relayed so far.
    rounds: u32,
}

impl Relay {
    pub(crate) fn new(
        out: std::sync::mpsc::Sender<FromAdapter>,
        answers: mpsc::UnboundedReceiver<(u32, Answers)>,
        timeout: Duration,
    ) -> Self {
        Self {
            out,
            answers,
            timeout,
            rounds: 0,
        }
    }

    /// Relays a round of prompts and waits for its answers: one per prompt, for this round, within
    /// the timeout. Other answers are dropped with a warn line.
    async fn ask(&mut self, mut prompt: AuthPrompt, addr: &str) -> Result<Answers, Failure> {
        self.rounds += 1;
        let round = self.rounds;
        prompt.round = round;
        let count = prompt.prompts.len();
        if self.out.send(FromAdapter::AuthPrompt(prompt)).is_err() {
            return Err(fail(FailCode::Internal, "the IPC writer is gone"));
        }
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            match tokio::time::timeout_at(deadline, self.answers.recv()).await {
                Ok(Some((r, answers))) if r == round && answers.0.len() == count => {
                    return Ok(answers);
                }
                Ok(Some((r, answers))) => tracing::warn!(
                    round = r,
                    answers = answers.0.len(),
                    expected_round = round,
                    expected_answers = count,
                    "dropping an answer that doesn't answer the prompt"
                ),
                Ok(None) => return Err(fail(FailCode::Internal, "the edge went away")),
                Err(_) => {
                    let timeout_s = self.timeout.as_secs();
                    tracing::warn!(round, timeout_s, "auth prompt timed out");
                    return Err(fail(
                        FailCode::AuthTimeout,
                        format!("{addr}: no answer to the target's prompt within {timeout_s} s"),
                    ));
                }
            }
        }
    }
}

/// An authentication method the chain tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Publickey,
    Password,
    KeyboardInteractive,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Publickey => "publickey",
            Self::Password => "password",
            Self::KeyboardInteractive => "keyboard-interactive",
        }
    }
}

/// The server's answer to one attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Success,
    /// `remaining` is what the server allows next, by name; `partial` that it accepted the
    /// method and wants another.
    Failure {
        remaining: Vec<String>,
        partial: bool,
    },
}

impl From<AuthResult> for Outcome {
    fn from(result: AuthResult) -> Self {
        match result {
            AuthResult::Success => Self::Success,
            AuthResult::Failure {
                remaining_methods,
                partial_success,
            } => Self::failure(&remaining_methods, partial_success),
        }
    }
}

impl Outcome {
    pub(crate) fn failure(remaining: &MethodSet, partial: bool) -> Self {
        Self::Failure {
            remaining: remaining.iter().map(String::from).collect(),
            partial,
        }
    }

    /// `success`, `partial` or `failure`, for the `auth method` line.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure { partial: true, .. } => "partial",
            Self::Failure { .. } => "failure",
        }
    }
}

/// The method chain, as a pure function of the server's answers.
#[derive(Debug, Clone)]
pub struct Chain {
    password: bool,
    interactive: bool,
    tried: Vec<Method>,
    /// The server's last `remaining_methods`.
    allowed: Vec<String>,
    /// The server's last answer accepted the method and wants another.
    partial: bool,
    /// The server refused something Salsa holds: a password, or a certificate for a host that
    /// takes publickey (it still lists publickey after refusing it). A host that doesn't take
    /// publickey at all never saw what Salsa holds.
    refused: bool,
}

impl Chain {
    /// `password`: the session has one. `interactive`: a terminal session, which may relay
    /// prompts.
    pub fn new(password: bool, interactive: bool) -> Self {
        Self {
            password,
            interactive,
            tried: Vec::new(),
            allowed: Vec::new(),
            partial: false,
            refused: false,
        }
    }

    /// The next method to try: the certificate first, then the first untried method this
    /// session can use that the server's last answer allows. `None` when none is left.
    pub fn next(&self) -> Option<Method> {
        if self.tried.is_empty() {
            return Some(Method::Publickey);
        }
        [
            (Method::Password, self.password),
            (Method::KeyboardInteractive, self.interactive),
        ]
        .into_iter()
        .filter(|&(m, usable)| usable && !self.tried.contains(&m))
        .map(|(m, _)| m)
        .find(|m| self.allowed.iter().any(|a| a == m.as_str()))
    }

    /// Records an attempt's outcome; true if the session is logged in.
    pub fn record(&mut self, method: Method, outcome: &Outcome) -> bool {
        self.tried.push(method);
        match outcome {
            Outcome::Success => true,
            Outcome::Failure { remaining, partial } => {
                self.refused |= !partial
                    && (method != Method::Publickey
                        || remaining.iter().any(|m| m == Method::Publickey.as_str()));
                self.allowed = remaining.clone();
                self.partial = *partial;
                false
            }
        }
    }

    /// Why the session failed once no method is left: `addr` is `HOST:PORT`, `principal` the
    /// certificate's `TARGET/USER`. An agent session's ends with [`salsa_ipc::NEEDS_A_PERSON`]
    /// only when the host refused nothing Salsa holds and would go on to keyboard-interactive:
    /// Test connection reads that as a sign-in it can't try, so a refused certificate or password
    /// never ends that way, whatever else the host allows.
    pub fn message(&self, addr: &str, user: &str, principal: &str) -> String {
        let last = self.tried.last().copied();
        let mut message = if self.partial && last == Some(Method::Publickey) {
            format!(
                "{addr} took the certificate for {user} (principal {principal}) and asks for {}",
                self.allowed.join(", ")
            )
        } else if self.partial && last == Some(Method::Password) {
            format!(
                "{addr} took the password for {user} and asks for {}",
                self.allowed.join(", ")
            )
        } else if self.tried == [Method::Publickey] {
            format!("{addr} refused the certificate for {user} (principal {principal})")
        } else {
            let tried: Vec<String> = self
                .tried
                .iter()
                .map(|m| match m {
                    Method::Publickey => format!("publickey (certificate for {principal})"),
                    other => other.as_str().to_owned(),
                })
                .collect();
            let allowed = if self.allowed.is_empty() {
                "nothing more".to_owned()
            } else {
                self.allowed.join(", ")
            };
            format!(
                "{addr} refused {user}: tried {}; it allows {allowed}",
                tried.join(", ")
            )
        };
        if !self.interactive
            && !self.refused
            && self
                .allowed
                .iter()
                .any(|a| a == Method::KeyboardInteractive.as_str())
        {
            message.push_str("; ");
            message.push_str(salsa_ipc::NEEDS_A_PERSON);
        }
        message
    }
}

/// Logs in after the certificate's attempt: tries each method the chain names, and logs `auth
/// method` for each. `certificate` is the first attempt's outcome.
pub(crate) async fn authenticate(
    handle: &mut Handle<Client>,
    user: &str,
    addr: &str,
    principal: &str,
    certificate: Outcome,
    mut login: Login,
) -> Result<(), Failure> {
    let mut chain = Chain::new(login.password.is_some(), login.prompts.is_some());
    let mut outcome = Some(certificate);
    while let Some(method) = chain.next() {
        let result = match method {
            Method::Publickey => outcome.take().expect("the certificate is tried first"),
            Method::Password => {
                let secret = login.password.as_ref().expect("the chain needs a password");
                // russh takes a String: ours is zeroized when the call returns.
                let password =
                    Zeroizing::new(String::from_utf8_lossy(secret.value.expose()).into_owned());
                handle
                    .authenticate_password(user, password.as_str())
                    .await
                    .map_err(|e| unreachable(addr, e))?
                    .into()
            }
            Method::KeyboardInteractive => {
                let relay = login.prompts.as_mut().expect("the chain needs a relay");
                keyboard_interactive(handle, user, addr, relay).await?
            }
        };
        tracing::info!(
            method = method.as_str(),
            result = result.as_str(),
            "auth method"
        );
        if chain.record(method, &result) {
            return Ok(());
        }
    }
    Err(fail(
        FailCode::AuthFailed,
        chain.message(addr, user, principal),
    ))
}

/// One keyboard-interactive attempt: every round is checked, an empty one answered at once, and
/// the others relayed to the controller.
async fn keyboard_interactive(
    handle: &mut Handle<Client>,
    user: &str,
    addr: &str,
    relay: &mut Relay,
) -> Result<Outcome, Failure> {
    let limits = |what: String| {
        fail(
            FailCode::AuthFailed,
            format!(
                "{addr}: the target's keyboard-interactive request breaks Salsa's limits ({what})"
            ),
        )
    };
    let mut response = handle
        .authenticate_keyboard_interactive_start(user, None)
        .await
        .map_err(|e| unreachable(addr, e))?;
    let mut requests = 0;
    loop {
        let (name, instructions, prompts) = match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(Outcome::Success),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => return Ok(Outcome::failure(&remaining_methods, partial_success)),
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => (name, instructions, prompts),
        };
        requests += 1;
        if requests > MAX_AUTH_ROUNDS {
            return Err(limits(format!("more than {MAX_AUTH_ROUNDS} rounds")));
        }
        let round = check_round(&name, &instructions, &prompts).map_err(limits)?;
        // russh takes the Strings, so Salsa keeps no copy of them; the relay's `Secret`s are
        // zeroized when this round ends.
        let answers: Vec<String> = match round {
            None => Vec::new(),
            Some(round) => relay
                .ask(round, addr)
                .await?
                .0
                .iter()
                .map(|a| String::from_utf8_lossy(a.expose()).into_owned())
                .collect(),
        };
        response = handle
            .authenticate_keyboard_interactive_respond(answers)
            .await
            .map_err(|e| unreachable(addr, e))?;
    }
}

/// The target's connection failed while logging in.
fn unreachable(addr: &str, e: russh::Error) -> Failure {
    fail(
        FailCode::TargetUnreachable,
        format!("{addr}: authenticating: {e}"),
    )
}

/// A round, sanitized and checked against Salsa's limits: `None` for a round with no prompts,
/// which is answered at once and never relayed. The error says which limit it breaks.
pub fn check_round(
    name: &str,
    instructions: &str,
    prompts: &[Prompt],
) -> Result<Option<AuthPrompt>, String> {
    if prompts.len() > MAX_AUTH_PROMPTS {
        return Err(format!(
            "{} prompts; at most {MAX_AUTH_PROMPTS}",
            prompts.len()
        ));
    }
    let name = sanitize(name, false);
    let instruction = sanitize(instructions, true);
    let prompts: Vec<PromptLine> = prompts
        .iter()
        .map(|p| PromptLine {
            text: sanitize(&p.prompt, false),
            echo: p.echo,
        })
        .collect();
    if let Some(p) = prompts.iter().find(|p| p.text.len() > MAX_PROMPT_BYTES) {
        return Err(format!(
            "a prompt of {} bytes; at most {MAX_PROMPT_BYTES}",
            p.text.len()
        ));
    }
    if name.len() > MAX_AUTH_NAME_BYTES {
        return Err(format!(
            "a name of {} bytes; at most {MAX_AUTH_NAME_BYTES}",
            name.len()
        ));
    }
    if instruction.len() > MAX_AUTH_INSTRUCTION_BYTES {
        return Err(format!(
            "an instruction of {} bytes; at most {MAX_AUTH_INSTRUCTION_BYTES}",
            instruction.len()
        ));
    }
    if prompts.is_empty() {
        return Ok(None);
    }
    Ok(Some(AuthPrompt {
        round: 0,
        name,
        instruction,
        prompts,
    }))
}

/// A target-supplied string without its control characters: C0 controls other than HT (and LF,
/// when `keep_lf`), DEL, and the C1 controls.
pub fn sanitize(text: &str, keep_lf: bool) -> String {
    text.chars()
        .filter(|&c| match c {
            '\t' => true,
            '\n' => keep_lf,
            c => !c.is_control(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(remaining: &[&str], partial: bool) -> Outcome {
        Outcome::Failure {
            remaining: remaining.iter().map(|&m| m.to_owned()).collect(),
            partial,
        }
    }

    /// Runs the chain against the server's answers, in order: the methods tried, and whether it
    /// logged in.
    fn run(chain: &mut Chain, answers: &[Outcome]) -> (Vec<Method>, bool) {
        let mut tried = Vec::new();
        let mut answers = answers.iter();
        while let Some(method) = chain.next() {
            tried.push(method);
            let answer = answers
                .next()
                .expect("the chain asked more than the server answered");
            if chain.record(method, answer) {
                return (tried, true);
            }
        }
        (tried, false)
    }

    const ADDR: &str = "127.0.0.1:2222";
    const PRINCIPAL: &str = "dev-otp/otp";
    use Method::{KeyboardInteractive as Ki, Password as Pw, Publickey as Pk};

    #[test]
    fn auth_chain_tries_each_method_once() {
        let all = ["publickey", "password", "keyboard-interactive"];

        // The certificate alone, accepted.
        let mut chain = Chain::new(true, true);
        assert_eq!(run(&mut chain, &[Outcome::Success]), (vec![Pk], true));

        // The order: the certificate, then the password, then keyboard-interactive, whatever
        // order the server lists them in.
        let mut chain = Chain::new(true, true);
        let answers = [
            failure(&["keyboard-interactive", "password"], false),
            failure(&all, false),
            Outcome::Success,
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw, Ki], true));

        // Partial success needs no special case: the next method the server allows.
        let mut chain = Chain::new(true, true);
        let answers = [failure(&["password"], true), Outcome::Success];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw], true));
        let mut chain = Chain::new(false, true);
        let answers = [failure(&["keyboard-interactive"], true), Outcome::Success];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Ki], true));
        // Password, then a prompt (the password accepted partly).
        let mut chain = Chain::new(true, true);
        let answers = [
            failure(&["password"], false),
            failure(&["keyboard-interactive"], true),
            Outcome::Success,
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw, Ki], true));

        // No password without one: the failure's message, since nothing else could be tried.
        let mut chain = Chain::new(false, true);
        assert_eq!(
            run(&mut chain, &[failure(&["password"], false)]),
            (vec![Pk], false)
        );
        assert_eq!(
            chain.message(ADDR, "otp", PRINCIPAL),
            "127.0.0.1:2222 refused the certificate for otp (principal dev-otp/otp)"
        );

        // No keyboard-interactive in agent sessions, and a message that says why.
        let mut chain = Chain::new(false, false);
        assert_eq!(
            run(&mut chain, &[failure(&["keyboard-interactive"], true)]),
            (vec![Pk], false)
        );
        assert_eq!(
            chain.message(ADDR, "otp", PRINCIPAL),
            "127.0.0.1:2222 took the certificate for otp (principal dev-otp/otp) and asks for \
             keyboard-interactive; keyboard-interactive needs a person, and agent sessions don't \
             answer prompts"
        );
        // A certificate refused outright, with keyboard-interactive the host's fallback.
        let mut chain = Chain::new(false, false);
        assert_eq!(
            run(&mut chain, &[failure(&["keyboard-interactive"], false)]),
            (vec![Pk], false)
        );
        assert_eq!(
            chain.message(ADDR, "otp", PRINCIPAL),
            format!(
                "127.0.0.1:2222 refused the certificate for otp (principal dev-otp/otp); {}",
                salsa_ipc::NEEDS_A_PERSON
            )
        );
        let mut chain = Chain::new(true, false);
        let answers = [
            failure(&["password", "keyboard-interactive"], false),
            failure(&["keyboard-interactive"], true),
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw], false));
        assert_eq!(
            chain.message(ADDR, "pw", "dev-pw/pw"),
            "127.0.0.1:2222 took the password for pw and asks for keyboard-interactive; \
             keyboard-interactive needs a person, and agent sessions don't answer prompts"
        );

        // Upstream OpenSSH's default lists every method it allows after a refusal. What Salsa
        // holds refused there is refused, never a question for a person, though the host would
        // go on to keyboard-interactive: a refused password...
        let upstream = ["publickey", "password", "keyboard-interactive"];
        let mut chain = Chain::new(true, false);
        let answers = [failure(&upstream, false), failure(&upstream, false)];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw], false));
        assert_eq!(
            chain.message(ADDR, "pw", "dev-pw/pw"),
            "127.0.0.1:2222 refused pw: tried publickey (certificate for dev-pw/pw), password; \
             it allows publickey, password, keyboard-interactive"
        );
        // ...a refused certificate (it still takes publickey)...
        let mut chain = Chain::new(false, false);
        assert_eq!(
            run(&mut chain, &[failure(&upstream, false)]),
            (vec![Pk], false)
        );
        assert_eq!(
            chain.message(ADDR, "u", "t/u"),
            "127.0.0.1:2222 refused the certificate for u (principal t/u)"
        );
        // ...and a password refused after the certificate was taken.
        let mut chain = Chain::new(true, false);
        let answers = [
            failure(&["password", "keyboard-interactive"], true),
            failure(&["password", "keyboard-interactive"], false),
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw], false));
        assert!(
            !chain
                .message(ADDR, "u", "t/u")
                .ends_with(salsa_ipc::NEEDS_A_PERSON),
            "{}",
            chain.message(ADDR, "u", "t/u")
        );
        // A person's session asks them instead, so its message never says it can't.
        let mut chain = Chain::new(false, true);
        let answers = [
            failure(&["keyboard-interactive"], true),
            failure(&[], false),
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Ki], false));
        assert!(
            !chain.message(ADDR, "u", "t/u").contains("needs a person"),
            "{}",
            chain.message(ADDR, "u", "t/u")
        );

        // Each method at most once, even when the server allows it again.
        let mut chain = Chain::new(true, true);
        let answers = [
            failure(&["password"], false),
            failure(&["password", "publickey"], false),
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw], false));
        assert_eq!(
            chain.message(ADDR, "pw", "dev-pw/pw"),
            "127.0.0.1:2222 refused pw: tried publickey (certificate for dev-pw/pw), password; \
             it allows password, publickey"
        );
        let mut chain = Chain::new(true, true);
        let answers = [
            failure(&all, false),
            failure(&all, false),
            failure(&all, false),
        ];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw, Ki], false));
        assert_eq!(
            chain.message(ADDR, "u", "t/u"),
            "127.0.0.1:2222 refused u: tried publickey (certificate for t/u), password, \
             keyboard-interactive; it allows publickey, password, keyboard-interactive"
        );
        // A server that allows nothing more.
        let mut chain = Chain::new(true, true);
        let answers = [failure(&["password"], false), failure(&[], false)];
        assert_eq!(run(&mut chain, &answers), (vec![Pk, Pw], false));
        assert!(
            chain.message(ADDR, "u", "t/u").ends_with(
                "tried publickey (certificate for t/u), password; it allows nothing more"
            ),
            "{}",
            chain.message(ADDR, "u", "t/u")
        );
        // Methods the session can't use (none, hostbased) are never tried.
        let mut chain = Chain::new(true, true);
        assert_eq!(
            run(
                &mut chain,
                &[failure(&["none", "hostbased", "gssapi-with-mic"], false)]
            ),
            (vec![Pk], false)
        );
    }

    fn prompt(text: &str, echo: bool) -> Prompt {
        Prompt {
            prompt: text.into(),
            echo,
        }
    }

    #[test]
    fn prompts_are_sanitized_and_bounded() {
        // Each kind of control character goes; HT stays, and LF stays in the instruction only.
        let dirty = "a\u{0}b\u{7}c\u{1b}[31md\re\tf\ng\u{7f}h\u{80}i\u{9b}j\u{9f}k\u{a0}l";
        assert_eq!(sanitize(dirty, false), "abc[31mde\tfghijk\u{a0}l");
        assert_eq!(sanitize(dirty, true), "abc[31mde\tf\nghijk\u{a0}l");
        assert_eq!(sanitize("one\ntwo\r\n", true), "one\ntwo\n");
        assert_eq!(sanitize("one\ntwo", false), "onetwo");
        let round = check_round(
            "Na\u{1b}me\n",
            "Line one\u{7}\nLine two",
            &[prompt("Code:\u{9b} ", true), prompt("PIN:\n ", false)],
        )
        .unwrap()
        .unwrap();
        assert_eq!(round.name, "Name");
        assert_eq!(round.instruction, "Line one\nLine two");
        assert_eq!(
            round.prompts,
            [
                PromptLine {
                    text: "Code: ".into(),
                    echo: true
                },
                PromptLine {
                    text: "PIN: ".into(),
                    echo: false
                }
            ]
        );

        // Empty rounds are answered, not relayed.
        assert_eq!(check_round("", "", &[]), Ok(None));
        assert_eq!(check_round("name", "an instruction", &[]), Ok(None));

        // Each limit at its edge, after sanitizing.
        let eight: Vec<Prompt> = (0..8).map(|i| prompt(&format!("p{i}"), false)).collect();
        assert_eq!(
            check_round("", "", &eight).unwrap().unwrap().prompts.len(),
            8
        );
        let nine: Vec<Prompt> = (0..9).map(|i| prompt(&format!("p{i}"), false)).collect();
        assert_eq!(
            check_round("", "", &nine),
            Err("9 prompts; at most 8".into())
        );
        let p1024 = "p".repeat(1024);
        assert!(
            check_round("", "", &[prompt(&p1024, true)])
                .unwrap()
                .is_some()
        );
        // Control characters don't count.
        assert!(check_round("", "", &[prompt(&format!("{p1024}\u{1b}\u{7}"), true)]).is_ok());
        assert_eq!(
            check_round("", "", &[prompt(&"p".repeat(1025), true)]),
            Err("a prompt of 1025 bytes; at most 1024".into())
        );
        let one = [prompt("Code: ", true)];
        assert!(check_round(&"n".repeat(256), "", &one).is_ok());
        assert_eq!(
            check_round(&"n".repeat(257), "", &one),
            Err("a name of 257 bytes; at most 256".into())
        );
        assert!(check_round("", &"i".repeat(4096), &one).is_ok());
        assert_eq!(
            check_round("", &"i".repeat(4097), &one),
            Err("an instruction of 4097 bytes; at most 4096".into())
        );
        // An empty round is bounded too.
        assert!(check_round(&"n".repeat(257), "", &[]).is_err());
        // Multi-byte characters count in bytes.
        assert!(check_round("", "", &[prompt(&"é".repeat(513), true)]).is_err());
    }
}
