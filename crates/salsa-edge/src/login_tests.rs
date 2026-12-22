//! The login's edge tests: a prompt target opens without the vault and refuses agents, and
//! `session.opened` names the account an rdp session logged in as. And a vnc target's user,
//! which Apple Remote Desktop authentication logs in as, reaches the adapter.

use std::time::Duration;

use salsa_ipc::{FromAdapter, RdpCredentials, ToAdapter};
use salsa_proto::control::Egress;

use super::passthrough_tests::dev_state;
use super::testing::{Conn, rdp_desktop_opened};
use super::*;

/// An rdp target `name` with these login keys, through the config's checks.
fn target(name: &str, lines: &str) -> crate::config::Target {
    let text = format!(
        "[[target]]\nname = \"{name}\"\nkind = \"rdp\"\nhost = \"rdp.corp.example\"\n\
         port = 3389\ncert_sha256 = \"{}\"\n{lines}",
        "01".repeat(32)
    );
    crate::config::Config::parse(&text, std::path::Path::new("."))
        .unwrap()
        .targets
        .remove(0)
}

const PROMPT: &str =
    "credentials = \"prompt\"\nrealm = \"corp.example\"\nkdc = \"tcp://kdc.corp.example\"\n";

#[tokio::test]
async fn rdp_prompt_targets_open_without_the_vault_and_refuse_agents() {
    // No vault read: a prompt target names no password_ref, so the keys process is never asked
    // (an unreachable vault would fail any read).
    let prompt = target("ask", PROMPT);
    assert_eq!(prompt.password_ref, None);
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    assert_eq!(
        crate::keys::terminal_password(&state.keys, &prompt).await,
        Ok(None)
    );
    // OpenRdp.credentials is Prompt with the configured timeout, and the user is empty.
    let mut password = None;
    let opening = desktop_opening(
        &prompt,
        &mut password,
        (1024, 768),
        salsa_ipc::ClipboardPolicy::default(),
        salsa_ipc::GfxProfile::Text,
        None,
        None,
        45,
    )
    .unwrap();
    match open_message(opening, None, "v-1", false, None) {
        ToAdapter::OpenRdp {
            target,
            credentials,
            login,
            ..
        } => {
            assert_eq!(credentials, RdpCredentials::Prompt { timeout_s: 45 });
            assert_eq!((target.user.as_str(), target.domain.as_str()), ("", ""));
            match login.auth {
                salsa_ipc::RdpAuth::Kerberos(k) => {
                    assert_eq!(k.realm, "CORP.EXAMPLE");
                    assert_eq!(k.kdc, "tcp://kdc.corp.example");
                    assert_eq!(k.spn_host, "rdp.corp.example");
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(login.logon, salsa_ipc::RdpLogon::Delegate);
        }
        other => panic!("{other:?}"),
    }
    // A vaulted Kerberos target's user loses its realm, and its domain is the realm.
    let vault = target(
        "k",
        "user = \"alice@CORP.EXAMPLE\"\npassword_ref = \"k-pw\"\nrealm = \"corp.example\"\n\
         kdc = \"tcp://kdc.corp.example\"\n",
    );
    let mut password = Some(salsa_ipc::NamedSecret {
        name: "k-pw".into(),
        value: salsa_ipc::Secret::new(b"pw".to_vec()),
    });
    let opening = desktop_opening(
        &vault,
        &mut password,
        (1024, 768),
        salsa_ipc::ClipboardPolicy::default(),
        salsa_ipc::GfxProfile::Text,
        None,
        None,
        45,
    )
    .unwrap();
    assert!(password.is_none(), "the password went into the opening");
    match open_message(opening, None, "v-1", false, None) {
        ToAdapter::OpenRdp {
            target,
            credentials: RdpCredentials::Vault(secret),
            login,
            ..
        } => {
            assert_eq!(secret.name, "k-pw");
            assert_eq!(
                (target.user.as_str(), target.domain.as_str()),
                ("alice", "CORP.EXAMPLE")
            );
            assert_eq!(login.logon, salsa_ipc::RdpLogon::RestrictedAdmin);
        }
        other => panic!("{other:?}"),
    }
    // An agent's open of a prompt target is refused, before any vault read or adapter.
    let e = crate::agent::refuse_prompt_target(&prompt).unwrap_err();
    assert_eq!(e.code, crate::api::Code::InvalidRequest);
    assert_eq!(
        e.message,
        "ask asks the person who opens it for an account: agent sessions open rdp targets with \
         vaulted credentials"
    );
    assert!(crate::agent::refuse_prompt_target(&vault).is_ok());
}

#[test]
fn a_vnc_targets_user_reaches_the_adapter_for_ard() {
    // From the config's checks to OpenVnc: the user ARD sends, or "" for none.
    for (lines, user) in [
        (
            "user = \"Ada Example\"\npassword_ref = \"mac-pw\"\n",
            "Ada Example",
        ),
        ("password_ref = \"desk-pw\"\n", ""),
    ] {
        let text = format!(
            "[[target]]\nname = \"mac\"\nkind = \"vnc\"\nhost = \"192.0.2.11\"\nport = 5900\n{lines}"
        );
        let target = crate::config::Config::parse(&text, std::path::Path::new("."))
            .unwrap()
            .targets
            .remove(0);
        // The target's clipboard policy goes too: the adapter asks for no text it keeps.
        let clipboard = salsa_ipc::ClipboardPolicy::from_mode("to-remote").unwrap();
        let opening = desktop_opening(
            &target,
            &mut None,
            (1024, 768),
            clipboard,
            salsa_ipc::GfxProfile::Text,
            None,
            None,
            45,
        )
        .unwrap();
        match open_message(opening, None, "v-1", false, None) {
            ToAdapter::OpenVnc {
                target,
                clipboard: sent,
                ..
            } => {
                assert_eq!(
                    (target.host.as_str(), target.port, target.user.as_str()),
                    ("192.0.2.11", 5900, user)
                );
                assert_eq!(sent, clipboard);
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn session_opened_records_the_account_an_rdp_session_logged_in_as() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let opened = async |state: &crate::AppState| -> Vec<serde_json::Value> {
        state.audit.written().await;
        state
            .db
            .run(|s| s.audit_entries(0))
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "session.opened")
            .map(|e| e.detail)
            .collect()
    };
    // The adapter's Login comes just before Opened: session.opened's ssh_user is the account.
    let (_conn, link) = Conn::new();
    let (_played, _controller, _frame) = rdp_desktop_opened(
        state.audit.clone(),
        false,
        Egress::V,
        link,
        Duration::from_secs(60),
        vec![FromAdapter::Login {
            account: "alice@SALSA.TEST".into(),
        }],
    )
    .await;
    let entries = opened(&state).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["ssh_user"], "alice@SALSA.TEST");
    assert_eq!(entries[0]["kind"], "desktop");
    // An NTLM vault target's: the target's user as given.
    let (_conn, link) = Conn::new();
    let (_played2, _, _) = rdp_desktop_opened(
        state.audit.clone(),
        false,
        Egress::V,
        link,
        Duration::from_secs(60),
        vec![FromAdapter::Login {
            account: "CORP\\alice".into(),
        }],
    )
    .await;
    let entries = opened(&state).await;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1]["ssh_user"], "CORP\\alice");
    // Without a Login (a vnc session): empty, as before.
    let (_conn, link) = Conn::new();
    let (_played3, _, _) = rdp_desktop_opened(
        state.audit.clone(),
        false,
        Egress::V,
        link,
        Duration::from_secs(60),
        Vec::new(),
    )
    .await;
    let entries = opened(&state).await;
    assert_eq!(entries[2]["ssh_user"], "");
}
