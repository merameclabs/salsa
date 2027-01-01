//! Desktop secrets' tests at the edge: an act's `type_secret` types a typeable
//! vault secret into a field once a person confirms it, the agent never sees the value, each value
//! is typed once, and the field is blanked in the screen's images until it is gone; on desktop
//! sessions whose hub the test plays ([`crate::desktop::testing`]).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::Principal;
use salsa_ipc::picture::Rect;
use serde_json::{Value, json};
use sha2::Digest as _;

use crate::AppState;
use crate::desktop::testing::{Drawn, Got, SCREEN, played, tile_count};
use crate::desktop::{self, Keys, Typed};
use crate::desktop_mcp_tests::{after_inputs, decisions, dev_state_with, ok, refused};
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::settle::TileSet;

/// The secret's value: typed, and never in a result, an approval or a record.
const VALUE: &str = "Pa55-word!";
/// The field it is typed into, in screen pixels (the played screen's), and the click's place.
const FIELD: Rect = Rect {
    x: 400,
    y: 300,
    width: 240,
    height: 32,
};
const CENTRE: (u16, u16) = (519, 315);

/// `--dev` with `desk` and `prod-desk`, and a vault in `dir` holding `otp` (typeable) and `plain`
/// (not), both bound to `desk`, and `elsewhere` (typeable), bound to `prod-desk`.
async fn state(dir: &std::path::Path) -> AppState {
    let state_dir = dir.join("state");
    let vault = salsa_keys::vault::FileSecretStore::open(&state_dir).unwrap();
    let desk = ["desk".to_owned()];
    let value = |v: &str| salsa_ipc::Secret::new(v.as_bytes().to_vec());
    vault
        .set_as("otp", &desk, &value(VALUE), false, true, 1_793_880_000)
        .unwrap();
    vault
        .set("plain", &desk, &value("plain-value"), false, 1_793_880_000)
        .unwrap();
    vault
        .set_as(
            "elsewhere",
            &["prod-desk".to_owned()],
            &value("elsewhere-value"),
            false,
            true,
            1_793_880_000,
        )
        .unwrap();
    let keys = crate::keys::in_process_at(&state_dir).await;
    dev_state_with(dir, keys).await
}

/// An MCP call as `principal`, numbered `call` in its session's recording: its whole result.
async fn call_as(
    state: &AppState,
    principal: Principal,
    tool: &'static str,
    args: &Value,
    call: Option<u64>,
) -> Value {
    let ctx = Ctx {
        state: state.clone(),
        principal,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call,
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

async fn call(state: &AppState, tool: &'static str, args: &Value, n: u64) -> Value {
    call_as(state, Principal::Dev, tool, args, Some(n)).await
}

/// An act of `type_secret` alone, in screen pixels, returning no screen.
fn type_secret(h: &str, name: &str) -> Value {
    json!({"handle": h, "space": "screen", "return": "none", "actions": [{"type": "type_secret",
        "ref": name, "region": {"x": FIELD.x, "y": FIELD.y, "width": FIELD.width,
        "height": FIELD.height}}]})
}

/// The keys `type` sends for `text` on VNC: each character's keysym pressed and released.
fn keys_of(text: &str) -> Vec<Got> {
    text.chars()
        .flat_map(|c| [Got::K(c as u32, true), Got::K(c as u32, false)])
        .collect()
}

/// The click at the field's centre that gives it the focus.
fn click() -> Vec<Got> {
    let (x, y) = CENTRE;
    vec![
        Got::P(x, y, 0, None),
        Got::P(x, y, 1, None),
        Got::P(x, y, 0, None),
    ]
}

fn inputs_of(got: &[Got]) -> Vec<Got> {
    got.iter()
        .filter(|g| matches!(g, Got::P(..) | Got::K(..)))
        .cloned()
        .collect()
}

/// The approval a held call names.
fn held(result: &Value) -> String {
    refused(result, "approval_required")["approval"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Every event the played hub recorded, by name.
fn events(got: &[Got], name: &str) -> Vec<Value> {
    got.iter()
        .filter_map(|g| match g {
            Got::Record(7, p) => serde_json::from_slice::<Value>(p).ok(),
            _ => None,
        })
        .filter(|v| v["event"] == name)
        .collect()
}

/// What the vault says of `name` now.
fn listed(state: &AppState, name: &str) -> salsa_ipc::keys::SecretInfo {
    salsa_keys::vault::FileSecretStore::open(&state.config.state_dir)
        .unwrap()
        .list()
        .unwrap()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap()
}

#[tokio::test]
async fn type_secret_types_a_vault_secret_once_under_a_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
    played.take();

    // Held on a target with no tag: secret.type, with the secret's name and its field.
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    let a = state.approvals.get(&id).unwrap();
    assert_eq!(a.action.as_str(), "secret.type");
    assert_eq!(a.call.secret_ref, "otp");
    assert_eq!(
        (
            a.call.region.x,
            a.call.region.y,
            a.call.region.width,
            a.call.region.height
        ),
        (400, 300, 240, 32)
    );
    assert_eq!(
        a.call.command,
        "type_secret \"otp\" into 400,300 240x32 (clicked at 519,315)"
    );
    assert_eq!(a.policies, ["allow", "confirm-secret-type"]);
    // The binding: the tile under the click, and every tile of the field.
    let bound = a.screen.as_ref().unwrap().bound.clone();
    let mut field = TileSet::empty(SCREEN);
    field.add_rect(FIELD);
    let want: Vec<usize> = (0..tile_count()).filter(|&i| field.contains(i)).collect();
    let mut got: Vec<usize> = bound.tiles.iter().map(|t| t.0).collect();
    got.sort_unstable();
    assert_eq!(got, want);
    assert!(!bound.whole);
    let item = a.item().to_string();
    assert!(!item.contains(VALUE), "{item}");
    assert!(
        inputs_of(&played.take()).is_empty(),
        "nothing typed while held"
    );
    assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");

    // Confirmed: the click at the field's centre, then the value's keys, and nothing else.
    state.approvals.decide(&id, true).unwrap();
    let result = call(&state, "act", &type_secret(&h, "otp"), 3).await;
    let sc = ok(&result);
    assert_eq!(sc["actions"], 1);
    assert!(!result.to_string().contains(VALUE), "{result}");
    let got = after_inputs(&played, 3 + 2 * VALUE.len()).await;
    let mut want = click();
    want.extend(keys_of(VALUE));
    assert_eq!(inputs_of(&got), want);
    assert!(listed(&state, "otp").typed_at.is_some(), "marked typed");
    // Marked in the recording: the secret's name and its field, never the value.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got = [got, played.take()].concat();
    let typed = events(&got, "secret_typed");
    assert_eq!(
        typed,
        [
            json!({"event": "secret_typed", "call": 3, "secret_ref": "otp",
                "region": {"x": 400, "y": 300, "width": 240, "height": 32}})
        ]
    );
    assert!(
        got.iter().all(|g| match g {
            Got::Record(_, p) => !String::from_utf8_lossy(p).contains(VALUE),
            _ => true,
        }),
        "no record holds the value"
    );

    // Blanked in the agent's observations while the field is there.
    assert_eq!(played.desk.blanks().len(), 1);
    ok(&call(&state, "observe", &json!({"handle": h}), 4).await);
    let got = played.take();
    assert!(got.contains(&Got::Blank(vec![FIELD])), "{got:?}");
    // What shows in the field (its dots, or the secret shown) doesn't end it.
    let own: Vec<usize> = (0..tile_count()).filter(|&i| field.contains(i)).collect();
    played.done(&own);
    ok(&call(&state, "observe", &json!({"handle": h}), 5).await);
    assert!(played.take().contains(&Got::Blank(vec![FIELD])));
    // The page around it changed: the field is gone, and the screen shows again.
    played.done(&desktop::ring(FIELD, SCREEN));
    ok(&call(&state, "observe", &json!({"handle": h}), 6).await);
    let got = played.take();
    assert!(!got.iter().any(|g| matches!(g, Got::Blank(_))), "{got:?}");
    assert!(played.desk.blanks().is_empty());

    // The value was typed: another act is refused at once, and says why; no person is asked to
    // confirm it. (Another act: the same one within 2 s is a replay.)
    let mut other = type_secret(&h, "otp");
    other["actions"][0]["region"]["width"] = json!(200);
    let again = call(&state, "act", &other, 7).await;
    let e = refused(&again, "policy_denied");
    assert!(e.get("approval").is_none(), "{again}");
    let message = e["message"].as_str().unwrap();
    assert!(message.contains("otp's value was typed at"), "{message}");
    assert!(message.contains("--typeable --replace"), "{message}");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty());
    let audited = decisions(&state).await;
    assert!(audited.contains(&("secret.type".to_owned(), "held".to_owned())));
}

/// The agent typed its user name, whose caret blinks
/// above the password field, held a type_secret into the field, and looks at the screen again
/// while a person confirms it. A look that changed only what blinks isn't a newer screen: the
/// confirmed act types. A look that changed the field is, and the act is stale.
#[tokio::test]
async fn a_confirmed_type_secret_runs_while_only_a_caret_blinks_beside_its_field() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    let grid = TileSet::empty(SCREEN);
    let mut field = TileSet::empty(SCREEN);
    field.add_rect(FIELD);
    // The user name's caret, in the field above, on a tile of its own.
    let caret = grid.tile_at((410, 200)).unwrap();
    assert!(!field.contains(caret) && grid.tile_at(CENTRE) != Some(caret));
    let field_tile = grid.tile_at(CENTRE).unwrap();
    // Each blink changes its tile; three in 3 s make it active.
    let blink = |n: usize| {
        for _ in 0..n {
            played.done(&[caret]);
        }
    };
    let mut n = 0;
    let mut call_n = |tool: &'static str, args: Value| {
        n += 1;
        let state = state.clone();
        async move { call(&state, tool, &args, n).await }
    };

    // The field changed after the hold, and the agent saw it: stale, nothing typed.
    blink(3);
    let seen = call_n("observe", json!({"handle": h})).await;
    assert!(
        !ok(&seen)["active_regions"].as_array().unwrap().is_empty(),
        "{seen}"
    );
    let id = held(&call_n("act", type_secret(&h, "otp")).await);
    played.done(&[field_tile]);
    ok(&call_n("observe", json!({"handle": h})).await);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call_n("act", type_secret(&h, "otp")).await;
    assert_eq!(
        refused(&r, "stale_observation")["message"],
        desktop::STALE_STEP,
        "{r}"
    );
    assert_eq!(
        state.approvals.get(&id).unwrap().status,
        crate::approvals::Status::Stale
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty(), "nothing typed");
    assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");

    // Held again on this screen; the caret blinks on, and the agent looks again: the screen it
    // sees changed only where the caret blinks, so the confirmed act types.
    blink(1);
    let id = held(&call_n("act", type_secret(&h, "otp")).await);
    blink(2);
    let seen = call_n("observe", json!({"handle": h})).await;
    let before = state.approvals.get(&id).unwrap().screen.unwrap().bound.step;
    assert_ne!(
        ok(&seen)["step"].as_str().unwrap(),
        before,
        "a newer frame was seen"
    );
    blink(1);
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let result = call_n("act", type_secret(&h, "otp")).await;
    let sc = ok(&result);
    assert_eq!(sc["actions"], 1);
    let got = after_inputs(&played, 3 + 2 * VALUE.len()).await;
    let mut want = click();
    want.extend(keys_of(VALUE));
    assert_eq!(inputs_of(&got), want);
    assert_eq!(
        state.approvals.get(&id).unwrap().status,
        crate::approvals::Status::Used
    );
    assert!(listed(&state, "otp").typed_at.is_some(), "typed once");
}

