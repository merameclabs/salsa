//! The settings document both ways: every kind and alternative
//! written and read back normalized, and the CLI's flags and the document checked alike.

use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};

use super::*;
use crate::inventory::AdminRefusal;
use crate::rdp_login::RdpLoginInput;
use crate::store::Store;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const CA: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvJ7zBHQ/WZUNvyK40kqkDdFH3XvDpYBDzaV4LQ8Ksj";
const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn ssh(name: &str) -> Value {
    json!({"name": name, "kind": "ssh", "address": {"type": "tcp", "host": "10.0.0.5", "port": 22},
           "user": "deploy", "host_trust": {"type": "pin", "sha256": PIN}, "password_ref": null,
           "max_sessions": 10, "sudo_path": "/usr/bin/sudo", "osc52": "deny",
           "osc8_schemes": ["http", "https"], "files": "both", "roles": ["ops"], "tags": []})
}

fn vnc(name: &str) -> Value {
    json!({"name": name, "kind": "vnc", "address": {"type": "tcp", "host": "10.0.0.6", "port": 5900},
           "user": null, "password_ref": "desk-pw", "cert_sha256": null, "cert_ca": null,
           "clipboard": {"mode": "both", "max_bytes": 1048576,
                         "formats": "text-html-image", "max_image_bytes": 8388608},
           "files": "both", "files_via": null, "roles": [], "tags": []})
}

fn rdp(name: &str) -> Value {
    json!({"name": name, "kind": "rdp",
           "address": {"type": "tcp", "host": "win1.corp.example", "port": 3389},
           "cert_sha256": HEX,
           "login": {"auth": {"type": "kerberos", "realm": "CORP.EXAMPLE",
                              "kdc": "tcp://kdc.corp.example", "kdc_cert_sha256": null,
                              "spn_host": null},
                     "credentials": {"type": "vault", "user": "svc", "password_ref": "win-pw"},
                     "logon": "restricted-admin"},
           "clipboard": {"mode": "to-remote", "max_bytes": 4096, "formats": "text-image",
                         "max_image_bytes": 65536},
           "files": "download", "files_via": null, "audio": "off", "class": "lean", "session_hosts": [],
           "roles": ["lab", "ops"], "tags": ["prod"]})
}

/// A test CA's certificate, in PEM: a vnc target's `cert_ca`.
fn ca_pem() -> String {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.self_signed(&key).unwrap().pem().trim().to_owned()
}

fn with(mut doc: Value, pointer: &str, value: Value) -> Value {
    *doc.pointer_mut(pointer).unwrap() = value;
    doc
}

/// Writes `doc` through the store as `alice`, then reads it back: its document and tag.
fn round_trip(store: &mut Store, doc: &Value) -> (Value, String) {
    let name = doc["name"].as_str().unwrap();
    let entry = check(doc, name).unwrap_or_else(|p| panic!("{doc}: {p:?}"));
    assert_eq!(entry.source, Source::Api);
    let (_, written) = store
        .put_target_if(&entry, &Precondition::Absent, "u-alice", 1_800_000_000)
        .unwrap();
    let read = store.admin_target(name).unwrap().unwrap();
    assert_eq!(read, written);
    let settings = document(&read.entry);
    (settings.clone(), etag(&settings))
}

