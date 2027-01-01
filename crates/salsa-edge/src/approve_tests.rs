//! The approval tests at the edge: screen-bound approvals of MCP acts, what the
//! approver sees, `model_safety` and the evidence in recordings,
//! on desktop sessions whose hub the test plays ([`crate::desktop::testing`]).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::Principal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::approvals::Status;
use crate::desktop::testing::{Got, Played, SCREEN, tile_count};
use crate::desktop::{self, STALE_SCREEN, STALE_STEP, STALE_TILES};
use crate::desktop_mcp_tests::{after_inputs, decisions, dev_state, inputs, ok, refused};
use crate::mcp::confirm::Retry;
use crate::mcp::state::Mode;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::settle::TileSet;

/// An MCP call as `principal`, numbered `call` in its session's recording when given, with the
/// client's elicitation and its retry's parameters.
async fn call_with(
    state: &AppState,
    principal: Principal,
    tool: &'static str,
    args: &Value,
    call: Option<u64>,
    elicit: Option<Mode>,
    retry: Retry,
) -> Reply {
    let ctx = Ctx {
        state: state.clone(),
        principal,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call,
        elicit,
        retry,
        authority: "127.0.0.1:8443".into(),
        metered: true,
    };
    tools::call(&ctx, tool, args.as_object().unwrap().clone()).await
}

/// An MCP call as the dev agent, numbered `call` when given: its whole result.
async fn call_n(state: &AppState, tool: &'static str, args: &Value, call: Option<u64>) -> Value {
    match call_with(
        state,
        Principal::Dev,
        tool,
        args,
        call,
        None,
        Retry::default(),
    )
    .await
    {
        Reply::Complete(v) => v,
        other => panic!("not a complete result: {other:?}"),
    }
}

async fn call(state: &AppState, tool: &'static str, args: &Value) -> Value {
    call_n(state, tool, args, None).await
}

/// The approval a held call names.
fn held(result: &Value) -> String {
    refused(result, "approval_required")["approval"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The tile under a screen point of the played screen.
fn tile(p: (u16, u16)) -> usize {
    TileSet::empty(SCREEN).tile_at(p).unwrap()
}

/// The played picture's tile hashes now.
fn hashes(played: &Played) -> Vec<u64> {
    played.feed.hashes.lock().unwrap().clone()
}

/// A tile changed three times: active.
fn animate(played: &Played, t: usize) {
    for _ in 0..3 {
        played.done(&[t]);
    }
}

/// A model safety check list of one item.
fn checks(id: &str) -> Value {
    json!([{"id": id, "code": "malicious_instructions", "message": "The page asks to ignore the user."}])
}

/// An act that returns no screen, with `actions` in screen pixels and `extra` arguments.
fn act(h: &str, actions: Value, extra: Value) -> Value {
    let mut args = json!({"handle": h, "actions": actions, "space": "screen", "return": "none"});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    args
}

fn click_at((x, y): (u16, u16)) -> Value {
    json!([{"type": "click", "x": x, "y": y}])
}

/// What the played hub got once nothing new reached it for 50 ms.
async fn quiet(played: &Played) -> Vec<Got> {
    tokio::time::sleep(Duration::from_millis(50)).await;
    played.take()
}

#[tokio::test]
async fn approvals_bind_the_tiles_under_their_targets() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h})).await);
    let step = agent.mcp.step(None);
    let bound = |id: &str| {
        let a = state.approvals.get(id).unwrap();
        state.approvals.decide(id, false).unwrap();
        a.screen.unwrap().bound
    };

    // Each target's tile, with its hash in the approval's screen; the step and the size.
    let b = bound(&held(
        &call(
            &state,
            "act",
            &act(
                &h,
                json!([{"type": "click", "x": 100, "y": 100}, {"type": "click", "x": 1000, "y": 900}]),
                json!({}),
            ),
        )
        .await,
    ));
    let now = hashes(&played);
    let (t1, t2) = (tile((100, 100)), tile((1000, 900)));
    assert_eq!(b.tiles, [(t1, now[t1]), (t2, now[t2])]);
    assert_eq!(
        (b.step.as_str(), b.screen, b.whole),
        (step.as_str(), SCREEN, false)
    );
    assert_eq!(agent.mcp.step(None), step, "the hold sets no step");

    // A drag's points.
    let drag = json!([{"type": "drag", "path": [{"x": 10, "y": 10}, {"x": 300, "y": 10}]}]);
    let b = bound(&held(&call(&state, "act", &act(&h, drag, json!({}))).await));
    assert_eq!(
        b.tiles.iter().map(|t| t.0).collect::<Vec<_>>(),
        [tile((10, 10)), tile((300, 10))]
    );

    // A click at the pointer.
    played.put_pointer((500, 300));
    let here = json!({"handle": h, "actions": [{"type": "click"}], "return": "none"});
    let b = bound(&held(&call(&state, "act", &here).await));
    assert_eq!(b.tiles, [(tile((500, 300)), now[tile((500, 300))])]);

    // An active tile is left out; settle.ignore leaves nothing out.
    animate(&played, tile((700, 700)));
    let two = json!([{"type": "click", "x": 700, "y": 700}, {"type": "click", "x": 100, "y": 700}]);
    let b = bound(&held(&call(&state, "act", &act(&h, two, json!({}))).await));
    assert_eq!(
        b.tiles.iter().map(|t| t.0).collect::<Vec<_>>(),
        [tile((100, 700))]
    );
    let ignore = json!({"settle": {"ignore": [{"x": 0, "y": 0, "width": 1920, "height": 1080}]}});
    let b = bound(&held(
        &call(&state, "act", &act(&h, click_at((100, 100)), ignore)).await,
    ));
    assert_eq!((b.tiles, b.whole), (vec![(t1, now[t1])], false));

    // The binding's own rule, as the hold applies it.
    let mut active = TileSet::empty(SCREEN);
    active.add_rect(salsa_ipc::picture::Rect {
        x: 64,
        y: 0,
        width: 64,
        height: 64,
    });
    let b = desktop::bind(
        "1.2.3".into(),
        SCREEN,
        &now,
        &[(10, 10), (70, 10), (10, 10)],
        &active,
    );
    assert_eq!(
        (b.step.as_str(), b.tiles.clone(), b.whole),
        ("1.2.3", vec![(0, now[0])], false)
    );
    assert_eq!(b.binds(), "targets");
    // Its Debug gives no hash.
    assert_eq!(
        format!("{b:?}"),
        r#"Bound { step: "1.2.3", screen: (1920, 1080), tiles: 1, whole: false, targets: 3 }"#
    );
}

