//! `observe` and `act` over MCP, on desktop sessions whose hub
//! the test plays ([`crate::desktop::testing`]): the results and their lines, the policy's
//! classes, replays, and the wrong kind of session.

use std::sync::{Arc, Mutex};

use salsa_control::Principal;
use serde_json::{Value, json};

use crate::AppState;
use crate::desktop::testing::Got;
use crate::desktop::{self, ActArgs, Class};
use crate::mcp::confirm::Retry;
use crate::mcp::tools::{self, Ctx, Reply};
use crate::policy::{Asked, description};
use salsa_control::policy::{Action, Call};

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";

fn target(name: &str, tags: &[&str]) -> crate::config::Target {
    salsa_control::inventory::TargetInput {
        group: None,
        client: false,
        client_of: None,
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
        rdp_login: Default::default(),
        name: name.into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("127.0.0.1".into()),
        port: Some(22),
        url: None,
        headers: Vec::new(),
        user: "u".into(),
        host_key_sha256: Some(PIN.into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: Vec::new(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
    }
    .check()
    .unwrap()
    .target
}

/// `--dev` with `desk` and `prod-desk` (tagged prod).
pub(crate) async fn dev_state(dir: &std::path::Path) -> AppState {
    dev_state_with(dir, crate::keys::in_process().await).await
}

/// [`dev_state`], with this keys service.
pub(crate) async fn dev_state_with(dir: &std::path::Path, keys: crate::keys::Keys) -> AppState {
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config {
            targets: vec![target("desk", &[]), target("prod-desk", &["prod"])],
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state_with(config, supervisor, keys).await;
    let _ = state.public.set("https://127.0.0.1:8443".into());
    state
}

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

pub(crate) fn ok(result: &Value) -> &Value {
    assert_eq!(result["isError"], false, "{result}");
    &result["structuredContent"]
}

pub(crate) fn refused<'a>(result: &'a Value, code: &str) -> &'a Value {
    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(result["structuredContent"]["code"], code, "{result}");
    &result["structuredContent"]
}

/// The decisions' actions and outcomes, in order.
pub(crate) async fn decisions(state: &AppState) -> Vec<(String, String)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "policy.decided")
        .map(|e| {
            (
                e.detail["action"].as_str().unwrap().to_owned(),
                e.detail["decision"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

pub(crate) fn observes(got: &[Got]) -> usize {
    got.iter().filter(|g| matches!(g, Got::Observe(..))).count()
}

pub(crate) fn inputs(got: &[Got]) -> usize {
    got.iter()
        .filter(|g| matches!(g, Got::P(..) | Got::K(..)))
        .count()
}

/// A refusal's text has its code, whether to try again, and its message with what to do next: a
/// client's model is given nothing else.
#[test]
fn a_refusals_text_has_its_code_and_what_to_do_next() {
    use crate::api::{ApiError, Code, Limited};
    for code in [
        Code::Unauthenticated,
        Code::Forbidden,
        Code::InvalidRequest,
        Code::NotFound,
        Code::SessionExpired,
        Code::PreconditionFailed,
        Code::OutOfBounds,
        Code::TargetUnavailable,
        Code::HostKeyMismatch,
        Code::AuthFailed,
        Code::Internal,
        Code::PermissionDenied,
        Code::TargetDenied,
        Code::RecordingBehind,
        Code::PolicyDenied,
        Code::ApprovalRequired,
        Code::RateLimited,
        Code::AgentKilled,
        Code::ControlRevoked,
        Code::Paused,
        Code::ObserverRequired,
        Code::StaleObservation,
    ] {
        let e = tools::error(&ApiError::new(code, "do\nthis next"));
        let said = &e["structuredContent"];
        assert_eq!(
            e["content"][0]["text"],
            format!(
                "error code={} retryable={}: do this next",
                said["code"].as_str().unwrap(),
                said["retryable"]
            )
        );
    }
    let limited = ApiError::limited(
        "too many calls; retry after 7 s".into(),
        Limited {
            retry_after: 7,
            limit: "calls_per_minute",
        },
    );
    let text = tools::error(&limited)["content"][0]["text"].clone();
    assert!(text.as_str().unwrap().contains("retry after 7 s"), "{text}");
}

/// What a model needs of a result's members is in its text, since that is all it is given.
#[test]
fn the_text_says_what_moves_and_what_was_acknowledged() {
    let region = |x: u32| json!({"x": x, "y": 2, "width": 30, "height": 40, "hz": 1.5});
    let act = |regions: Value, checks: Value| {
        let sc = json!({"actions": 1, "method_used": null, "replayed": false, "acknowledged": checks,
            "observation": {"frame": 7, "active_regions": regions, "settle": {"settled": false}},
            "step": "0.1.1"});
        tools::line("act", sc.as_object().unwrap())
    };
    assert!(act(json!([]), json!(null)).ends_with(" settled=false events=null step=0.1.1"));
    assert!(
        act(
            json!([region(1), region(9)]),
            json!([{"id": "c1"}, {"id": "c2"}])
        )
        .ends_with(" events=null active_regions=1,2,30x40;9,2,30x40 acknowledged=c1,c2 step=0.1.1")
    );
    let many: Vec<Value> = (0..6).map(region).collect();
    assert!(act(json!(many), json!(null)).contains(";3,2,30x40 and 2 more step="));
}

#[tokio::test]
async fn mcp_desktop_results_carry_the_image_and_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();

    // observe: the image item, then the line; structuredContent without the image's bytes.
    let r = call(&state, "observe", json!({"handle": h})).await;
    let sc = ok(&r);
    let content = r["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{r}");
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["mimeType"], "image/png");
    assert_eq!(content[0]["data"], "iVBORw==");
    assert_eq!(content[1]["type"], "text");
    assert_eq!(
        content[1]["text"],
        "frame=1 image=1365x768 screen=1920x1080 region=null cursor=null omitted=null \
         settled=null events=null step=0.1.0"
    );
    let members: Vec<&str> = sc.as_object().unwrap().keys().map(String::as_str).collect();
    let mut want = vec![
        "frame",
        "screen",
        "image",
        "omitted",
        "region",
        "cursor",
        "age_ms",
        "silent_ms",
        "settle",
        "events",
        "active_regions",
        "handle",
        "run_id",
        "step",
    ];
    let mut got = members.clone();
    want.sort_unstable();
    got.sort_unstable();
    assert_eq!(got, want);
    assert_eq!(
        sc["image"],
        json!({"width": 1365, "height": 768, "mime_type": "image/png", "bytes": 4,
            "sha256": salsa_ipc::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"\x89PNG"))})
    );
    assert!(!r.to_string().contains("\\u0000"), "{r}");

    // A PNG over max_bytes comes as a JPEG: the item and the image's members say so.
    let r = call(&state, "observe", json!({"handle": h, "max_bytes": 16384})).await;
    let sc = ok(&r);
    let content = r["content"].as_array().unwrap();
    assert_eq!(
        content[0],
        json!({"type": "image", "data": "/9j/4A==", "mimeType": "image/jpeg"})
    );
    assert_eq!(
        sc["image"],
        json!({"width": 1365, "height": 768, "mime_type": "image/jpeg", "bytes": 4,
            "sha256": salsa_ipc::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"\xFF\xD8\xFF\xE0"))})
    );
    assert_eq!(sc["omitted"], Value::Null);

    // A region, and the pointer, in the line.
    ok(&call(
        &state,
        "act",
        json!({"handle": h, "actions": [{"type": "move", "x": 400, "y": 300}],
            "space": "screen", "return": "none"}),
    )
    .await);
    let r = call(
        &state,
        "observe",
        json!({"handle": h, "region": {"x": 200, "y": 100, "width": 300, "height": 200},
            "space": "screen", "run_id": "a"}),
    )
    .await;
    assert_eq!(
        r["content"][1]["text"],
        "frame=1 image=300x200 screen=1920x1080 region=200,100,300x200 cursor=284,213 \
         omitted=null settled=null events=null step=0.1.0"
    );
    // Unchanged: no image item.
    let r = call(
        &state,
        "observe",
        json!({"handle": h, "if_changed_since": 1}),
    )
    .await;
    let content = r["content"].as_array().unwrap();
    assert_eq!(content.len(), 1, "{r}");
    assert_eq!(
        content[0]["text"],
        "frame=1 image=null screen=1920x1080 region=null cursor=284,213 omitted=unchanged \
         settled=null events=null step=0.1.1"
    );
    assert_eq!(ok(&r)["image"], Value::Null);

    // act: its members, the image first, and the line.
    let r = call(
        &state,
        "act",
        json!({"handle": h, "actions": [{"type": "click", "x": 683, "y": 384},
            {"type": "type", "text": "hi"}], "settle": {"timeout_ms": 100}}),
    )
    .await;
    let sc = ok(&r);
    let mut got: Vec<&str> = sc.as_object().unwrap().keys().map(String::as_str).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "acknowledged",
            "actions",
            "handle",
            "method_used",
            "observation",
            "replayed",
            "run_id",
            "step",
            "stopped"
        ]
    );
    assert_eq!(r["content"][0]["type"], "image");
    let waited = sc["observation"]["settle"]["waited_ms"].as_u64().unwrap();
    assert_eq!(
        r["content"][1]["text"],
        format!(
            "actions=2 method_used=keysym replayed=false frame=1 image=1365x768 screen=1920x1080 \
             region=null cursor=683,384 omitted=null settled=false waited_ms={waited} events=null \
             step=0.1.2"
        )
    );
    assert!(sc["observation"]["image"].get("data").is_none());
    // return none: the observation's part all null, and no image.
    let r = call(
        &state,
        "act",
        json!({"handle": h, "actions": [{"type": "wait", "ms": 0}], "return": "none"}),
    )
    .await;
    assert_eq!(r["content"].as_array().unwrap().len(), 1);
    assert_eq!(
        r["content"][0]["text"],
        "actions=1 method_used=null replayed=false frame=null image=null screen=null region=null \
         cursor=null omitted=null settled=null events=null step=0.1.3"
    );
    assert_eq!(ok(&r)["observation"], Value::Null);

    // session_open on a desktop: an ssh session's members, then the observation.
    let mut sc = serde_json::Map::new();
    for (k, v) in [
        ("handle", json!(h)),
        ("target", json!("desk")),
        ("open_key", json!("k")),
        ("idle_ttl_ms", json!(600000)),
        ("created", json!(true)),
        ("run_id", Value::Null),
        ("step", json!("0.1.0")),
        (
            "observation",
            json!({"frame": 1, "screen": {"width": 1920, "height": 1080},
                "image": {"width": 1365, "height": 768}, "omitted": null, "region": null,
                "cursor": null, "age_ms": 3, "silent_ms": null}),
        ),
    ] {
        sc.insert(k.into(), v);
    }
    assert_eq!(
        tools::line("session_open", &sc),
        format!(
            "handle={h} target=desk created=true run_id=null step=0.1.0 frame=1 image=1365x768 \
             screen=1920x1080 region=null cursor=null omitted=null settled=null events=null"
        )
    );
    // An ssh session's line is as it was.
    sc.remove("observation");
    assert_eq!(
        tools::line("session_open", &sc),
        format!("handle={h} target=desk created=true run_id=null step=0.1.0")
    );
}

