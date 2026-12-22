//! The access sweep: a role taken from a person or from a target, or a removed target, ends the
//! running sessions it alone authorized, a person's and an agent's, saying which; the others go
//! on. An admin's removal through the API ends its sessions at once.

use std::sync::Arc;

use salsa_control::Principal;
use salsa_proto::control::CloseReason;
use tokio::sync::mpsc;

use super::sweep_once;
use crate::AppState;
use crate::agent::Cmd as AgentCmd;
use crate::app_api::tests::{signed_in, target_input};
use crate::config::Config;
use crate::hub::{Cmd, Hub};

/// A person's session `id` on `target`, opened by `opener`: what it is sent.
fn person_session(
    state: &AppState,
    id: &str,
    opener: &Principal,
    target: &str,
) -> mpsc::Receiver<Cmd> {
    let rx = Hub::register_live(&state.sessions, id, opener.id(), target, 1, Vec::new());
    state.sessions.lock().unwrap().get_mut(id).unwrap().opener = Some(Arc::new(opener.clone()));
    rx
}

/// An agent session of `owner` on `target`: its handle, and what it is sent.
fn agent_session(
    state: &AppState,
    owner: &str,
    target: &str,
) -> (String, mpsc::Receiver<AgentCmd>) {
    let handle = crate::random_id::<12>("sh-");
    let (agent, rx) = state
        .agents
        .insert_test_agent_with(owner, "", target, handle, None, None);
    let opener = if owner == "dev" {
        Principal::Dev
    } else {
        Principal::Service(owner.to_owned())
    };
    agent.opener.set(opener).unwrap();
    (agent.handle.clone(), rx)
}

fn ended_revoked(rx: &mut mpsc::Receiver<Cmd>) -> bool {
    matches!(rx.try_recv(), Ok(Cmd::End(CloseReason::AccessRevoked)))
}

fn agent_ended(rx: &mut mpsc::Receiver<AgentCmd>) -> Option<&'static str> {
    match rx.try_recv() {
        Ok(AgentCmd::End { reason }) => Some(reason),
        _ => None,
    }
}