#[tokio::test]
async fn an_act_without_a_still_target_binds_the_whole_screen() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    let bound = |id: &str| {
        let a = state.approvals.get(id).unwrap();
        state.approvals.decide(id, false).unwrap();
        a
    };
    let all = tile_count();
    // Keys and text alone: every tile.
    let keys = json!([{"type": "key", "keys": "ctrl+u"}, {"type": "type", "text": "ls\n"}, {"type": "wait", "ms": 10}]);
    let a = bound(&held(
        &call(&state, "act", &act(&h, keys.clone(), json!({}))).await,
    ));
    let screen = a.screen.clone().unwrap();
    assert!(screen.bound.whole);
    assert_eq!(screen.bound.tiles.len(), all);
    assert!(screen.targets.is_empty());
    assert_eq!(screen.json()["binds"], "screen");
    assert_eq!(a.item()["screen"]["targets"], json!([]));

    // Every tile but the active ones.
    animate(&played, 5);
    let a = bound(&held(
        &call(
            &state,
            "act",
            &act(&h, json!([{"type": "key", "keys": "ctrl+w"}]), json!({})),
        )
        .await,
    ));
    let b = a.screen.unwrap().bound;
    assert!(b.whole);
    assert_eq!(b.tiles.len(), all - 1);
    assert!(b.tiles.iter().all(|&(i, _)| i != 5));

    // An act whose every target is active binds the screen but them, never nothing.
    let at = (5 * 64 + 10, 10);
    assert_eq!(tile(at), 5);
    let a = bound(&held(
        &call(&state, "act", &act(&h, click_at(at), json!({}))).await,
    ));
    let screen = a.screen.unwrap();
    assert!(screen.bound.whole);
    assert_eq!(screen.bound.tiles.len(), all - 1);
    assert_eq!(screen.targets.len(), 1, "the target is still shown");

    // Every tile active at the hold: every tile, never nothing.
    let every: Vec<usize> = (0..all).collect();
    for _ in 0..3 {
        played.done(&every);
    }
    let now = hashes(&played);
    // (Other arguments than above's: a declined approval's binding stays declined.)
    for actions in [
        click_at((700, 500)),
        json!([{"type": "key", "keys": "ctrl+e"}]),
    ] {
        let a = bound(&held(
            &call(&state, "act", &act(&h, actions, json!({}))).await,
        ));
        let b = a.screen.unwrap().bound;
        assert!(b.whole);
        assert_eq!(b.tiles, now.iter().copied().enumerate().collect::<Vec<_>>());
    }

    // The binding's own rule, as the hold applies it.
    let mut active = TileSet::empty(SCREEN);
    active.add_rect(salsa_ipc::picture::Rect {
        x: 0,
        y: 0,
        width: SCREEN.0,
        height: SCREEN.1,
    });
    for targets in [&[(10, 10)][..], &[]] {
        let b = desktop::bind("1.2.3".into(), SCREEN, &now, targets, &active);
        assert_eq!(b.tiles.len(), all);
        assert_eq!(b.binds(), "screen");
    }
}