#[test]
fn a_target_settings_document_round_trips_for_every_kind() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let ws = json!({"type": "websocket", "url": "wss://a.example/ssh",
                    "headers": [{"name": "x-token", "secret_ref": "tok-1"}], "cert_sha256": null});
    let ntlm_prompt = json!({"auth": {"type": "ntlm"}, "credentials": {"type": "prompt"},
                             "logon": "delegate"});
    let ntlm_vault = json!({"auth": {"type": "ntlm"},
                            "credentials": {"type": "vault", "user": "CORP\\svc", "password_ref": "p"},
                            "logon": "delegate"});
    let proxy = with(
        with(
            rdp("r-proxy"),
            "/login/auth/kdc",
            json!("https://kdc.corp.example/KdcProxy"),
        ),
        "/login/auth/kdc_cert_sha256",
        json!(HEX),
    );
    let exact = [
        ssh("s-pin"),
        with(
            ssh("s-ca"),
            "/host_trust",
            json!({"type": "ca", "public_key": CA}),
        ),
        with(
            with(ssh("s-ws"), "/address", ws.clone()),
            "/password_ref",
            json!("ssh-pw"),
        ),
        with(
            with(ssh("s-osc"), "/osc52", json!("allow-write")),
            "/osc8_schemes",
            json!(["https", "ftp"]),
        ),
        vnc("v-tcp"),
        with(vnc("v-tls"), "/cert_sha256", json!(HEX)),
        with(vnc("v-ca"), "/cert_ca", json!(ca_pem())),
        with(vnc("v-web-pki"), "/cert_ca", json!("webpki")),
        with(
            with(
                vnc("v-ws"),
                "/address",
                with(ws, "/cert_sha256", json!(HEX)),
            ),
            "/password_ref",
            json!(null),
        ),
        rdp("r-krb"),
        with(rdp("r-ntlm"), "/login", ntlm_prompt),
        with(rdp("r-ntlm-vault"), "/login", ntlm_vault.clone()),
        with(
            with(
                rdp("r-krb-prompt"),
                "/login/credentials",
                json!({"type": "prompt"}),
            ),
            "/login/logon",
            json!("delegate"),
        ),
        with(
            rdp("r-spn"),
            "/login/auth/spn_host",
            json!("host.corp.example"),
        ),
        // A broker's session hosts.
        with(
            rdp("r-broker"),
            "/session_hosts",
            json!([
                {"host": "rdsh1.corp.example", "port": 3389, "cert_sha256": HEX},
                {"host": "rdsh2.corp.example", "port": 3390, "cert_sha256": HEX},
            ]),
        ),
        proxy,
    ];
    for doc in exact {
        let (back, tag) = round_trip(&mut store, &doc);
        assert_eq!(back, doc, "{}", doc["name"]);
        // The tag is over the answer's compact bytes, and equal settings have equal tags.
        assert_eq!(tag, etag(&doc));
        assert!(
            tag.len() == 34 && tag.starts_with('"') && tag.ends_with('"'),
            "{tag}"
        );
        assert!(
            tag[1..33]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
    }

    // Normalized: pins in lowercase hex, the realm uppercased, roles and tags sorted, a host CA
    // without its comment, and a null logon resolved.
    let colons = HEX
        .as_bytes()
        .chunks(2)
        .map(|p| std::str::from_utf8(p).unwrap().to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":");
    let normalized = [
        (
            with(rdp("n-pin"), "/cert_sha256", json!(colons)),
            "/cert_sha256",
            json!(HEX),
        ),
        (
            with(rdp("n-realm"), "/login/auth/realm", json!("corp.example")),
            "/login/auth/realm",
            json!("CORP.EXAMPLE"),
        ),
        (
            with(ssh("n-roles"), "/roles", json!(["z", "a"])),
            "/roles",
            json!(["a", "z"]),
        ),
        (
            with(ssh("n-tags"), "/tags", json!(["z", "a"])),
            "/tags",
            json!(["a", "z"]),
        ),
        (
            with(
                ssh("n-ca"),
                "/host_trust",
                json!({"type": "ca", "public_key": format!("# CA\n{CA} host-ca\n")}),
            ),
            "/host_trust/public_key",
            json!(CA),
        ),
        (
            with(
                with(rdp("n-logon"), "/login", ntlm_vault),
                "/login/logon",
                json!(null),
            ),
            "/login/logon",
            json!("delegate"),
        ),
        (
            with(rdp("n-logon-krb"), "/login/logon", json!(null)),
            "/login/logon",
            json!("restricted-admin"),
        ),
    ];
    for (doc, pointer, want) in normalized {
        let (back, _) = round_trip(&mut store, &doc);
        assert_eq!(back, with(doc.clone(), pointer, want), "{}", doc["name"]);
    }
}

