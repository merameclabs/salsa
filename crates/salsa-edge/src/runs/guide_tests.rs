//! An Ask's guide run's grants: the edge's, whatever its model asks. It
//! may draw on the person's session it was asked on, in the newest picture's pixels, and do
//! nothing else: no act, no observe, no session of its own, no command, and no mark on any other
//! session.

use std::time::Duration;

use super::*;
use crate::hub::{Cmd, Hub};
use base64::Engine;

const MINE: &str = "s-00000000000000000000000a";
const OTHER: &str = "s-00000000000000000000000b";

/// A PNG's start, `width` × `height`, in base64: as much of one as an Ask's picture is read by.
pub(crate) fn png_of(width: u32, height: u32) -> String {
    let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn guide_spec(session: &str) -> Spec {
    Spec {
        task: "Where do I change the font?".into(),
        target: "desk".into(),
        desktop: true,
        about: String::new(),
        also: Vec::new(),
        provider: "claude".into(),
        kind: "anthropic".into(),
        model: "claude-opus-5-5".into(),
        budget: 1000,
        skill: None,
        guide: Some(Guide {
            session: session.into(),
        }),
    }
}

async fn called(state: &AppState, run: &Arc<Run>, tool: &str, args: Value) -> Value {
    call_value(state, run, tool, args.to_string().as_bytes(), false)
        .await
        .unwrap()
}

fn code(value: &Value) -> &str {
    value
        .pointer("/structuredContent/code")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The commands the hub has had so far.
fn commands(rx: &mut tokio::sync::mpsc::Receiver<Cmd>) -> Vec<Cmd> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[test]
fn a_picture_is_a_png_within_its_bounds() {
    let p = Picture::of(&png_of(1366, 768)).unwrap();
    assert_eq!(p.size, (1366, 768));
    assert_eq!(p.sha256.len(), 64);
    assert_eq!(p.json()["width"], 1366);
    for bad in [
        "not base64!".to_owned(),
        base64::engine::general_purpose::STANDARD.encode(b"GIF89a, not a PNG at all, not one!"),
        png_of(0, 768),
        png_of(MAX_PICTURE_SIDE + 1, 768),
        "A".repeat(MAX_PICTURE.div_ceil(3) * 4 + 4),
    ] {
        assert!(Picture::of(&bad).is_err(), "{}", &bad[..bad.len().min(40)]);
    }
}

#[tokio::test]
async fn a_guide_run_draws_only_on_its_person_s_session_and_can_t_act_or_observe() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::lease::tests::dev_state(dir.path()).await;
    let mut mine = Hub::register_live_desktop(&state.sessions, MINE, "dev", "desk", 0);
    let mut other = Hub::register_live_desktop(&state.sessions, OTHER, "dev", "desk", 0);
    let run = Arc::new(Run::new("dev", guide_spec(MINE)));

    // Whatever the model asks, it can't act, look, open a session or run a command: on its
    // person's session or any other.
    let click = json!({"handle": MINE, "actions": [{"type": "click", "x": 10, "y": 10}]});
    for (tool, args) in [
        ("act", click),
        ("observe", json!({"handle": MINE})),
        ("session_open", json!({"target": "desk"})),
        ("shell_run", json!({"handle": MINE, "cmd": "true"})),
        (
            "request_human",
            json!({"handle": MINE, "kind": "other", "reason": "hi"}),
        ),
        ("wait_event", json!({"handle": MINE})),
        (
            "message_person",
            json!({"handle": MINE, "to": "a@b.c", "text": "hi"}),
        ),
    ] {
        let refused = called(&state, &run, tool, args).await;
        assert_eq!(code(&refused), "forbidden", "{tool}: {refused}");
        assert!(refused.to_string().contains("may not call"), "{tool}");
    }
    // No mark before the person sent a picture: it has no coordinates.
    let circle = |session: &str, x: u64| {
        json!({"handle": session, "space": "image", "ttl_ms": 60_000, "marks": [
            {"type": "circle", "rect": {"x": x, "y": 50, "width": 40, "height": 20}, "label": "Font"},
        ]})
    };
    let none = called(&state, &run, "annotate", circle(MINE, 100)).await;
    assert_eq!(code(&none), "invalid_request", "{none}");
    assert!(none.to_string().contains("sent no picture"), "{none}");
    // The person sends one, which the model hears.
    run.asked_first(
        "Where do I change the font?",
        Some(Picture::of(&png_of(683, 384)).unwrap()),
    );
    let heard: Value = serde_json::from_slice(&hear(&run, false).await).unwrap();
    assert_eq!(heard["messages"][0]["text"], "Where do I change the font?");
    assert_eq!(heard["messages"][0]["picture"], png_of(683, 384));
    // Another session, the person's own too, is never its to draw on.
    let elsewhere = called(&state, &run, "annotate", circle(OTHER, 100)).await;
    assert_eq!(code(&elsewhere), "forbidden", "{elsewhere}");
    // Off the picture: refused as an act's point would be.
    let off = called(&state, &run, "annotate", circle(MINE, 683)).await;
    assert_eq!(code(&off), "out_of_bounds", "{off}");
    assert!(commands(&mut other).is_empty() && commands(&mut mine).is_empty());

    // On its own session, in the picture's pixels: recorded, then the watchers told.
    let drawn = called(&state, &run, "annotate", circle(MINE, 100)).await;
    assert_eq!(drawn["isError"], false, "{drawn}");
    assert_eq!(drawn["structuredContent"]["count"], 1, "{drawn}");
    let hub = crate::hub::lookup(&state.sessions, MINE).unwrap();
    let marks = hub.marks.message().unwrap();
    assert_eq!(marks.screen, (683, 384));
    assert_eq!(marks.rects, [100, 50, 40, 20]);
    let sent = commands(&mut mine);
    assert!(matches!(sent.last(), Some(Cmd::MarksChanged)), "{sent:?}");
    let recorded: Vec<Value> = sent
        .iter()
        .filter_map(|c| match c {
            Cmd::Record { kind, payload } if *kind == salsa_rec::kind::EVENT => {
                serde_json::from_slice(payload).ok()
            }
            _ => None,
        })
        .collect();
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["event"], "mark");
    assert_eq!(recorded[0]["by"], run.principal.id());
    assert_eq!(
        recorded[0]["rect"],
        json!({"x": 100, "y": 50, "width": 40, "height": 20})
    );
    assert!(commands(&mut other).is_empty());

    // Its steps say what it drew, and what it was refused.
    let kinds: Vec<(String, String)> = run
        .inner()
        .events
        .iter()
        .map(|e| {
            (
                e["kind"].as_str().unwrap().to_owned(),
                e["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(
        kinds
            .iter()
            .any(|(k, t)| k == "action" && t.contains("circle")),
        "{kinds:?}"
    );
    assert!(
        kinds
            .iter()
            .any(|(k, t)| k == "result" && t.starts_with("forbidden: ")),
        "{kinds:?}"
    );

    // A policy that forbids the marks forbids its.
    crate::policy_tests::set_policy(
        &state,
        "@id(\"no-marks\") forbid (principal, action == Salsa::Action::\"annotate\", resource);",
    );
    let denied = called(&state, &run, "annotate", circle(MINE, 100)).await;
    assert_eq!(code(&denied), "policy_denied", "{denied}");

    // Its end takes its marks away, and the session's end ends it.
    let hub_marks = || hub.marks.message().map(|m| m.ids.len()).unwrap_or(0);
    assert_eq!(hub_marks(), 1);
    crate::marks::clear_on_hub(&hub).await;
    assert_eq!(hub_marks(), 0);
    // The session goes on: the run doesn't end.
    let going = tokio::time::timeout(Duration::from_millis(100), left(&state, &run)).await;
    assert!(going.is_err());
    // The session ends (its hub's queue closes): the person left.
    drop(mine);
    tokio::time::timeout(Duration::from_secs(5), left(&state, &run))
        .await
        .expect("the person left");
}
