//! `salsa-dev testenv authsshd`, with a russh client: each method chain,
//! wrong values, keyboard-interactive rounds with their echo flags and an empty round, the auth
//! log, a PTY shell and an exec.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse as Ki};
use russh::keys::{Certificate, PrivateKeyWithHashAlg};
use russh::{ChannelMsg, MethodKind};
use salsa_devkit::testenv::{
    Account, AuthConfig, AuthMethod, AuthSshd, AuthSshdInfo, Round, RoundPrompt,
};
use serde_json::Value;

struct Client {
    pin: String,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        Ok(key.fingerprint(russh::keys::HashAlg::Sha256).to_string() == self.pin)
    }
}

async fn connect(info: &AuthSshdInfo) -> client::Handle<Client> {
    let config = Arc::new(client::Config {
        nodelay: true,
        ..client::Config::default()
    });
    let pin = info.host_key_sha256.clone();
    tokio::time::timeout(
        Duration::from_secs(10),
        client::connect(config, ("127.0.0.1", info.port), Client { pin }),
    )
    .await
    .unwrap()
    .unwrap()
}

fn prompt(text: &str, echo: bool, answer: &str) -> RoundPrompt {
    RoundPrompt {
        prompt: text.into(),
        echo,
        answer: answer.into(),
    }
}

fn keygen(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

/// Signs `key`'s public key with `ca` as a user certificate.
fn certify(ca: &Path, key: &Path, id: &str, principals: &str, validity: &str) -> Certificate {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-s"])
        .arg(ca)
        .args(["-I", id, "-n", principals, "-V", validity])
        .arg(key.with_extension("pub"))
        .status()
        .unwrap();
    assert!(status.success());
    let cert = key.with_file_name(format!(
        "{}-cert.pub",
        key.file_name().unwrap().to_str().unwrap()
    ));
    russh::keys::load_openssh_certificate(cert).unwrap()
}

fn failure(result: AuthResult) -> (Vec<MethodKind>, bool) {
    match result {
        AuthResult::Failure {
            remaining_methods,
            partial_success,
        } => (remaining_methods.to_vec(), partial_success),
        AuthResult::Success => panic!("accepted"),
    }
}

fn ki_failure(response: Ki) -> (Vec<MethodKind>, bool) {
    match response {
        Ki::Failure {
            remaining_methods,
            partial_success,
        } => (remaining_methods.to_vec(), partial_success),
        other => panic!("{other:?}"),
    }
}

/// A round: its name, instruction, and prompts with their echo flags.
fn info_request(response: Ki) -> (String, String, Vec<(String, bool)>) {
    match response {
        Ki::InfoRequest {
            name,
            instructions,
            prompts,
        } => (
            name,
            instructions,
            prompts.into_iter().map(|p| (p.prompt, p.echo)).collect(),
        ),
        other => panic!("{other:?}"),
    }
}

/// Output, stderr and the exit status of a channel, until it closes.
async fn drain(channel: &mut russh::Channel<client::Msg>) -> (Vec<u8>, Vec<u8>, Option<u32>) {
    let (mut out, mut err, mut status) = (Vec::new(), Vec::new(), None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, channel.wait())
            .await
            .unwrap()
        {
            Some(ChannelMsg::Data { data }) => out.extend_from_slice(&data),
            Some(ChannelMsg::ExtendedData { data, ext: 1 }) => err.extend_from_slice(&data),
            Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
            Some(ChannelMsg::Close) | None => return (out, err, status),
            Some(_) => {}
        }
    }
}

/// Reads PTY output until it holds `want`.
async fn read_until(channel: &mut russh::Channel<client::Msg>, seen: &mut Vec<u8>, want: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(seen).contains(want) {
        match tokio::time::timeout_at(deadline, channel.wait()).await {
            Ok(Some(ChannelMsg::Data { data })) => seen.extend_from_slice(&data),
            Ok(Some(_)) => {}
            other => panic!(
                "no {want:?} in {:?}: {other:?}",
                String::from_utf8_lossy(seen)
            ),
        }
    }
}

fn auth_events(info: &AuthSshdInfo, conn: u64) -> Vec<Value> {
    info.auth_lines()
        .unwrap()
        .into_iter()
        .filter(|l| l["conn"] == conn)
        .collect()
}

/// The `auth` lines of connection `conn`, as `METHOD RESULT`, with `/ROUND/PROMPTS` when prompted.
fn auth_summary(info: &AuthSshdInfo, conn: u64) -> Vec<String> {
    auth_events(info, conn)
        .iter()
        .filter(|l| l["event"] == "auth")
        .map(|l| {
            let mut s = format!(
                "{} {} {}",
                l["user"].as_str().unwrap(),
                l["method"].as_str().unwrap(),
                l["result"].as_str().unwrap()
            );
            if l["result"] == "prompted" {
                s.push_str(&format!("/{}/{}", l["round"], l["prompts"]));
            }
            s
        })
        .collect()
}