/// A tile beside the field that flickers
/// and settles on something new after the hold leaves the confirmed type_secret stale, though the
/// agent looked while it flickered (active then): its look once it settled shows a newer screen
/// than the hold's, and without that look, the screen at the act's turn does; the caret blinks
/// all along. Nothing is typed or released.
#[tokio::test]
async fn a_confirmed_type_secret_is_stale_once_a_change_seen_flickering_settled() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    let grid = TileSet::empty(SCREEN);
    let mut field = TileSet::empty(SCREEN);
    field.add_rect(FIELD);
    let caret = grid.tile_at((410, 200)).unwrap();
    // A banner beside the form, on tiles of its own.
    let banner = grid.tile_at((900, 200)).unwrap();
    for t in [caret, banner] {
        assert!(!field.contains(t) && grid.tile_at(CENTRE) != Some(t));
    }
    assert_ne!(caret, banner);
    let blink = |tile: usize, n: usize| {
        for _ in 0..n {
            played.done(&[tile]);
        }
    };
    let observe = |n: u64| {
        let state = state.clone();
        let h = h.clone();
        async move { ok(&call(&state, "observe", &json!({"handle": h}), n).await).clone() }
    };

    blink(caret, 3);
    observe(1).await;
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    blink(banner, 3);
    blink(caret, 1);
    let seen = observe(3).await;
    assert_eq!(
        seen["active_regions"].as_array().unwrap().len(),
        2,
        "the banner flickers beside the caret: {seen}"
    );
    tokio::time::sleep(crate::settle::ACTIVE_SPAN + Duration::from_millis(100)).await;
    blink(caret, 3);
    let seen = observe(4).await;
    assert_eq!(
        seen["active_regions"].as_array().unwrap().len(),
        1,
        "the banner settled: {seen}"
    );
    state.approvals.decide(&id, true).unwrap();
    played.take();
    let r = call(&state, "act", &type_secret(&h, "otp"), 5).await;
    assert_eq!(
        refused(&r, "stale_observation")["message"],
        desktop::STALE_STEP,
        "{r}"
    );
    assert_eq!(
        state.approvals.get(&id).unwrap().status,
        crate::approvals::Status::Stale
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty(), "nothing typed");
    assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");

    // Held again; the banner flickers once more, and the agent looks only while it flickers. By
    // the act's turn it settled: stale too.
    blink(caret, 3);
    observe(6).await;
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 7).await);
    blink(banner, 3);
    blink(caret, 1);
    observe(8).await;
    state.approvals.decide(&id, true).unwrap();
    tokio::time::sleep(crate::settle::ACTIVE_SPAN + Duration::from_millis(100)).await;
    blink(caret, 3);
    played.take();
    let r = call(&state, "act", &type_secret(&h, "otp"), 9).await;
    assert_eq!(
        refused(&r, "stale_observation")["message"],
        desktop::STALE_STEP,
        "{r}"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty(), "nothing typed");
    assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");
}

/// The user name's caret blinks between
/// two states, the agent's looks after the hold catch it in both, and it stops blinking (Chromium's
/// does a minute after the last input) in the state the counted look didn't show, before the
/// person confirms. The confirmed type_secret types, whether the agent looked again once it
/// stopped or not.
#[tokio::test]
async fn a_confirmed_type_secret_runs_once_a_caret_seen_blinking_stopped() {
    for look_once_stopped in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path()).await;
        let (agent, played) =
            state
                .agents
                .insert_desk_task("dev", "desk", Duration::from_secs(600));
        let h = agent.handle.clone();
        let grid = TileSet::empty(SCREEN);
        let mut field = TileSet::empty(SCREEN);
        field.add_rect(FIELD);
        let caret = grid.tile_at((410, 200)).unwrap();
        assert!(!field.contains(caret) && grid.tile_at(CENTRE) != Some(caret));
        // A caret shows one of two pictures: each blink changes its tile to the other.
        let (off, on) = (100, 101);
        let blink = |to: u64| {
            played.done(&[caret]);
            played.feed.hashes.lock().unwrap()[caret] = to;
        };
        let observe = |n: u64| {
            let state = state.clone();
            let h = h.clone();
            async move { ok(&call(&state, "observe", &json!({"handle": h}), n).await).clone() }
        };
        let active = |seen: &Value| !seen["active_regions"].as_array().unwrap().is_empty();

        blink(off);
        assert!(!active(&observe(1).await), "the look that counts");
        let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
        for to in [on, off, on, off] {
            blink(to);
        }
        assert!(active(&observe(3).await), "blinking, off");
        blink(on);
        assert!(active(&observe(4).await), "blinking, on");
        tokio::time::sleep(crate::settle::ACTIVE_SPAN + Duration::from_millis(100)).await;
        if look_once_stopped {
            assert!(!active(&observe(5).await), "stopped, on");
        }
        state.approvals.decide(&id, true).unwrap();
        played.take();
        let result = call(&state, "act", &type_secret(&h, "otp"), 6).await;
        assert_eq!(ok(&result)["actions"], 1, "{result}");
        let got = after_inputs(&played, 3 + 2 * VALUE.len()).await;
        let mut want = click();
        want.extend(keys_of(VALUE));
        assert_eq!(
            inputs_of(&got),
            want,
            "looked once stopped: {look_once_stopped}"
        );
        assert_eq!(
            state.approvals.get(&id).unwrap().status,
            crate::approvals::Status::Used
        );
    }
}

