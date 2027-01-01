//! Grace holds at the edge: an MCP act a `@hold("grace")` permit holds
//! waits out its grace and runs with no one's decision; a person's Stop in it declines it and
//! nothing is typed; a screen that changed under its target fails it, as a confirmed act's; the
//! audit log has the hold and its end; and the act's targets are marked on the session meanwhile.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use salsa_control::Principal;
use serde_json::{Value, json};

use crate::AppState;
use crate::approvals::{Approval, Status, Via};
use crate::desktop::testing::{Got, Played, SCREEN};
use crate::desktop_mcp_tests::{decisions, dev_state, inputs, ok, refused};
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::policy_tests::set_policy;
use crate::settle::TileSet;

/// A grace on the keyboard on `desk` (5 s, the default), and one of 1 s on its pointer.
const GRACE: &str = r#"
@id("grace-keys") @hold("grace")
permit (principal, action == Salsa::Action::"keyboard", resource == Salsa::Target::"desk");
@id("grace-clicks") @hold("grace") @grace("1s")
permit (principal, action == Salsa::Action::"pointer", resource == Salsa::Target::"desk");
"#;

/// An MCP call as the dev agent: its whole result.
async fn call(state: &AppState, tool: &'static str, args: Value) -> Value {
    let ctx = Ctx {
        state: state.clone(),
        principal: Principal::Dev,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call: None,
        elicit: None,
        retry: Retry::default(),
        authority: "127.0.0.1:8443".into(),
        metered: true,
    };
    match tools::call(&ctx, tool, args.as_object().unwrap().clone()).await {
        Reply::Complete(v) => v,
        other => panic!("not a complete result: {other:?}"),
    }
}

/// `act` with `actions` in screen pixels, returning no screen.
fn act(h: &str, actions: Value) -> Value {
    json!({"handle": h, "actions": actions, "space": "screen", "return": "none"})
}

/// The act that types: a click into a field at (100, 100), then text.
fn typing(h: &str) -> Value {
    act(
        h,
        json!([{"type": "click", "x": 100, "y": 100}, {"type": "type", "text": "hi"}]),
    )
}

/// The dev user's held call, once the call `running` made it: waits up to 5 s.
async fn held(state: &AppState) -> Approval {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(a) = state.approvals.pending_for("dev").into_iter().next() {
            return a;
        }
        assert!(Instant::now() < deadline, "nothing was held");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The keys the played hub got.
fn keys(got: &[Got]) -> usize {
    got.iter().filter(|g| matches!(g, Got::K(..))).count()
}

/// What the played hub got once nothing new reached it for 50 ms.
async fn quiet(played: &Played) -> Vec<Got> {
    tokio::time::sleep(Duration::from_millis(50)).await;
    played.take()
}

#[tokio::test]
async fn a_grace_hold_runs_its_act_after_its_grace() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    set_policy(&state, GRACE);
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let started = Instant::now();
    let running = tokio::spawn({
        let (state, args) = (state.clone(), typing(&h));
        async move { call(&state, "act", args).await }
    });

    // Held, for 5 s, with its screen; the person sees it as a held call with its grace.
    let a = held(&state).await;
    assert_eq!(a.grace_ms, Some(5_000));
    assert_eq!(a.action, salsa_control::policy::Action::Keyboard);
    let item = a.item();
    assert_eq!(
        item["grace_until"],
        json!(crate::runs::rfc3339_ms(a.created_ms + 5_000))
    );
    assert_eq!(item["screen"]["targets"].as_array().unwrap().len(), 1);
    // Its target is marked on the session for its watchers, numbered as the held screen's.
    let marks = agent.lease.marks.message().expect("marked");
    assert_eq!(
        (marks.rects[..2].to_vec(), marks.labels.clone()),
        (vec![100, 100], vec!["1".to_owned()])
    );
    assert_eq!(keys(&played.got()), 0, "nothing typed yet");

    let r = running.await.unwrap();
    ok(&r);
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(4_900) && took < Duration::from_secs(9),
        "{took:?}"
    );
    // The text was typed; the marks are gone.
    assert!(keys(&quiet(&played).await) > 0);
    assert!(
        agent.lease.marks.message().unwrap().ids.is_empty(),
        "the marks went with the grace"
    );
    assert_eq!(state.approvals.get(&a.id).unwrap().status, Status::Used);
    // Audited: held, then the grace's end; no person confirmed it.
    let d = decisions(&state).await;
    assert_eq!(
        d.iter()
            .filter(|(action, _)| action == "keyboard")
            .map(|(_, o)| o.as_str())
            .collect::<Vec<_>>(),
        ["held", "grace_elapsed"],
        "{d:?}"
    );
    // No approval_required, no wait_event: the call's own result.
    assert_eq!(r["structuredContent"]["replayed"], false);
}

