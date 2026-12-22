//! `salsa provider`: an operator sets up, replaces, lists and removes an LLM
//! provider from the command line. The key comes from stdin alone, goes to the vault, and is in no
//! output, audit entry or argument; each change is audited as `cli:UID`.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use salsa_control::Store;

const KEY: &str = "sk-ant-cli-test-0123456789";

/// `salsa provider ARGS --state-dir STATE` (but `kinds`), with `stdin` written to its stdin.
fn salsa(state: &std::path::Path, args: &[&str], stdin: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_salsa"));
    cmd.arg("provider").args(args);
    if args[0] != "kinds" {
        cmd.arg("--state-dir").arg(state);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that refuses before it reads stdin may have exited already: what it printed, and
    // its status, are what the caller checks (a broken pipe failed the test).
    match child.stdin.take().unwrap().write_all(stdin.as_bytes()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        written => written.unwrap(),
    }
    let out = child.wait_with_output().unwrap();
    for stream in [&out.stdout, &out.stderr] {
        assert!(
            !String::from_utf8_lossy(stream).contains(KEY),
            "salsa provider {args:?} printed the key"
        );
    }
    out
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn err(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    String::from_utf8(out.stderr.clone()).unwrap()
}

#[test]
fn an_operator_sets_up_lists_and_removes_a_provider() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let key_file = state.join("keys/vault/providers/claude.key");

    assert_eq!(
        ok(&salsa(&state, &["kinds"], "")),
        "anthropic\nopenai\ngemini\n"
    );

    // Set up, with the vendor's own address by default.
    let set = [
        "set",
        "claude",
        "--kind",
        "anthropic",
        "--model",
        "claude-opus-5-5",
    ];
    assert_eq!(
        ok(&salsa(&state, &set, &format!("{KEY}\n"))),
        "set up provider claude: anthropic, model claude-opus-5-5, base URL https://api.anthropic.com\n"
    );
    assert_eq!(std::fs::read_to_string(&key_file).unwrap(), KEY);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // A second set is refused without --replace, before the key is read.
    assert!(err(&salsa(&state, &set, "sk-ant-another-key\n")).contains("--replace"));
    assert_eq!(std::fs::read_to_string(&key_file).unwrap(), KEY);

    // Refused where it is typed: a kind the runner doesn't speak (clap's usage error), a short
    // key, an http:// base URL off loopback, a bad name.
    let mistral = salsa(
        &state,
        &["set", "mis", "--kind", "mistral", "--model", "m"],
        "",
    );
    assert_eq!(mistral.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&mistral.stderr)
            .contains("[possible values: anthropic, openai, gemini]")
    );
    // Every key refused (short, none, too long, a CR in it) is refused in the provider's words,
    // never the vault secret's (whose rule speaks of vnc and rdp targets).
    let long = "k".repeat(2000);
    for key in ["sk\n", "", &long, "sk-ant-0123\r456789\n"] {
        let refusal = err(&salsa(
            &state,
            &["set", "short", "--kind", "anthropic", "--model", "m"],
            key,
        ));
        assert_eq!(
            refusal,
            "salsa provider: the key of short must be 8 to 1024 bytes of UTF-8, with no NUL, CR or LF\n",
            "for a key of {} bytes",
            key.len()
        );
    }
    assert!(
        Store::open(&state)
            .unwrap()
            .provider("short")
            .unwrap()
            .is_none()
    );
    assert!(
        err(&salsa(
            &state,
            &[
                "set",
                "far",
                "--kind",
                "anthropic",
                "--model",
                "m",
                "--base-url",
                "http://10.0.0.1"
            ],
            &format!("{KEY}\n"),
        ))
        .contains("loopback")
    );
    assert!(
        err(&salsa(
            &state,
            &["set", "Bad", "--kind", "anthropic", "--model", "m"],
            &format!("{KEY}\n"),
        ))
        .contains("^[a-z0-9]")
    );

    // Replaced: a model, a gateway on loopback, a role, a new key.
    let replaced = ok(&salsa(
        &state,
        &[
            "set",
            "claude",
            "--kind",
            "anthropic",
            "--model",
            "claude-sonnet-5-5",
            "--base-url",
            "http://127.0.0.1:4000/gw",
            "--role",
            "ops",
            "--replace",
        ],
        "sk-ant-cli-test-new-key\n",
    ));
    assert!(
        replaced.starts_with("replaced provider claude:"),
        "{replaced}"
    );
    assert_eq!(
        std::fs::read_to_string(&key_file).unwrap(),
        "sk-ant-cli-test-new-key"
    );

    let listed: serde_json::Value =
        serde_json::from_str(&ok(&salsa(&state, &["list", "--json"], ""))).unwrap();
    let p = &listed["providers"][0];
    assert_eq!(
        (
            p["name"].as_str(),
            p["model"].as_str(),
            p["base_url"].as_str(),
            p["roles"].clone(),
            p["key_set"].as_bool()
        ),
        (
            Some("claude"),
            Some("claude-sonnet-5-5"),
            Some("http://127.0.0.1:4000/gw"),
            serde_json::json!(["ops"]),
            Some(true)
        )
    );
    assert_eq!(listed["providers"].as_array().unwrap().len(), 1);
    let table = ok(&salsa(&state, &["list"], ""));
    assert!(table.starts_with("NAME"), "{table}");
    assert!(table.contains("claude-sonnet-5-5"), "{table}");

    assert_eq!(
        ok(&salsa(&state, &["remove", "claude"], "")),
        "removed provider claude\n"
    );
    assert!(!key_file.exists());
    assert!(err(&salsa(&state, &["remove", "claude"], "")).contains("no provider named claude"));

    // Audited as the CLI's actor, the key in no entry.
    let entries = Store::open(&state).unwrap().audit_entries(0).unwrap();
    let actions: Vec<&str> = entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        actions,
        ["provider.set", "provider.set", "provider.removed"]
    );
    for e in &entries {
        assert!(e.actor.starts_with("cli:"), "{}", e.actor);
        assert!(
            !e.detail.to_string().contains("sk-ant-cli-test"),
            "{}",
            e.detail
        );
    }
}