/// Lets the sweep's spawned ends reach their hubs.
async fn settle() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_revoked_role_or_a_removed_target_ends_the_sessions_it_authorized() {
    let (state, _root) = crate::first_run::tests::state_with(Config {
        step_up: false,
        ..Config::login_without_file()
    })
    .await;
    state
        .db
        .run(|s| {
            for (name, roles) in [("dev-ssh", &["ops"][..]), ("lab-ssh", &["lab"][..])] {
                let entry = target_input(name, "ssh", roles)
                    .check()
                    .map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let (_, alice) = signed_in(&state, "alice", &["ops"]).await;
    let (_, bob) = signed_in(&state, "bob", &["lab", "ops"]).await;
    let (alice, bob) = (Principal::User(alice), Principal::User(bob));
    let mut alices = person_session(&state, "s-alice", &alice, "dev-ssh");
    let mut bobs_lab = person_session(&state, "s-bob-lab", &bob, "lab-ssh");
    let mut bobs_dev = person_session(&state, "s-bob-dev", &bob, "dev-ssh");
    // Two service principals' agents, ci's (ops) on dev-ssh and lab-bot's (lab) on lab-ssh, and
    // the dev user's.
    let add_principal = |name: &'static str, role: &'static str| {
        let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
            &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
        )
        .unwrap()
        .jwk()
        .clone();
        state
            .db
            .run(move |s| anyhow::Ok(s.add_principal(name, &jwk, &[role.to_owned()], 1)?))
    };
    let ci: String = add_principal("ci", "ops").await.unwrap();
    let lab_bot: String = add_principal("lab-bot", "lab").await.unwrap();
    let (cis_agent, mut cis_agent_rx) = agent_session(&state, &ci, "dev-ssh");
    let (labs_agent, mut labs_agent_rx) = agent_session(&state, &lab_bot, "lab-ssh");
    let (devs_agent, mut devs_agent_rx) = agent_session(&state, "dev", "dev-ssh");

    // Nothing changed: nothing ends.
    assert_eq!(sweep_once(&state).await, super::Ended::default());

    // Alice and ci lose ops: her session and its agent's end; bob's and dev's go on.
    let ci_id = ci.clone();
    state
        .db
        .run(move |s| {
            s.revoke_roles("alice@example.test", &["ops".to_owned()], 2)?;
            s.execute_batch(&format!(
                "DELETE FROM principal_roles WHERE principal = '{ci_id}'"
            ))?;
            anyhow::Ok(())
        })
        .await
        .unwrap();
    let ended = sweep_once(&state).await;
    assert_eq!(ended.sessions, ["s-alice"]);
    assert_eq!(ended.agent_sessions, std::slice::from_ref(&cis_agent));
    settle().await;
    assert!(ended_revoked(&mut alices));
    assert_eq!(agent_ended(&mut cis_agent_rx), Some("access_revoked"));
    assert!(bobs_lab.try_recv().is_err() && bobs_dev.try_recv().is_err());
    assert_eq!(agent_ended(&mut devs_agent_rx), None);
    assert_eq!(agent_ended(&mut labs_agent_rx), None);
    // The agent's next call says why its session is gone.
    let ci = Principal::Service(ci);
    let gone = state.agents.gone(&ci, &cis_agent);
    assert_eq!(gone.code, crate::api::Code::SessionExpired);
    assert!(
        gone.message.contains("access was revoked"),
        "{}",
        gone.message
    );
    assert!(
        !state
            .agents
            .gone(&ci, "sh-other")
            .message
            .contains("revoked")
    );
    // Another principal's call on its handle isn't told.
    assert!(
        !state
            .agents
            .gone(&Principal::Dev, &cis_agent)
            .message
            .contains("revoked")
    );

    // lab-ssh loses its role lab: bob's session there and lab-bot's agent's end, his dev-ssh one
    // goes on.
    state
        .db
        .run(|s| s.execute_batch("DELETE FROM target_roles WHERE target = 'lab-ssh'"))
        .await
        .unwrap();
    // The hub that ended is gone from the registry as its task would take it.
    state.sessions.lock().unwrap().remove("s-alice");
    let ended = sweep_once(&state).await;
    assert_eq!(ended.sessions, ["s-bob-lab"]);
    assert_eq!(ended.agent_sessions, [labs_agent]);
    settle().await;
    assert!(ended_revoked(&mut bobs_lab));
    assert_eq!(agent_ended(&mut labs_agent_rx), Some("access_revoked"));
    assert!(bobs_dev.try_recv().is_err());

    // dev-ssh is removed: every session on it ends, the dev user's agent's too, saying so.
    state.sessions.lock().unwrap().remove("s-bob-lab");
    state.db.run(|s| s.remove_target("dev-ssh")).await.unwrap();
    let ended = sweep_once(&state).await;
    assert_eq!(ended.sessions, ["s-bob-dev"]);
    assert_eq!(ended.agent_sessions, [devs_agent]);
    settle().await;
    assert!(matches!(
        bobs_dev.try_recv(),
        Ok(Cmd::End(CloseReason::TargetRemoved))
    ));
    assert_eq!(agent_ended(&mut devs_agent_rx), Some("target_removed"));
    // Nothing is left to end.
    state.sessions.lock().unwrap().remove("s-bob-dev");
    assert_eq!(sweep_once(&state).await, super::Ended::default());
}

#[tokio::test]
async fn a_removal_here_ends_its_targets_sessions_at_once_saying_it_was_removed() {
    let (state, _root) = crate::first_run::tests::state_with(Config {
        step_up: false,
        ..Config::login_without_file()
    })
    .await;
    let alice = Principal::User("u-alice".into());
    let mut gone = person_session(&state, "s-gone", &alice, "gone-ssh");
    let mut kept = person_session(&state, "s-kept", &alice, "kept-ssh");
    let (_, mut gone_agent) = agent_session(&state, "dev", "gone-ssh");
    let (_, mut kept_agent) = agent_session(&state, "dev", "kept-ssh");
    // No sweep: the removal itself ends them.
    assert_eq!(super::end_removed(&state, "gone-ssh").await, 2);
    assert!(matches!(
        gone.try_recv(),
        Ok(Cmd::End(CloseReason::TargetRemoved))
    ));
    assert_eq!(agent_ended(&mut gone_agent), Some("target_removed"));
    assert!(kept.try_recv().is_err());
    assert_eq!(agent_ended(&mut kept_agent), None);
}

#[test]
fn a_kept_sessions_opener_is_its_owners() {
    assert_eq!(super::opener_of("dev", false), Some(Principal::Dev));
    assert_eq!(
        super::opener_of("u-1", false),
        Some(Principal::User("u-1".into()))
    );
    assert_eq!(
        super::opener_of("sp-1", true),
        Some(Principal::Service("sp-1".into()))
    );
    assert_eq!(super::opener_of("sp-1", false), None);
}

/// A browser's launch carries its sign-in to the ticket,
/// and the login sweep detaches the connections of a sign-in that is gone (signed out, expired);
/// another browser's of the same person goes on.
#[tokio::test]
async fn a_sign_out_or_an_expiry_detaches_the_connections_it_launched() {
    use crate::app_api::tests::{LOGIN_HOST, SO, call, h, login_state, with};
    use salsa_control::sessions::{Method, login_session_id};
    use sha2::Digest;

    let (state, _root, _) = login_state().await;
    let ((name, cookie), alice) = signed_in(&state, "alice", &["ops"]).await;
    let token = |cookie: &str| cookie.split_once('=').unwrap().1.to_owned();
    let id_of = |token: &str| login_session_id(&sha2::Sha256::digest(token.as_bytes()));
    let one = token(&cookie);
    let made = alice.clone();
    let (two, expired) = state
        .db
        .run(move |s| {
            let now = salsa_control::store::now();
            let two = s.create_session(&made, Method::Oidc, 3600, now)?;
            let expired = s.create_session(&made, Method::Oidc, 300, now - 1000)?;
            anyhow::Ok((two.expose().to_owned(), expired.expose().to_owned()))
        })
        .await
        .unwrap();

    // The launch's ticket names the browser's sign-in.
    let app = crate::http::router(state.clone());
    let headers = with(&h(&[("host", LOGIN_HOST), SO]), &[(name, cookie.clone())]);
    let launch = Some(r#"{"target":"dev-ssh"}"#.to_owned());
    let code = call(&app, "POST", "/api/v1/launches", &headers, launch).await;
    assert_eq!(code.status, 200, "{:?}", code.json);
    let key = salsa_devkit::ticket::PopKey::generate();
    let body = serde_json::json!({"code": code.json["code"], "jwk": key.jwk()}).to_string();
    let ticket = call(
        &app,
        "POST",
        "/api/v1/tickets",
        &h(&[("host", LOGIN_HOST), SO]),
        Some(body),
    )
    .await;
    assert_eq!(ticket.status, 200, "{:?}", ticket.json);
    let claims = salsa_control::ticket::claims_unverified(ticket.json["ticket"].as_str().unwrap());
    assert_eq!(claims["login"], id_of(&one).as_str());

    // Three browsers' connections: two live, one whose sign-in has expired.
    let held = |token: &str| state.logins.hold(&id_of(token));
    let (first, second, stale) = (held(&one), held(&two), held(&expired));
    let first_again = held(&one);
    assert_eq!(super::sweep_logins(&state).await, [id_of(&expired)]);
    assert!(stale.ended.is_cancelled());
    assert!(!first.ended.is_cancelled() && !second.ended.is_cancelled());

    // The first browser signs out: both its connections detach, the second's go on.
    let gone = one.clone();
    state
        .db
        .run(move |s| s.sign_out(&gone, salsa_control::store::now()))
        .await
        .unwrap();
    assert_eq!(super::sweep_logins(&state).await, [id_of(&one)]);
    assert!(first.ended.is_cancelled() && first_again.ended.is_cancelled());
    assert!(!second.ended.is_cancelled());
    assert!(super::sweep_logins(&state).await.is_empty());

    // A connection that ends leaves the registry: nothing is read for none.
    drop((first, first_again, stale, second));
    assert!(state.logins.ids().is_empty());
}

/// The sweep reads the running sessions' access again only
/// when the store's count of changes to who may use what moved (its triggers count each), and a
/// new session's once: what nothing changed isn't read every second. Here the count's trigger on
/// the grants is dropped, so that a revoke goes uncounted and shows what the sweep reads.
#[tokio::test]
async fn the_sweep_reads_access_again_only_when_it_changed() {
    let (state, _root) = crate::first_run::tests::state_with(Config {
        step_up: false,
        ..Config::login_without_file()
    })
    .await;
    state
        .db
        .run(|s| {
            for name in ["dev-ssh", "lab-ssh"] {
                let entry = target_input(name, "ssh", &["ops"])
                    .check()
                    .map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let (_, alice) = signed_in(&state, "alice", &["ops"]).await;
    let alice = Principal::User(alice);
    let mut on_dev = person_session(&state, "s-dev", &alice, "dev-ssh");
    assert_eq!(sweep_once(&state).await, super::Ended::default());

    // Alice loses ops, uncounted: her session goes on, its access not read again.
    state
        .db
        .run(|s| {
            s.execute_batch("DROP TRIGGER access_changes_role_grants_delete")?;
            s.revoke_roles("alice@example.test", &["ops".to_owned()], 2)
        })
        .await
        .unwrap();
    assert_eq!(sweep_once(&state).await, super::Ended::default());
    // A session of hers that opens now is read once, on its own: it ends, the other goes on.
    let mut on_lab = person_session(&state, "s-lab", &alice, "lab-ssh");
    let ended = sweep_once(&state).await;
    assert_eq!(ended.sessions, ["s-lab"]);
    settle().await;
    assert!(ended_revoked(&mut on_lab));
    assert!(on_dev.try_recv().is_err());
    state.sessions.lock().unwrap().remove("s-lab");
    assert_eq!(sweep_once(&state).await, super::Ended::default());

    // Any counted change, here bob's grant, and every session's access is read again.
    state
        .db
        .run(|s| s.grant_roles("bob@example.test", &["lab".to_owned()], 3))
        .await
        .unwrap();
    let ended = sweep_once(&state).await;
    assert_eq!(ended.sessions, ["s-dev"]);
    settle().await;
    assert!(ended_revoked(&mut on_dev));
}