/// The user name's caret blinks in a tile of the
/// password's own top row, the one the type_secret clicks, so the confirmation binds it and the
/// act's base check looks at it. It starts to blink only as the type_secret is held (the agent
/// typed the user name and held it at once), so it isn't active then; the hold's watch sees it
/// come back to its state at the hold. A person typing into the password after
/// the hold leaves the confirmed type_secret stale, with nothing typed or released; else it types
/// while the caret blinks, and once it stopped in the other state, without a look by the agent.
#[tokio::test]
async fn a_confirmed_type_secret_runs_while_a_caret_blinks_in_its_fields_tile_row() {
    for stop in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path()).await;
        let (agent, played) =
            state
                .agents
                .insert_desk_task("dev", "desk", Duration::from_secs(600));
        let h = agent.handle.clone();
        let grid = TileSet::empty(SCREEN);
        let mut field = TileSet::empty(SCREEN);
        field.add_rect(FIELD);
        // The user name ends 10 px above the field's top, in the field's top tile row, above
        // the click at the field's centre.
        let caret = grid.tile_at((CENTRE.0 + 10, 290)).unwrap();
        let dots = grid.tile_at((FIELD.x + 4, FIELD.y + 4)).unwrap();
        assert!(field.contains(caret) && field.contains(dots));
        assert!(grid.tile_at(CENTRE) == Some(caret) && caret != dots);
        let (on, off) = (101, 100);
        played.feed.hashes.lock().unwrap()[caret] = on;
        ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
        // The user name's last key draws the caret, on; it blinks every 250 ms from the hold's
        // screen on (the next observation the played hub answers: a call slower than a blink
        // to take it would be held on a caret drawn off), until it stops in the state `stopped`.
        let blink = || {
            played.done(&[caret]);
            played.feed.hashes.lock().unwrap()[caret] = on;
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (feed, stopped) = (played.feed.clone(), stop.clone());
            let log = played.log.clone();
            let reads = move || {
                let log = log.lock().unwrap();
                log.iter()
                    .filter(|(got, _)| matches!(got, Got::Observe(..)))
                    .count()
            };
            let before = reads();
            let blinker = tokio::spawn(async move {
                while reads() == before && !stopped.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                while !stopped.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    // A `Done` changes the played hashes; the caret's is set after it.
                    let was = feed.hashes.lock().unwrap()[caret];
                    feed.done(&[caret]);
                    feed.hashes.lock().unwrap()[caret] = if was == on { off } else { on };
                }
            });
            let feed = played.feed.clone();
            async move |stopped: u64| {
                stop.store(true, std::sync::atomic::Ordering::SeqCst);
                blinker.await.unwrap();
                feed.hashes.lock().unwrap()[caret] = stopped;
                // Its blinks no longer active.
                tokio::time::sleep(crate::settle::ACTIVE_SPAN + Duration::from_millis(100)).await;
            }
        };
        let bound_caret = |id: &str| {
            let bound = state.approvals.get(id).unwrap().screen.unwrap().bound;
            assert!(
                bound
                    .tiles
                    .iter()
                    .any(|&(i, hash)| i == caret && hash == on),
                "the caret's tile is bound, as the hold showed it: {:?} {caret}",
                bound.tiles
            );
        };

        // A person types into the password after the hold: stale, nothing typed.
        let mut stopped = Some(blink());
        let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
        bound_caret(&id);
        played.done(&[dots]);
        played.feed.hashes.lock().unwrap()[dots] = 77;
        if stop {
            stopped.take().unwrap()(off).await;
        }
        state.approvals.decide(&id, true).unwrap();
        played.take();
        let r = call(&state, "act", &type_secret(&h, "otp"), 3).await;
        assert_eq!(
            refused(&r, "stale_observation")["message"],
            desktop::STALE_SCREEN,
            "stopped: {stop}: {r}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(inputs_of(&played.take()).is_empty(), "nothing typed");
        assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");
        if let Some(stopped) = stopped {
            stopped(on).await;
        }

        // Held again, the caret blinking anew: it types.
        let mut stopped = Some(blink());
        let id = held(&call(&state, "act", &type_secret(&h, "otp"), 4).await);
        bound_caret(&id);
        if stop {
            stopped.take().unwrap()(off).await;
        }
        state.approvals.decide(&id, true).unwrap();
        played.take();
        let result = call(&state, "act", &type_secret(&h, "otp"), 5).await;
        assert_eq!(ok(&result)["actions"], 1, "stopped: {stop}: {result}");
        let got = after_inputs(&played, 3 + 2 * VALUE.len()).await;
        let mut want = click();
        want.extend(keys_of(VALUE));
        assert_eq!(inputs_of(&got), want, "stopped: {stop}");
        assert!(listed(&state, "otp").typed_at.is_some(), "typed once");
        if let Some(stopped) = stopped {
            stopped(on).await;
        }
    }
}

/// The agent types its user name and
/// holds a type_secret into the password at once; a second after the type act's screen, the
/// browser's spell checker underlines the user name (two of its still tiles change, once). The
/// hold's screen is taken once that is drawn, so the agent's look after the hold, which shows it,
/// is no newer screen, and the confirmed type_secret types. A person's change to the user name
/// after the hold, which that look shows too, leaves it stale, with nothing typed or released.
#[tokio::test]
async fn a_confirmed_type_secret_runs_though_a_look_shows_the_spell_checkers_underline() {
    for person in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = state(dir.path()).await;
        let (agent, played) =
            state
                .agents
                .insert_desk_task("dev", "desk", Duration::from_secs(600));
        let h = agent.handle.clone();
        let grid = TileSet::empty(SCREEN);
        let mut field = TileSet::empty(SCREEN);
        field.add_rect(FIELD);
        // The user name, above the password, on two tiles of its own.
        let name = [
            grid.tile_at((410, 200)).unwrap(),
            grid.tile_at((480, 200)).unwrap(),
        ];
        assert_ne!(name[0], name[1]);
        for t in name {
            assert!(!field.contains(t) && grid.tile_at(CENTRE) != Some(t));
        }
        ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
        let typed = call(
            &state,
            "act",
            &json!({"handle": h, "space": "screen", "actions": [
                {"type": "click", "x": 420, "y": 200},
                {"type": "type", "text": "alice@example.test"}]}),
            2,
        )
        .await;
        ok(&typed);
        let feed = played.feed.clone();
        let underline = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            feed.done(&name);
        });
        let id = held(&call(&state, "act", &type_secret(&h, "otp"), 3).await);
        underline.await.unwrap();
        if person {
            played.done(&name[..1]);
        }
        let seen = ok(&call(&state, "observe", &json!({"handle": h}), 4).await).clone();
        assert!(
            seen["active_regions"].as_array().unwrap().is_empty(),
            "{seen}"
        );
        state.approvals.decide(&id, true).unwrap();
        played.take();
        let r = call(&state, "act", &type_secret(&h, "otp"), 5).await;
        if person {
            assert_eq!(
                refused(&r, "stale_observation")["message"],
                desktop::STALE_STEP,
                "{r}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(inputs_of(&played.take()).is_empty(), "nothing typed");
            assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");
        } else {
            assert_eq!(ok(&r)["actions"], 1, "{r}");
            let got = after_inputs(&played, 3 + 2 * VALUE.len()).await;
            let mut want = click();
            want.extend(keys_of(VALUE));
            assert_eq!(inputs_of(&got), want);
            assert!(listed(&state, "otp").typed_at.is_some(), "typed once");
        }
    }
}

/// A held type_secret's screen names the field the
/// secret will be typed into, in the image's pixels beside the click's marker, so the person sees
/// the box they confirm; sealed with the rest of its screen, it reads the same after a restart
/// (a new edge on the store, with the instance's key).
#[tokio::test]
async fn a_held_type_secrets_screen_names_its_field_in_the_images_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, _played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    let item = state.approvals.get(&id).unwrap().item();
    let s = &item["screen"];
    // The 1920x1080 screen as a 1365x768 image: the field's first pixel (400, 300) and its last
    // (639, 331), each on the image's pixel whose centre it holds; the click at (519, 315).
    assert_eq!(
        (&s["image"]["width"], &s["image"]["height"]),
        (&json!(1365), &json!(768))
    );
    assert_eq!(
        s["region"],
        json!({"x": 284, "y": 213, "width": 171, "height": 23})
    );
    assert_eq!(s["targets"], json!([{"x": 369, "y": 224}]));

    // A restart: another edge on the same store reads the item as it was made.
    let db = crate::db::Db::open(
        salsa_control::store::Location::File(
            state.config.state_dir.join(salsa_control::store::DB_FILE),
        ),
        "restarted".into(),
        4,
    )
    .unwrap();
    let key = state.keys.edge_key().await.unwrap();
    assert!(db.sealer().set_key(key.expose()));
    let restarted = crate::approvals::Approvals::on(db, state.config.targets.confirm_ttl_s);
    assert_eq!(restarted.get(&id).unwrap().item()["screen"], *s);
}