#[tokio::test]
async fn a_person_s_stop_in_the_grace_declines_the_act() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    set_policy(&state, GRACE);
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let started = Instant::now();
    let running = tokio::spawn({
        let (state, args) = (state.clone(), typing(&h));
        async move { call(&state, "act", args).await }
    });
    let a = held(&state).await;
    // Stopped through the approver's API's path, by the person.
    let stopped = state.approvals.decide(&a.id, false).unwrap();
    crate::approvals::decided(&state, &stopped, Via::Page, "u-stopper", None);

    let r = running.await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(4), "it didn't wait");
    assert_eq!(
        refused(&r, "policy_denied")["message"],
        "the dev user declined this action"
    );
    assert_eq!(keys(&quiet(&played).await), 0, "nothing typed");
    assert!(agent.lease.marks.message().unwrap().ids.is_empty());
    // Audited: held, then declined, and who stopped it.
    let d = decisions(&state).await;
    assert_eq!(
        d.iter()
            .filter(|(action, _)| action == "keyboard")
            .map(|(_, o)| o.as_str())
            .collect::<Vec<_>>(),
        ["held", "declined"]
    );
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let by = entries
        .iter()
        .find(|e| e.action == "approval.decided")
        .unwrap();
    assert_eq!(
        (by.actor.as_str(), by.detail["decision"].as_str()),
        ("u-stopper", Some("declined"))
    );
    // The same act again is declined while the stop lasts, as a declined confirmation's.
    let again = call(&state, "act", typing(&h)).await;
    refused(&again, "policy_denied");
    assert_eq!(keys(&quiet(&played).await), 0);

    // Go now: a person's confirmation lets it run at once.
    let go = tokio::spawn({
        let (state, args) = (
            state.clone(),
            act(&h, json!([{"type": "type", "text": "go"}])),
        );
        async move { call(&state, "act", args).await }
    });
    let a = held(&state).await;
    let started = Instant::now();
    state.approvals.decide(&a.id, true).unwrap();
    ok(&go.await.unwrap());
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(keys(&quiet(&played).await) > 0);
    let d = decisions(&state).await;
    assert_eq!(d.last().unwrap(), &("keyboard".into(), "confirmed".into()));
}

#[tokio::test]
async fn a_screen_changed_under_the_target_in_the_grace_fails_the_act() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    set_policy(&state, GRACE);
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let click = act(&h, json!([{"type": "click", "x": 100, "y": 100}]));
    let running = tokio::spawn({
        let state = state.clone();
        async move { call(&state, "act", click).await }
    });
    let a = held(&state).await;
    assert_eq!(a.grace_ms, Some(1_000));
    // A dialog opened under the click's target meanwhile.
    played.done(&[TileSet::empty(SCREEN).tile_at((100, 100)).unwrap()]);
    played.take();
    let r = running.await.unwrap();
    assert_eq!(
        refused(&r, "stale_observation")["message"],
        crate::desktop::STALE_SCREEN_GRACE
    );
    assert_eq!(inputs(&quiet(&played).await), 0, "nothing clicked");
    assert_eq!(state.approvals.get(&a.id).unwrap().status, Status::Stale);
    let d = decisions(&state).await;
    assert_eq!(
        d.iter()
            .filter(|(action, _)| action == "pointer")
            .map(|(_, o)| o.as_str())
            .collect::<Vec<_>>(),
        ["held", "grace_elapsed", "stale"]
    );
}

/// Two lanes that make the same act on one session at once each run it: the second isn't refused
/// for the first's hold, which its arguments match.
#[tokio::test]
async fn the_same_act_of_two_lanes_in_one_grace_runs_twice() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    set_policy(&state, GRACE);
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let click = |lane: &str| {
        let mut args = act(
            &agent.handle,
            json!([{"type": "click", "x": 100, "y": 100}]),
        );
        args["run_id"] = json!(lane);
        args
    };
    let first = tokio::spawn({
        let (state, args) = (state.clone(), click("a"));
        async move { call(&state, "act", args).await }
    });
    held(&state).await;
    let second = tokio::spawn({
        let (state, args) = (state.clone(), click("b"));
        async move { call(&state, "act", args).await }
    });
    ok(&first.await.expect("the first lane's call"));
    ok(&second.await.expect("the second lane's call"));
    let d = decisions(&state).await;
    assert_eq!(
        d.iter()
            .filter(|(action, o)| action == "pointer" && o == "grace_elapsed")
            .count(),
        2,
        "{d:?}"
    );
    assert!(inputs(&quiet(&played).await) >= 2, "both clicked");
}

/// A confirmation among the holds makes the call one a person confirms, as before: no grace.
#[tokio::test]
async fn a_confirmation_among_the_holds_wins() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    set_policy(
        &state,
        r#"@id("grace-all-keys") @hold("grace")
           permit (principal, action == Salsa::Action::"keyboard", resource);"#,
    );
    let (agent, _played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let r = call(
        &state,
        "act",
        act(&agent.handle, json!([{"type": "type", "text": "x"}])),
    )
    .await;
    let id = refused(&r, "approval_required")["approval"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let a = state.approvals.get(&id).unwrap();
    assert_eq!(a.grace_ms, None);
    assert_eq!(a.item()["grace_until"], Value::Null);
}

/// A call that ends in its grace (the agent's connection went) leaves no grace hold counting down
/// for the person: its approval expires, and nothing is typed.
#[tokio::test]
async fn a_call_that_ends_in_its_grace_expires_its_hold() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    set_policy(&state, GRACE);
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let running = tokio::spawn({
        let (state, args) = (state.clone(), typing(&agent.handle));
        async move { call(&state, "act", args).await }
    });
    let a = held(&state).await;
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    assert_eq!(state.approvals.get(&a.id).unwrap().status, Status::Expired);
    assert!(state.approvals.pending_for("dev").is_empty());
    assert_eq!(keys(&quiet(&played).await), 0, "nothing typed");
}