/// A CA's certificate, in PEM.
fn ca_pem(name: &str) -> String {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    params.self_signed(&key).unwrap().pem()
}

#[test]
fn a_provider_trusts_the_ca_file_s_own_certificates() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let ca = ca_pem("Gateway CA");
    let file = dir.path().join("bundle.pem");
    std::fs::write(&file, format!("# the gateway's\n{ca}")).unwrap();
    let file_arg = file.to_str().unwrap();
    let set = |extra: &[&str]| {
        let mut args = vec![
            "set",
            "gw",
            "--kind",
            "anthropic",
            "--model",
            "claude-sonnet-5-5",
            "--base-url",
            "https://llm-gw.internal.example/anthropic",
        ];
        args.extend_from_slice(extra);
        salsa(&state, &args, &format!("{KEY}\n"))
    };
    assert_eq!(
        ok(&set(&["--ca-file", file_arg])),
        format!(
            "set up provider gw: anthropic, model claude-sonnet-5-5, base URL \
             https://llm-gw.internal.example/anthropic, trusting 1 CA certificate of {file_arg}\n"
        )
    );
    let stored = Store::open(&state)
        .unwrap()
        .provider("gw")
        .unwrap()
        .unwrap();
    let fingerprints = salsa_control::providers::ca_fingerprints(&ca);
    assert_eq!(
        salsa_control::providers::ca_fingerprints(&stored.settings.ca_certificates),
        fingerprints
    );
    let listed: serde_json::Value =
        serde_json::from_str(&ok(&salsa(&state, &["list", "--json"], ""))).unwrap();
    assert_eq!(
        listed["providers"][0]["ca_sha256"],
        serde_json::json!(fingerprints)
    );
    // The audit says which certificates, by their SHA-256.
    let entries = Store::open(&state).unwrap().audit_entries(0).unwrap();
    assert_eq!(
        entries[0].detail["ca_sha256"],
        serde_json::json!(fingerprints)
    );

    // Refused where it is typed, naming the flag and the file: not PEM, a key, no such file.
    let bad = dir.path().join("bad.pem");
    for (text, says) in [
        ("not a certificate".to_owned(), "must be PEM"),
        (
            format!("{ca}-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n"),
            "PRIVATE KEY block",
        ),
    ] {
        std::fs::write(&bad, text).unwrap();
        let said = err(&set(&["--ca-file", bad.to_str().unwrap(), "--replace"]));
        assert!(
            said.contains(&format!("--ca-file {}: the CA certificates", bad.display())),
            "{said}"
        );
        assert!(said.contains(says), "{said}");
    }
    let said = err(&set(&["--ca-file", "/no/such/ca.pem", "--replace"]));
    assert!(said.contains("--ca-file /no/such/ca.pem: "), "{said}");
    // Nothing refused was written.
    assert_eq!(
        Store::open(&state)
            .unwrap()
            .provider("gw")
            .unwrap()
            .unwrap(),
        stored
    );
}