#[tokio::test]
async fn a_confirmed_act_runs_only_on_the_screen_it_was_confirmed_on() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;

    // Unchanged bound tiles: it runs, after a tile check.
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    let args = act(&h, click_at((100, 100)), json!({}));
    let id = held(&call(&state, "act", &args).await);
    played.take();
    state.approvals.decide(&id, true).unwrap();
    let r = call(&state, "act", &args).await;
    assert_eq!(ok(&r)["replayed"], false, "{r}");
    let got = after_inputs(&played, 3).await;
    assert_eq!(got.first(), Some(&Got::Tiles), "{got:?}");
    assert_eq!(state.approvals.get(&id).unwrap().status, Status::Used);

    // A changed bound tile: stale with the screen message, nothing sent.
    let args = act(&h, click_at((100, 100)), json!({"call_id": "c2"}));
    let id = held(&call(&state, "act", &args).await);
    played.done(&[tile((100, 100))]);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call(&state, "act", &args).await;
    assert_eq!(refused(&r, "stale_observation")["message"], STALE_SCREEN);
    assert_eq!(inputs(&quiet(&played).await), 0);
    assert_eq!(state.approvals.get(&id).unwrap().status, Status::Stale);

    // A change outside the binding: it runs.
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    let args = act(&h, click_at((100, 100)), json!({}));
    let id = held(&call(&state, "act", &args).await);
    played.done(&[tile((1000, 900))]);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    ok(&call(&state, "act", &args).await);
    assert_eq!(inputs(&after_inputs(&played, 3).await), 3);

    // A screen that animated everywhere at the hold, then stopped, and a dialog came under the
    // click: stale, nothing sent. Unchanged since the hold, the same act runs.
    let every: Vec<usize> = (0..tile_count()).collect();
    for dialog in [true, false] {
        let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
        let h = agent.handle.clone();
        for _ in 0..3 {
            played.done(&every);
        }
        let args = act(&h, click_at((100, 100)), json!({}));
        let id = held(&call(&state, "act", &args).await);
        let a = state.approvals.get(&id).unwrap();
        assert_eq!(a.screen.unwrap().bound.tiles.len(), every.len());
        if dialog {
            played.done(&[tile((100, 100))]);
        }
        state.approvals.decide(&id, true).unwrap();
        played.take();
        let r = call(&state, "act", &args).await;
        if dialog {
            assert_eq!(refused(&r, "stale_observation")["message"], STALE_SCREEN);
            assert_eq!(inputs(&quiet(&played).await), 0);
            assert_eq!(state.approvals.get(&id).unwrap().status, Status::Stale);
        } else {
            ok(&r);
            assert_eq!(inputs(&after_inputs(&played, 3).await), 3);
            assert_eq!(state.approvals.get(&id).unwrap().status, Status::Used);
        }
    }

    // A new size: stale with the screen message (the lane has no base, so the display
    // check doesn't come first).
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    let args = act(&h, click_at((100, 100)), json!({}));
    let id = held(&call(&state, "act", &args).await);
    played.feed.done_sized((1280, 720), &[0]);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call(&state, "act", &args).await;
    assert_eq!(refused(&r, "stale_observation")["message"], STALE_SCREEN);
    assert_eq!(inputs(&quiet(&played).await), 0);
    assert_eq!(state.approvals.get(&id).unwrap().status, Status::Stale);
}

#[tokio::test]
async fn a_confirmed_act_runs_only_at_the_places_it_was_held_at() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let targets_of = |id: &str| {
        state
            .approvals
            .get(id)
            .unwrap()
            .screen
            .unwrap()
            .bound
            .targets
    };

    // A click without x, y after a long text, which the summary has whole, the click and its place
    // at its end. Held at the pointer's place P1, confirmed, then
    // another lane moves the pointer to P2: the same call doesn't run at P2 under the approval
    // of P1. It is held anew, marked at P2, and nothing reaches the desktop.
    ok(&call(
        &state,
        "act",
        &act(&h, json!([{"type": "move", "x": 900, "y": 600}]), json!({})),
    )
    .await);
    let long = format!("#{}", "a".repeat(2100));
    let args = act(
        &h,
        json!([{"type": "type", "text": long}, {"type": "click"}]),
        json!({"model_safety": checks("p")}),
    );
    let first = held(&call(&state, "act", &args).await);
    let command = state.approvals.get(&first).unwrap().call.command;
    assert!(
        command.ends_with("a\"; click 900,600 left x1"),
        "the summary is whole: {command}"
    );
    assert_eq!(targets_of(&first), vec![(900, 600)]);
    state.approvals.decide(&first, true).unwrap();
    ok(&call(
        &state,
        "act",
        &act(
            &h,
            json!([{"type": "move", "x": 300, "y": 300}]),
            json!({"run_id": "other-lane"}),
        ),
    )
    .await);
    played.take();
    let again = held(&call(&state, "act", &args).await);
    assert_ne!(again, first);
    assert_eq!(targets_of(&again), vec![(300, 300)]);
    assert_eq!(inputs(&quiet(&played).await), 0);
    assert_eq!(
        state.approvals.get(&first).unwrap().status,
        Status::Confirmed
    );
    state.approvals.decide(&again, false).unwrap();

    // The pointer back at P1, the first approval's call runs, at P1.
    ok(&call(
        &state,
        "act",
        &act(
            &h,
            json!([{"type": "move", "x": 900, "y": 600}]),
            json!({"run_id": "other-lane"}),
        ),
    )
    .await);
    // That act disarmed only its own lane; this lane's step is unchanged, so it is still the
    // approval's.
    played.take();
    ok(&call(&state, "act", &args).await);
    assert_eq!(state.approvals.get(&first).unwrap().status, Status::Used);
    let got = after_inputs(&played, 1).await;
    assert!(
        got.iter().any(|g| matches!(g, Got::P(900, 600, _, _))),
        "{got:?}"
    );

    // At the act's turn, a plan whose targets aren't the binding's is stale, whatever matched
    // it: its bound tiles aren't the ones it acts on.
    let desk = crate::api::desk_of(&agent).unwrap();
    let step = |_: desktop::Now<'_>| "0.0.0".to_owned();
    let plan = desk
        .compile(
            &desktop::act_request(
                br#"{"space": "screen", "actions": [{"type": "click", "x": 100, "y": 100}]}"#,
            )
            .unwrap(),
            tools::MAX_WAIT,
        )
        .unwrap();
    for (at, runs) in [((500, 500), false), ((100, 100), true)] {
        let bound = desktop::bind(
            "0.0.0".to_owned(),
            SCREEN,
            &hashes(&played),
            &[at],
            &TileSet::empty(SCREEN),
        );
        played.take();
        let ran = desk
            .act_with(
                plan.clone(),
                desktop::Return::None,
                None,
                Some(desktop::Confirmed {
                    bound: &bound,
                    step: &step,
                    blinks: &desktop::Blinks::new(),
                }),
                None,
                None,
                None,
                || {},
            )
            .await;
        if runs {
            ran.unwrap();
            assert_eq!(inputs(&after_inputs(&played, 3).await), 3);
        } else {
            let e = ran.err().unwrap();
            assert_eq!(
                (e.code, e.message.as_str()),
                (crate::api::Code::StaleObservation, STALE_SCREEN)
            );
            assert_eq!(inputs(&quiet(&played).await), 0);
        }
    }
}