/// `salsa target add`'s fields for an ssh target, as the CLI fills them.
fn flags(name: &str, kind: TargetKind) -> TargetInput {
    TargetInput {
        group: None,
        client: false,
        client_of: None,
        name: name.into(),
        kind,
        host: None,
        port: None,
        url: None,
        headers: Vec::new(),
        user: String::new(),
        host_key_sha256: None,
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: Vec::new(),
        tags: Vec::new(),
        cert_sha256: None,
        cert_ca: None,
        clipboard: None,
        clipboard_max_bytes: None,
        clipboard_formats: None,
        clipboard_max_image_bytes: None,
        files: None,
        files_via: None,
        class: None,
        audio: None,
        session_hosts: Vec::new(),
        rdp_login: RdpLoginInput::default(),
    }
}

/// Proxmox consoles: a console's terminal is an ssh target whose host trust is `none` and whose
/// user is null; its document reads back as it was written, and is what the CLI's flags make.
#[test]
fn a_proxmox_consoles_terminal_round_trips_its_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let address = json!({"type": "websocket",
        "url": "wss://pve.test:8006/api2/json/nodes/pve1/lxc/101/vncwebsocket",
        "headers": [{"name": "Authorization", "secret_ref": "pve-token"}], "cert_sha256": HEX});
    let mut doc = with(ssh("pve-ct"), "/address", address.clone());
    for (pointer, value) in [
        ("/user", Value::Null),
        ("/host_trust", json!({"type": "none"})),
        ("/files", json!("off")),
    ] {
        doc = with(doc, pointer, value);
    }
    let (read, _) = round_trip(&mut store, &doc);
    assert_eq!(read, doc);
    let entry = check(&doc, "pve-ct").unwrap();
    assert!(entry.target.proxmox_console().is_some());
    assert_eq!(entry.target.files, Files::Off);
    // The CLI's flags make the same target.
    let mut cli = flags("pve-ct", TargetKind::Ssh);
    cli.url = Some(address["url"].as_str().unwrap().to_owned());
    cli.headers = vec!["Authorization=pve-token".into()];
    cli.cert_sha256 = Some(HEX.into());
    cli.roles = vec!["ops".into()];
    assert_eq!(cli.check_cli().unwrap().target, entry.target);

    // A form's default for the file transfers, `both`, is taken as a console's `off`.
    let from_form = check(&with(doc.clone(), "/files", json!("both")), "pve-ct").unwrap();
    assert_eq!(from_form.target, entry.target);
    // An SSH account's members are refused by their pointers, and `none` is for a console alone.
    let refused = |doc: &Value| match check(doc, "pve-ct") {
        Ok(_) => panic!("{doc} was taken"),
        Err(refusal) => format!("{refusal:?}"),
    };
    for (pointer, value) in [
        ("/user", json!("root")),
        ("/host_trust", json!({"type": "pin", "sha256": PIN})),
        ("/password_ref", json!("pw")),
        ("/max_sessions", json!(4)),
        ("/sudo_path", json!("/bin/sudo")),
        ("/files", json!("upload")),
    ] {
        let said = refused(&with(doc.clone(), pointer, value));
        assert!(
            said.contains(pointer) && said.contains("is for a target with SSH"),
            "{pointer}: {said}"
        );
    }
    // `none` at an address that isn't a console is said of the URL, as the form leaves the user
    // blank for a console or has one typed in, or of the trust when there is no URL.
    let plain = with(ssh("s-none"), "/host_trust", json!({"type": "none"}));
    let said = match check(&plain, "s-none") {
        Ok(_) => panic!("an ssh host with no trust was taken"),
        Err(refusal) => format!("{refusal:?}"),
    };
    assert!(
        said.contains("/host_trust/type") && said.contains(salsa_ipc::ws::PROXMOX_CONSOLE_URL),
        "{said}"
    );
    for url in [
        "wss://pve.test:8006/api2/json/nodes/pve1/lxc/101/vncwebsocket/",
        "wss://example.com/foo",
    ] {
        for user in [Value::Null, json!(""), json!("root")] {
            let near = with(with(doc.clone(), "/address/url", json!(url)), "/user", user);
            let said = refused(&near);
            assert!(
                said.contains("pointer: \"/address/url\"")
                    && said.contains("isn't a Proxmox console's")
                    && said.contains(salsa_ipc::ws::PROXMOX_CONSOLE_URL),
                "{url}: {said}"
            );
        }
    }
    // An empty URL is said to be missing, not to be a URL that isn't a console's.
    let said = refused(&with(doc.clone(), "/address/url", json!("")));
    assert!(
        said.contains("pointer: \"/address/url\"")
            && said.contains("/address/url is required")
            && said.contains(salsa_ipc::ws::PROXMOX_CONSOLE_URL),
        "an empty URL: {said}"
    );
    // With a host's trust, a URL in the API that isn't a console is refused as one.
    let pinned = with(
        with(ssh("s-near"), "/address", address.clone()),
        "/address/url",
        json!("wss://pve.test:8006/api2/json/nodes/pve1/qemu/abc/vncwebsocket"),
    );
    let said = match check(&pinned, "s-near") {
        Ok(_) => panic!("a near console was taken"),
        Err(refusal) => format!("{refusal:?}"),
    };
    assert!(
        said.contains("pointer: \"/address/url\"") && said.contains("isn't a guest's console"),
        "{said}"
    );
    // A VM's screen: a vnc target's document, with no password secret.
    let vm = with(
        with(
            vnc("pve-vm"),
            "/address",
            with(
                address,
                "/url",
                json!("wss://pve.test:8006/api2/json/nodes/pve1/qemu/100/vncwebsocket"),
            ),
        ),
        "/password_ref",
        Value::Null,
    );
    let (read, _) = round_trip(&mut store, &vm);
    assert_eq!(read, vm);
    let said = match check(&with(vm, "/password_ref", json!("vnc-pw")), "pve-vm") {
        Ok(_) => panic!("a console with a password secret was taken"),
        Err(refusal) => format!("{refusal:?}"),
    };
    assert!(
        said.contains("/password_ref") && said.contains("ticket"),
        "{said}"
    );
}