/// Where the edge's blank of a typed field ends, the
/// session's recording says so (`secret_field_gone`, the field as typed), at the first screen
/// taken after the field went, and not while the field is there; the player and the video blank
/// the field between its two marks.
#[tokio::test]
async fn the_recording_marks_where_a_typed_fields_blank_ends() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    state.approvals.decide(&id, true).unwrap();
    ok(&call(&state, "act", &type_secret(&h, "otp"), 3).await);
    let typing = after_inputs(&played, 3 + 2 * VALUE.len()).await;
    let mut field = TileSet::empty(SCREEN);
    field.add_rect(FIELD);
    let own: Vec<usize> = (0..tile_count()).filter(|&i| field.contains(i)).collect();
    // What shows in the field changed: still blanked, and nothing ends.
    played.done(&own);
    ok(&call(&state, "observe", &json!({"handle": h}), 4).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got = [typing, played.take()].concat();
    assert_eq!(events(&got, "secret_typed").len(), 1);
    assert!(events(&got, "secret_field_gone").is_empty(), "{got:?}");
    // The page around it changed: the next screen finds it gone, and the recording says so once.
    played.done(&desktop::ring(FIELD, SCREEN));
    ok(&call(&state, "observe", &json!({"handle": h}), 5).await);
    ok(&call(&state, "observe", &json!({"handle": h}), 6).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got = played.take();
    assert_eq!(
        events(&got, "secret_field_gone"),
        [json!({"event": "secret_field_gone",
            "region": {"x": 400, "y": 300, "width": 240, "height": 32}})]
    );
}

/// The recording marks what each screen the agent is
/// shown greyed (`secret_blanks`), when it differs from the last it marked: the field where it is
/// (moved a line up with what is around it, as a terminal's Return scrolls it) and where
/// `salsa frame` painted the typing's echo; then, the field gone and the echo nowhere, nothing.
#[tokio::test]
async fn the_recording_marks_what_each_screen_greyed() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    let blanks = |got: &[Got]| events(got, "secret_blanks");
    let region = |r: Rect| json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height});
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    state.approvals.decide(&id, true).unwrap();
    // Nothing was greyed yet: nothing marked.
    assert!(blanks(&played.take()).is_empty());
    let (echo, at) = (ink(400, 310), around(300));
    *played.feed.drawn.lock().unwrap() = Drawn {
        inks: vec![echo.clone()],
        around: Some(at.clone()),
        places: Vec::new(),
        found: Some((0, 0)),
    };
    ok(&call(&state, "act", &type_secret(&h, "otp"), 3).await);
    after_inputs(&played, 3 + 2 * VALUE.len()).await;
    ok(&call(&state, "observe", &json!({"handle": h}), 4).await);
    ok(&call(&state, "observe", &json!({"handle": h}), 5).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        blanks(&played.take()),
        [json!({"event": "secret_blanks", "fields": [region(FIELD)], "inks": [region(echo.at)]})]
    );
    // A line up: the field and the echo there.
    {
        let mut drawn = played.feed.drawn.lock().unwrap();
        drawn.places = vec![(at.at, vec![(0, -13)])];
        drawn.found = Some((0, -13));
    }
    let up = |r: Rect| Rect { y: r.y - 13, ..r };
    ok(&call(&state, "observe", &json!({"handle": h}), 6).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        blanks(&played.take()),
        [
            json!({"event": "secret_blanks", "fields": [region(up(FIELD))],
            "inks": [region(up(echo.at))]})
        ]
    );
    // Scrolled off: the field's end, then a screen that greyed nothing; once.
    {
        let mut drawn = played.feed.drawn.lock().unwrap();
        drawn.places = vec![(at.at, Vec::new())];
        drawn.found = None;
    }
    ok(&call(&state, "observe", &json!({"handle": h}), 7).await);
    ok(&call(&state, "observe", &json!({"handle": h}), 8).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got: Vec<Value> = played
        .take()
        .iter()
        .filter_map(|g| match g {
            Got::Record(7, p) => serde_json::from_slice::<Value>(p).ok(),
            _ => None,
        })
        .filter(|v| {
            v["event"]
                .as_str()
                .is_some_and(|e| e.starts_with("secret_"))
        })
        .collect();
    assert_eq!(
        got,
        [
            json!({"event": "secret_field_gone", "region": region(FIELD)}),
            json!({"event": "secret_blanks", "fields": [], "inks": []})
        ]
    );
}

/// Where `salsa frame` greys what the typings drew,
/// found again as the picture changed between the agent's screens, the recording marks too: with
/// the fields typed since the last mark, where typed (the act took no screen), then with the
/// fields the last screen had; the same places again mark nothing.
#[tokio::test]
async fn the_recording_marks_where_the_echo_went_between_the_agents_screens() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    let blanks = |got: &[Got]| events(got, "secret_blanks");
    let region = |r: Rect| json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height});
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    state.approvals.decide(&id, true).unwrap();
    let echo = ink(400, 310);
    *played.feed.drawn.lock().unwrap() = Drawn {
        inks: vec![echo.clone()],
        found: Some((0, 0)),
        ..Drawn::default()
    };
    ok(&call(&state, "act", &type_secret(&h, "otp"), 3).await);
    after_inputs(&played, 3 + 2 * VALUE.len()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(blanks(&played.take()).is_empty());
    // The terminal scrolled five lines: the echo there, the field where it was typed.
    let up = Rect {
        y: echo.at.y - 5 * 13,
        ..echo.at
    };
    played.desk.inks_greyed(vec![up]);
    played.desk.inks_greyed(vec![up]);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mark = |fields: &[Rect], inks: &[Rect]| {
        let list = |l: &[Rect]| l.iter().copied().map(region).collect::<Vec<_>>();
        json!({"event": "secret_blanks", "fields": list(fields), "inks": list(inks)})
    };
    assert_eq!(blanks(&played.take()), [mark(&[FIELD], &[up])]);
    // A screen, then the echo scrolled off: the screen's field, and no ink.
    ok(&call(&state, "observe", &json!({"handle": h}), 4).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(blanks(&played.take()), [mark(&[FIELD], &[echo.at])]);
    played.desk.inks_greyed(Vec::new());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(blanks(&played.take()), [mark(&[FIELD], &[])]);
}

#[tokio::test]
async fn type_secret_types_nothing_it_may_not() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);

    // The act's only action, with a ref and a region of their shapes.
    let shapes = [
        (
            json!([{"type": "click", "x": 1, "y": 1}, {"type": "type_secret", "ref": "otp",
                    "region": {"x": 0, "y": 0, "width": 9, "height": 9}}]),
            "is its act's only action",
        ),
        (
            json!([{"type": "type_secret", "ref": "otp"}]),
            "needs region",
        ),
        (
            json!([{"type": "type_secret", "region": {"x": 0, "y": 0, "width": 9, "height": 9}}]),
            "needs ref",
        ),
        (
            json!([{"type": "type_secret", "ref": "Not A Name",
                    "region": {"x": 0, "y": 0, "width": 9, "height": 9}}]),
            "ref must match",
        ),
        (
            json!([{"type": "type_secret", "ref": "otp", "text": "x",
                    "region": {"x": 0, "y": 0, "width": 9, "height": 9}}]),
            "takes no text",
        ),
        (
            json!([{"type": "type", "text": "x", "ref": "otp"}]),
            "takes no ref",
        ),
    ];
    for (i, (actions, why)) in shapes.into_iter().enumerate() {
        let args = json!({"handle": h, "space": "screen", "return": "none", "actions": actions});
        let r = call(&state, "act", &args, 10 + i as u64).await;
        let message = refused(&r, "invalid_request")["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(message.contains(why), "{message}");
    }

    // Not typeable, no such secret, or one bound to another target: refused at once, with the
    // vault's reason, and no person is asked to confirm a typing that would type nothing. (A
    // typeable one is held, for its approver.)
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 19).await);
    let approver = state.approvals.get(&id).unwrap().approver;
    for (n, (name, code, why)) in [
        ("plain", "policy_denied", "the secret plain isn't typeable"),
        (
            "nope",
            "not_found",
            "no secret named nope is bound to the target desk",
        ),
        (
            "elsewhere",
            "not_found",
            "no secret named elsewhere is bound to the target desk",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(&state, "act", &type_secret(&h, name), 20 + n as u64).await;
        let e = refused(&r, code);
        let message = e["message"].as_str().unwrap().to_owned();
        assert!(message.contains(why), "{message}");
        assert!(!message.contains("-value"), "{message}");
        assert!(e.get("approval").is_none(), "{r}");
    }
    let pending: Vec<String> = state
        .approvals
        .pending_for(&approver)
        .into_iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(pending, [id]);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty());
    assert!(played.desk.blanks().is_empty());

    // A policy that allows secret.type with no hold types nothing: only a person's confirmation
    // shows the field is the right one.
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .audited_as("cli:1000".into())
        .set_policy(
            "@id(\"allow\") permit (principal, action, resource);\n",
            salsa_control::store::now(),
        )
        .unwrap();
    let r = call(&state, "act", &type_secret(&h, "otp"), 30).await;
    let message = refused(&r, "policy_denied")["message"].as_str().unwrap();
    assert!(
        message.contains("only once a person confirms it"),
        "{message}"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty());
    assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");
}