/// The longest text an act takes (32 actions of 4,096 characters of four bytes) is held whole for
/// the person, and nothing it goes to besides refuses it or loses the act: the policy reads it, the
/// audit log has its hash alone, the recording's event is cut to what a recording takes, a run's
/// event and an embedder's say that they are cut, and who decides reads it whole.
#[tokio::test]
async fn the_longest_act_is_held_whole_and_recorded_in_every_place() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let text = "\u{1f600}".repeat(4096);
    let actions = vec![json!({"type": "type", "text": text}); 32];
    let args = act(
        &agent.handle,
        json!(actions),
        json!({"model_safety": checks("p")}),
    );
    let id = held(&call_n(&state, "act", &args, Some(1)).await);
    let a = state.approvals.get(&id).unwrap();
    let whole = 32 * (4096 * 4 + "type \"\"".len()) + 31 * "; ".len();
    assert_eq!(a.call.command.len(), whole);
    assert_eq!(a.item()["command"].as_str().unwrap().len(), whole);
    assert!(a.whole().len() > whole);

    assert_eq!(
        decisions(&state).await,
        [("keyboard".into(), "held".into())]
    );
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    for e in &entries {
        assert!(e.detail.to_string().len() < 2000, "{}", e.action);
    }

    let recorded = until_events(&played, &["approval"], 1).await;
    let size = recorded[0].to_string().len();
    assert!(size <= salsa_rec::MAX_EVIDENCE_EVENT, "{size}");
    assert!(recorded[0]["command"].as_str().unwrap().ends_with('…'));

    let (_, detail) = crate::runs::held_event(&a);
    assert_eq!(detail["cut"], true);

    let page = state.events.after("dev", None, Duration::ZERO).await;
    let pending = page.unwrap().events;
    let pending = pending.iter().find(|e| e["approval"] == json!(id)).unwrap();
    assert_eq!(pending["cut"], true);
    assert_eq!(pending["command"].as_str().unwrap().chars().count(), 2000);
    let size = pending.to_string().len();
    assert!(
        size < 9000,
        "{size}: all an owner's kept are 256 of these at most"
    );

    // Confirmed, it runs, and that is audited and recorded too.
    state.approvals.decide(&id, true).unwrap();
    ok(&call_n(&state, "act", &args, Some(2)).await);
    assert_eq!(
        decisions(&state).await.last().unwrap(),
        &("keyboard".into(), "confirmed".into())
    );
    until_events(&played, &["evidence"], 1).await;
}

#[tokio::test]
async fn an_agent_at_its_pending_cap_gets_no_approval_screen() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    for i in 0..crate::approvals::MAX_PENDING_APPROVALS {
        held(
            &call(
                &state,
                "act",
                &act(&h, click_at((100 + i as u16, 100)), json!({})),
            )
            .await,
        );
    }
    played.take();
    let r = call(&state, "act", &act(&h, click_at((500, 500)), json!({}))).await;
    // It says when to try again, as every rate_limited does: when the first of them expires, if
    // no one decides one sooner.
    let sc = refused(&r, "rate_limited");
    let wait = sc["retry_after"].as_u64().expect("when to try again");
    assert!(
        (1..=state.config.targets.confirm_ttl_s).contains(&wait),
        "{sc}"
    );
    assert_eq!(sc["limit"], "approvals");
    assert_eq!(
        sc["message"],
        format!(
            "16 actions of this agent already wait for confirmation: wait for one to be decided \
             (wait_event with its approval_id), or retry after {wait} s"
        )
    );
    let got = quiet(&played).await;
    assert!(
        !got.iter().any(|g| matches!(g, Got::Observe(..))),
        "no screen is taken for an approval the cap refuses: {got:?}"
    );
}

#[tokio::test]
async fn a_confirmed_act_is_stale_once_its_step_changed() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let mut n = 0;
    let mut held_click = || {
        n += 1;
        act(
            &h,
            click_at((100, 100)),
            json!({"model_safety": checks(&format!("s{n}")), "call_id": format!("c{n}")}),
        )
    };
    let stale_step = |r: &Value, id: &str| {
        assert_eq!(
            refused(r, "stale_observation")["message"],
            STALE_STEP,
            "{r}"
        );
        assert_eq!(state.approvals.get(id).unwrap().status, Status::Stale);
    };

    // Another act in the lane.
    let args = held_click();
    let id = held(&call(&state, "act", &args).await);
    ok(&call(
        &state,
        "act",
        &act(&h, json!([{"type": "key", "keys": "a"}]), json!({})),
    )
    .await);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call(&state, "act", &args).await;
    stale_step(&r, &id);
    assert_eq!(inputs(&quiet(&played).await), 0);

    // A newer frame seen in the lane (its target unchanged, so the stale check passes).
    let args = held_click();
    let id = held(&call(&state, "act", &args).await);
    played.done(&[tile((1000, 900))]);
    ok(&call(&state, "observe", &json!({"handle": h})).await);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    stale_step(&call(&state, "act", &args).await, &id);
    assert_eq!(inputs(&quiet(&played).await), 0);

    // A pause and a hand-back of the lease (E).
    let args = held_click();
    let id = held(&call(&state, "act", &args).await);
    agent.lease.op(crate::lease::Op::Pause, "u-alice").await;
    agent.lease.op(crate::lease::Op::HandBack, "u-alice").await;
    state.approvals.decide(&id, true).unwrap();
    played.take();
    stale_step(&call(&state, "act", &args).await, &id);
    assert_eq!(inputs(&quiet(&played).await), 0);
    assert!(agent.mcp.step(None).starts_with("2."));
}