#[tokio::test]
async fn desktop_act_replays_without_a_stale_image() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let args = json!({"handle": h, "actions": [{"type": "click", "x": 10, "y": 10}],
        "space": "screen", "call_id": "c-1"});
    let first = call(&state, "act", args.clone()).await;
    assert_eq!(ok(&first)["replayed"], false);
    let got = played.take();
    assert_eq!((inputs(&got), observes(&got)), (3, 1));

    // The replay runs nothing, and its screen is taken anew.
    let again = call(&state, "act", args.clone()).await;
    let sc = ok(&again);
    assert_eq!(sc["replayed"], true);
    assert_eq!(sc["step"], first["structuredContent"]["step"]);
    let got = played.take();
    assert_eq!((inputs(&got), observes(&got)), (0, 1), "{got:?}");
    assert_eq!(again["content"][0]["type"], "image");
    assert_eq!(sc["observation"]["image"]["width"], 1365);
    assert!(
        again["content"][2]["text"]
            .as_str()
            .unwrap()
            .starts_with("actions=1 method_used=null replayed=true frame=1 image=1365x768")
    );

    // It says that nothing ran, and how to do it again; done so, it runs, and says no such thing.
    // The words are an item of their own: the last one, the line, is only `key=value` pairs.
    let said = |r: &Value| r["content"].to_string();
    assert!(said(&again).contains("Nothing ran"), "{}", said(&again));
    assert!(!said(&first).contains("Nothing ran"), "{}", said(&first));
    for r in [&first, &again] {
        let line = r["content"].as_array().unwrap().last().unwrap()["text"]
            .as_str()
            .unwrap();
        assert!(line.split(' ').all(|pair| pair.contains('=')), "{line}");
    }
    let mut anew = args.clone();
    anew["step"] = sc["step"].clone();
    let anew = call(&state, "act", anew).await;
    assert_eq!(ok(&anew)["replayed"], false);
    assert!(!said(&anew).contains("Nothing ran"), "{}", said(&anew));
    assert_eq!(inputs(&played.take()), 3);

    // The memory holds no image.
    for kept in agent.mcp.remembered() {
        let text = kept.to_string();
        assert!(!text.contains("iVBORw"), "{text}");
        assert!(!text.contains("\\u0000"), "{text}");
    }

    // A replay of an act that returned nothing takes nothing.
    let none = json!({"handle": h, "actions": [{"type": "click", "x": 20, "y": 20}],
        "space": "screen", "return": "none"});
    ok(&call(&state, "act", none.clone()).await);
    played.take();
    let r = call(&state, "act", none).await;
    assert_eq!(ok(&r)["replayed"], true);
    assert_eq!(ok(&r)["observation"], Value::Null);
    let got = played.take();
    assert_eq!((inputs(&got), observes(&got)), (0, 0), "{got:?}");
}

