//! Logging in with more than a certificate, against `salsa serve --dev` and a russh test
//! server (`salsa_dev::testenv::AuthSshd`): a vaulted password, and keyboard-interactive prompts
//! relayed to the session's controller over SWP.

use std::io::{BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

use salsa_dev::term::Term;
use salsa_dev::testenv::{Account, AuthConfig, AuthMethod, AuthSshd, Round, RoundPrompt};

mod common;
use common::{STEP, refused};

/// An authsshd and a `salsa serve --dev` with targets on it.
struct Env {
    authsshd: AuthSshd,
    server: Child,
    swp: String,
    state: std::path::PathBuf,
    _stdout: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Env {
    /// `targets` are `(name, user, extra lines)`; `config` is the rest of the config file. Each
    /// account's principal `NAME/USER` is listed, and the authsshd trusts the server's user CA.
    fn start(accounts: AuthConfig, targets: &[(&str, &str, &str)], config: &str) -> Self {
        let authsshd = AuthSshd::start(&accounts).unwrap();
        let info = authsshd.info().clone();
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let mut text = config.to_owned();
        for (name, user, extra) in targets {
            text.push_str(&info.target_toml(name, user, extra));
            info.allow(&format!("{name}/{user}")).unwrap();
        }
        let file = dir.path().join("salsa.toml");
        std::fs::write(&file, text).unwrap();
        let (server, stdout, startup) = common::serve_dev(dir.path(), &file, |_| {});
        info.trust_state(&state).unwrap();
        Self {
            authsshd,
            server,
            swp: startup["swp"].as_str().unwrap().to_owned(),
            state,
            _stdout: stdout,
            _dir: dir,
        }
    }

    /// `salsa secret set NAME --target TARGET`, the value on stdin.
    fn secret_set(&self, name: &str, target: &str, value: &str, replace: bool) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_salsa"));
        cmd.args(["secret", "set", name, "--target", target, "--state-dir"])
            .arg(&self.state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if replace {
            cmd.arg("--replace");
        }
        let mut child = cmd.spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "{value}").unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The authsshd's `auth` lines, as `USER METHOD RESULT`.
    fn auth_summary(&self) -> Vec<String> {
        self.authsshd
            .info()
            .auth_lines()
            .unwrap()
            .iter()
            .filter(|l| l["event"] == "auth")
            .map(|l| {
                format!(
                    "{} {} {}",
                    l["user"].as_str().unwrap(),
                    l["method"].as_str().unwrap(),
                    l["result"].as_str().unwrap()
                )
            })
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

#[tokio::test]
async fn vaulted_password_logs_in_after_the_certificate() {
    let accounts = AuthConfig {
        accounts: vec![Account {
            user: "pw".into(),
            methods: vec![AuthMethod::Password],
            password: Some("vaulted-password-1".into()),
            rounds: Vec::new(),
            offers: Vec::new(),
            alone: Vec::new(),
        }],
    };
    let env = Env::start(
        accounts,
        &[("dev-password", "pw", "password_ref = \"dev-password\"")],
        "",
    );
    // The secret is set with the CLI while the server runs.
    env.secret_set("dev-password", "dev-password", "vaulted-password-1", false);
    let (mut term, _) = Term::open(&env.swp, true, "dev-password", 80, 24)
        .await
        .expect("opening dev-password");
    term.wait_text(salsa_dev::testenv::PROMPT, STEP)
        .await
        .unwrap();
    term.type_text("echo logged-''in\r").await.unwrap();
    term.wait_text("logged-in", STEP).await.unwrap();

    // The authsshd's log, in order: the connection, the certificate refused, the password.
    let lines = env.authsshd.info().auth_lines().unwrap();
    let events: Vec<&str> = lines.iter().map(|l| l["event"].as_str().unwrap()).collect();
    assert_eq!(events[..3], ["connect", "auth", "auth"]);
    assert_eq!(
        env.auth_summary(),
        ["pw publickey refused", "pw password accepted"]
    );
    assert!(
        lines[1]["key_id"]
            .as_str()
            .unwrap()
            .starts_with("user:dev/s:s-"),
        "{}",
        lines[1]
    );

    // A wrong value in the vault: auth_failed, after the authsshd refused it.
    env.secret_set("dev-password", "dev-password", "not-the-password", true);
    assert_eq!(
        refused(Term::open(&env.swp, true, "dev-password", 80, 24).await),
        "auth_failed"
    );
    assert_eq!(
        env.auth_summary()[2..],
        ["pw publickey refused", "pw password refused"]
    );
    // The log never holds the passwords.
    let log = std::fs::read_to_string(&env.authsshd.info().auth_log).unwrap();
    assert!(!log.contains("vaulted-password-1") && !log.contains("not-the-password"));
}

/// The answers to the test server's two prompts, which its log must never hold. Neither can turn
/// up there by chance: they were `314159` and `2468`, and a log line's timestamp, pid or port can
/// hold four digits in a row (a run failed on `2468`).
const CODE: &str = "otp-314159-code";
const PIN: &str = "pin-2468-secret";

#[tokio::test]
async fn keyboard_interactive_prompts_reach_the_controller() {
    let accounts = AuthConfig {
        accounts: vec![Account {
            user: "otp".into(),
            methods: vec![AuthMethod::Publickey, AuthMethod::KeyboardInteractive],
            password: None,
            rounds: vec![Round {
                name: "Second factor".into(),
                instruction: "Salsa's test server asks for a code and a PIN.\nTwo lines.".into(),
                prompts: vec![
                    RoundPrompt {
                        prompt: "Verification code: ".into(),
                        echo: true,
                        answer: CODE.into(),
                    },
                    RoundPrompt {
                        prompt: "PIN: ".into(),
                        echo: false,
                        answer: PIN.into(),
                    },
                ],
            }],
            offers: Vec::new(),
            alone: Vec::new(),
        }],
    };
    let env = Env::start(accounts, &[("dev-otp", "otp", "")], "");
    // The prompt reaches the controller over SWP, with its name, instruction and echo flags; the
    // answers open the session, and a shell runs.
    let client = salsa_dev::client::Client::attach(
        &env.swp,
        true,
        &salsa_dev::ticket::Launch::Open("dev-otp".into()),
    )
    .await
    .unwrap();
    let mut client = client;
    client
        .send(&salsa_proto::control::ControlMessage::Open(
            salsa_proto::control::Open {
                target: "dev-otp".into(),
                cols: Some(80),
                rows: Some(24),
                ..Default::default()
            },
        ))
        .await
        .unwrap();
    let prompt = loop {
        match tokio::time::timeout(STEP, client.recv())
            .await
            .unwrap()
            .unwrap()
        {
            salsa_dev::client::Event::Message(
                salsa_proto::control::ControlMessage::AuthPrompt(p),
            ) => break p,
            salsa_dev::client::Event::Message(salsa_proto::control::ControlMessage::Ping {
                nonce,
            }) => client
                .send(&salsa_proto::control::ControlMessage::Pong { nonce })
                .await
                .unwrap(),
            other => panic!("expected AuthPrompt, got {other:?}"),
        }
    };
    assert_eq!(
        prompt,
        salsa_proto::control::AuthPrompt {
            round: 1,
            prompts: vec!["Verification code: ".into(), "PIN: ".into()],
            echo: vec![true, false],
            name: Some("Second factor".into()),
            instruction: Some("Salsa's test server asks for a code and a PIN.\nTwo lines.".into()),
        }
    );
    let answer = |round: u64, answers: &[&str]| {
        salsa_proto::control::ControlMessage::AuthAnswer(salsa_proto::control::AuthAnswer {
            round,
            answers: answers
                .iter()
                .map(|&a| a.to_owned())
                .collect::<Vec<_>>()
                .into(),
        })
    };
    // A wrong count, and a wrong round: no_prompt, and the prompt stays.
    for wrong in [answer(1, &[CODE]), answer(2, &[CODE, PIN])] {
        client.send(&wrong).await.unwrap();
        match tokio::time::timeout(STEP, client.recv())
            .await
            .unwrap()
            .unwrap()
        {
            salsa_dev::client::Event::Message(salsa_proto::control::ControlMessage::Error {
                code,
                ..
            }) => assert_eq!(code, "no_prompt"),
            other => panic!("expected no_prompt, got {other:?}"),
        }
    }
    client.send(&answer(1, &[CODE, PIN])).await.unwrap();
    let mut term = salsa_dev::term::Term::opened(client, (80, 24))
        .await
        .expect("the answers open the session");
    term.wait_text(salsa_dev::testenv::PROMPT, STEP)
        .await
        .unwrap();
    term.type_text("echo after-''prompt\r").await.unwrap();
    term.wait_text("after-prompt", STEP).await.unwrap();

    // The authsshd saw the certificate first, then the round, then the answers.
    assert_eq!(
        env.auth_summary(),
        [
            "otp publickey partial",
            "otp keyboard-interactive prompted",
            "otp keyboard-interactive accepted"
        ]
    );
    let log = std::fs::read_to_string(&env.authsshd.info().auth_log).unwrap();
    assert!(!log.contains(CODE) && !log.contains(PIN), "{log}");
}