#[test]
fn the_cli_and_the_api_check_a_target_alike() {
    // ssh: the flags as given, the document with every member.
    let mut ssh_flags = flags("web-1", TargetKind::Ssh);
    ssh_flags.host = Some("10.0.0.5".into());
    ssh_flags.port = Some(22);
    ssh_flags.user = "deploy".into();
    ssh_flags.host_key_sha256 = Some(PIN.into());
    ssh_flags.roles = vec!["ops".into()];
    let mut vnc_flags = flags("desk-1", TargetKind::Vnc);
    vnc_flags.host = Some("10.0.0.6".into());
    vnc_flags.port = Some(5900);
    vnc_flags.password_ref = Some("desk-pw".into());
    // A Mac's: the user Apple Remote Desktop authentication sends.
    let mut mac_flags = vnc_flags.clone();
    mac_flags.user = "ec2-user".into();
    // VeNCrypt's: the server's certificate pin, given in capitals, answered in lower case.
    let mut tls_flags = vnc_flags.clone();
    tls_flags.cert_sha256 = Some(HEX.to_uppercase());
    // Or its CA, the PEM a file holds, answered trimmed.
    let ca = ca_pem();
    let mut ca_flags = vnc_flags.clone();
    ca_flags.cert_ca = Some(format!("{ca}\n"));
    let mut rdp_flags = flags("win-1", TargetKind::Rdp);
    rdp_flags.host = Some("win1.corp.example".into());
    rdp_flags.port = Some(3389);
    rdp_flags.user = "svc".into();
    rdp_flags.password_ref = Some("win-pw".into());
    rdp_flags.cert_sha256 = Some(HEX.into());
    rdp_flags.rdp_login.realm = Some("corp.example".into());
    rdp_flags.rdp_login.kdc = Some("tcp://kdc.corp.example".into());
    rdp_flags.clipboard = Some("to-remote".into());
    rdp_flags.clipboard_max_bytes = Some(4096);
    rdp_flags.clipboard_formats = Some("text-image".into());
    rdp_flags.clipboard_max_image_bytes = Some(65536);
    rdp_flags.roles = vec!["ops".into(), "lab".into()];
    rdp_flags.tags = vec!["prod".into()];
    rdp_flags.class = Some("lean".into());
    rdp_flags.audio = Some("off".into());
    rdp_flags.files = Some("download".into());
    for (cli, doc) in [
        (ssh_flags.clone(), ssh("web-1")),
        (vnc_flags, vnc("desk-1")),
        (mac_flags, with(vnc("desk-1"), "/user", json!("ec2-user"))),
        (tls_flags, with(vnc("desk-1"), "/cert_sha256", json!(HEX))),
        (ca_flags, with(vnc("desk-1"), "/cert_ca", json!(ca))),
        (rdp_flags.clone(), rdp("win-1")),
    ] {
        let from_flags = cli.check_cli().unwrap();
        let name = doc["name"].as_str().unwrap();
        let from_doc = check(&doc, name).unwrap();
        assert_eq!(from_flags.source, Source::Cli);
        assert_eq!(from_doc.source, Source::Api);
        assert_eq!(from_flags.target, from_doc.target, "{name}");
        assert_eq!(from_flags.roles, from_doc.roles, "{name}");
        assert_eq!(document(&from_flags), doc);
    }

    // The same rule refused by both: named by the flag, and by the pointer.
    let refusals = [
        {
            let mut f = ssh_flags.clone();
            f.port = Some(70000);
            (
                f,
                with(ssh("web-1"), "/address/port", json!(70000)),
                "--port",
                "/address/port",
            )
        },
        {
            let mut f = ssh_flags.clone();
            f.max_sessions = Some(1);
            (
                f,
                with(ssh("web-1"), "/max_sessions", json!(1)),
                "--max-sessions",
                "/max_sessions",
            )
        },
        {
            let mut f = ssh_flags.clone();
            f.osc8_schemes = Some(vec!["javascript".into()]);
            (
                f,
                with(ssh("web-1"), "/osc8_schemes", json!(["javascript"])),
                "--osc8-scheme",
                "/osc8_schemes",
            )
        },
        {
            let mut f = rdp_flags.clone();
            f.rdp_login.kdc = Some("https://kdc.corp.example/KdcProxy".into());
            (
                f,
                with(
                    rdp("win-1"),
                    "/login/auth/kdc",
                    json!("https://kdc.corp.example/KdcProxy"),
                ),
                "--kdc-cert-sha256",
                "/login/auth/kdc_cert_sha256",
            )
        },
        {
            let mut f = rdp_flags.clone();
            f.host = Some("192.0.2.1".into());
            (
                f,
                with(rdp("win-1"), "/address/host", json!("192.0.2.1")),
                "--spn-host",
                "/login/auth/spn_host",
            )
        },
        {
            let mut f = rdp_flags.clone();
            f.user = "svc@OTHER.EXAMPLE".into();
            (
                f,
                with(
                    rdp("win-1"),
                    "/login/credentials/user",
                    json!("svc@OTHER.EXAMPLE"),
                ),
                "--user",
                "/login/credentials/user",
            )
        },
        {
            let mut f = rdp_flags.clone();
            f.clipboard_max_bytes = Some(0);
            (
                f,
                with(rdp("win-1"), "/clipboard/max_bytes", json!(0)),
                "--clipboard-max-bytes",
                "/clipboard/max_bytes",
            )
        },
    ];
    for (cli, doc, flag, pointer) in refusals {
        let by_flag = cli.check_cli().unwrap_err();
        let by_pointer = check(&doc, doc["name"].as_str().unwrap()).unwrap_err();
        assert!(
            by_flag.message.contains(flag),
            "{flag}: {}",
            by_flag.message
        );
        assert_eq!(by_pointer.pointer, pointer, "{}", by_pointer.message);
        // The same message, the flag's label for the pointer's.
        let cli_style = by_pointer.message.replace(pointer, flag);
        assert!(
            by_flag.message == cli_style || by_pointer.message.contains(pointer),
            "{} / {}",
            by_flag.message,
            by_pointer.message
        );
    }
    let flag_message = {
        let mut f = ssh_flags;
        f.port = Some(70000);
        f.check_cli().unwrap_err().message
    };
    assert_eq!(flag_message, "--port is 70000; it must be from 1 to 65535");
    let pointer_message = check(&with(ssh("web-1"), "/address/port", json!(70000)), "web-1")
        .unwrap_err()
        .message;
    assert_eq!(
        pointer_message,
        "/address/port is 70000; it must be from 1 to 65535"
    );
}