/// An act whose call goes away after its inputs went is remembered, so the retry with the
/// same call_id replays and runs nothing again.
#[tokio::test]
async fn an_act_whose_call_went_away_is_not_run_again() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let args = json!({"handle": h, "call_id": "dup-1", "space": "screen",
        "actions": [{"type": "click", "x": 200, "y": 100}, {"type": "type", "text": "ab"},
                    {"type": "wait", "ms": 3000}]});
    let (st, a) = (state.clone(), args.clone());
    let first = tokio::spawn(async move { call(&st, "act", a).await });
    // The click (move, down, up) and the typing (two keys, down and up) went; then it waits.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while inputs(&played.got()) < 7 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the act's inputs went");
    first.abort();
    let _ = first.await;
    played.take();

    let again = call(&state, "act", args).await;
    let sc = ok(&again);
    assert_eq!(sc["replayed"], true, "{again}");
    assert_eq!(sc["actions"], 3);
    let got = played.take();
    assert_eq!((inputs(&got), observes(&got)), (0, 1), "{got:?}");
}

#[tokio::test]
async fn desktop_calls_are_decided_as_observe_pointer_or_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;

    // The summary's grammar, in screen pixels where each action acts.
    let args = |actions: Value| -> ActArgs {
        desktop::act_request(
            json!({"actions": actions, "space": "screen"})
                .to_string()
                .as_bytes(),
        )
        .unwrap()
    };
    let compile = |a: &ActArgs| {
        desktop::compile(
            a,
            (1920, 1080),
            desktop::DEFAULT_PROFILE,
            Some((5, 6)),
            desktop::Keys::Vnc,
            tools::MAX_WAIT,
        )
        .unwrap()
    };
    let all = compile(&args(json!([
        {"type": "move", "x": 10, "y": 20},
        {"type": "click", "button": "right", "count": 2},
        {"type": "down", "x": 30, "y": 40, "button": "middle"},
        {"type": "up", "button": "middle"},
        {"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}, {"x": 5, "y": 6}]},
        {"type": "scroll", "x": 7, "y": 8, "dx": -1, "dy": 2},
        {"type": "key", "keys": "ctrl+c"},
        {"type": "key_down", "key": "shift"},
        {"type": "key_up", "key": "shift"},
        {"type": "type", "text": "a\"b\n"},
        {"type": "wait", "ms": 5},
    ])));
    assert_eq!(
        all.summary,
        "move 10,20; click 10,20 right x2; down 30,40 middle; up 30,40 middle; \
         drag 1,2 to 5,6 left (3 points); scroll 7,8 dx=-1 dy=2; key ctrl+c; key_down shift; \
         key_up shift; type \"a\\\"b\\n\"; wait 5ms"
    );
    assert_eq!(all.class, Class::Keyboard);
    // In the image space, the screen's pixels.
    let image =
        desktop::act_request(br#"{"actions": [{"type": "click", "x": 683, "y": 384}]}"#).unwrap();
    let p = compile(&image);
    assert_eq!(
        (p.summary.as_str(), p.class),
        ("click 961,540 left x1", Class::Pointer)
    );
    // However long, it is whole: the person confirms its end too, and the policy reads it.
    let text = format!("{} not", "é".repeat(4000));
    let long = compile(&args(json!([{"type": "type", "text": text}])));
    assert_eq!(long.summary, format!("type \"{text}\""));

    // What each call asks: its class, and an act's context.
    let (desk, _) = state.agents.insert_desk("dev", "", "desk", false);
    let observe = Asked::new("observe", &desk, "h".into()).observe();
    assert_eq!(
        (observe.action, &observe.call),
        (Action::Observe, &Call::default())
    );
    assert_eq!(description(&observe), "see the screen");
    let pointer = Asked::new("act", &desk, "h".into()).act(&p, Some("to open it"));
    assert_eq!(pointer.action, Action::Pointer);
    assert_eq!(
        pointer.call,
        Call {
            command: "click 961,540 left x1".into(),
            ..Call::default()
        }
    );
    assert_eq!(pointer.justification.as_deref(), Some("to open it"));
    assert_eq!(
        description(&pointer),
        "use the pointer: \"click 961,540 left x1\""
    );
    let keyboard = Asked::new("act", &desk, "h".into()).act(&all, None);
    assert_eq!(keyboard.action, Action::Keyboard);
    assert_eq!(keyboard.call.command, all.summary);
    // Its window: in its context, its description and
    // what a confirmation binds; none read binds as before.
    let titled = pointer
        .clone()
        .window("Submit CHG0001 · Change desk - Chromium".into());
    assert_eq!(
        titled.call.window,
        "Submit CHG0001 · Change desk - Chromium"
    );
    assert_eq!(
        description(&titled),
        "use the pointer: \"click 961,540 left x1\" in the window \"Submit CHG0001 · Change desk - Chromium\""
    );
    assert_eq!(
        pointer.clone().window(String::new()).bound(),
        pointer.bound()
    );
    assert_ne!(titled.bound(), pointer.bound());
    assert_ne!(
        titled.bound(),
        pointer.clone().window("Other - Chromium".into()).bound()
    );
    assert!(
        description(&keyboard.clone().window("a\nb".into())).ends_with(" in the window \"a b\"")
    );
    for keys in [
        json!([{"type": "key", "keys": "a"}]),
        json!([{"type": "key_down", "key": "a"}]),
        json!([{"type": "key_up", "key": "a"}]),
        json!([{"type": "type", "text": "a"}]),
    ] {
        assert_eq!(compile(&args(keys)).class, Class::Keyboard);
    }
    for pointer in [
        json!([{"type": "scroll", "dy": 1}]),
        json!([{"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}]}]),
        json!([{"type": "wait", "ms": 1}]),
    ] {
        assert_eq!(compile(&args(pointer)).class, Class::Pointer);
    }

    // Over MCP, each decided once with its class; on prod, pointer and keyboard are held and
    // run nothing, and observe runs.
    let (prod, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let h = prod.handle.clone();
    ok(&call(&state, "observe", json!({"handle": h})).await);
    let click = json!({"handle": h, "actions": [{"type": "click", "x": 1, "y": 1}],
        "return": "none"});
    let held = call(&state, "act", click).await;
    let sc = refused(&held, "approval_required");
    assert!(sc["approval"]["id"].as_str().unwrap().starts_with("ap-"));
    let typed = json!({"handle": h, "actions": [{"type": "type", "text": "x"}],
        "return": "none"});
    refused(&call(&state, "act", typed).await, "approval_required");
    assert_eq!(inputs(&played.take()), 0);
    let ok_desk = desk.handle.clone();
    ok(&call(
        &state,
        "act",
        json!({"handle": ok_desk, "actions": [{"type": "key", "keys": "a"}], "return": "none"}),
    )
    .await);
    assert_eq!(
        decisions(&state).await,
        [
            ("observe", "allow"),
            ("pointer", "held"),
            ("keyboard", "held"),
            ("keyboard", "allow"),
        ]
        .map(|(a, d)| (a.to_owned(), d.to_owned()))
    );

    // The wrong kind of session, both ways: refused before the memory and the policy.
    let msg = "desk is a vnc target: jobs and files need an ssh target";
    for (tool, args) in [
        ("shell_run", json!({"handle": ok_desk, "cmd": "true"})),
        ("fs_read", json!({"handle": ok_desk, "path": "/etc/hosts"})),
        (
            "fs_write",
            json!({"handle": ok_desk, "path": "/x", "if_match": "absent", "content": "x"}),
        ),
        (
            "wait_event",
            json!({"handle": ok_desk, "job": "j-000000000000000000000000"}),
        ),
        (
            "shell_write",
            json!({"handle": ok_desk, "job": "j-000000000000000000000000", "chars": "x"}),
        ),
    ] {
        let r = call(&state, tool, args).await;
        assert_eq!(refused(&r, "invalid_request")["message"], msg, "{tool}");
    }
    let (rdp, _) = state.agents.insert_desk("dev", "", "desk", true);
    let r = call(
        &state,
        "shell_run",
        json!({"handle": rdp.handle, "cmd": "true"}),
    )
    .await;
    assert_eq!(
        refused(&r, "invalid_request")["message"],
        "desk is an rdp target: jobs and files need an ssh target"
    );
    let (ssh, _) = state.agents.insert_fake("dev", "", "desk");
    let msg = "desk is an ssh target: observe and act need a vnc or rdp target";
    let r = call(&state, "observe", json!({"handle": ssh.handle})).await;
    assert_eq!(refused(&r, "invalid_request")["message"], msg);
    let r = call(
        &state,
        "act",
        json!({"handle": ssh.handle, "actions": [{"type": "wait", "ms": 0}]}),
    )
    .await;
    assert_eq!(refused(&r, "invalid_request")["message"], msg);
    // Nothing more was decided.
    assert_eq!(decisions(&state).await.len(), 4);
}

/// A held act without x, y is confirmed for the position its summary named. If the
/// pointer moves before the agent repeats it, the repeat names another position and is held
/// anew; once that one is confirmed, it runs there and nowhere else.
#[tokio::test]
async fn a_confirmed_act_runs_where_its_summary_said() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (prod, played) = state.agents.insert_desk("dev", "", "prod-desk", false);
    let click = json!({"handle": prod.handle, "actions": [{"type": "click"}], "return": "none"});
    let held_at = |result: &Value| -> (String, String) {
        let sc = refused(result, "approval_required");
        let id = sc["approval"]["id"].as_str().unwrap().to_owned();
        let command = state.approvals.get(&id).unwrap().call.command;
        (id, command)
    };

    played.put_pointer((10, 10));
    let (first, command) = held_at(&call(&state, "act", click.clone()).await);
    assert_eq!(command, "click 10,10 left x1");
    state.approvals.decide(&first, true).unwrap();
    // Another act moved the pointer meanwhile.
    played.put_pointer((500, 300));
    let (second, command) = held_at(&call(&state, "act", click.clone()).await);
    assert_ne!(second, first);
    assert_eq!(command, "click 500,300 left x1");
    assert_eq!(inputs(&played.take()), 0);

    state.approvals.decide(&second, true).unwrap();
    ok(&call(&state, "act", click).await);
    // The confirmed act's tile check first, then its inputs.
    assert_eq!(
        played.take(),
        [
            Got::Tiles,
            Got::P(500, 300, 0, None),
            Got::P(500, 300, 1, None),
            Got::P(500, 300, 0, None)
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Staleness

pub(crate) fn tile_checks(got: &[Got]) -> usize {
    got.iter().filter(|g| matches!(g, Got::Tiles)).count()
}

/// What the played hub got once `n` inputs have reached it (they go through the hub's queue): a
/// tile check, which an act makes before its inputs, has too.
pub(crate) async fn after_inputs(played: &crate::desktop::testing::Played, n: usize) -> Vec<Got> {
    let start = std::time::Instant::now();
    while inputs(&played.got()) < n {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            played.got()
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    played.take()
}

/// Every tile of a picture of `size`.
fn all_tiles(size: (u16, u16)) -> Vec<usize> {
    let (c, r) = salsa_ipc::frame::grid(size.0, size.1);
    (0..c * r).collect()
}

/// A click at screen (x, y) that returns no screen, in lane `run_id`, with `extra` arguments:
/// a call of its own (a `call_id` of its own unless `extra` gives one), never a replay.
fn click(h: &str, run_id: Option<&str>, (x, y): (u16, u16), extra: Value) -> Value {
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut args = json!({"handle": h, "actions": [{"type": "click", "x": x, "y": y}],
        "space": "screen", "return": "none", "run_id": run_id, "call_id": format!("click-{n}")});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    args
}

#[tokio::test]
async fn the_first_act_after_an_observation_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    // A lane with no base yet skips both checks.
    ok(&call(&state, "act", click(&h, None, (10, 10), json!({}))).await);
    assert_eq!(tile_checks(&after_inputs(&played, 3).await), 0);
    // An observation arms the lane: its first act is checked, then the lane is disarmed.
    ok(&call(&state, "observe", json!({"handle": h})).await);
    assert!(agent.mcp.base(None).unwrap().armed);
    ok(&call(&state, "act", click(&h, None, (10, 10), json!({}))).await);
    let got = after_inputs(&played, 3).await;
    assert_eq!((tile_checks(&got), inputs(&got)), (1, 3), "{got:?}");
    assert!(!agent.mcp.base(None).unwrap().armed);
    // A second act isn't checked, even though the screen changed under it.
    played.done(&[0]);
    ok(&call(&state, "act", click(&h, None, (10, 10), json!({}))).await);
    let got = after_inputs(&played, 3).await;
    assert_eq!((tile_checks(&got), inputs(&got)), (0, 3), "{got:?}");
    // An act's own screen arms the lane again.
    ok(&call(
        &state,
        "act",
        click(
            &h,
            None,
            (10, 10),
            json!({"return": "screenshot", "settle": {"timeout_ms": 100}}),
        ),
    )
    .await);
    assert!(agent.mcp.base(None).unwrap().armed);
    after_inputs(&played, 3).await;
    // A key-only act has no target: it passes without a tile check, and disarms.
    let keys = json!({"handle": h, "actions": [{"type": "key", "keys": "a"}], "return": "none"});
    ok(&call(&state, "act", keys).await);
    let got = after_inputs(&played, 2).await;
    assert_eq!((tile_checks(&got), inputs(&got)), (0, 2), "{got:?}");
    assert!(!agent.mcp.base(None).unwrap().armed);
    // Lanes are apart: an observation in lane a arms only lane a.
    ok(&call(&state, "observe", json!({"handle": h, "run_id": "a"})).await);
    ok(&call(&state, "act", click(&h, None, (10, 10), json!({}))).await);
    assert_eq!(tile_checks(&after_inputs(&played, 3).await), 0);
    ok(&call(&state, "act", click(&h, Some("a"), (10, 10), json!({}))).await);
    assert_eq!(tile_checks(&after_inputs(&played, 3).await), 1);
    // A click at the pointer (no x, y) is checked at where it clicks.
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.done(&[0]);
    let here = json!({"handle": h, "actions": [{"type": "click"}], "return": "none"});
    refused(&call(&state, "act", here).await, "stale_observation");
}

#[tokio::test]
async fn a_stale_act_runs_nothing_and_returns_a_fresh_observation() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.take();
    // Tile 0 (screen 0–63, 0–63) changes after the observation: a click on it is stale.
    played.done(&[0]);
    let act = click(&h, None, (10, 10), json!({"call_id": "c1"}));
    let r = call(&state, "act", act.clone()).await;
    let sc = refused(&r, "stale_observation");
    let got = played.take();
    assert_eq!(inputs(&got), 0, "no input: {got:?}");
    assert_eq!((tile_checks(&got), observes(&got)), (1, 1), "{got:?}");
    // Not remembered: the memory has no result of it.
    assert!(agent.mcp.remembered().is_empty());
    // The fresh observation is the lane's base, armed; the step's F is its frame, and S counts
    // no action for it.
    let base = agent.mcp.base(None).unwrap();
    assert_eq!((base.frame, base.armed), (2, true));
    assert_eq!(sc["observation"]["frame"], 2);
    assert_eq!(sc["step"], "0.2.0");
    // The same call again, against that base: nothing changed since, so it runs.
    let r = call(&state, "act", act.clone()).await;
    assert_eq!(ok(&r)["replayed"], false, "{r}");
    let got = after_inputs(&played, 3).await;
    assert_eq!((tile_checks(&got), inputs(&got)), (1, 3), "{got:?}");
    // A change elsewhere, or under ignore, isn't stale.
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.done(&[5]);
    ok(&call(&state, "act", click(&h, None, (10, 10), json!({}))).await);
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.done(&[0]);
    let ignore = json!({"settle": {"ignore": [{"x": 0, "y": 0, "width": 64, "height": 64}]}});
    ok(&call(&state, "act", click(&h, None, (10, 10), ignore)).await);
    // A drag's later point is a target.
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.done(&[1]);
    let drag = json!({"handle": h, "space": "screen", "return": "none", "actions": [
        {"type": "drag", "path": [{"x": 10, "y": 10}, {"x": 70, "y": 10}], "dwell_ms": 0}]});
    refused(&call(&state, "act", drag).await, "stale_observation");
    // REST acts aren't checked.
    played.take();
    played.done(&[0]);
    let p = played
        .desk
        .compile(
            &desktop::act_request(br#"{"actions": [{"type": "click", "x": 10, "y": 10}], "space": "screen", "return": "none"}"#)
                .unwrap(),
            tools::MAX_WAIT,
        )
        .unwrap();
    played.desk.act(p, desktop::Return::None).await.unwrap();
    let got = after_inputs(&played, 3).await;
    assert_eq!((tile_checks(&got), inputs(&got)), (0, 3), "{got:?}");
}

#[tokio::test]
async fn acts_after_a_display_change_are_stale() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", json!({"handle": h})).await);
    // The act that runs disarms the lane.
    ok(&call(&state, "act", click(&h, None, (10, 10), json!({}))).await);
    assert!(!agent.mcp.base(None).unwrap().armed);
    after_inputs(&played, 3).await;
    // The screen's size changes: the next act is stale, armed or not, and so is a key-only act.
    played.feed.done_sized((1280, 720), &all_tiles((1280, 720)));
    let keys = |id: &str| {
        json!({"handle": h, "actions": [{"type": "key", "keys": "a"}], "return": "none",
            "call_id": id})
    };
    let r = call(&state, "act", keys("k1")).await;
    let sc = refused(&r, "stale_observation");
    assert_eq!(sc["message"], desktop::STALE_DISPLAY);
    assert_eq!(
        sc["observation"]["events"][0],
        json!({"type": "display_changed", "rect": null,
            "screen": {"width": 1280, "height": 720}, "image": {"width": 1280, "height": 720}})
    );
    assert_eq!(
        sc["observation"]["screen"],
        json!({"width": 1280, "height": 720})
    );
    let got = played.take();
    assert_eq!(inputs(&got), 0, "{got:?}");
    // Its fresh observation is the new base: the act runs now.
    ok(&call(&state, "act", keys("k2")).await);
    assert_eq!(inputs(&after_inputs(&played, 2).await), 2);
    // Another lane whose base is the old size is stale too, though it is disarmed.
    ok(&call(&state, "observe", json!({"handle": h, "run_id": "b"})).await);
    ok(&call(&state, "act", click(&h, Some("b"), (10, 10), json!({}))).await);
    played
        .feed
        .done_sized((1920, 1080), &all_tiles((1920, 1080)));
    let r = call(&state, "act", click(&h, Some("b"), (10, 10), json!({}))).await;
    assert_eq!(
        refused(&r, "stale_observation")["message"],
        desktop::STALE_DISPLAY
    );
}

/// An armed act's drain waits up to 300 ms at its turn. A take-over
/// or a recording freeze that comes meanwhile stops it as one before its turn does: it is refused
/// at once, and nothing reaches the desktop.
#[tokio::test]
async fn a_revoke_or_a_freeze_during_the_drain_runs_nothing() {
    for freeze in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
        let h = agent.handle.clone();
        ok(&call(&state, "observe", json!({"handle": h})).await);
        played.take();
        let act = {
            let (state, h) = (state.clone(), h.clone());
            tokio::spawn(async move {
                let r = call(&state, "act", click(&h, None, (10, 10), json!({}))).await;
                (r, std::time::Instant::now())
            })
        };
        // A change away from the target every 20 ms keeps the drain waiting.
        for _ in 0..5 {
            played.done(&[5]);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let at = std::time::Instant::now();
        let desk = &played.desk;
        if freeze {
            desk.hub().frozen.send_replace(true);
        } else {
            let refusal = crate::lease::revoked(&h, salsa_proto::control::LeaseState::Person);
            desk.revoke(refusal, std::time::Duration::ZERO).await;
        }
        played.done(&[5]);
        let (r, answered) = act.await.unwrap();
        refused(
            &r,
            if freeze {
                "recording_behind"
            } else {
                "control_revoked"
            },
        );
        // At once, not after the rest of the drain's 300 ms (about 200) and the tile check.
        assert!(
            answered.duration_since(at) < std::time::Duration::from_millis(150),
            "{:?}",
            answered.duration_since(at)
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let got = played.take();
        assert_eq!((inputs(&got), tile_checks(&got)), (0, 0), "{got:?}");
        // Not remembered: the same call may run once the lease or the recording allows it.
        assert!(agent.mcp.remembered().is_empty());
    }
}

#[tokio::test]
async fn mcp_stale_observation_carries_the_screen_and_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    ok(&call(&state, "observe", json!({"handle": h, "run_id": "r"})).await);
    played.done(&[0]);
    let r = call(&state, "act", click(&h, Some("r"), (10, 10), json!({}))).await;
    assert_eq!(r["isError"], true, "{r}");
    let content = r["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{r}");
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["data"], "iVBORw==");
    assert_eq!(
        content[1]["text"],
        format!(
            "error code=stale_observation retryable=true: {} frame=2 image=1365x768 \
             screen=1920x1080 region=null cursor=null omitted=null settled=null \
             events=unsolicited_change step=0.2.0",
            desktop::STALE_TILES
        )
    );
    let sc = &r["structuredContent"];
    let mut got: Vec<&str> = sc.as_object().unwrap().keys().map(String::as_str).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "code",
            "handle",
            "message",
            "observation",
            "retryable",
            "run_id",
            "step"
        ]
    );
    assert_eq!(
        (&sc["code"], &sc["retryable"], &sc["handle"], &sc["run_id"]),
        (
            &json!("stale_observation"),
            &json!(true),
            &json!(h),
            &json!("r")
        )
    );
    assert_eq!(sc["message"], desktop::STALE_TILES);
    assert_eq!(
        sc["observation"]["events"],
        json!([{"type": "unsolicited_change", "rect": {"x": 0, "y": 0, "width": 64, "height": 64},
            "screen": null, "image": null}])
    );
    assert_eq!(sc["observation"]["settle"], Value::Null);
    assert!(sc["observation"]["image"].get("data").is_none());
    assert!(!r.to_string().contains("\\u0000"), "{r}");
    // The REST code: retryable, 409, MCP's only.
    let code = crate::api::Code::StaleObservation;
    assert_eq!(
        (code.as_str(), code.retryable()),
        ("stale_observation", true)
    );
    assert_eq!(code.status(), axum::http::StatusCode::CONFLICT);
}