/// A secret's keys on RDP: Shift_L around a shifted US key, as `type` types; a value with a
/// control character isn't typed; the keys never show in a `Debug`.
#[tokio::test]
async fn type_secret_shifts_on_rdp_as_type_does() {
    let typed = Typed::of("otp", "aB!é".as_bytes(), Keys::Rdp).unwrap();
    assert_eq!(format!("{typed:?}"), "Typed(4)");
    let p = played(true);
    let args = desktop::act_request(
        &serde_json::to_vec(
            &json!({"space": "screen", "actions": [{"type": "type_secret",
            "ref": "otp", "region": {"x": 400, "y": 300, "width": 240, "height": 32}}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let plan = p.desk.compile(&args, tools::MAX_WAIT).unwrap();
    assert_eq!(plan.class, desktop::Class::Secret);
    assert_eq!(plan.method, None, "how a secret was typed isn't said");
    let field = plan.secret.clone().unwrap();
    assert_eq!((field.name.as_str(), field.region), ("otp", FIELD));
    assert_eq!(plan.targets, [CENTRE]);
    let stop = tokio_util::sync::CancellationToken::new();
    p.desk
        .run(
            &plan.ops,
            &stop,
            Duration::ZERO,
            &[],
            (&[], &[]),
            None,
            Some(&typed),
            &plan.shown,
        )
        .await
        .unwrap();
    let got = after_inputs(&p, 3 + 2 + 4 + 2 + 2).await;
    let (x, y) = CENTRE;
    let shift = 0xffe1;
    assert_eq!(
        inputs_of(&got),
        [
            Got::P(x, y, 0, None),
            Got::P(x, y, 1, None),
            Got::P(x, y, 0, None),
            Got::K('a' as u32, true),
            Got::K('a' as u32, false),
            Got::K(shift, true),
            Got::K('B' as u32, true),
            Got::K('B' as u32, false),
            Got::K(shift, false),
            Got::K(shift, true),
            Got::K('!' as u32, true),
            Got::K('!' as u32, false),
            Got::K(shift, false),
            Got::K(0xe9, true),
            Got::K(0xe9, false),
        ]
    );
    let e = Typed::of("otp", b"a\tb", Keys::Vnc).unwrap_err();
    assert_eq!(
        e.message,
        "the secret otp holds a character type_secret can't type"
    );
}

/// The tiles around a field: those that touch it, side or corner, on the screen, less its own.
#[test]
fn a_blank_ends_when_the_tiles_around_its_field_changed() {
    // A field within one tile, away from the edges: the eight around it.
    let one = Rect {
        x: 70,
        y: 70,
        width: 10,
        height: 10,
    };
    let (cols, _) = salsa_ipc::frame::grid(SCREEN.0, SCREEN.1);
    let at = |c: usize, r: usize| r * cols + c;
    assert_eq!(
        desktop::ring(one, SCREEN),
        [
            at(0, 0),
            at(1, 0),
            at(2, 0),
            at(0, 1),
            at(2, 1),
            at(0, 2),
            at(1, 2),
            at(2, 2)
        ]
    );
    // At the corner: only those on the screen.
    let corner = Rect {
        x: 0,
        y: 0,
        width: 64,
        height: 64,
    };
    assert_eq!(
        desktop::ring(corner, SCREEN),
        [at(1, 0), at(0, 1), at(1, 1)]
    );
    // The whole screen: none.
    let all = Rect {
        x: 0,
        y: 0,
        width: SCREEN.0,
        height: SCREEN.1,
    };
    assert!(desktop::ring(all, SCREEN).is_empty());
}

/// A hosted client may not type a vault secret: refused before anything is decided or held.
#[tokio::test]
async fn hosted_clients_may_not_type_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let principal = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: "u-0000000000000000000000a3".into(),
            name: "bot".into(),
            audience: "https://localhost:8443".into(),
            tools: vec!["act".into()],
            targets: vec!["desk".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    let r = call_as(
        &state,
        principal,
        "act",
        &type_secret("sh-000000000000000000000000", "otp"),
        Some(1),
    )
    .await;
    assert_eq!(
        refused(&r, "forbidden")["message"],
        "type_secret isn't available to hosted MCP clients"
    );
    assert!(decisions(&state).await.is_empty());
}

/// REST can't ask for a confirmation: a `type_secret` there is refused before anything is
/// decided, looked up or typed.
#[tokio::test]
async fn rest_never_types_a_secret() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let mut state = state(dir.path()).await;
    let token = crate::oauth::testing::TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let host = "127.0.0.1:8443";
    let uri = format!("/api/v1/sessions/{}/act", agent.handle);
    let mut body = type_secret(&agent.handle, "otp");
    body.as_object_mut().unwrap().remove("handle");
    let mut request = Request::builder()
        .method("POST")
        .uri(&uri)
        .header("host", host)
        .header("content-type", "application/json");
    for (name, value) in token.headers("POST", host, &uri) {
        request = request.header(name, value);
    }
    let response = app
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "policy_denied", "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("only the MCP tools can ask for"),
        "{body}"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty());
    assert!(decisions(&state).await.is_empty());
    assert!(listed(&state, "otp").typed_at.is_none());
}

/// The field is blanked before the act's first key, so that an observation taken beside the act
/// never shows what typing draws; and a call that goes away part-way leaves it blanked.
#[tokio::test]
async fn a_typed_field_is_blanked_before_its_first_key() {
    let p = played(false);
    let plan = |desk: &desktop::Desk| {
        let args = desktop::act_request(
            &serde_json::to_vec(
                &json!({"space": "screen", "actions": [{"type": "type_secret",
                "ref": "otp", "region": {"x": 400, "y": 300, "width": 240, "height": 32}}]}),
            )
            .unwrap(),
        )
        .unwrap();
        desk.compile(&args, tools::MAX_WAIT).unwrap()
    };
    let reveal = || -> desktop::Reveal<'static> {
        Box::pin(async { Ok(salsa_ipc::Secret::new(VALUE.as_bytes().to_vec())) })
    };
    let fields = |desk: &desktop::Desk| desk.blanks().iter().map(|b| b.field).collect::<Vec<_>>();

    // Blanked when its inputs may go, before any has.
    let at_start = Mutex::new(None);
    p.desk
        .act_with(
            plan(&p.desk),
            desktop::Return::None,
            None,
            None,
            None,
            None,
            Some(reveal()),
            || *at_start.lock().unwrap() = Some((fields(&p.desk), inputs_of(&p.got()))),
        )
        .await
        .unwrap();
    assert_eq!(at_start.into_inner().unwrap(), Some((vec![FIELD], vec![])));
    assert_eq!(fields(&p.desk), [FIELD]);

    // A call dropped once its inputs may go: still blanked.
    let p = played(false);
    let started = std::sync::atomic::AtomicBool::new(false);
    {
        let mut act = std::pin::pin!(p.desk.act_with(
            plan(&p.desk),
            desktop::Return::None,
            None,
            None,
            None,
            None,
            Some(reveal()),
            || started.store(true, std::sync::atomic::Ordering::SeqCst),
        ));
        while !started.load(std::sync::atomic::Ordering::SeqCst) {
            let pending = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(act.as_mut().poll(cx).is_pending())
            })
            .await;
            assert!(pending);
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(fields(&p.desk), [FIELD]);
}

/// A call dropped while the store writes its field's blank, before its inputs may go, has typed
/// nothing: the blank goes again, on every session of the desktop, and nothing was sent.
#[tokio::test]
async fn a_call_dropped_while_its_blank_is_written_leaves_no_blank() {
    /// Says when the act it polls may go on.
    struct Woken(std::sync::atomic::AtomicBool);
    impl std::task::Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let kept = || Arc::new(desktop::DesktopBlanks::kept(Some(state.db.clone()), "desk"));
    let p = desktop::testing::played_on("sh-dropped", false, kept());
    // The desktop's blanks as another session, or another node, reads them from the store.
    let other = desktop::testing::played_on("sh-other", false, kept());
    let args = desktop::act_request(
        &serde_json::to_vec(
            &json!({"space": "screen", "actions": [{"type": "type_secret",
            "ref": "otp", "region": {"x": 400, "y": 300, "width": 240, "height": 32}}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let plan = p.desk.compile(&args, tools::MAX_WAIT).unwrap();
    let reveal: desktop::Reveal<'static> =
        Box::pin(async { Ok(salsa_ipc::Secret::new(VALUE.as_bytes().to_vec())) });
    let started = std::sync::atomic::AtomicBool::new(false);
    {
        let mut act = std::pin::pin!(p.desk.act_with(
            plan,
            desktop::Return::None,
            None,
            None,
            None,
            None,
            Some(reveal),
            || started.store(true, std::sync::atomic::Ordering::SeqCst),
        ));
        // Polled only when it was woken, and never again once the store has the blank: it is
        // dropped at the await of the blank's write.
        let woken = Arc::new(Woken(true.into()));
        let waker = std::task::Waker::from(woken.clone());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while other.desk.blanks_read().await.is_empty() {
            assert!(std::time::Instant::now() < deadline, "never blanked");
            if woken.0.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let mut cx = std::task::Context::from_waker(&waker);
                assert!(act.as_mut().poll(&mut cx).is_pending());
            }
            tokio::task::yield_now().await;
        }
        assert!(!started.load(std::sync::atomic::Ordering::SeqCst));
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !other.desk.blanks_read().await.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "a blank is left where nothing was typed: {:?}",
            other.desk.blanks()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(inputs_of(&p.got()).is_empty());
}

/// An ink `salsa frame` would tell of: ten blocks at `x`, `y`, each found by its hash.
fn ink(x: u16, y: u16) -> salsa_ipc::frame::Ink {
    salsa_ipc::frame::Ink {
        at: Rect {
            x,
            y,
            width: 80,
            height: 4,
        },
        block: (8, 4),
        blocks: (0..10).map(|n| (n * 8, 0, u64::from(x + y + n))).collect(),
        shapes: (0..10).map(|n| u64::from(x + y + n) << 32).collect(),
        around: None,
        laid: None,
    }
}

/// What is around a field at `y`, as `salsa frame` would tell it: the screen's width, above and
/// below it.
fn around(y: u16) -> salsa_ipc::frame::Ink {
    salsa_ipc::frame::Ink {
        at: Rect {
            x: 0,
            y: y - 64,
            width: SCREEN.0,
            height: 160,
        },
        shapes: Vec::new(),
        ..ink(0, y)
    }
}

/// A type_secret act into [`FIELD`] on `desk`, whose `salsa frame` tells that it drew `drawn`.
async fn type_drawing(p: &crate::desktop::testing::Played, drawn: Drawn) {
    let args = desktop::act_request(
        &serde_json::to_vec(
            &json!({"space": "screen", "actions": [{"type": "type_secret",
            "ref": "otp", "region": {"x": 400, "y": 300, "width": 240, "height": 32}}]}),
        )
        .unwrap(),
    )
    .unwrap();
    *p.feed.drawn.lock().unwrap() = drawn;
    p.desk
        .act_with(
            p.desk.compile(&args, tools::MAX_WAIT).unwrap(),
            desktop::Return::None,
            None,
            None,
            None,
            None,
            Some(Box::pin(async {
                Ok(salsa_ipc::Secret::new(VALUE.as_bytes().to_vec()))
            })),
            || {},
        )
        .await
        .unwrap();
}

/// An observation on `p`'s desk: the blanks it asked `salsa frame` to paint.
async fn observe_blanks(p: &crate::desktop::testing::Played) -> Vec<Got> {
    p.take();
    p.desk
        .observe(&desktop::ObserveArgs::default(), tools::MAX_WAIT)
        .await
        .unwrap();
    p.take()
        .into_iter()
        .filter(|g| matches!(g, Got::Inks(_) | Got::Blank(_)))
        .collect()
}

/// What the typing drew in the field (its ink, which `salsa frame` finds wherever it is) is
/// blanked with the field, and still once the field is gone (the screen around it changed, as a
/// terminal's next lines do): verify's two terminals. Another secret typed into the same field
/// keeps the first one's ink. The act asks `salsa frame` to keep the screen before its first key,
/// and what was drawn since after it.
#[tokio::test]
async fn what_typing_drew_stays_blanked_after_its_field_is_gone() {
    let p = played(false);
    let (a, b) = (ink(400, 300), ink(480, 300));

    type_drawing(
        &p,
        Drawn {
            inks: vec![a.clone()],
            ..Drawn::default()
        },
    )
    .await;
    let asked: Vec<Got> = p
        .take()
        .into_iter()
        .filter(|g| matches!(g, Got::Typing(_)))
        .collect();
    assert_eq!(
        asked[..2],
        [
            Got::Typing(salsa_ipc::frame::Typing::Before(FIELD)),
            Got::Typing(salsa_ipc::frame::Typing::Drew(FIELD))
        ]
    );
    let blanks = p.desk.blanks();
    assert_eq!(blanks.len(), 1);
    assert_eq!(blanks[0].inks, std::slice::from_ref(&a));
    assert_eq!(
        observe_blanks(&p).await,
        [Got::Blank(vec![FIELD]), Got::Inks(vec![a.at])]
    );
    // The screen around it changed: the field is gone, and what was drawn still blanked, where
    // `salsa frame` finds it.
    p.done(&desktop::ring(FIELD, SCREEN));
    for _ in 0..2 {
        assert_eq!(observe_blanks(&p).await, [Got::Inks(vec![a.at])]);
    }

    // A second secret into the field: the first's ink, and the second's with the field.
    type_drawing(
        &p,
        Drawn {
            inks: vec![b.clone()],
            ..Drawn::default()
        },
    )
    .await;
    assert_eq!(
        observe_blanks(&p).await,
        [Got::Blank(vec![FIELD]), Got::Inks(vec![a.at, b.at])]
    );
    // Drawn elsewhere (a terminal's cursor wasn't in the field): blanked where it is, and the
    // field too.
    let elsewhere = ink(400, 600);
    type_drawing(
        &p,
        Drawn {
            inks: vec![elsewhere.clone()],
            ..Drawn::default()
        },
    )
    .await;
    let all = vec![a.at, b.at, elsewhere.at];
    assert_eq!(
        observe_blanks(&p).await,
        [Got::Blank(vec![FIELD]), Got::Inks(all.clone())]
    );
    // Nothing drawn (an echo-less field): the field alone, until it is gone.
    type_drawing(&p, Drawn::default()).await;
    assert_eq!(
        observe_blanks(&p).await,
        [Got::Blank(vec![FIELD]), Got::Inks(all.clone())]
    );
}

/// The verify's terminal whose field was its last line: the tiles below and beside a terminal's
/// last line never change, but once what is around the field is nowhere (the terminal scrolled
/// it off), the field is gone, for good, and only what the typing drew stays blanked, wherever it
/// is. While what is around it is a line up (Return scrolled it), the field is blanked there,
/// not over the new prompt in its old place (the echo,
/// selected, isn't found by its pixels). An echo-less field (`read -rs`) alike.
#[tokio::test]
async fn a_field_whose_line_scrolled_away_is_gone() {
    let p = played(false);
    let echo = ink(400, 300);
    let at = around(300);
    type_drawing(
        &p,
        Drawn {
            inks: vec![echo.clone()],
            around: Some(at.clone()),
            places: Vec::new(),
            found: None,
        },
    )
    .await;
    assert_eq!(p.desk.blanks()[0].around, Some(at.clone()));
    // In place: the field and the echo.
    assert_eq!(
        observe_blanks(&p).await,
        [Got::Blank(vec![FIELD]), Got::Inks(vec![echo.at])]
    );
    // A line up: the field there.
    let up = Rect {
        y: FIELD.y - 13,
        ..FIELD
    };
    p.feed.drawn.lock().unwrap().places = vec![(at.at, vec![(0, -13)])];
    assert_eq!(
        observe_blanks(&p).await,
        [Got::Blank(vec![up]), Got::Inks(vec![echo.at])]
    );
    // Nowhere: gone; and it stays gone once back in place.
    for places in [Vec::new(), vec![(0, 0)]] {
        p.feed.drawn.lock().unwrap().places = vec![(at.at, places)];
        assert_eq!(observe_blanks(&p).await, [Got::Inks(vec![echo.at])]);
    }

    // Nothing drawn (`read -rs`): the field alone while what is around it is found, nothing once
    // it isn't, nor after.
    let p = played(false);
    let at = around(300);
    type_drawing(
        &p,
        Drawn {
            around: Some(at.clone()),
            ..Drawn::default()
        },
    )
    .await;
    assert_eq!(observe_blanks(&p).await, [Got::Blank(vec![FIELD])]);
    p.feed.drawn.lock().unwrap().places = vec![(at.at, Vec::new())];
    assert_eq!(observe_blanks(&p).await, []);
    p.feed.drawn.lock().unwrap().places = Vec::new();
    assert_eq!(observe_blanks(&p).await, []);
    assert!(p.desk.blanks().is_empty());
}

/// Its follow-up's findings, the edge's part: a field is blanked while what is around it is
/// where it was, whatever the field shows and whatever its ink (which `salsa frame` no longer
/// finds once the password is shown or the text selected), and wherever what is around it moved
/// (a form scrolled, a terminal's lines), until it is nowhere.
#[tokio::test]
async fn a_typed_field_is_blanked_wherever_what_is_around_it_is() {
    let p = played(false);
    let dots = ink(410, 310);
    let at = around(300);
    type_drawing(
        &p,
        Drawn {
            inks: vec![dots.clone()],
            around: Some(at.clone()),
            places: Vec::new(),
            found: None,
        },
    )
    .await;
    // The field's every tile and those around it changed (the dots shown as text, the button
    // beside it hovered): what is around it is in place, so the field is.
    p.done(&(0..tile_count()).collect::<Vec<_>>());
    for _ in 0..2 {
        assert_eq!(
            observe_blanks(&p).await,
            [Got::Blank(vec![FIELD]), Got::Inks(vec![dots.at])]
        );
    }
    // The page scrolled by 40 and the form moved right by 8: the field there; then partly off the
    // top of the screen: what is left of it.
    for ((dx, dy), moved) in [
        (
            (8, -40),
            Rect {
                x: 408,
                y: 260,
                ..FIELD
            },
        ),
        (
            (0, -310),
            Rect {
                x: 400,
                y: 0,
                width: 240,
                height: 22,
            },
        ),
    ] {
        p.feed.drawn.lock().unwrap().places = vec![(at.at, vec![(dx, dy)])];
        assert_eq!(
            observe_blanks(&p).await,
            [Got::Blank(vec![moved]), Got::Inks(vec![dots.at])]
        );
    }
}

/// The blanks are the desktop's, not the session's: another agent session on it, opened after
/// the typing or reopened once the first closed, blanks what the first typed; one on another
/// desktop doesn't. The edge keeps each target's blanks by its name.
#[tokio::test]
async fn a_new_session_blanks_what_an_earlier_one_typed() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let blanks = state.agents.blanks_of("desk");
    assert!(Arc::ptr_eq(&blanks, &state.agents.blanks_of("desk")));
    assert!(!Arc::ptr_eq(&blanks, &state.agents.blanks_of("prod-desk")));

    let first = crate::desktop::testing::played_on("sh-first", false, blanks.clone());
    let echo = ink(400, 300);
    type_drawing(
        &first,
        Drawn {
            inks: vec![echo.clone()],
            ..Drawn::default()
        },
    )
    .await;
    let other = crate::desktop::testing::played_on("sh-other", false, blanks.clone());
    assert_eq!(
        observe_blanks(&other).await,
        [Got::Blank(vec![FIELD]), Got::Inks(vec![echo.at])]
    );
    first.desk.end(None).await;
    drop(first);
    let reopened = crate::desktop::testing::played_on("sh-first", false, blanks.clone());
    assert_eq!(
        observe_blanks(&reopened).await,
        [Got::Blank(vec![FIELD]), Got::Inks(vec![echo.at])]
    );
    let elsewhere =
        crate::desktop::testing::played_on("sh-prod", false, state.agents.blanks_of("prod-desk"));
    assert_eq!(observe_blanks(&elsewhere).await, []);
}

/// What a type_secret typed stays blanked after the
/// server restarts under the session: a session opened on the desktop by the next edge blanks the
/// field, where what is around it is now (a terminal scrolled a line), and what the typing drew.
/// The store keeps them sealed, with no value, and what changes them: another desktop has none.
#[tokio::test]
async fn a_typed_secret_stays_blanked_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let echo = salsa_ipc::frame::Ink {
        around: Some(Box::new(around(400))),
        ..ink(400, 300)
    };
    {
        let before = state(dir.path()).await;
        let typed =
            crate::desktop::testing::played_on("sh-before", false, before.agents.blanks_of("desk"));
        type_drawing(
            &typed,
            Drawn {
                inks: vec![echo.clone()],
                around: Some(around(FIELD.y)),
                ..Drawn::default()
            },
        )
        .await;
        before.shutdown.cancel();
    }

    // As `salsa serve` starts again on the same state: its store and keys.
    let restart = async || {
        let keys = crate::keys::in_process_at(&dir.path().join("state")).await;
        dev_state_with(dir.path(), keys).await
    };
    let restarted = restart().await;
    let id: [u8; 32] = sha2::Sha256::digest(b"desk").into();
    let (kept, _) = restarted
        .db
        .run(move |s| s.held_get("desktop-blanks", &id))
        .await
        .unwrap()
        .expect("the desktop's blanks are in the store");
    let clear = String::from_utf8_lossy(&kept);
    assert!(
        !clear.contains("blanks") && !clear.contains(VALUE),
        "sealed"
    );

    let after =
        crate::desktop::testing::played_on("sh-after", false, restarted.agents.blanks_of("desk"));
    // The terminal scrolled a line: what was around the field is 16 px higher.
    after.feed.drawn.lock().unwrap().places = vec![(around(FIELD.y).at, vec![(0, -16)])];
    let moved = Rect {
        y: FIELD.y - 16,
        ..FIELD
    };
    assert_eq!(
        observe_blanks(&after).await,
        [Got::Blank(vec![moved]), Got::Inks(vec![echo.at])]
    );
    let elsewhere = crate::desktop::testing::played_on(
        "sh-prod",
        false,
        restarted.agents.blanks_of("prod-desk"),
    );
    assert_eq!(observe_blanks(&elsewhere).await, []);

    // The field gone (what was around it is nowhere, every tile changed): what it drew stays
    // blanked, after another restart too.
    after.feed.drawn.lock().unwrap().places = vec![(around(FIELD.y).at, Vec::new())];
    after.done(&(0..tile_count()).collect::<Vec<_>>());
    assert_eq!(observe_blanks(&after).await, [Got::Inks(vec![echo.at])]);
    restarted.shutdown.cancel();
    let again = restart().await;
    let last = crate::desktop::testing::played_on("sh-last", false, again.agents.blanks_of("desk"));
    assert_eq!(observe_blanks(&last).await, [Got::Inks(vec![echo.at])]);
}

/// Two nodes on one store. A session on
/// node 2, open before node 1's second type_secret, blanks what it typed at its next observation;
/// node 2's change of the blanks (the terminal scrolled) keeps node 1's newer typing, so that a
/// session on node 1 after it restarted still blanks both typings' echoes.
#[tokio::test]
async fn a_typed_secret_is_blanked_on_every_node() {
    let dir = tempfile::tempdir().unwrap();
    let node = async || {
        let keys = crate::keys::in_process_at(&dir.path().join("state")).await;
        dev_state_with(dir.path(), keys).await
    };
    let one = state(dir.path()).await;
    let two = node().await;
    let echo = |y| salsa_ipc::frame::Ink {
        around: Some(Box::new(around(y))),
        ..ink(400, y)
    };
    let (first, second) = (echo(400), echo(440));
    let typing = |echo: &salsa_ipc::frame::Ink| Drawn {
        inks: vec![echo.clone()],
        around: Some(around(FIELD.y)),
        ..Drawn::default()
    };

    let on_one = crate::desktop::testing::played_on("sh-1", false, one.agents.blanks_of("desk"));
    type_drawing(&on_one, typing(&first)).await;
    let on_two = crate::desktop::testing::played_on("sh-2", false, two.agents.blanks_of("desk"));
    assert_eq!(
        observe_blanks(&on_two).await,
        [Got::Blank(vec![FIELD]), Got::Inks(vec![first.at])]
    );

    // Node 1 types again into the field while node 2's session is open.
    type_drawing(&on_one, typing(&second)).await;
    // The terminal scrolled a line: node 2's session sees it, which changes the blanks.
    on_two.feed.drawn.lock().unwrap().places = vec![(around(FIELD.y).at, vec![(0, -16)])];
    let moved = Rect {
        y: FIELD.y - 16,
        ..FIELD
    };
    let both = [
        Got::Blank(vec![moved]),
        Got::Inks(vec![first.at, second.at]),
    ];
    assert_eq!(observe_blanks(&on_two).await, both);

    // Node 1 restarts: a session on it blanks both typings, the field where node 2 found it.
    one.shutdown.cancel();
    drop(on_one);
    let one = node().await;
    let after = crate::desktop::testing::played_on("sh-3", false, one.agents.blanks_of("desk"));
    after.feed.drawn.lock().unwrap().places = vec![(around(FIELD.y).at, vec![(0, -16)])];
    assert_eq!(observe_blanks(&after).await, both);
    two.shutdown.cancel();
}

/// An act that returns no screen still reads what its typing drew once the
/// screen settled, not only as its last key goes: a browser paints its field's echo after the
/// keys, and an ink read before that missed the echo, which showed once the field was gone.
#[tokio::test(start_paused = true)]
async fn a_typing_is_read_once_the_screen_settled() {
    let p = played(false);
    // The first picture, every tile, is over a second old.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let feed = p.feed.clone();
    let log = p.log.clone();
    // The echo drawn 100 ms and 250 ms after the last key.
    let painter = tokio::spawn(async move {
        let last_key = loop {
            let keys = log
                .lock()
                .unwrap()
                .iter()
                .filter(|(g, _)| matches!(g, Got::K(..)))
                .count();
            if keys == keys_of(VALUE).len() {
                break tokio::time::Instant::now();
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        for ms in [100, 250] {
            tokio::time::sleep_until(last_key + Duration::from_millis(ms)).await;
            feed.done(&[0]);
        }
        last_key + Duration::from_millis(250)
    });
    type_drawing(&p, Drawn::default()).await;
    let painted = painter.await.unwrap();
    let read = p
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|(g, _)| *g == Got::Typing(salsa_ipc::frame::Typing::Drew(FIELD)))
        .map(|(_, at)| *at)
        .collect::<Vec<_>>();
    // Read as the keys end (a stopped act's), then once settled, which is what it keeps.
    assert_eq!(read.len(), 2, "{read:?}");
    assert!(read[0] < painted);
    assert!(read[1] >= painted, "read before the echo was drawn");
}

/// A field template of [`FIELD`] on the played screen, binding the field's tiles as `hashes` has
/// them.
fn template_of(hashes: &[u64]) -> crate::field_templates::FieldTemplate {
    let mut field = TileSet::empty(SCREEN);
    field.add_rect(FIELD);
    crate::field_templates::FieldTemplate {
        name: "login-otp".into(),
        field: FIELD,
        screen: SCREEN,
        tiles: (0..tile_count())
            .filter(|&i| field.contains(i))
            .map(|i| (i, hashes[i]))
            .collect(),
        approval: "ap-000000000000000000000000".into(),
        created_at: 0,
        etag: String::new(),
    }
}

/// A field matches a template while the template's field
/// holds it on a screen of its size that shows its tiles; and a type_secret that runs under one
/// types only if the screen still shows them at its turn: a field that changed after the decision
/// types nothing, and the vault releases nothing.
#[tokio::test]
async fn a_type_secret_under_a_template_types_only_while_its_tiles_show() {
    let p = played(false);
    let t = template_of(&p.feed.hashes.lock().unwrap());
    let matched = |field: Rect| {
        let t = t.clone();
        let desk = p.desk.clone();
        async move {
            desk.template_of(std::slice::from_ref(&t), field)
                .await
                .unwrap()
                .map(|t| t.name.clone())
        }
    };
    let inner = Rect {
        x: 410,
        width: 200,
        ..FIELD
    };
    assert_eq!(matched(FIELD).await.as_deref(), Some("login-otp"));
    assert_eq!(matched(inner).await.as_deref(), Some("login-otp"));
    let wider = Rect {
        width: 300,
        ..FIELD
    };
    assert_eq!(matched(wider).await, None, "a field it doesn't hold");

    // The field changed after the decision: at the act's turn nothing is typed or released.
    let own: Vec<usize> = t.tiles.iter().map(|&(i, _)| i).collect();
    p.done(&own[..1]);
    assert_eq!(matched(FIELD).await, None, "a field that changed");
    let args = desktop::act_request(
        &serde_json::to_vec(
            &json!({"space": "screen", "actions": [{"type": "type_secret",
            "ref": "otp", "region": {"x": 400, "y": 300, "width": 240, "height": 32}}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let revealed = std::sync::atomic::AtomicBool::new(false);
    let reveal = || -> desktop::Reveal<'_> {
        Box::pin(async {
            revealed.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(salsa_ipc::Secret::new(VALUE.as_bytes().to_vec()))
        })
    };
    p.take();
    let e = p
        .desk
        .act_with(
            p.desk.compile(&args, tools::MAX_WAIT).unwrap(),
            desktop::Return::None,
            None,
            None,
            Some(&t),
            None,
            Some(reveal()),
            || panic!("no input may go"),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, crate::api::Code::StaleObservation, "{e:?}");
    assert!(e.message.contains("field template login-otp"), "{e:?}");
    assert!(!revealed.load(std::sync::atomic::Ordering::SeqCst));
    assert!(inputs_of(&p.take()).is_empty());

    // A template of the screen as it is now: typed.
    let t = template_of(&p.feed.hashes.lock().unwrap());
    p.desk
        .act_with(
            p.desk.compile(&args, tools::MAX_WAIT).unwrap(),
            desktop::Return::None,
            None,
            None,
            Some(&t),
            None,
            Some(reveal()),
            || {},
        )
        .await
        .unwrap();
    assert!(revealed.load(std::sync::atomic::Ordering::SeqCst));
    let mut want = click();
    want.extend(keys_of(VALUE));
    assert_eq!(inputs_of(&p.got()), want);
}

/// Typing a secret without a person, end to end: a person confirms a field once, an admin
/// registers it as a template through the admin API, and a policy that lifts the hold where a
/// template matched lets the agent's next type_secret into it type with no person. A field that
/// changed is held for a person again, and once the template is removed so is every typing.
#[tokio::test]
async fn a_registered_field_template_types_without_a_person() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path()).await;
    let config_targets = state.config.targets.targets.clone();
    state
        .db
        .run(move |s| s.provision(&config_targets, 1))
        .await
        .unwrap();
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    ok(&call(&state, "observe", &json!({"handle": h}), 1).await);
    played.take();

    // Held, as every secret.type under the built-in: no template matched.
    let id = held(&call(&state, "act", &type_secret(&h, "otp"), 2).await);
    assert_eq!(state.approvals.get(&id).unwrap().call.template, "");
    let app = crate::http::router(state.clone());
    let browser = crate::admin_api::tests::browser();
    let http = |method: &'static str,
                uri: String,
                pre: Option<(&'static str, String)>,
                body: Option<Value>| {
        let (app, mut headers) = (app.clone(), browser.clone());
        headers.extend(pre);
        async move {
            crate::app_api::tests::call(&app, method, &uri, &headers, body.map(|b| b.to_string()))
                .await
        }
    };
    let create = || Some(("if-none-match", "*".to_owned()));
    let one = "/api/v1/admin/targets/desk/templates/login-otp".to_owned();
    // Not yet confirmed: not a field a person confirmed.
    let a = http("PUT", one.clone(), create(), Some(json!({"approval": id}))).await;
    assert_eq!(a.status.as_u16(), 400, "{a:?}");
    assert!(a.json.to_string().contains("wasn't confirmed"), "{a:?}");
    state.approvals.decide(&id, true).unwrap();
    // A name a template can't have: the path's `template`, not the target's `name`.
    let bad = "/api/v1/admin/targets/desk/templates/Login".to_owned();
    let a = http("PUT", bad, create(), Some(json!({"approval": id}))).await;
    assert_eq!(a.status.as_u16(), 400, "{a:?}");
    assert_eq!(a.json["errors"][0]["in"], "path", "{a:?}");
    assert_eq!(a.json["errors"][0]["name"], "template", "{a:?}");
    // An edit names its precondition.
    let a = http("PUT", one.clone(), None, Some(json!({"approval": id}))).await;
    assert_eq!(a.status.as_u16(), 428, "{a:?}");
    let a = http("PUT", one.clone(), create(), Some(json!({"approval": id}))).await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    let made = a.etag.clone().unwrap();
    assert_eq!(a.json["etag"], json!(made));
    let a = http("PUT", one.clone(), create(), Some(json!({"approval": id}))).await;
    assert_eq!(a.status.as_u16(), 412, "{a:?}");
    // Replaced by its tag: a new tag; the old one is stale.
    let a = http(
        "PUT",
        one.clone(),
        Some(("if-match", made.clone())),
        Some(json!({"approval": id})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let replaced = a.etag.clone().unwrap();
    assert_ne!(replaced, made);
    assert_eq!(a.json["name"], "login-otp");
    assert_eq!(
        a.json["field"],
        json!({"x": 400, "y": 300, "width": 240, "height": 32})
    );
    assert_eq!(a.json["screen"], json!({"width": 1920, "height": 1080}));
    assert_eq!(a.json["approval"], json!(id));
    let a = http(
        "GET",
        "/api/v1/admin/targets/desk/templates".into(),
        None,
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert_eq!(a.json["items"][0]["etag"], json!(replaced));
    assert_eq!(a.json["items"].as_array().unwrap().len(), 1);
    // Another target's approval, or no target: refused.
    let a = http(
        "PUT",
        "/api/v1/admin/targets/prod-desk/templates/login-otp".into(),
        create(),
        Some(json!({"approval": id})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 400, "{a:?}");
    let a = http(
        "GET",
        "/api/v1/admin/targets/no-such/templates".into(),
        None,
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 404, "{a:?}");

    // The policy holds secret.type except where the template login-otp matched on desk.
    let held_rule = "permit (principal, action == Salsa::Action::\"secret.type\", resource);";
    let policy = salsa_control::policy::BUILT_IN.replace(
        held_rule,
        "permit (principal, action == Salsa::Action::\"secret.type\", resource)
         unless { resource == Salsa::Target::\"desk\" && context.template == \"login-otp\" };",
    );
    assert_ne!(policy, salsa_control::policy::BUILT_IN);
    salsa_control::Store::open(&state.config.state_dir)
        .unwrap()
        .audited_as("cli:1000".into())
        .set_policy(&policy, salsa_control::store::now())
        .unwrap();

    // A field within the template's: typed, with no person, and marked so in the recording.
    let mut inner = type_secret(&h, "otp");
    inner["actions"][0]["region"] = json!({"x": 410, "y": 300, "width": 200, "height": 32});
    let result = call(&state, "act", &inner, 3).await;
    ok(&result);
    let got = after_inputs(&played, 3 + 2 * VALUE.len()).await;
    let (x, y) = (509, 315);
    let mut want = vec![
        Got::P(x, y, 0, None),
        Got::P(x, y, 1, None),
        Got::P(x, y, 0, None),
    ];
    want.extend(keys_of(VALUE));
    assert_eq!(inputs_of(&got), want);
    assert!(listed(&state, "otp").typed_at.is_some(), "marked typed");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got = [got, played.take()].concat();
    let typed = events(&got, "secret_typed");
    assert_eq!(typed.len(), 1, "{typed:?}");
    assert_eq!(typed[0]["template"], "login-otp");
    assert_eq!(
        state.approvals.get(&id).unwrap().status,
        crate::approvals::Status::Confirmed,
        "the person's confirmation wasn't used"
    );

    // A new value. The field changed: no template matches, so it is held for a person.
    salsa_keys::vault::FileSecretStore::open(&state.config.state_dir)
        .unwrap()
        .set_as(
            "otp",
            &["desk".to_owned()],
            &salsa_ipc::Secret::new(VALUE.as_bytes().to_vec()),
            true,
            true,
            1_793_880_100,
        )
        .unwrap();
    let mut field = TileSet::empty(SCREEN);
    field.add_rect(FIELD);
    let own: Vec<usize> = (0..tile_count()).filter(|&i| field.contains(i)).collect();
    played.done(&own[..1]);
    ok(&call(&state, "observe", &json!({"handle": h}), 4).await);
    played.take();
    // (Another act: the same one within 2 s is a replay.)
    inner["actions"][0]["region"]["width"] = json!(210);
    let r = call(&state, "act", &inner, 5).await;
    let changed = held(&r);
    assert_eq!(state.approvals.get(&changed).unwrap().call.template, "");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(inputs_of(&played.take()).is_empty());
    assert!(listed(&state, "otp").typed_at.is_none(), "nothing released");

    // Removed: no template, so held as before; and gone a second time.
    let a = http("DELETE", one.clone(), None, None).await;
    assert_eq!(a.status.as_u16(), 428, "{a:?}");
    let a = http("DELETE", one.clone(), Some(("if-match", made)), None).await;
    assert_eq!(a.status.as_u16(), 412, "{a:?}");
    let a = http("DELETE", one.clone(), Some(("if-match", replaced)), None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = http("DELETE", one.clone(), Some(("if-match", "*".into())), None).await;
    assert_eq!(a.status.as_u16(), 404, "{a:?}");
    let a = http(
        "GET",
        "/api/v1/admin/targets/desk/templates".into(),
        None,
        None,
    )
    .await;
    assert_eq!(a.json["items"], json!([]));
    let entries = state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let audited: Vec<(&str, &str, Value)> = entries
        .iter()
        .filter(|e| e.action.starts_with("field_template."))
        .map(|e| (e.action.as_str(), e.subject.as_str(), e.detail.clone()))
        .collect();
    assert_eq!(
        audited,
        [
            (
                "field_template.set",
                "desk",
                json!({"name": "login-otp", "approval": id, "replaced": false})
            ),
            (
                "field_template.set",
                "desk",
                json!({"name": "login-otp", "approval": id, "replaced": true})
            ),
            (
                "field_template.removed",
                "desk",
                json!({"name": "login-otp"})
            ),
        ]
    );
}