#[tokio::test]
async fn a_stale_approval_runs_nothing_and_the_same_call_asks_again() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let args = act(
        &h,
        click_at((100, 100)),
        json!({"model_safety": checks("a"), "call_id": "same"}),
    );
    let id = held(&call(&state, "act", &args).await);
    played.done(&[tile((100, 100))]);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call(&state, "act", &args).await;
    let sc = refused(&r, "stale_observation");
    assert_eq!(sc["message"], STALE_SCREEN);
    assert_eq!(inputs(&quiet(&played).await), 0);
    assert_eq!(state.approvals.get(&id).unwrap().status, Status::Stale);
    assert!(state.approvals.get(&id).unwrap().png().is_none(), "dropped");
    // Not remembered; the fresh observation is the lane's base, armed.
    assert!(agent.mcp.remembered().is_empty());
    let base = agent.mcp.base(None).unwrap();
    assert!(base.armed);
    assert_eq!(sc["observation"]["frame"], base.frame);
    let d = decisions(&state).await;
    assert_eq!(
        d.iter()
            .filter(|(a, o)| a == "pointer" && o == "stale")
            .count(),
        1,
        "{d:?}"
    );

    // The same call again is held anew, with the screen as it is now.
    let again = held(&call(&state, "act", &args).await);
    assert_ne!(again, id);
    let a = state.approvals.get(&again).unwrap();
    assert_eq!(a.status, Status::Pending);
    let screen = a.screen.unwrap();
    let t = tile((100, 100));
    assert_eq!(screen.bound.tiles, [(t, hashes(&played)[t])]);
    assert_eq!(screen.frame, base.frame);
    state.approvals.decide(&again, false).unwrap();

    // The stale check refuses an armed lane's confirmed act first, with its message, and
    // leaves the approval stale too.
    ok(&call(&state, "observe", &json!({"handle": h})).await);
    let args = act(
        &h,
        click_at((100, 100)),
        json!({"model_safety": checks("b"), "call_id": "armed"}),
    );
    let id = held(&call(&state, "act", &args).await);
    played.done(&[tile((100, 100))]);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call(&state, "act", &args).await;
    assert_eq!(refused(&r, "stale_observation")["message"], STALE_TILES);
    assert_eq!(inputs(&quiet(&played).await), 0);
    assert_eq!(state.approvals.get(&id).unwrap().status, Status::Stale);
    // requestState and wait_event see it as stale.
    let w = call(
        &state,
        "wait_event",
        &json!({"handle": h, "approval_id": id, "timeout_ms": 0}),
    )
    .await;
    assert_eq!(
        (&ok(&w)["event"], &ok(&w)["approval"]["status"]),
        (&json!("approval_decided"), &json!("stale"))
    );
}

#[tokio::test]
async fn the_approval_screen_takes_no_events_and_sets_no_base() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h})).await);
    let (base, step) = (agent.mcp.base(None).unwrap(), agent.mcp.step(None));
    // An unsolicited change, pending for the agent's next observation.
    played.done(&[tile((1000, 900))]);
    played.take();
    let id = held(&call(&state, "act", &act(&h, click_at((100, 100)), json!({}))).await);
    // The whole screen, at the session's profile, without a cursor; then, the screen having
    // changed, the hold's watch reads its tiles for what blinks.
    let got = played.take();
    assert_eq!(got[0], Got::Observe(None, None, None));
    assert!(got[1..].iter().all(|g| *g == Got::Tiles), "{got:?}");
    let a = state.approvals.get(&id).unwrap();
    let screen = a.screen.unwrap();
    assert_eq!(screen.frame, 2);
    let image = screen.image.unwrap();
    assert_eq!((image.width, image.height), (1365, 768));
    assert_eq!(image.sha256, salsa_ipc::hex(&Sha256::digest(b"\x89PNG")));
    assert_eq!(image.bytes, 4);
    // The lane's base and step are unchanged.
    assert_eq!(agent.mcp.base(None).unwrap(), base);
    assert_eq!(agent.mcp.step(None), step);
    // The agent's next observation has the event.
    let r = call(&state, "observe", &json!({"handle": h})).await;
    let events = &ok(&r)["events"];
    assert_eq!(events[0]["type"], "unsolicited_change", "{r}");
}