#[test]
fn a_document_shape_is_refused_at_its_pointer() {
    let refused = |doc: Value, name: &str| check(&doc, name).unwrap_err().pointer;
    assert_eq!(refused(ssh("a"), "b"), "/name");
    assert_eq!(
        refused(with(ssh("a"), "/address/port", json!("22")), "a"),
        "/address/port"
    );
    assert_eq!(
        refused(with(ssh("a"), "/kind", json!("telnet")), "a"),
        "/kind"
    );
    assert_eq!(
        refused(with(ssh("a"), "/roles", json!(["x", "x"])), "a"),
        "/roles"
    );
    assert_eq!(
        refused(
            with(
                ssh("a"),
                "/tags",
                json!((0..17).map(|i| format!("t{i}")).collect::<Vec<_>>())
            ),
            "a"
        ),
        "/tags"
    );
    let mut extra = ssh("a");
    extra["bogus"] = json!(1);
    assert_eq!(refused(extra, "a"), "/bogus");
    let mut missing = ssh("a");
    missing.as_object_mut().unwrap().remove("user");
    assert_eq!(refused(missing, "a"), "/user");
    assert_eq!(
        refused(with(rdp("a"), "/cert_sha256", json!(null)), "a"),
        "/cert_sha256"
    );
    // A vnc target's pin is its VNC server's (VeNCrypt): a hex SHA-256, on a tcp address alone.
    assert_eq!(
        refused(with(vnc("a"), "/cert_sha256", json!("abc")), "a"),
        "/cert_sha256"
    );
    assert_eq!(
        refused(
            with(
                with(vnc("a"), "/cert_sha256", json!(HEX)),
                "/address",
                json!({"type": "websocket", "url": "wss://x/y", "headers": [], "cert_sha256": null})
            ),
            "a"
        ),
        "/cert_sha256"
    );
    let mut missing = vnc("a");
    missing.as_object_mut().unwrap().remove("cert_sha256");
    assert_eq!(refused(missing, "a"), "/cert_sha256");
    // Its CA: PEM, or webpki; on a tcp address alone, and never with a pin.
    let ca = ca_pem();
    let mut missing = vnc("a");
    missing.as_object_mut().unwrap().remove("cert_ca");
    assert_eq!(refused(missing, "a"), "/cert_ca");
    assert_eq!(
        refused(with(vnc("a"), "/cert_ca", json!("not pem")), "a"),
        "/cert_ca"
    );
    assert_eq!(
        refused(
            with(
                with(vnc("a"), "/cert_ca", json!(ca)),
                "/address",
                json!({"type": "websocket", "url": "wss://x/y", "headers": [], "cert_sha256": null})
            ),
            "a"
        ),
        "/cert_ca"
    );
    assert_eq!(
        refused(
            with(
                with(vnc("a"), "/cert_ca", json!(ca)),
                "/address",
                json!({"type": "client"})
            ),
            "a"
        ),
        "/cert_ca"
    );
    assert_eq!(
        refused(
            with(
                with(vnc("a"), "/cert_ca", json!(ca)),
                "/cert_sha256",
                json!(HEX)
            ),
            "a"
        ),
        "/cert_ca"
    );
    assert_eq!(
        refused(
            with(
                rdp("a"),
                "/address",
                json!({"type": "websocket", "url": "wss://x/y", "headers": [], "cert_sha256": null})
            ),
            "a"
        ),
        "/address/type"
    );
    assert_eq!(
        refused(
            with(
                rdp("a"),
                "/login/auth",
                json!({"type": "ntlm", "realm": "X"})
            ),
            "a"
        ),
        "/login/auth/realm"
    );
}