#[tokio::test]
async fn authsshd_follows_its_accounts() {
    let config = AuthConfig {
        accounts: vec![
            Account {
                user: "cert".into(),
                methods: vec![AuthMethod::Publickey],
                password: None,
                rounds: Vec::new(),
                offers: Vec::new(),
                alone: Vec::new(),
            },
            Account {
                user: "otp".into(),
                methods: vec![AuthMethod::Publickey, AuthMethod::KeyboardInteractive],
                password: None,
                rounds: vec![Round {
                    name: String::new(),
                    instruction: "Salsa's test server asks for a code and a PIN.".into(),
                    prompts: vec![
                        prompt("Verification code: ", true, "314159"),
                        prompt("PIN: ", false, "2468"),
                    ],
                }],
                offers: Vec::new(),
                alone: vec!["agent:".into()],
            },
            Account {
                user: "pw".into(),
                methods: vec![AuthMethod::Password],
                password: Some("correct horse".into()),
                rounds: Vec::new(),
                offers: Vec::new(),
                alone: Vec::new(),
            },
            Account {
                user: "rounds".into(),
                methods: vec![AuthMethod::Password, AuthMethod::KeyboardInteractive],
                password: Some("first-password".into()),
                rounds: vec![
                    Round {
                        name: "One".into(),
                        instruction: String::new(),
                        prompts: vec![prompt("First: ", true, "a")],
                    },
                    Round {
                        name: "Nothing to ask".into(),
                        instruction: "line one\nline two".into(),
                        prompts: Vec::new(),
                    },
                    Round {
                        name: String::new(),
                        instruction: String::new(),
                        prompts: vec![prompt("Third: ", false, "")],
                    },
                ],
                offers: Vec::new(),
                alone: Vec::new(),
            },
            // As upstream OpenSSH's default lists methods: all it allows, after each answer.
            Account {
                user: "upstream".into(),
                methods: vec![AuthMethod::Password],
                password: Some("upstream-password".into()),
                rounds: Vec::new(),
                offers: vec![
                    AuthMethod::Publickey,
                    AuthMethod::Password,
                    AuthMethod::KeyboardInteractive,
                ],
                alone: Vec::new(),
            },
        ],
    };
    // The JSON form round-trips, and its rules hold.
    let json = config.to_json().to_string();
    assert_eq!(AuthConfig::parse(&json).unwrap(), config);
    for bad in [
        r#"{"accounts": [{"user": "u", "methods": ["password"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "password": "p"}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["keyboard-interactive"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["keyboard-interactive"], "rounds": []}]}"#,
        r#"{"accounts": [{"user": "u", "methods": []}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey", "publickey"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["hostbased"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "shell": "x"}]}"#,
        r#"{"accounts": [], "extra": 1}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "offers": ["hostbased"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "offers": ["password", "password"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "offers": "password"}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["password"], "password": "p", "alone": ["agent:"]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "alone": [""]}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"], "alone": "agent:"}]}"#,
        r#"{"accounts": [{"user": "u", "methods": ["publickey"]}, {"user": "u", "methods": ["publickey"]}]}"#,
    ] {
        assert!(AuthConfig::parse(bad).is_err(), "{bad}");
    }

    let server = AuthSshd::start(&config).unwrap();
    let info = server.info().clone();
    let keys = tempfile::tempdir().unwrap();
    let ca = keygen(keys.path(), "ca");
    let other_ca = keygen(keys.path(), "other-ca");
    std::fs::write(
        &info.user_ca_keys,
        std::fs::read_to_string(ca.with_extension("pub")).unwrap(),
    )
    .unwrap();
    std::fs::write(&info.principals, "t/cert\nt/otp\n").unwrap();
    let user_key = keygen(keys.path(), "user");
    let key = Arc::new(russh::keys::load_secret_key(&user_key, None).unwrap());
    let cert = |id: &str, principals: &str, validity: &str| {
        certify(&ca, &user_key, id, principals, validity)
    };
    let mut conn = 0;

    // A certificate alone: accepted, then a PTY shell that echoes and exits.
    conn += 1;
    let mut h = connect(&info).await;
    let auth = h
        .authenticate_openssh_cert("cert", key.clone(), cert("cert-id", "t/cert", "-5m:+1h"))
        .await
        .unwrap();
    assert!(auth.success());
    let mut channel = h.channel_open_session().await.unwrap();
    channel
        .request_pty(true, "xterm-256color", 100, 30, 0, 0, &[])
        .await
        .unwrap();
    channel.request_shell(true).await.unwrap();
    let mut seen = Vec::new();
    read_until(&mut channel, &mut seen, salsa_devkit::testenv::PROMPT).await;
    channel
        .data(&b"stty size; echo hel''lo\n"[..])
        .await
        .unwrap();
    read_until(&mut channel, &mut seen, "hello").await;
    read_until(&mut channel, &mut seen, "30 100").await;
    channel.data(&b"exit 7\n"[..]).await.unwrap();
    let (_, _, status) = drain(&mut channel).await;
    assert_eq!(status, Some(7));
    assert_eq!(auth_summary(&info, conn), ["cert publickey accepted"]);
    let events = auth_events(&info, conn);
    assert_eq!(events[0]["event"], "connect");
    assert_eq!(events[1]["key_id"], "cert-id");
    drop(h);

    // Refused certificates: a plain key, another CA's, a principal not listed, an expired one.
    // russh refuses an expired certificate itself, before the server sees it: no line for it.
    conn += 1;
    let mut h = connect(&info).await;
    let plain = PrivateKeyWithHashAlg::new(key.clone(), None);
    assert_eq!(
        failure(h.authenticate_publickey("cert", plain).await.unwrap()),
        (vec![MethodKind::PublicKey], false)
    );
    let foreign = certify(&other_ca, &user_key, "foreign", "t/cert", "-5m:+1h");
    for bad in [
        foreign,
        cert("unlisted", "t/nobody", "-5m:+1h"),
        cert("expired", "t/cert", "-2h:-1h"),
    ] {
        let result = h.authenticate_openssh_cert("cert", key.clone(), bad).await;
        assert!(!result.unwrap().success());
    }
    // A user with no account.
    let result = h.authenticate_password("nobody", "anything").await.unwrap();
    assert!(!result.success());
    assert_eq!(
        auth_summary(&info, conn),
        [
            "cert publickey refused",
            "cert publickey refused",
            "cert publickey refused",
            "nobody password refused"
        ]
    );
    drop(h);

    // Partial success after the certificate, then a round with its echo flags: a wrong answer
    // ends the attempt, and the next starts again from round 1.
    conn += 1;
    let mut h = connect(&info).await;
    // Keyboard-interactive before the certificate is refused, naming publickey.
    let early = h
        .authenticate_keyboard_interactive_start("otp", None)
        .await
        .unwrap();
    assert_eq!(ki_failure(early), (vec![MethodKind::PublicKey], false));
    let auth = h
        .authenticate_openssh_cert("otp", key.clone(), cert("otp-id", "t/otp", "-5m:+1h"))
        .await
        .unwrap();
    assert_eq!(failure(auth), (vec![MethodKind::KeyboardInteractive], true));
    let round = h
        .authenticate_keyboard_interactive_start("otp", None)
        .await
        .unwrap();
    assert_eq!(
        info_request(round),
        (
            String::new(),
            "Salsa's test server asks for a code and a PIN.".to_owned(),
            vec![
                ("Verification code: ".to_owned(), true),
                ("PIN: ".to_owned(), false)
            ]
        )
    );
    let wrong = h
        .authenticate_keyboard_interactive_respond(vec!["314159".into(), "0000".into()])
        .await
        .unwrap();
    assert_eq!(
        ki_failure(wrong),
        (vec![MethodKind::KeyboardInteractive], true)
    );
    let round = h
        .authenticate_keyboard_interactive_start("otp", None)
        .await
        .unwrap();
    assert_eq!(info_request(round).2.len(), 2);
    let done = h
        .authenticate_keyboard_interactive_respond(vec!["314159".into(), "2468".into()])
        .await
        .unwrap();
    assert!(matches!(done, Ki::Success), "{done:?}");
    assert_eq!(
        auth_summary(&info, conn),
        [
            "otp keyboard-interactive refused",
            "otp publickey partial",
            "otp keyboard-interactive prompted/1/2",
            "otp keyboard-interactive refused",
            "otp keyboard-interactive prompted/1/2",
            "otp keyboard-interactive accepted"
        ]
    );
    drop(h);

    // An agent's certificate (its key ID starts with one of the account's `alone`) passes the
    // account on its own: no round.
    conn += 1;
    let mut h = connect(&info).await;
    let auth = h
        .authenticate_openssh_cert(
            "otp",
            key.clone(),
            cert("agent:dev/s:s-1", "t/otp", "-5m:+1h"),
        )
        .await
        .unwrap();
    assert!(auth.success());
    assert_eq!(auth_summary(&info, conn), ["otp publickey accepted"]);
    drop(h);

    // A password: a wrong one, then the right one; an exec with stderr and its exit status.
    conn += 1;
    let mut h = connect(&info).await;
    assert_eq!(
        failure(h.authenticate_password("pw", "wrong horse").await.unwrap()),
        (vec![MethodKind::Password], false)
    );
    assert!(
        h.authenticate_password("pw", "correct horse")
            .await
            .unwrap()
            .success()
    );
    let mut channel = h.channel_open_session().await.unwrap();
    channel
        .exec(true, "echo out; echo err >&2; exit 3")
        .await
        .unwrap();
    let (out, err, status) = drain(&mut channel).await;
    assert_eq!(
        (out.as_slice(), err.as_slice()),
        (&b"out\n"[..], &b"err\n"[..])
    );
    assert_eq!(status, Some(3));
    assert_eq!(
        auth_summary(&info, conn),
        ["pw password refused", "pw password accepted"]
    );
    drop(h);

    // A password, then three rounds, the second with no prompts.
    conn += 1;
    let mut h = connect(&info).await;
    assert_eq!(
        failure(
            h.authenticate_password("rounds", "first-password")
                .await
                .unwrap()
        ),
        (vec![MethodKind::KeyboardInteractive], true)
    );
    let one = h
        .authenticate_keyboard_interactive_start("rounds", None)
        .await
        .unwrap();
    assert_eq!(
        info_request(one),
        (
            "One".to_owned(),
            String::new(),
            vec![("First: ".to_owned(), true)]
        )
    );
    let two = h
        .authenticate_keyboard_interactive_respond(vec!["a".into()])
        .await
        .unwrap();
    assert_eq!(
        info_request(two),
        (
            "Nothing to ask".to_owned(),
            "line one\nline two".to_owned(),
            vec![]
        )
    );
    let three = h
        .authenticate_keyboard_interactive_respond(vec![])
        .await
        .unwrap();
    assert_eq!(
        info_request(three),
        (
            String::new(),
            String::new(),
            vec![("Third: ".to_owned(), false)]
        )
    );
    let done = h
        .authenticate_keyboard_interactive_respond(vec![String::new()])
        .await
        .unwrap();
    assert!(matches!(done, Ki::Success), "{done:?}");
    assert_eq!(
        auth_summary(&info, conn),
        [
            "rounds password partial",
            "rounds keyboard-interactive prompted/1/1",
            "rounds keyboard-interactive prompted/2/0",
            "rounds keyboard-interactive prompted/3/1",
            "rounds keyboard-interactive accepted"
        ]
    );
    drop(h);

    // An account that offers more lists it after each refusal, the method at the cursor first;
    // an offered method out of turn is refused.
    conn += 1;
    let mut h = connect(&info).await;
    let upstream = vec![
        MethodKind::Password,
        MethodKind::PublicKey,
        MethodKind::KeyboardInteractive,
    ];
    let refused = h
        .authenticate_openssh_cert("upstream", key.clone(), cert("up", "t/upstream", "-5m:+1h"))
        .await
        .unwrap();
    assert_eq!(failure(refused), (upstream.clone(), false));
    let ki = h
        .authenticate_keyboard_interactive_start("upstream", None)
        .await
        .unwrap();
    assert_eq!(ki_failure(ki), (upstream.clone(), false));
    let wrong = h
        .authenticate_password("upstream", "not-the-password")
        .await
        .unwrap();
    assert_eq!(failure(wrong), (upstream, false));
    assert!(
        h.authenticate_password("upstream", "upstream-password")
            .await
            .unwrap()
            .success()
    );
    assert_eq!(
        auth_summary(&info, conn),
        [
            "upstream publickey refused",
            "upstream keyboard-interactive refused",
            "upstream password refused",
            "upstream password accepted"
        ]
    );
    drop(h);

    // Every connection's disconnect is logged, and no line holds a password or an answer.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while auth_events(&info, conn).last().map(|l| l["event"].clone()) != Some("disconnect".into()) {
        assert!(std::time::Instant::now() < deadline, "no disconnect line");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Each line as written, less the two numbers every line has (`t_ms`, a 13-digit time, holds
    // a 4-digit answer by chance about once in a thousand lines): every other field is searched.
    let log = std::fs::read_to_string(&info.auth_log)
        .unwrap()
        .lines()
        .map(|line| {
            let mut v: Value = serde_json::from_str(line).unwrap();
            let fields = v.as_object_mut().expect("a log line is an object");
            assert!(fields.remove("t_ms").is_some_and(|t| t.is_u64()), "{line}");
            assert!(fields.remove("conn").is_some_and(|c| c.is_u64()), "{line}");
            v.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    for secret in [
        "correct horse",
        "wrong horse",
        "first-password",
        "upstream-password",
        "not-the-password",
        "314159",
        "2468",
    ] {
        assert!(!log.contains(secret), "{secret} is in the auth log");
    }
    for line in info.auth_lines().unwrap() {
        assert!(line["t_ms"].as_u64().unwrap() > 1_700_000_000_000);
        assert!(line["conn"].as_u64().unwrap() >= 1);
    }
    server.stop();
}