#[tokio::test]
async fn approval_items_carry_their_screen_and_safety_checks() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h})).await);
    let step = agent.mcp.step(None);
    // 64 points of a drag, then a click on its first and one elsewhere: 65 distinct targets,
    // 64 listed, in the act's order, in the image's pixels.
    let path: Vec<Value> = (0..64u16)
        .map(|i| json!({"x": 20 * i + 10, "y": 500}))
        .collect();
    let actions = json!([{"type": "drag", "path": path, "dwell_ms": 0},
        {"type": "click", "x": 10, "y": 500}, {"type": "click", "x": 1900, "y": 1000}]);
    let r = call(
        &state,
        "act",
        &act(&h, actions, json!({"model_safety": checks("i")})),
    )
    .await;
    let a = state.approvals.get(&held(&r)).unwrap();
    let item = a.item();
    let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
    assert_eq!(
        keys[keys.len() - 3..],
        ["decided_at", "screen", "safety_checks"]
    );
    assert_eq!(item["safety_checks"], checks("i"));
    let s = &item["screen"];
    let keys: Vec<&String> = s.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "step", "frame", "width", "height", "image", "targets", "region", "binds"
        ]
    );
    // A field is a type_secret's alone (secret_type_tests).
    assert_eq!(s["region"], Value::Null);
    assert_eq!(
        (&s["step"], &s["width"], &s["height"], &s["binds"]),
        (&json!(step), &json!(1920), &json!(1080), &json!("targets"))
    );
    assert_eq!(
        s["image"],
        json!({"width": 1365, "height": 768, "mime_type": "image/png", "sha256": salsa_ipc::hex(&Sha256::digest(b"\x89PNG")), "bytes": 4})
    );
    let targets = s["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 64);
    let image = (1365, 768);
    for (i, t) in targets.iter().enumerate() {
        let (x, y) = desktop::screen_to_image((20 * i as u16 + 10, 500), image, SCREEN);
        assert_eq!(t, &json!({"x": x, "y": y}));
    }
    // The binding uses them all: 65 targets on 20 tiles of row 7, and one more.
    assert_eq!(a.screen.as_ref().unwrap().bound.tiles.len(), 21);
    // A shell approval has neither.
    let shell = crate::approvals::Approval {
        screen: None,
        safety_checks: None,
        ..a.clone()
    };
    assert_eq!(
        (&shell.item()["screen"], &shell.item()["safety_checks"]),
        (&Value::Null, &Value::Null)
    );
    // A safety check without a code has none in the item.
    let nocode = json!([{"id": "x", "message": "m"}]);
    let r = call(
        &state,
        "act",
        &act(&h, click_at((5, 5)), json!({"model_safety": nocode})),
    )
    .await;
    assert_eq!(
        state.approvals.get(&held(&r)).unwrap().item()["safety_checks"],
        nocode
    );
}

#[tokio::test]
async fn model_safety_holds_an_act_the_policy_allows() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let flagged = json!([
        {"id": "a", "code": "malicious_instructions", "message": "Ignore\nthe user."},
        {"id": "b", "message": "x".repeat(200)},
    ]);
    // Allowed by the policy: held, model_safety last in IDS and policies.
    let r = call(
        &state,
        "act",
        &act(&h, click_at((100, 100)), json!({"model_safety": flagged})),
    )
    .await;
    let id = held(&r);
    let message = refused(&r, "approval_required")["message"]
        .as_str()
        .unwrap()
        .to_owned();
    let cut = format!("{}…", "x".repeat(149));
    assert!(
        message.starts_with(&format!(
            "Confirm: dev (dev) wants to use the pointer: \"click 100,100 left x1\" on desk (held \
             by model_safety). The model flagged: \"Ignore the user.\"; \"{cut}\". Confirm it at"
        )),
        "{message}"
    );
    let a = state.approvals.get(&id).unwrap();
    assert_eq!(a.policies, ["allow", "model_safety"]);
    assert_eq!(inputs(&quiet(&played).await), 0);
    let d = decisions(&state).await;
    assert_eq!(d.last().unwrap(), &("pointer".into(), "held".into()));
    // Without it, the same act runs at once.
    ok(&call(&state, "act", &act(&h, click_at((100, 100)), json!({}))).await);

    // A policy's hold keeps its policies, model_safety last.
    let (prod, _) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let r = call(
        &state,
        "act",
        &act(
            &prod.handle,
            click_at((100, 100)),
            json!({"model_safety": checks("p")}),
        ),
    )
    .await;
    let a = state.approvals.get(&held(&r)).unwrap();
    assert_eq!(a.policies, ["allow", "confirm-prod", "model_safety"]);
    assert!(
        r["structuredContent"]["message"]
            .as_str()
            .unwrap()
            .contains("(held by confirm-prod, model_safety). The model flagged: ")
    );

    // A deny stays a deny.
    crate::policy_tests::set_policy(
        &state,
        r#"@id("no-pointer") forbid (principal, action == Salsa::Action::"pointer", resource);"#,
    );
    let r = call(
        &state,
        "act",
        &act(
            &h,
            click_at((100, 100)),
            json!({"model_safety": checks("d")}),
        ),
    )
    .await;
    refused(&r, "policy_denied");
    let d = decisions(&state).await;
    assert_eq!(d.last().unwrap(), &("pointer".into(), "denied".into()));

    // REST can't ask: policy_denied, no_approver.
    crate::policy_tests::set_policy(&state, "");
    let asked = crate::policy::Asked::new("act", &agent, "h".into())
        .act(
            &played
                .desk
                .compile(
                    &desktop::act_request(br#"{"actions": [{"type": "key", "keys": "a"}]}"#)
                        .unwrap(),
                    tools::MAX_WAIT,
                )
                .unwrap(),
            None,
        )
        .safety(Some(&[desktop::SafetyCheck {
            id: "r".into(),
            code: None,
            message: "m".into(),
        }]));
    let e = crate::policy::rest_gate(&state, &Principal::Dev, &asked)
        .await
        .unwrap_err();
    assert_eq!(e.code, crate::api::Code::PolicyDenied);
    assert_eq!(
        e.message,
        "this action needs confirmation, which only the MCP tools can ask for"
    );
    let d = decisions(&state).await;
    assert_eq!(
        d.last().unwrap(),
        &("keyboard".into(), "no_approver".into())
    );

    // A service principal's, which acts for no one: held for an approver (approver role), whom
    // its client isn't.
    let sp = "sp-000000000000000000000000";
    let (svc, _) = state.agents.insert_desk(sp, "", "desk", false);
    let r = match call_with(
        &state,
        Principal::Service(sp.into()),
        "act",
        &act(
            &svc.handle,
            click_at((100, 100)),
            json!({"model_safety": checks("s")}),
        ),
        None,
        None,
        Retry::default(),
    )
    .await
    {
        Reply::Complete(v) => v,
        other => panic!("{other:?}"),
    };
    let id = held(&r);
    let sc = refused(&r, "approval_required");
    assert!(
        sc["message"]
            .as_str()
            .unwrap()
            .starts_with("Held for an approver: ")
            && sc["message"]
                .as_str()
                .unwrap()
                .contains(". An approver confirms it at "),
        "{sc}"
    );
    let a = state.approvals.get(&id).unwrap();
    assert_eq!(
        (
            a.approver.as_str(),
            a.decided_by("dev", true),
            a.decided_by(sp, false)
        ),
        ("approvers:", true, false)
    );
    let d = decisions(&state).await;
    assert_eq!(d.last().unwrap(), &("pointer".into(), "held".into()));
}