/// A vnc target's `ClientAddress` round-trips, and is refused for the other
/// kinds and with any member beside `type`.
#[test]
fn a_client_address_is_a_vnc_targets_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let client = with(vnc("c1"), "/address", json!({"type": "client"}));
    let (read, _) = round_trip(&mut store, &client);
    assert_eq!(read, client);
    let target = store.target("c1").unwrap().unwrap();
    assert!(target.client);
    assert!(store.client_state("c1", 0).unwrap().is_some());
    // An address in its place ends the client's row.
    let entry = check(&vnc("c1"), "c1").unwrap();
    store
        .put_target_if(&entry, &Precondition::Exists, "u-alice", 1_800_000_001)
        .unwrap();
    assert!(store.client_state("c1", 0).unwrap().is_none());
    let refused = |doc: Value, name: &str| check(&doc, name).unwrap_err().pointer;
    assert_eq!(
        refused(with(rdp("a"), "/address", json!({"type": "client"})), "a"),
        "/address/type"
    );
    assert_eq!(
        refused(
            with(vnc("a"), "/address", json!({"type": "client", "host": "x"})),
            "a"
        ),
        "/address/host"
    );
    // An ssh target's is a ClientShellAddress, which names its computer.
    assert_eq!(
        refused(with(ssh("a"), "/address", json!({"type": "client"})), "a"),
        "/address/computer"
    );
}