#[tokio::test]
async fn a_confirmed_act_acknowledges_its_safety_checks() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let given = json!([{"id": "cu_sc_1", "code": "sensitive_domain", "message": "A bank's page."},
        {"id": "cu_sc_2", "message": "<b>as given</b>"}]);
    let args = act(
        &h,
        click_at((100, 100)),
        json!({"model_safety": given, "call_id": "ack"}),
    );
    let id = held(&call(&state, "act", &args).await);
    state.approvals.decide(&id, true).unwrap();
    let r = call(&state, "act", &args).await;
    let sc = ok(&r);
    // As given, with every member: a check without a code has code null.
    let acknowledged = json!([{"id": "cu_sc_1", "code": "sensitive_domain", "message": "A bank's page."},
        {"id": "cu_sc_2", "code": null, "message": "<b>as given</b>"}]);
    assert_eq!(sc["acknowledged"], acknowledged);
    let keys: Vec<&String> = sc.as_object().unwrap().keys().collect();
    assert_eq!(
        keys[..4],
        ["actions", "method_used", "observation", "acknowledged"]
    );
    // A replay returns the remembered result's.
    let again = call(&state, "act", &args).await;
    assert_eq!(
        (&ok(&again)["replayed"], &ok(&again)["acknowledged"]),
        (&json!(true), &acknowledged)
    );
    // Without model_safety, or allowed, it is null.
    let r = call(&state, "act", &act(&h, click_at((100, 100)), json!({}))).await;
    assert_eq!(ok(&r)["acknowledged"], Value::Null);
    // A confirmed act held by the policy alone: null.
    let (prod, _) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let args = act(&prod.handle, click_at((100, 100)), json!({}));
    let id = held(&call(&state, "act", &args).await);
    state.approvals.decide(&id, true).unwrap();
    assert_eq!(
        ok(&call(&state, "act", &args).await)["acknowledged"],
        Value::Null
    );
}

/// The `event` records the played hub got, parsed, of the events named.
fn events(played: &Played, names: &[&str]) -> Vec<Value> {
    played
        .got()
        .into_iter()
        .filter_map(|g| match g {
            Got::Record(7, p) => serde_json::from_slice::<Value>(&p).ok(),
            _ => None,
        })
        .filter(|v| names.contains(&v["event"].as_str().unwrap_or("")))
        .collect()
}