/// An ssh target's `ClientShellAddress` names a client target, round-trips,
/// and is refused for a computer that is no client target (by the store), for a host CA, for its
/// own name and for any member beside `type` and `computer`.
#[test]
fn a_client_shell_address_names_a_client_target() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    round_trip(
        &mut store,
        &with(vnc("desk"), "/address", json!({"type": "client"})),
    );
    let through = |computer: &str| {
        with(
            ssh("desk-sh"),
            "/address",
            json!({"type": "client", "computer": computer}),
        )
    };
    let shell = through("desk");
    let (read, _) = round_trip(&mut store, &shell);
    assert_eq!(read, shell);
    let target = store.target("desk-sh").unwrap().unwrap();
    assert_eq!(target.client_computer(), Some("desk"));
    assert!(!target.enrolled_client());
    // Its enrolment is the computer's: it has none of its own.
    assert!(store.client_state("desk-sh", 0).unwrap().is_none());
    let address = store.target_address("desk-sh").unwrap().unwrap();
    assert_eq!((address.host.as_str(), address.port), ("desk", 0));
    assert!(address.client);

    // A computer that isn't a client target: refused when written, naming the computer.
    round_trip(&mut store, &vnc("plain"));
    for computer in ["plain", "nobody"] {
        let entry = check(&through(computer), "desk-sh").unwrap();
        match store.put_target_if(&entry, &Precondition::Exists, "u-alice", 1_800_000_001) {
            Err(AdminRefusal::NoComputer(no)) => assert_eq!(no.0, computer),
            other => panic!("{computer}: {other:?}"),
        }
    }
    let refused = |doc: Value, name: &str| check(&doc, name).unwrap_err();
    let ca = with(
        through("desk"),
        "/host_trust",
        json!({"type": "ca", "public_key": CA}),
    );
    let p = refused(ca, "desk-sh");
    assert_eq!(p.pointer, "/host_trust/public_key", "{}", p.message);
    assert!(p.message.contains("host key's pin"), "{}", p.message);
    assert_eq!(
        refused(through("desk-sh"), "desk-sh").pointer,
        "/address/computer"
    );
    assert_eq!(
        refused(through("Desk"), "desk-sh").pointer,
        "/address/computer"
    );
    assert_eq!(
        refused(
            with(
                ssh("a"),
                "/address",
                json!({"type": "client", "computer": "desk", "port": 22})
            ),
            "a"
        )
        .pointer,
        "/address/port"
    );
}

/// The rich clipboard: `formats` and `max_image_bytes` are required, as every member
/// of a settings document is, and each is refused by its pointer.
#[test]
fn clipboard_settings_formats_are_checked() {
    for (clipboard, at) in [
        (
            json!({"mode": "both", "max_bytes": 1}),
            "/clipboard/formats",
        ),
        (
            json!({"mode": "both", "max_bytes": 1, "formats": "text"}),
            "/clipboard/max_image_bytes",
        ),
        (
            json!({"mode": "both", "max_bytes": 1, "formats": "html", "max_image_bytes": 1}),
            "/clipboard/formats",
        ),
        (
            json!({"mode": "both", "max_bytes": 1, "formats": ["text"], "max_image_bytes": 1}),
            "/clipboard/formats",
        ),
        (
            json!({"mode": "both", "max_bytes": 1, "formats": "text", "max_image_bytes": 0}),
            "/clipboard/max_image_bytes",
        ),
        (
            json!({"mode": "both", "max_bytes": 1, "formats": "text", "max_image_bytes": 1, "colours": 3}),
            "/clipboard/colours",
        ),
    ] {
        let doc = with(vnc("v-bad"), "/clipboard", clipboard.clone());
        let err = check(&doc, "v-bad").unwrap_err();
        assert_eq!(err.pointer, at, "{clipboard}: {}", err.message);
    }
}

/// A broker's `session_hosts` are required (an empty list for none), and each
/// is checked as `--session-host` is, its refusal at `/session_hosts`, or at the member whose shape
/// is wrong.
#[test]
fn a_broker_s_session_hosts_are_checked_at_their_pointer() {
    let hosts = |v: Value| with(rdp("r"), "/session_hosts", v);
    assert!(
        check(&rdp("r"), "r")
            .unwrap()
            .target
            .rdp_session_hosts
            .is_empty()
    );
    let mut missing = rdp("r");
    missing.as_object_mut().unwrap().remove("session_hosts");
    assert_eq!(check(&missing, "r").unwrap_err().pointer, "/session_hosts");
    let entry = check(
        &hosts(json!([{"host": "RDSH1.corp.example", "port": 3390, "cert_sha256": HEX}])),
        "r",
    )
    .unwrap();
    assert_eq!(
        entry.target.rdp_session_hosts[0].spec(),
        format!("rdsh1.corp.example:3390={HEX}")
    );
    let refused = |v: Value| check(&hosts(v), "r").unwrap_err();
    let p = refused(json!("rdsh1"));
    assert_eq!(p.pointer, "/session_hosts");
    assert!(p.message.contains("array of RdpSessionHost"), "{p:?}");
    let p = refused(json!([{"host": "rdsh1", "port": 3389}]));
    assert_eq!(p.pointer, "/session_hosts/0/cert_sha256");
    let p = refused(json!([{"host": "10.0.0.7", "port": 3389, "cert_sha256": HEX}]));
    assert_eq!(p.pointer, "/session_hosts");
    assert!(p.message.contains("by its DNS name"), "{p:?}");
}

/// A desktop's `files` and `files_via`, which a client of the first release doesn't send: its
/// clipboard's directions then, and no files connection. An ssh target has no `files_via`.
#[test]
fn a_desktops_files_may_be_left_out_and_go_over_an_ssh_target() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    round_trip(&mut store, &ssh("host"));
    for (doc, files) in [(rdp("r"), "upload"), (vnc("v"), "both")] {
        let via = with(doc.clone(), "/files_via", json!("host"));
        let (back, _) = round_trip(&mut store, &via);
        assert_eq!(back, via);
        let mut old = doc.clone();
        for member in ["files", "files_via"] {
            old.as_object_mut().unwrap().remove(member);
        }
        let name = doc["name"].as_str().unwrap();
        assert_eq!(
            document(&check(&old, name).unwrap()),
            with(doc.clone(), "/files", json!(files))
        );
        for (pointer, value) in [
            ("/files", json!("none")),
            ("/files", Value::Null),
            ("/files_via", json!("Not A Name")),
            ("/files_via", json!(name)),
            ("/files_via", json!(7)),
        ] {
            let problem = check(&with(doc.clone(), pointer, value.clone()), name).unwrap_err();
            assert_eq!(problem.pointer, pointer, "{value}: {problem:?}");
        }
    }
    let mut extra = ssh("s");
    extra["files_via"] = json!("host");
    assert_eq!(check(&extra, "s").unwrap_err().pointer, "/files_via");
}