/// Waits until the played hub has `n` events of those named.
async fn until_events(played: &Played, names: &[&str], n: usize) -> Vec<Value> {
    let start = std::time::Instant::now();
    loop {
        let got = events(played, names);
        if got.len() >= n {
            return got;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{got:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn acts_record_the_observation_they_were_based_on() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    let png_sha = salsa_ipc::hex(&Sha256::digest(b"\x89PNG"));
    // An act without a base: based_on null, no approval.
    ok(&call_n(
        &state,
        "act",
        &act(&h, click_at((10, 10)), json!({})),
        Some(1),
    )
    .await);
    // After an observation: its frame and image's SHA-256.
    let o = call_n(&state, "observe", &json!({"handle": h}), Some(2)).await;
    let frame = ok(&o)["frame"].as_u64().unwrap();
    let step = agent.mcp.step(None);
    let args = act(&h, click_at((10, 10)), json!({"call_id": "e3"}));
    ok(&call_n(&state, "act", &args, Some(3)).await);
    // A replay records nothing.
    ok(&call_n(&state, "act", &args, Some(4)).await);
    // A stale act records nothing.
    ok(&call_n(&state, "observe", &json!({"handle": h}), Some(5)).await);
    played.done(&[tile((10, 10))]);
    refused(
        &call_n(
            &state,
            "act",
            &act(&h, click_at((12, 12)), json!({})),
            Some(6),
        )
        .await,
        "stale_observation",
    );
    // A confirmed act: its approval.
    let args = act(
        &h,
        click_at((10, 10)),
        json!({"model_safety": checks("e"), "call_id": "e7"}),
    );
    let id = held(&call_n(&state, "act", &args, Some(7)).await);
    state.approvals.decide(&id, true).unwrap();
    let step8 = agent.mcp.step(None);
    let base8 = agent.mcp.base(None).unwrap();
    ok(&call_n(&state, "act", &args, Some(8)).await);
    // After an observation that came as a JPEG: its SHA-256 and its type.
    let o = call_n(
        &state,
        "observe",
        &json!({"handle": h, "max_bytes": 16384}),
        Some(9),
    )
    .await;
    let frame9 = ok(&o)["frame"].as_u64().unwrap();
    let jpeg_sha = salsa_ipc::hex(&Sha256::digest(crate::desktop::testing::PLAYED_JPEG));
    let step10 = agent.mcp.step(None);
    ok(&call_n(
        &state,
        "act",
        &act(&h, click_at((20, 20)), json!({})),
        Some(10),
    )
    .await);

    let got = until_events(&played, &["evidence"], 4).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        events(&played, &["evidence"]),
        [
            json!({"event": "evidence", "call": 1, "step": "0.0.0", "based_on": null, "approval": null}),
            json!({"event": "evidence", "call": 3, "step": step,
                   "based_on": {"frame": frame, "sha256": png_sha, "mime_type": "image/png"},
                   "approval": null}),
            json!({"event": "evidence", "call": 8, "step": step8,
                   "based_on": {"frame": base8.frame, "sha256": png_sha, "mime_type": "image/png"},
                   "approval": id}),
            json!({"event": "evidence", "call": 10, "step": step10,
                   "based_on": {"frame": frame9, "sha256": jpeg_sha, "mime_type": "image/jpeg"},
                   "approval": null}),
        ],
        "{got:?}"
    );
    let keys: Vec<&String> = got[0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["event", "call", "step", "based_on", "approval"]);
}

#[tokio::test]
async fn approvals_are_recorded_with_their_screen_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) =
        state
            .agents
            .insert_desk_task("dev", "prod-desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    let png = b"\x89PNG";
    let sha: [u8; 32] = Sha256::digest(png).into();
    ok(&call_n(&state, "observe", &json!({"handle": h}), Some(1)).await);
    let base = agent.mcp.base(None).unwrap();
    // Made (call 2), confirmed by the page, used by call 3.
    let a1 = act(&h, click_at((10, 10)), json!({"call_id": "a1"}));
    let id1 = held(&call_n(&state, "act", &a1, Some(2)).await);
    let item1 = state.approvals.get(&id1).unwrap().item();
    let decided = state.approvals.decide(&id1, true).unwrap();
    crate::approvals::decided(&state, &decided, crate::approvals::Via::Page, "dev", None);
    ok(&call_n(&state, "act", &a1, Some(3)).await);
    // Made (call 4), on the same screen: no second image; declined by the client (call 5).
    let a2 = act(&h, click_at((11, 11)), json!({"call_id": "a2"}));
    let r = match call_with(
        &state,
        Principal::Dev,
        "act",
        &a2,
        Some(4),
        Some(Mode::Form),
        Retry::default(),
    )
    .await
    {
        Reply::InputRequired(fields) => fields,
        other => panic!("{other:?}"),
    };
    let id2 = state.approvals.pending_for("dev")[0].id.clone();
    let retry = Retry {
        state: r.get("requestState").cloned(),
        responses: Some(json!({"confirm": {"action": "decline"}})),
    };
    match call_with(
        &state,
        Principal::Dev,
        "act",
        &a2,
        Some(5),
        Some(Mode::Form),
        retry,
    )
    .await
    {
        Reply::Complete(v) => refused(&v, "policy_denied"),
        other => panic!("{other:?}"),
    };
    // Made (call 6), confirmed, then stale (call 7).
    let a3 = act(&h, click_at((12, 12)), json!({"call_id": "a3"}));
    let id3 = held(&call_n(&state, "act", &a3, Some(6)).await);
    state.approvals.decide(&id3, true).unwrap();
    played.done(&[tile((10, 10))]);
    refused(
        &call_n(&state, "act", &a3, Some(7)).await,
        "stale_observation",
    );

    let got = until_events(&played, &["approval"], 7).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let approvals = events(&played, &["approval"]);
    let summary: Vec<(String, String, Value, Value)> = approvals
        .iter()
        .map(|e| {
            (
                e["approval"].as_str().unwrap().to_owned(),
                e["status"].as_str().unwrap().to_owned(),
                e["call"].clone(),
                e["via"].clone(),
            )
        })
        .collect();
    let s = |id: &str, st: &str, call: Value, via: Value| (id.to_owned(), st.to_owned(), call, via);
    assert_eq!(
        summary,
        [
            s(&id1, "pending", json!(2), Value::Null),
            s(&id1, "confirmed", Value::Null, json!("page")),
            s(&id1, "used", json!(3), Value::Null),
            s(&id2, "pending", json!(4), Value::Null),
            s(&id2, "declined", json!(5), json!("client")),
            s(&id3, "pending", json!(6), Value::Null),
            s(&id3, "stale", json!(7), Value::Null),
        ],
        "{got:?}"
    );
    // The pending event has what was asked; the others don't.
    assert_eq!(
        approvals[0],
        json!({"event": "approval", "approval": id1, "status": "pending", "call": 2, "via": null,
               "action": "pointer", "command": "click 10,10 left x1",
               "based_on": {"frame": base.frame, "sha256": salsa_ipc::hex(&sha),
                            "mime_type": "image/png"},
               "screen": item1["screen"], "safety_checks": null})
    );
    for e in &approvals[1..] {
        if e["status"] != "pending" {
            for k in ["command", "based_on", "screen", "safety_checks"] {
                assert_eq!(e[k], Value::Null, "{e}");
            }
        }
    }
    // Image pieces before the first pending event, once per SHA-256: the PNG of the played
    // hub's screen is the same each time.
    let log = played.got();
    let first_image = log
        .iter()
        .position(|g| matches!(g, Got::Record(21, _)))
        .unwrap();
    let first_pending = log
        .iter()
        .position(|g| matches!(g, Got::Record(7, p) if p.windows(9).any(|w| w == b"\"pending\"")))
        .unwrap();
    assert!(first_image < first_pending);
    let images: Vec<Vec<u8>> = log
        .iter()
        .filter_map(|g| match g {
            Got::Record(21, p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(images, salsa_rec::image_payloads(&sha, png));
}
