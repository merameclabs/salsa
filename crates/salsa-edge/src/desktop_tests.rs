//! `observe` and `act` against a played hub: the test answers what the desk sends it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;

use super::testing::{Got, Played, played, tile_count};
use super::*;
use crate::api::Code;

const CAP: Duration = Duration::from_secs(25);

fn args(actions: serde_json::Value, extra: serde_json::Value) -> ActArgs {
    let mut body = json!({"actions": actions});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    act_request(&serde_json::to_vec(&body).unwrap()).unwrap()
}

fn plan(actions: serde_json::Value, extra: serde_json::Value) -> Result<Plan, ApiError> {
    compile(
        &args(actions, extra),
        (1920, 1080),
        DEFAULT_PROFILE,
        Some((5, 5)),
        Keys::Vnc,
        CAP,
    )
}

fn refused(r: Result<Plan, ApiError>, code: Code, message: Option<&str>) {
    match r {
        Err(e) => {
            assert_eq!(e.code, code, "{}", e.message);
            if let Some(m) = message {
                assert_eq!(e.message, m);
            }
        }
        Ok(p) => panic!("not refused: {p:?}"),
    }
}

/// Models write a key action's chord as `key`, the field of key_down and key_up.
#[test]
fn a_key_actions_key_is_its_keys() {
    for chord in ["return", "ctrl+l", "ctrl+shift+tab"] {
        assert_eq!(
            args(json!([{"type": "key", "key": chord}]), json!({})),
            args(json!([{"type": "key", "keys": chord}]), json!({})),
        );
    }
    // `key`'s own length holds, as the contract has it.
    let long = json!({"actions": [{"type": "key", "key": "ctrl+shift+alt+pagedown"}]});
    assert!(act_request(&serde_json::to_vec(&long).unwrap()).is_err());
    // Both at once say two things; the others' fields are as they were.
    for (bad, message) in [
        (
            json!([{"type": "key", "key": "a", "keys": "b"}]),
            "actions[0] (key) takes no key",
        ),
        (
            json!([{"type": "key_down", "keys": "a"}]),
            "actions[0] (key_down) takes no keys",
        ),
        (
            json!([{"type": "type", "key": "a"}]),
            "actions[0] (type) takes no key",
        ),
    ] {
        refused(plan(bad, json!({})), Code::InvalidRequest, Some(message));
    }
}

#[test]
fn desktop_actions_validate_before_any_runs() {
    // The shape: types, ranges, enums, lengths, closed objects.
    let shape = |body: serde_json::Value| act_request(&serde_json::to_vec(&body).unwrap());
    for bad in [
        json!({}),
        json!({"actions": []}),
        json!({"actions": vec![json!({"type": "wait", "ms": 1}); 33]}),
        json!({"actions": [{"type": "jump"}]}),
        json!({"actions": [{"type": "move", "x": -1, "y": 0}]}),
        json!({"actions": [{"type": "move", "x": 8192, "y": 0}]}),
        json!({"actions": [{"type": "click", "count": 4}]}),
        json!({"actions": [{"type": "click", "button": "fourth"}]}),
        json!({"actions": [{"type": "drag", "path": [{"x": 1, "y": 1}]}]}),
        json!({"actions": [{"type": "drag", "path": [{"x": 1, "y": 1}, {"x": 1}]}]}),
        json!({"actions": [{"type": "drag", "path": [{"x": 1, "y": 1}, {"x": 1, "y": 1, "z": 1}]}]}),
        json!({"actions": [{"type": "drag", "dwell_ms": 1001}]}),
        json!({"actions": [{"type": "scroll", "dy": 21}]}),
        json!({"actions": [{"type": "scroll", "dx": -21}]}),
        json!({"actions": [{"type": "key", "keys": ""}]}),
        json!({"actions": [{"type": "key", "keys": "a".repeat(65)}]}),
        json!({"actions": [{"type": "key_down", "key": "a".repeat(17)}]}),
        json!({"actions": [{"type": "type", "text": ""}]}),
        json!({"actions": [{"type": "type", "text": "é".repeat(4097)}]}),
        json!({"actions": [{"type": "wait", "ms": 10_001}]}),
        json!({"actions": [{"type": "wait", "ms": 1, "extra": 1}]}),
        json!({"actions": [{"type": "wait", "ms": 1}], "space": "pixels"}),
        json!({"actions": [{"type": "wait", "ms": 1}], "return": "all"}),
        json!({"actions": [{"type": "wait", "ms": 1}], "justification": "j".repeat(1001)}),
        json!({"actions": [{"type": "wait", "ms": 1}], "step": "0.0.0"}),
    ] {
        let e = shape(bad.clone()).expect_err(&bad.to_string());
        assert_eq!(e.code, Code::InvalidRequest, "{bad}: {}", e.message);
    }
    // Lengths count code points, as JSON Schema does: 4,096 two-byte characters pass.
    shape(json!({"actions": [{"type": "type", "text": "é".repeat(4096)}]})).unwrap();
    shape(json!({"actions": [{"type": "wait", "ms": 1}], "justification": "é".repeat(1000)}))
        .unwrap();
    // Nulls are absent members.
    let a = shape(
        json!({"actions": [{"type": "move", "x": 1, "y": 2, "button": null}],
        "space": null, "return": null, "justification": null}),
    )
    .unwrap();
    assert_eq!((a.space, a.ret), (Space::Image, Return::Screenshot));

    // Each action's meaning, with its code and message; a bad action anywhere runs none.
    let none = Some((5, 5));
    let at = |actions, pointer| {
        compile(
            &args(actions, json!({})),
            (1920, 1080),
            DEFAULT_PROFILE,
            pointer,
            Keys::Vnc,
            CAP,
        )
    };
    refused(
        at(json!([{"type": "click"}]), None),
        Code::InvalidRequest,
        Some("no pointer position yet: give x and y"),
    );
    // A move earlier in the act gives the position.
    at(
        json!([{"type": "move", "x": 1, "y": 1}, {"type": "click"}]),
        None,
    )
    .unwrap();
    refused(
        at(
            json!([{"type": "move", "x": 1, "y": 1}, {"type": "key", "keys": "ctrl+nosuchkey"}]),
            none,
        ),
        Code::InvalidRequest,
        Some("unknown key name nosuchkey"),
    );
    refused(
        at(json!([{"type": "move", "x": 1, "y": 1, "text": "a"}]), none),
        Code::InvalidRequest,
        Some("actions[0] (move) takes no text"),
    );
    refused(
        at(json!([{"type": "click", "x": 5}]), none),
        Code::InvalidRequest,
        Some("actions[0] (click): x and y come together"),
    );
    refused(
        at(json!([{"type": "type", "text": "a\u{1}b"}]), none),
        Code::InvalidRequest,
        Some("text may hold no control character but newline and tab"),
    );
    refused(
        at(json!([{"type": "type", "text": "a\u{7f}"}]), none),
        Code::InvalidRequest,
        Some("text may hold no control character but newline and tab"),
    );
    refused(
        at(json!([{"type": "scroll", "dx": 0, "dy": 0}]), none),
        Code::InvalidRequest,
        None,
    );
    refused(
        at(
            json!([{"type": "wait", "ms": 9000}, {"type": "wait", "ms": 9000}, {"type": "wait", "ms": 9000}]),
            none,
        ),
        Code::InvalidRequest,
        Some("the act waits 27000 ms in all; a call may wait at most 25000 ms"),
    );
    // A drag's dwell counts once per point.
    let path: Vec<_> = (0..64).map(|i| json!({"x": i, "y": 1})).collect();
    refused(
        at(
            json!([{"type": "drag", "path": path, "dwell_ms": 400}]),
            none,
        ),
        Code::InvalidRequest,
        None,
    );
    let drag = compile(
        &args(
            json!([{"type": "drag", "path": path, "dwell_ms": 390}]),
            json!({}),
        ),
        (1920, 1080),
        DEFAULT_PROFILE,
        none,
        Keys::Vnc,
        CAP,
    );
    drag.unwrap();
    // A smaller cap, a configured client's.
    refused(
        compile(
            &args(json!([{"type": "wait", "ms": 600}]), json!({})),
            (1920, 1080),
            DEFAULT_PROFILE,
            none,
            Keys::Vnc,
            Duration::from_millis(500),
        ),
        Code::InvalidRequest,
        None,
    );
    for (actions, field) in [
        (json!([{"type": "move"}]), "x and y"),
        (json!([{"type": "drag"}]), "path"),
        (json!([{"type": "key"}]), "keys"),
        (json!([{"type": "key_down"}]), "key"),
        (json!([{"type": "type"}]), "text"),
        (json!([{"type": "wait"}]), "ms"),
    ] {
        let e = at(actions.clone(), none).expect_err(&actions.to_string());
        assert_eq!(e.code, Code::InvalidRequest);
        assert!(
            e.message.ends_with(&format!("needs {field}")),
            "{}",
            e.message
        );
    }
    for (actions, field) in [
        (
            json!([{"type": "move", "x": 1, "y": 1, "button": "left"}]),
            "button",
        ),
        (json!([{"type": "click", "dx": 1}]), "dx"),
        (json!([{"type": "key", "keys": "a", "key": "a"}]), "key"),
        (json!([{"type": "wait", "ms": 1, "x": 1, "y": 1}]), "x"),
        (json!([{"type": "scroll", "dy": 1, "count": 1}]), "count"),
    ] {
        let e = at(actions.clone(), none).expect_err(&actions.to_string());
        assert!(
            e.message.ends_with(&format!("takes no {field}")),
            "{}",
            e.message
        );
    }
    // Out of bounds in the space, wherever in the act.
    refused(
        at(
            json!([{"type": "wait", "ms": 1}, {"type": "move", "x": 1365, "y": 0}]),
            none,
        ),
        Code::OutOfBounds,
        None,
    );
}

#[test]
fn desktop_coordinates_map_from_each_space() {
    let screen = (1920u16, 1080u16);
    let image = image_of(screen, DEFAULT_PROFILE);
    assert_eq!(image, (1365, 768));
    // Image: the pixel under the image pixel's centre.
    assert_eq!(
        point_to_screen((683, 384), Space::Image, image, screen).unwrap(),
        (961, 540)
    );
    assert_eq!(
        point_to_screen((0, 0), Space::Image, image, screen).unwrap(),
        (0, 0)
    );
    assert_eq!(
        point_to_screen((1364, 767), Space::Image, image, screen).unwrap(),
        (1919, 1079)
    );
    // Screen: as given.
    assert_eq!(
        point_to_screen((1919, 1079), Space::Screen, image, screen).unwrap(),
        (1919, 1079)
    );
    // norm1000.
    assert_eq!(
        point_to_screen((500, 500), Space::Norm1000, image, screen).unwrap(),
        (960, 540)
    );
    assert_eq!(
        point_to_screen((999, 999), Space::Norm1000, image, screen).unwrap(),
        (1919, 1079)
    );
    assert_eq!(
        point_to_screen((250, 750), Space::Norm1000, image, screen).unwrap(),
        (480, 810)
    );
    for x in 0..1365u64 {
        let (xs, _) = point_to_screen((x, 0), Space::Image, image, screen).unwrap();
        assert_eq!(xs as u32, salsa_ipc::frame::to_screen(x as u32, 1365, 1920));
        assert_eq!(screen_to_image((xs, 0), image, screen).0, x as u32);
    }
    // out_of_bounds at each bound, naming the coordinate and the bound.
    for (p, space, name) in [
        ((1365, 0), Space::Image, "x"),
        ((0, 768), Space::Image, "y"),
        ((1920, 0), Space::Screen, "x"),
        ((0, 1080), Space::Screen, "y"),
        ((1000, 0), Space::Norm1000, "x"),
        ((0, 1000), Space::Norm1000, "y"),
    ] {
        let e = point_to_screen(p, space, image, screen).unwrap_err();
        assert_eq!(e.code, Code::OutOfBounds);
        assert!(
            e.message.starts_with(&format!("{name} is ")),
            "{}",
            e.message
        );
        assert!(e.message.contains("less than"), "{}", e.message);
    }
    // Regions: from the map of the first pixel to the map of the last, inclusive.
    let r = |x, y, width, height| Region {
        x,
        y,
        width,
        height,
    };
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    assert_eq!(
        region_to_screen(r(64, 96, 320, 160), Space::Screen, image, screen).unwrap(),
        rect(64, 96, 320, 160)
    );
    let x0 = salsa_ipc::frame::to_screen(100, 1365, 1920) as u16;
    let x1 = salsa_ipc::frame::to_screen(299, 1365, 1920) as u16;
    let y0 = salsa_ipc::frame::to_screen(100, 768, 1080) as u16;
    let y1 = salsa_ipc::frame::to_screen(199, 768, 1080) as u16;
    assert_eq!(
        region_to_screen(r(100, 100, 200, 100), Space::Image, image, screen).unwrap(),
        rect(x0, y0, x1 - x0 + 1, y1 - y0 + 1)
    );
    assert_eq!(
        region_to_screen(r(0, 0, 500, 500), Space::Norm1000, image, screen).unwrap(),
        rect(0, 0, 960, 540)
    );
    assert_eq!(
        region_to_screen(r(0, 0, 1000, 1000), Space::Norm1000, image, screen).unwrap(),
        rect(0, 0, 1920, 1080)
    );
    for (bad, space) in [
        (r(1900, 0, 21, 10), Space::Screen),
        (r(900, 0, 101, 10), Space::Norm1000),
        (r(0, 700, 10, 69), Space::Image),
    ] {
        let e = region_to_screen(bad, space, image, screen).unwrap_err();
        assert_eq!(e.code, Code::OutOfBounds, "{bad:?}");
    }
    // An act's points in each space, and its summary in screen pixels.
    let p = plan(json!([{"type": "click", "x": 683, "y": 384}]), json!({})).unwrap();
    assert_eq!(p.summary, "click 961,540 left x1");
    let p = plan(
        json!([{"type": "move", "x": 250, "y": 750}]),
        json!({"space": "norm1000"}),
    )
    .unwrap();
    assert_eq!(p.ops, [Op::Move(480, 810)]);
    // An action without x, y acts where the summary says: the plan moves to the pointer's
    // position as it was checked, once, and not after the act placed it.
    let p = plan(
        json!([{"type": "click"}, {"type": "scroll", "dy": 1}]),
        json!({}),
    )
    .unwrap();
    assert_eq!(p.summary, "click 5,5 left x1; scroll 5,5 dx=0 dy=1");
    assert_eq!(
        p.ops,
        [
            Op::Move(5, 5),
            Op::Button(1, true),
            Op::Button(1, false),
            Op::Wheel(WheelStep::Down)
        ]
    );
    let p = plan(
        json!([{"type": "move", "x": 10, "y": 20}, {"type": "click"}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    assert_eq!(
        p.ops,
        [Op::Move(10, 20), Op::Button(1, true), Op::Button(1, false)]
    );
    // A pause between two clicks of one action: a browser takes two of the same millisecond for one.
    let p = plan(json!([{"type": "click", "count": 2}]), json!({})).unwrap();
    assert_eq!(
        p.ops,
        [
            Op::Move(5, 5),
            Op::Button(1, true),
            Op::Button(1, false),
            Op::Wait(CLICK_GAP_MS),
            Op::Button(1, true),
            Op::Button(1, false)
        ]
    );
    let p = plan(
        json!([{"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}]},
        {"type": "up"}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    assert_eq!(p.ops.last(), Some(&Op::Button(1, false)));
    assert_eq!(
        p.ops.iter().filter(|o| matches!(o, Op::Move(..))).count(),
        2
    );
    // A screen within the profile is its own image.
    let small = (1024u16, 768u16);
    assert_eq!(image_of(small, DEFAULT_PROFILE), (1024, 768));
    assert_eq!(
        point_to_screen((1023, 767), Space::Image, (1024, 768), small).unwrap(),
        (1023, 767)
    );
    // The crop's rectangle, moved inside the screen.
    assert_eq!(crop(screen, (100, 100)), rect(0, 0, 960, 540));
    assert_eq!(crop(screen, (1900, 1000)), rect(960, 540, 960, 540));
    assert_eq!(crop(screen, (960, 540)), rect(480, 270, 960, 540));
}

#[test]
fn desktop_keys_and_text_become_keysyms() {
    // The table, in any case.
    for (name, sym) in [
        ("ctrl", 0xffe3),
        ("CONTROL", 0xffe3),
        ("Shift", 0xffe1),
        ("alt", 0xffe9),
        ("super", 0xffeb),
        ("win", 0xffeb),
        ("Meta", 0xffeb),
        ("cmd", 0xffeb),
        ("return", 0xff0d),
        ("Enter", 0xff0d),
        ("tab", 0xff09),
        ("esc", 0xff1b),
        ("escape", 0xff1b),
        ("backspace", 0xff08),
        ("space", 0x20),
        ("delete", 0xffff),
        ("del", 0xffff),
        ("insert", 0xff63),
        ("home", 0xff50),
        ("end", 0xff57),
        ("pageup", 0xff55),
        ("Page_Up", 0xff55),
        ("prior", 0xff55),
        ("pagedown", 0xff56),
        ("page_down", 0xff56),
        ("next", 0xff56),
        ("left", 0xff51),
        ("up", 0xff52),
        ("right", 0xff53),
        ("down", 0xff54),
        ("f1", 0xffbe),
        ("F12", 0xffc9),
        ("menu", 0xff67),
        ("print", 0xff61),
        ("pause", 0xff13),
        ("capslock", 0xffe5),
        ("caps_lock", 0xffe5),
        ("numlock", 0xff7f),
        ("num_lock", 0xff7f),
        ("scrolllock", 0xff14),
        ("scroll_lock", 0xff14),
        ("plus", 0x2b),
        ("a", 0x61),
        ("A", 0x41),
        ("é", 0xe9),
        ("€", 0x0100_20ac),
        ("😀", 0x0101_f600),
    ] {
        assert_eq!(key_name(name).unwrap(), sym, "{name}");
    }
    // One Shift alone has a name, so a chord's letter need ask for no other (`under_shift`).
    for bad in [
        "f0",
        "f13",
        "f01",
        "f+1",
        "f-1",
        "nosuchkey",
        "ctl",
        "",
        "shift_r",
        "Shift_L",
    ] {
        assert_eq!(
            key_name(bad).unwrap_err().message,
            format!("unknown key name {bad}")
        );
    }
    // Chords: pressed in order, released in reverse; `+` is plus.
    let p = plan(json!([{"type": "key", "keys": "ctrl+shift+t"}]), json!({})).unwrap();
    assert_eq!(
        p.ops,
        [
            Op::Key(0xffe3, true),
            Op::Key(0xffe1, true),
            Op::Key(0x54, true),
            Op::Key(0x54, false),
            Op::Key(0xffe1, false),
            Op::Key(0xffe3, false),
        ]
    );
    // Under Shift a VNC server gets a letter's capital, or it lifts Shift for the small one; an RDP
    // host gets the key's own.
    let sent = |keys, actions: serde_json::Value| -> Vec<u32> {
        let a = args(actions, json!({}));
        let p = compile(&a, (1920, 1080), DEFAULT_PROFILE, Some((5, 5)), keys, CAP).unwrap();
        let down = p.ops.iter().filter_map(|o| match o {
            Op::Key(k, true) => Some(*k),
            _ => None,
        });
        down.collect()
    };
    for (chord, vnc, rdp) in [
        ("ctrl+shift+s", 'S', 's'),
        ("shift+ctrl+S", 'S', 'S'),
        ("ctrl+shift+1", '1', '1'),
        ("shift+ö", 'Ö', 'ö'),
        ("shift+ß", 'ß', 'ß'),
        ("ctrl+s", 's', 's'),
        ("shift+space", ' ', ' '),
        ("s+shift", 's', 's'),
    ] {
        for (keys, c) in [(Keys::Vnc, vnc), (Keys::Rdp, rdp), (Keys::Windows, rdp)] {
            let got = sent(keys, json!([{"type": "key", "keys": chord}]));
            assert!(got.contains(&(c as u32)), "{chord} {keys:?}: {got:x?}");
        }
    }
    assert_eq!(
        sent(Keys::Vnc, json!([{"type": "key", "keys": "shift+Tab"}])),
        [0xffe1, 0xff09]
    );
    // A Shift held over several actions, and let go before the letter.
    let p = plan(
        json!([{"type": "key_down", "key": "shift"}, {"type": "key", "keys": "ctrl+z"},
            {"type": "key_down", "key": "a"}, {"type": "key_up", "key": "shift"},
            {"type": "key_up", "key": "a"}, {"type": "key", "keys": "b"}]),
        json!({}),
    )
    .unwrap();
    let keys: Vec<Op> = p
        .ops
        .iter()
        .filter(|o| matches!(o, Op::Key(..)))
        .cloned()
        .collect();
    assert_eq!(
        keys,
        [
            Op::Key(0xffe1, true),
            Op::Key(0xffe3, true),
            Op::Key(0x5a, true),
            Op::Key(0x5a, false),
            Op::Key(0xffe3, false),
            Op::Key(0x41, true),
            Op::Key(0xffe1, false),
            Op::Key(0x41, false),
            Op::Key(0x62, true),
            Op::Key(0x62, false),
        ]
    );
    assert_eq!(chord("ctrl+plus").unwrap(), [0xffe3, 0x2b]);
    assert_eq!(chord("f+1").unwrap(), [0x66, 0x31]);
    assert!(chord("ctrl++").is_err());
    assert!(chord("a+b+c+d+e+f+g+h").is_ok());
    assert!(chord("a+b+c+d+e+f+g+h+i").is_err());

    // A key that moves the focus (a chord with a modifier, or a key that types no text) holds
    // the act's next action until the screen shows it, as a person's hands do; not after its
    // last action, before a wait of its own, nor after a key that types text. The summary is the
    // actions'.
    let pause = Op::Seen(KEY_SEEN_MS);
    let p = plan(
        json!([{"type": "key", "keys": "ctrl+l"}, {"type": "type", "text": "a"},
        {"type": "key", "keys": "Return"}]),
        json!({}),
    )
    .unwrap();
    assert_eq!(
        p.ops,
        [
            Op::Key(0xffe3, true),
            Op::Key(0x6c, true),
            Op::Key(0x6c, false),
            Op::Key(0xffe3, false),
            pause,
            Op::Key(0x61, true),
            Op::Key(0x61, false),
            Op::Key(0xff0d, true),
            Op::Key(0xff0d, false),
        ]
    );
    assert_eq!(p.summary, r#"key ctrl+l; type "a"; key Return"#);
    assert_eq!(p.actions, 3);
    // Keys that only edit where the focus is go where the keys before them went: no wait, or
    // each would wait its whole KEY_SEEN_MS where the text just typed changed the screen.
    for (keys, pauses) in [
        ("Return", true),
        ("Tab", true),
        ("shift+Tab", true),
        ("F5", true),
        ("F6", true),
        ("Escape", true),
        ("ctrl+l", true),
        ("ctrl+L", true),
        ("ctrl+shift+t", true),
        ("ctrl+e", true),
        ("ctrl+w", true),
        ("ctrl+Tab", true),
        ("ctrl+Return", true),
        ("alt+d", true),
        ("alt+Left", true),
        ("alt+F4", true),
        ("super", true),
        ("ctrl+alt+a", true),
        ("Menu", true),
        ("a", false),
        ("space", false),
        ("é", false),
        ("plus", false),
        ("shift+a", false),
        ("shift+plus", false),
        ("BackSpace", false),
        ("Delete", false),
        ("Left", false),
        ("Right", false),
        ("Up", false),
        ("Down", false),
        ("Home", false),
        ("End", false),
        ("Page_Up", false),
        ("Page_Down", false),
        ("Insert", false),
        ("shift+End", false),
        ("shift+Home", false),
        ("ctrl+a", false),
        ("ctrl+A", false),
        ("ctrl+c", false),
        ("ctrl+v", false),
        ("ctrl+x", false),
        ("ctrl+y", false),
        ("ctrl+z", false),
        ("ctrl+shift+z", false),
        ("ctrl+shift+v", false),
        ("ctrl+BackSpace", false),
        ("ctrl+Left", false),
        ("ctrl+shift+Right", false),
        ("ctrl+End", false),
    ] {
        let p = plan(
            json!([{"type": "key", "keys": keys}, {"type": "key", "keys": "a"}]),
            json!({}),
        )
        .unwrap();
        assert_eq!(p.ops.contains(&pause), pauses, "{keys}");
    }
    let p = plan(
        json!([{"type": "key", "keys": "Tab"}, {"type": "wait", "ms": 5}, {"type": "click"}]),
        json!({}),
    )
    .unwrap();
    assert_eq!(
        p.ops
            .iter()
            .filter(|o| matches!(o, Op::Wait(_) | Op::Seen(_)))
            .count(),
        1
    );
    // So does a click before a key or text, for as long as a program takes to move the focus
    // there; not before another click, nor after the act's last.
    let focus = Op::Seen(CLICK_SEEN_MS);
    let p = plan(
        json!([{"type": "click", "x": 10, "y": 10}, {"type": "click", "x": 20, "y": 20},
            {"type": "key", "keys": "ctrl+a"}, {"type": "type", "text": "a"},
            {"type": "click", "x": 30, "y": 30, "count": 3}, {"type": "type", "text": "b"},
            {"type": "click", "x": 40, "y": 40}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    let waits: Vec<usize> = (0..p.ops.len()).filter(|&i| p.ops[i] == focus).collect();
    assert_eq!(waits.len(), 2, "{:?}", p.ops);
    assert_eq!(p.ops[waits[0] + 1], Op::Key(0xffe3, true));
    assert_eq!(p.ops[waits[1] + 1], Op::Key(0x62, true));
    assert!(!p.ops.contains(&pause));
    // They never refuse an act. They share what the act's own waits leave of the cap (the room)
    // with its settle: in all, the part the settle's timeout doesn't take, or half the room when
    // that is less. The settle gets back at run time what they didn't take
    // (desktop_act_s_waits_after_keys_leave_the_settle_its_time).
    let cap = |ms: u64, acts: serde_json::Value, extra: serde_json::Value| {
        compile(
            &args(acts, extra),
            (1920, 1080),
            DEFAULT_PROFILE,
            Some((5, 5)),
            Keys::Vnc,
            Duration::from_millis(ms),
        )
        .unwrap()
    };
    let ms = Duration::from_millis;
    let mut acts = vec![json!({"type": "key", "keys": "Tab"}); 32];
    acts[1] = json!({"type": "wait", "ms": 2500});
    let p = cap(4000, json!(acts), json!({}));
    assert_eq!(p.ops.iter().filter(|o| **o == pause).count(), 29);
    assert_eq!(
        (p.room, p.settle.timeout, p.seen),
        (ms(1500), ms(1500), ms(750))
    );
    let tabs = json!([{"type": "key", "keys": "Tab"}, {"type": "key", "keys": "Tab"}]);
    let p = cap(4000, tabs.clone(), json!({}));
    assert_eq!(
        (p.room, p.settle.timeout, p.seen),
        (ms(4000), ms(2000), ms(2000))
    );
    let p = cap(25_000, tabs.clone(), json!({}));
    assert_eq!(
        (p.room, p.settle.timeout, p.seen),
        (ms(25_000), ms(2000), ms(23_000))
    );
    let p = cap(
        25_000,
        tabs.clone(),
        json!({"settle": {"timeout_ms": 25_000}}),
    );
    assert_eq!(
        (p.room, p.settle.timeout, p.seen),
        (ms(25_000), ms(25_000), ms(12_500))
    );
    let p = cap(1000, tabs, json!({}));
    assert_eq!(
        (p.room, p.settle.timeout, p.seen),
        (ms(1000), ms(1000), ms(500))
    );
    // An act with no wait after a key has none to share.
    let p = cap(4000, json!([{"type": "key", "keys": "Tab"}]), json!({}));
    assert_eq!((p.settle.timeout, p.seen), (ms(2000), ms(0)));

    // Text, by code point; \n, \r\n and a lone \r are Return; \t is Tab.
    let syms: Vec<u32> = text_keysyms("Hi é😀\n\r\n\r\tx")
        .unwrap()
        .into_iter()
        .map(|(_, k)| k)
        .collect();
    assert_eq!(
        syms,
        [
            0x48,
            0x69,
            0x20,
            0xe9,
            0x0101_f600,
            0xff0d,
            0xff0d,
            0xff0d,
            0xff09,
            0x78
        ]
    );
    let p = plan(json!([{"type": "type", "text": "Hi"}]), json!({})).unwrap();
    assert_eq!(
        p.ops,
        [
            Op::Key(0x48, true),
            Op::Key(0x48, false),
            Op::Key(0x69, true),
            Op::Key(0x69, false)
        ]
    );
    assert_eq!(p.method, Some(Method::Keysym));
    assert_eq!(p.class, Class::Keyboard);

    // RDP: Shift_L around a shifted US character, unless the act holds a modifier.
    let rdp = |actions| {
        compile(
            &args(actions, json!({})),
            (1024, 768),
            DEFAULT_PROFILE,
            Some((5, 5)),
            Keys::Rdp,
            CAP,
        )
        .unwrap()
    };
    let p = rdp(json!([{"type": "type", "text": "aA:"}]));
    assert_eq!(
        p.ops,
        [
            Op::Key(0x61, true),
            Op::Key(0x61, false),
            Op::Key(0xffe1, true),
            Op::Key(0x41, true),
            Op::Key(0x41, false),
            Op::Key(0xffe1, false),
            Op::Key(0xffe1, true),
            Op::Key(0x3a, true),
            Op::Key(0x3a, false),
            Op::Key(0xffe1, false),
        ]
    );
    assert_eq!(p.method, Some(Method::Scancode));
    let p = rdp(json!([{"type": "key_down", "key": "ctrl"}, {"type": "type", "text": "A"}]));
    assert_eq!(
        p.ops,
        [
            Op::Key(0xffe3, true),
            Op::Key(0x41, true),
            Op::Key(0x41, false)
        ]
    );
    // Windows: each character as itself, so that none depends on the session's layout, except
    // under a held modifier, which makes it a chord; Return and Tab are keys.
    let windows = |actions| {
        compile(
            &args(actions, json!({})),
            (1024, 768),
            DEFAULT_PROFILE,
            Some((5, 5)),
            Keys::Windows,
            CAP,
        )
        .unwrap()
    };
    let p = windows(json!([{"type": "type", "text": "zA:é\n"}]));
    let typed: Vec<u32> = p
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Key(k, true) => Some(*k),
            _ => None,
        })
        .collect();
    assert_eq!(
        typed,
        [0x0100_007a, 0x0100_0041, 0x0100_003a, 0x0100_00e9, 0xff0d]
    );
    assert_eq!(p.method, Some(Method::Mixed));
    let p = windows(json!([{"type": "type", "text": "zebra"}]));
    assert_eq!(p.method, Some(Method::Unicode));
    let p = windows(json!([{"type": "key_down", "key": "ctrl"}, {"type": "type", "text": "z"}]));
    assert_eq!(p.ops[1], Op::Key(0x7a, true));
    assert_eq!(p.method, Some(Method::Scancode));
    // A triple click selects nothing in Windows' own fields: one that text would replace is
    // refused, and says what selects; elsewhere, and with what selects between, it goes.
    let click = json!({"type": "click", "x": 9, "y": 9, "count": 3});
    let after = |keys: Keys, next: serde_json::Value| {
        compile(
            &args(json!([click, next]), json!({"space": "screen"})),
            (1024, 768),
            DEFAULT_PROFILE,
            None,
            keys,
            CAP,
        )
    };
    let text = json!({"type": "type", "text": "x"});
    for next in [text.clone(), json!({"type": "key", "keys": "Delete"})] {
        let refused = after(Keys::Windows, next).unwrap_err();
        assert!(format!("{refused:?}").contains("press ctrl+a"));
    }
    assert!(after(Keys::Rdp, text.clone()).is_ok());
    assert!(after(Keys::Vnc, text).is_ok());
    assert!(after(Keys::Windows, json!({"type": "key", "keys": "ctrl+a"})).is_ok());
    // A released modifier no longer counts.
    let p = rdp(
        json!([{"type": "key_down", "key": "alt"}, {"type": "key_up", "key": "alt"},
        {"type": "type", "text": "A"}]),
    );
    assert_eq!(p.ops[2], Op::Key(0xffe1, true));
    // method_used's four values.
    assert_eq!(
        rdp(json!([{"type": "type", "text": "x\n\t"}])).method,
        Some(Method::Scancode)
    );
    assert_eq!(
        rdp(json!([{"type": "type", "text": "é😀"}])).method,
        Some(Method::Unicode)
    );
    assert_eq!(
        rdp(json!([{"type": "type", "text": "é"}, {"type": "type", "text": "e"}])).method,
        Some(Method::Mixed)
    );
    assert_eq!(rdp(json!([{"type": "key", "keys": "a"}])).method, None);
    let p = rdp(json!([{"type": "type", "text": "é"}]));
    assert_eq!(p.ops, [Op::Key(0xe9, true), Op::Key(0xe9, false)]);
    assert_eq!(Method::Keysym.name(), "keysym");
    assert_eq!(Method::Mixed.name(), "mixed");
}

/// An RDP session types by the US layout's keys until its server shows that it is Windows, by its
/// logon's notification.
#[tokio::test]
async fn desktop_act_types_characters_on_windows_alone() {
    let d = played(true);
    let method = || {
        let act = args(json!([{"type": "type", "text": "zebra"}]), json!({}));
        d.desk.compile(&act, CAP).unwrap().method
    };
    assert_eq!(method(), Some(Method::Scancode));
    d.desk.screen.logon(true, Instant::now());
    assert_eq!(method(), Some(Method::Unicode));
}

#[tokio::test]
async fn desktop_act_releases_what_it_holds() {
    let d = played(false);
    // At the act's end, in reverse order of the presses.
    let p = plan(
        json!([{"type": "key_down", "key": "shift"}, {"type": "down", "x": 10, "y": 10},
            {"type": "key_down", "key": "ctrl"}, {"type": "move", "x": 20, "y": 20}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    let acted = d.desk.act(p, Return::None).await.unwrap();
    assert_eq!((acted.actions, acted.method, acted.seen), (4, None, None));
    assert_eq!(
        d.take(),
        [
            Got::K(0xffe1, true),
            Got::P(10, 10, 0, None),
            Got::P(10, 10, 1, None),
            Got::K(0xffe3, true),
            Got::P(20, 20, 1, None),
            Got::K(0xffe3, false),
            Got::P(20, 20, 0, None),
            Got::K(0xffe1, false),
        ]
    );
    assert_eq!(d.desk.pointer(), Some((20, 20)));
    // What an act released itself isn't released again; nothing is held between acts. Checked
    // against the session, the act starts with a move to where its pointer is.
    let p = d
        .desk
        .compile(
            &args(
                json!([{"type": "down", "button": "right"}, {"type": "up", "button": "right"},
                    {"type": "key_down", "key": "a"}, {"type": "key_up", "key": "a"}]),
                json!({}),
            ),
            CAP,
        )
        .unwrap();
    d.desk.act(p, Return::None).await.unwrap();
    assert_eq!(
        d.take(),
        [
            Got::P(20, 20, 0, None),
            Got::P(20, 20, 4, None),
            Got::P(20, 20, 0, None),
            Got::K(0x61, true),
            Got::K(0x61, false),
        ]
    );

    // A call dropped mid-wait runs nothing more, and releases what it held.
    let p = plan(
        json!([{"type": "key_down", "key": "alt"}, {"type": "down", "x": 30, "y": 30},
            {"type": "wait", "ms": 5000}, {"type": "move", "x": 40, "y": 40}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    let desk = d.desk.clone();
    let call = tokio::spawn(async move { desk.act(p, Return::Screenshot).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    call.abort();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        d.take(),
        [
            Got::K(0xffe9, true),
            Got::P(30, 30, 0, None),
            Got::P(30, 30, 1, None),
            Got::P(30, 30, 0, None),
            Got::K(0xffe9, false),
        ]
    );
    // The next act runs: the turn was given back.
    let p = plan(
        json!([{"type": "move", "x": 1, "y": 1}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(2), d.desk.act(p, Return::None))
        .await
        .unwrap()
        .unwrap();
    d.take();

    // The session ending (a kill) stops an act and releases; its call fails with the kill's
    // refusal, and so do later ones.
    let p = plan(
        json!([{"type": "key_down", "key": "shift"}, {"type": "wait", "ms": 5000},
            {"type": "key", "keys": "x"}]),
        json!({}),
    )
    .unwrap();
    let desk = d.desk.clone();
    let call = tokio::spawn(async move { desk.act(p, Return::None).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    d.desk
        .end(Some(ApiError::new(Code::AgentKilled, "killed")))
        .await;
    let e = call.await.unwrap().unwrap_err();
    assert_eq!(e.code, Code::AgentKilled);
    assert_eq!(d.take(), [Got::K(0xffe1, true), Got::K(0xffe1, false)]);
    let e = d
        .desk
        .observe(&ObserveArgs::default(), CAP)
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::AgentKilled);
}

/// Plays `Done`s that change tile 0 at each of `at` (ms after now).
fn changes(d: &Played, at: &[u64]) -> tokio::task::JoinHandle<()> {
    let t0 = Instant::now();
    let (feed, at) = (d.feed.clone(), at.to_vec());
    tokio::spawn(async move {
        for ms in at {
            tokio::time::sleep_until(t0 + Duration::from_millis(ms)).await;
            feed.done(&[0]);
        }
    })
}

#[tokio::test(start_paused = true)]
async fn desktop_act_waits_for_the_focus_a_key_moves() {
    // After Ctrl+L, the act's next key goes once the
    // screen shows a change and then holds still for KEY_SEEN_QUIET, at most KEY_SEEN_MS after
    // the chord.
    let d = played(false);
    // The first picture, every tile, is over a second old.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let act = || {
        plan(
            json!([{"type": "key", "keys": "ctrl+l"}, {"type": "type", "text": "a"}]),
            json!({}),
        )
        .unwrap()
    };
    // When `a` went, in ms after the act began.
    let typed = |d: &Played, t0: Instant| {
        let log = d.log.lock().unwrap();
        let at = log
            .iter()
            .find(|(g, _)| *g == Got::K(0x61, true))
            .expect("a was typed")
            .1;
        at.duration_since(t0).as_millis()
    };
    let t0 = Instant::now();
    let shown = changes(&d, &[300]);
    d.desk.act(act(), Return::None).await.unwrap();
    shown.await.unwrap();
    assert_eq!(typed(&d, t0), 300 + KEY_SEEN_QUIET.as_millis());
    d.take();
    // Nothing shown: at most KEY_SEEN_MS.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let t0 = Instant::now();
    d.desk.act(act(), Return::None).await.unwrap();
    assert_eq!(typed(&d, t0), u128::from(KEY_SEEN_MS));
    d.take();
    // A tile that changed in the last second (a caret's blink) shows nothing: tile 5 blinks 500
    // ms before the act and 100 ms into it; tile 0's change at 400 ms is the key's.
    tokio::time::sleep(Duration::from_millis(600)).await;
    d.done(&[5]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let t0 = Instant::now();
    let blink = {
        let feed = d.feed.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            feed.done(&[5]);
            tokio::time::sleep(Duration::from_millis(300)).await;
            feed.done(&[0]);
        })
    };
    d.desk.act(act(), Return::None).await.unwrap();
    blink.await.unwrap();
    assert_eq!(typed(&d, t0), 400 + KEY_SEEN_QUIET.as_millis());
    d.take();
    // Something already moving across the screen (Chromium's download icon flying to its
    // toolbar) changes a tile it didn't change before every 20 ms, to
    // 500 ms into the act: none of its frames is the key's effect. The key's shows at 300 ms; the
    // next key goes once the screen holds still after both, not at the first frame, 20 ms in.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let t0 = Instant::now();
    let moving = {
        let feed = d.feed.clone();
        tokio::spawn(async move {
            for (k, tile) in (10..35).enumerate() {
                tokio::time::sleep_until(t0 + Duration::from_millis(20 * (k as u64 + 1))).await;
                feed.done(&[tile]);
            }
        })
    };
    let shown = changes(&d, &[300]);
    d.desk.act(act(), Return::None).await.unwrap();
    moving.await.unwrap();
    shown.await.unwrap();
    assert_eq!(typed(&d, t0), 500 + KEY_SEEN_QUIET.as_millis());
}

#[tokio::test(start_paused = true)]
async fn desktop_act_s_waits_after_keys_leave_the_settle_its_time() {
    // The waits after keys take from a pool what they really wait, and the settle gets what they
    // leave of the room: an act's screenshot always comes after a settle of its own, and the act
    // within its cap. Under a cap of 4 s with a settle of 3 s, two Ctrl+Ws (Op::Seen after each)
    // share a pool of 2 s. Each step changes a tile of its own; from `busy`, the screen changes
    // every 100 ms and never goes quiet, so the settle runs to its timeout.
    let d = played(false);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let act = || {
        compile(
            &args(
                json!([{"type": "key", "keys": "ctrl+w"}, {"type": "key", "keys": "ctrl+w"},
                {"type": "type", "text": "a"}]),
                json!({"settle": {"timeout_ms": 3000}}),
            ),
            (1920, 1080),
            DEFAULT_PROFILE,
            Some((5, 5)),
            Keys::Vnc,
            Duration::from_millis(4000),
        )
        .unwrap()
    };
    let feed = |shown: &[u64], busy: u64| {
        let t0 = Instant::now();
        let (feed, shown) = (d.feed.clone(), shown.to_vec());
        tokio::spawn(async move {
            for (tile, ms) in shown
                .into_iter()
                .chain((busy..6000).step_by(100))
                .enumerate()
            {
                tokio::time::sleep_until(t0 + Duration::from_millis(ms)).await;
                feed.done(&[tile + 1]);
            }
        })
    };
    // Each Ctrl+W shows 100 ms after it, and the screen then holds still for KEY_SEEN_QUIET: the
    // waits take 400 ms, and the settle its whole 3 s.
    let t0 = Instant::now();
    let f = feed(&[100, 300], 500);
    let acted = d.desk.act(act(), Return::Screenshot).await.unwrap();
    let settle = acted.seen.unwrap().settle.unwrap();
    assert_eq!((settle.settled, settle.waited_ms), (false, 3000));
    assert_eq!(t0.elapsed(), Duration::from_millis(3400));
    f.abort();
    d.take();
    // Neither shows: they wait 1 s each, the pool, and the settle gets the 2 s they left.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let t0 = Instant::now();
    let f = feed(&[], 2000);
    let acted = d.desk.act(act(), Return::Screenshot).await.unwrap();
    let settle = acted.seen.unwrap().settle.unwrap();
    assert_eq!((settle.settled, settle.waited_ms), (false, 2000));
    assert_eq!(t0.elapsed(), Duration::from_millis(4000));
    f.abort();
    d.take();
    // Five that never show, as many as the cap holds: the pool ends their waits at 2 s in all,
    // the last ones' at once, and the settle still gets its 2 s.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let mut acts = vec![json!({"type": "key", "keys": "alt+Tab"}); 5];
    acts.push(json!({"type": "type", "text": "a"}));
    let p = compile(
        &args(json!(acts), json!({"settle": {"timeout_ms": 3000}})),
        (1920, 1080),
        DEFAULT_PROFILE,
        Some((5, 5)),
        Keys::Vnc,
        Duration::from_millis(4000),
    )
    .unwrap();
    let t0 = Instant::now();
    let f = feed(&[], 2000);
    let acted = d.desk.act(p, Return::Screenshot).await.unwrap();
    let settle = acted.seen.unwrap().settle.unwrap();
    assert_eq!((settle.settled, settle.waited_ms), (false, 2000));
    assert_eq!(t0.elapsed(), Duration::from_millis(4000));
    f.abort();
}

#[tokio::test(start_paused = true)]
async fn desktop_return_waits_for_a_quiet_display() {
    // An act's screenshot waits for the default settle, a change and then 300 ms
    // without one, from its last input; no fixed 150 ms of quiet.
    let d = played(false);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let p = plan(json!([{"type": "click", "x": 1, "y": 1}]), json!({})).unwrap();
    // Changes at 100 ms and 250 ms after the act: its screen at 550 ms.
    let feed = changes(&d, &[100, 250]);
    let acted = d.desk.act(p, Return::Screenshot).await.unwrap();
    feed.await.unwrap();
    let log = d.log.lock().unwrap().clone();
    let (last_input, observed) = (log[log.len() - 2].1, log[log.len() - 1].1);
    assert!(matches!(
        log[log.len() - 1].0,
        Got::Observe(None, None, None)
    ));
    assert_eq!(observed - last_input, Duration::from_millis(550));
    let seen = acted.seen.unwrap();
    assert_eq!(
        seen.image.as_ref().map(|i| (i.width, i.height)),
        Some((1365, 768))
    );
    assert_eq!(seen.cursor, Some((1, 1)));
    let settle = seen.settle.unwrap();
    assert_eq!(
        (
            settle.until,
            settle.settled,
            settle.changed,
            settle.waited_ms
        ),
        (Until::ChangeThenQuiet, true, true, 550)
    );
    assert_eq!(seen.json(false)["settle"]["until"], "change_then_quiet");

    // No change at all: the timeout, 2 s, unsettled; the quiet wait answered at 150 ms.
    d.take();
    let p = plan(json!([{"type": "click", "x": 1, "y": 1}]), json!({})).unwrap();
    let acted = d.desk.act(p, Return::Screenshot).await.unwrap();
    let settle = acted.seen.unwrap().settle.unwrap();
    assert_eq!(
        (settle.settled, settle.changed, settle.waited_ms),
        (false, false, 2000)
    );

    // A change every 100 ms for 3 s: past the quiet wait's 1 s cap, the settle times out at 2 s.
    let p = plan(json!([{"type": "click", "x": 1, "y": 1}]), json!({})).unwrap();
    let feed = changes(&d, &(1..=30).map(|n| n * 100).collect::<Vec<_>>());
    let acted = d.desk.act(p, Return::Screenshot).await.unwrap();
    let settle = acted.seen.unwrap().settle.unwrap();
    assert_eq!(
        (settle.settled, settle.changed, settle.waited_ms),
        (false, true, 2000)
    );
    feed.await.unwrap();

    // `return: none` takes no screen and doesn't wait.
    let t0 = Instant::now();
    let p = plan(json!([{"type": "click", "x": 1, "y": 1}]), json!({})).unwrap();
    assert!(d.desk.act(p, Return::None).await.unwrap().seen.is_none());
    assert_eq!(t0.elapsed(), Duration::ZERO);
}

#[tokio::test]
async fn desktop_observe_maps_regions_and_reports_the_pointer() {
    let d = played(false);
    // The open's observation: the whole screen, no cursor yet.
    let seen = d.desk.observe(&ObserveArgs::default(), CAP).await.unwrap();
    assert_eq!(
        (seen.frame, seen.screen, seen.cursor, seen.region),
        (1, (1920, 1080), None, None)
    );
    let j = seen.json(false);
    assert_eq!(j["image"]["width"], 1365);
    assert_eq!(j["image"]["mime_type"], "image/png");
    assert!(j["image"].get("data").is_none());
    assert!(seen.json(true)["image"]["data"].is_string());
    assert!(!format!("{seen:?}").contains("[137"), "{seen:?}");
    // A PNG over max_bytes comes as a JPEG: REST's body names its type.
    let small = ObserveArgs {
        max_bytes: MIN_BYTES as u32,
        ..ObserveArgs::default()
    };
    let jpeg = d.desk.observe(&small, CAP).await.unwrap();
    let j = jpeg.json(true);
    assert_eq!(j["image"]["mime_type"], "image/jpeg");
    assert_eq!(j["image"]["data"], "/9j/4A==");
    assert_eq!(j["omitted"], Value::Null);
    assert_eq!(jpeg.base().mime_type, Some("image/jpeg"));
    assert_eq!(seen.base().mime_type, Some("image/png"));
    // A region in norm1000, with the pointer drawn.
    let p = plan(
        json!([{"type": "move", "x": 400, "y": 300}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    d.desk.act(p, Return::None).await.unwrap();
    d.take();
    let args = observe_request(
        &serde_json::to_vec(
            &json!({"region": {"x": 0, "y": 0, "width": 500, "height": 500},
            "space": "norm1000", "draw_cursor": true, "if_changed_since": 7}),
        )
        .unwrap(),
    )
    .unwrap();
    let seen = d.desk.observe(&args, CAP).await.unwrap();
    let whole = Rect {
        x: 0,
        y: 0,
        width: 960,
        height: 540,
    };
    assert_eq!(
        d.take(),
        [Got::Observe(Some(whole), Some((400, 300)), Some(7))]
    );
    assert_eq!(seen.region, Some(whole));
    assert_eq!(seen.cursor, Some((284, 213)));
    // Unchanged.
    let args = observe_request(br#"{"if_changed_since": 1}"#).unwrap();
    let seen = d.desk.observe(&args, CAP).await.unwrap();
    assert_eq!(
        (seen.image.is_none(), seen.omitted),
        (true, Some(Omitted::Unchanged))
    );
    assert_eq!(seen.json(false)["omitted"], "unchanged");
    // The shape.
    for bad in [
        r#"{"max_bytes": 16383}"#,
        r#"{"max_bytes": 3145729}"#,
        r#"{"region": {"x": 0, "y": 0, "width": 0, "height": 1}}"#,
        r#"{"region": {"x": 8192, "y": 0, "width": 1, "height": 1}}"#,
        r#"{"region": {"x": 0, "y": 0, "width": 1}}"#,
        r#"{"if_changed_since": 9007199254740992}"#,
        r#"{"space": "world"}"#,
        r#"{"draw_cursor": 1}"#,
        r#"{"other": 1}"#,
    ] {
        assert_eq!(
            observe_request(bad.as_bytes()).unwrap_err().code,
            Code::InvalidRequest,
            "{bad}"
        );
    }
    assert_eq!(observe_request(b"").unwrap(), ObserveArgs::default());
    assert_eq!(observe_request(b"{}").unwrap(), ObserveArgs::default());
}

#[tokio::test]
async fn desktop_acts_run_one_at_a_time_across_lanes() {
    use crate::mcp::once::{Begin, Key, Memory};
    let d = played(false);
    let memory = Arc::new(Memory::default());
    let lane = |name: &'static str, x: u16| {
        let (desk, memory) = (d.desk.clone(), memory.clone());
        tokio::spawn(async move {
            let mut key = Key::new("act", &serde_json::Map::new());
            key.run_id = Some(format!("R/{name}"));
            key.args[0] = x as u8;
            let Begin::Run(mut flight) = memory.begin(key).await else {
                panic!("a replay");
            };
            let step = flight.act().await;
            let p = compile(
                &args(
                    json!([{"type": "move", "x": x, "y": 1}, {"type": "wait", "ms": 300},
                        {"type": "move", "x": x + 1, "y": 1}]),
                    json!({"space": "screen"}),
                ),
                (1920, 1080),
                DEFAULT_PROFILE,
                None,
                Keys::Vnc,
                CAP,
            )
            .unwrap();
            desk.act(p, Return::None).await.unwrap();
            step
        })
    };
    let t0 = Instant::now();
    let (a, b) = (lane("a", 100), lane("b", 200));
    // An observe answers during the acts' waits.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let o0 = Instant::now();
    d.desk.observe(&ObserveArgs::default(), CAP).await.unwrap();
    assert!(
        o0.elapsed() < Duration::from_millis(100),
        "{:?}",
        o0.elapsed()
    );
    let (sa, sb) = (a.await.unwrap(), b.await.unwrap());
    assert!(
        t0.elapsed() >= Duration::from_millis(600),
        "{:?}",
        t0.elapsed()
    );
    // Each lane counts its own S.
    assert_eq!((sa.as_str(), sb.as_str()), ("0.0.1", "0.0.1"));
    // The moves didn't interleave: one act's two, then the other's.
    let xs: Vec<u16> = d
        .got()
        .into_iter()
        .filter_map(|g| match g {
            Got::P(x, ..) => Some(x),
            _ => None,
        })
        .collect();
    assert!(
        xs == [100, 101, 200, 201] || xs == [200, 201, 100, 101],
        "{xs:?}"
    );
}

#[test]
fn an_act_starts_where_its_first_pointer_action_acts_before_any_key() {
    // The window at `start` is the act's, so a click is
    // in the window it clicks in, not the one the pointer was over.
    let start =
        |actions: serde_json::Value| plan(actions, json!({"space": "screen"})).unwrap().start;
    assert_eq!(
        start(json!([{"type": "click", "x": 700, "y": 450}])),
        Some((700, 450))
    );
    assert_eq!(
        start(
            json!([{"type": "wait", "ms": 10}, {"type": "move", "x": 1, "y": 2}, {"type": "click", "x": 700, "y": 450}])
        ),
        Some((1, 2))
    );
    // At the pointer: where it is as the act is checked.
    assert_eq!(start(json!([{"type": "scroll", "dy": 1}])), Some((5, 5)));
    let path = json!([{"x": 10, "y": 20}, {"x": 30, "y": 40}]);
    assert_eq!(
        start(json!([{"type": "drag", "path": path}])),
        Some((10, 20))
    );
    // Keys first: they act in the window with the focus, and so does the act.
    assert_eq!(start(json!([{"type": "key", "keys": "ctrl+Return"}])), None);
    assert_eq!(
        start(json!([{"type": "type", "text": "x"}, {"type": "click", "x": 700, "y": 450}])),
        None
    );
    assert_eq!(start(json!([{"type": "wait", "ms": 10}])), None);
}

#[test]
fn an_act_is_decided_again_where_its_window_may_have_changed() {
    // After a click, a key, a button or a typed Return
    // (once its waits are over), and before a pointer action at a point of its own, the rest of
    // the act is decided again in the window it is in then.
    let at = |actions: serde_json::Value| {
        let p = plan(actions, json!({"space": "screen"})).unwrap();
        p.points.iter().map(|&(_, i)| i).collect::<Vec<_>>()
    };
    let p = plan(
        json!([{"type": "click", "x": 100, "y": 100}, {"type": "wait", "ms": 1000},
            {"type": "key", "keys": "ctrl+Return"}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    // Before the key's first op, after the wait.
    assert_eq!(p.points, [(4, 2)]);
    assert_eq!(p.ops[4], Op::Key(0xffe3, true));
    assert_eq!(
        Plan::rest_of(&p.steps, &p.targets, 2),
        Rest {
            class: Class::Keyboard,
            summary: "key ctrl+Return".into(),
            targets: vec![],
            start: None,
        }
    );
    // The whole act from its first action is the act as decided.
    let all = Plan::rest_of(&p.steps, &p.targets, 0);
    assert_eq!(
        (all.class, all.summary, all.start),
        (p.class, p.summary.clone(), p.start)
    );
    assert_eq!(all.targets, p.targets);
    // A move, then a click at a point of its own: it may be in another window.
    let p = plan(
        json!([{"type": "move", "x": 1, "y": 2}, {"type": "click", "x": 700, "y": 450}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    assert_eq!(p.points, [(1, 1)]);
    assert_eq!(
        Plan::rest_of(&p.steps, &p.targets, 1),
        Rest {
            class: Class::Pointer,
            summary: "click 700,450 left x1".into(),
            targets: vec![(700, 450)],
            start: Some((700, 450)),
        }
    );
    // Ctrl+L, an address and Return: after the key; the text moves nothing, and Return ends it.
    assert_eq!(
        at(
            json!([{"type": "key", "keys": "ctrl+l"}, {"type": "type", "text": "https://x"},
            {"type": "key", "keys": "Return"}])
        ),
        [1]
    );
    // A typed newline is a Return.
    assert_eq!(
        at(json!([{"type": "type", "text": "a\n"}, {"type": "key", "keys": "x"}])),
        [1]
    );
    assert_eq!(
        at(json!([{"type": "type", "text": "a"}, {"type": "key", "keys": "x"}])),
        Vec::<usize>::new()
    );
    // Not before a wait, nor after a scroll or a move at the pointer; after a wait, though, even
    // one the act starts with: the page an earlier act's click opened may have loaded meanwhile.
    assert_eq!(
        at(json!([{"type": "wait", "ms": 1000}, {"type": "key", "keys": "ctrl+Return"}])),
        [1]
    );
    assert_eq!(
        at(
            json!([{"type": "scroll", "dy": 1}, {"type": "wait", "ms": 1}, {"type": "scroll", "dy": 1}])
        ),
        [2]
    );
    assert_eq!(
        at(
            json!([{"type": "click", "x": 1, "y": 1}, {"type": "wait", "ms": 1},
            {"type": "wait", "ms": 1}, {"type": "type", "text": "a"}])
        ),
        [3]
    );
    assert_eq!(
        at(
            json!([{"type": "scroll", "dy": 1}, {"type": "scroll", "dy": 1},
            {"type": "click"}])
        ),
        Vec::<usize>::new()
    );
    // A drag acts at points of its own; a click at the pointer after a key is in the window then.
    assert_eq!(
        at(json!([{"type": "scroll", "dy": 1},
            {"type": "drag", "path": [{"x": 1, "y": 1}, {"x": 9, "y": 9}]}])),
        [1]
    );
    let p = plan(
        json!([{"type": "key", "keys": "Tab"}, {"type": "click"}, {"type": "type", "text": "a"}]),
        json!({"space": "screen"}),
    )
    .unwrap();
    assert_eq!(p.points.iter().map(|&(_, i)| i).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(
        Plan::rest_of(&p.steps, &p.targets, 1),
        Rest {
            class: Class::Keyboard,
            summary: "click 5,5 left x1; type \"a\"".into(),
            targets: vec![(5, 5)],
            start: Some((5, 5)),
        }
    );
    // One action: nothing to decide again.
    assert_eq!(
        at(json!([{"type": "click", "x": 1, "y": 1}])),
        Vec::<usize>::new()
    );
}

/// Says why not at its `stop` action, and records each action it was asked about.
struct Halts {
    stop: usize,
    asked: Arc<std::sync::Mutex<Vec<usize>>>,
}

impl Redecide for Halts {
    fn rest(
        &mut self,
        from: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + '_>> {
        self.asked.lock().unwrap().push(from);
        let why = (from == self.stop).then(|| "the window changed".to_owned());
        Box::pin(async move { why })
    }
}

#[tokio::test]
async fn an_act_whose_rest_isn_t_to_go_on_stops_there_and_says_why() {
    let d = played(false);
    let actions = json!([{"type": "key_down", "key": "shift"}, {"type": "click", "x": 10, "y": 10},
        {"type": "wait", "ms": 1}, {"type": "key", "keys": "ctrl+Return"},
        {"type": "click", "x": 20, "y": 20}]);
    let p = plan(actions.clone(), json!({"space": "screen"})).unwrap();
    assert_eq!(
        p.points.iter().map(|&(_, i)| i).collect::<Vec<_>>(),
        [1, 3, 4]
    );
    let asked = Arc::default();
    let halts = Halts {
        stop: 3,
        asked: Arc::clone(&asked),
    };
    let acted = d
        .desk
        .act_with(
            p,
            Return::None,
            None,
            None,
            None,
            Some(Box::new(halts)),
            None,
            || {},
        )
        .await
        .unwrap();
    // Asked at each point up to the one that stopped it; the key and what follows never went,
    // and what it held is released.
    assert_eq!(*asked.lock().unwrap(), [1, 3]);
    assert_eq!(acted.actions, 3);
    assert_eq!(acted.stopped.as_deref(), Some("the window changed"));
    assert_eq!(acted.json(false)["stopped"], "the window changed");
    assert_eq!(
        d.take(),
        [
            Got::K(0xffe1, true),
            Got::P(10, 10, 0, None),
            Got::P(10, 10, 1, None),
            Got::P(10, 10, 0, None),
            Got::K(0xffe1, false),
        ]
    );
    // Allowed throughout, the act runs whole.
    let p = plan(actions, json!({"space": "screen"})).unwrap();
    let halts = Halts {
        stop: usize::MAX,
        asked: Arc::default(),
    };
    let acted = d
        .desk
        .act_with(
            p,
            Return::None,
            None,
            None,
            None,
            Some(Box::new(halts)),
            None,
            || {},
        )
        .await
        .unwrap();
    assert_eq!((acted.actions, acted.stopped), (5, None));
    assert!(d.take().contains(&Got::P(20, 20, 0, None)));
}

/// The tile of a 1920x1080 screen at a point.
fn tile_of(at: (u16, u16)) -> usize {
    TileSet::empty((1920, 1080)).tile_at(at).unwrap()
}

/// A screen of 1920x1080 as a look of it: every tile 0, but `tiles` as `hash`, their cells too.
fn page(tiles: impl IntoIterator<Item = usize>, hash: u64) -> Look {
    let mut hashes = vec![0; testing::tile_count()];
    for i in tiles {
        hashes[i] = hash;
    }
    let screen = (1920, 1080);
    Look {
        screen,
        cells: Cells(Arc::new(testing::cells_of_tiles(&hashes, screen))),
        tiles: Tiles(Arc::new(hashes)),
    }
}

/// A page none of the lane's screens showed, at the place to press: not a screen it saw, whatever
/// came between; nor one that differs from such a screen in a few tiles, or elsewhere, or only
/// where it moves.
#[test]
fn a_page_never_shown_is_one_that_differs_at_the_place_and_widely() {
    let size = (1920, 1080);
    let at = (100, 100);
    let here = tile_of(at);
    let looks = [page([], 0), page(0..200, 7)];
    let still = TileSet::empty(size);
    let is = |now: &Look| unseen(&looks, now, at, &still);
    // Seen, both of them.
    assert!(!is(&looks[0]));
    assert!(!is(&looks[1]));
    // A page of its own.
    assert!(is(&page(0..200, 8)));
    // A field typed in and its focus ring: some tiles, the place's among them.
    assert!(!is(&page(here..here + ANOTHER_PAGE - 1, 8)));
    assert!(is(&page(here..here + ANOTHER_PAGE, 8)));
    // Much of the page is another, but the place shows what it showed: around it, and in its own
    // tile a line above.
    assert!(!is(&page(here + 1..here + 200, 8)));
    let mut beside = page(0..200, 8);
    let place = |at: (u16, u16)| usize::from(at.1 / 8) * 240 + usize::from(at.0 / 8);
    // A shade lighter is no other look: its text is smoothed another way.
    let (looked, mut cells) = (&looks[1].cells.0, beside.cells.0.to_vec());
    let mut shaded = |by: u8| {
        for (x, y) in (94..106).flat_map(|y| (88..112).map(move |x| (x, y))) {
            cells[place((x, y))] = looked[place((x, y))] + u16::from(by);
        }
        beside.cells = Cells(Arc::new(cells.clone()));
        is(&beside)
    };
    assert!(!shaded(0));
    assert!(!shaded(LOOKS_SAME));
    assert!(shaded(LOOKS_SAME + 1));
    // The place moves by itself: its tile is no sign.
    let mut moving = TileSet::empty(size);
    moving.add_rect(Rect {
        x: at.0,
        y: at.1,
        width: 1,
        height: 1,
    });
    assert!(!unseen(&looks, &page(0..200, 8), at, &moving));
    // At another size, a place is none it saw.
    let small = Look {
        screen: (1280, 800),
        tiles: Tiles(Arc::new(vec![0; 260])),
        cells: Cells(Arc::new(vec![0; 16_000])),
    };
    assert!(unseen(&looks, &small, at, &TileSet::empty((1280, 800))));
}

#[tokio::test(start_paused = true)]
async fn an_act_stops_before_it_presses_on_a_page_its_agent_never_saw() {
    let d = played(false);
    let seen = d.desk.observe(&ObserveArgs::default(), CAP).await.unwrap();
    let form = seen.look().unwrap();
    let list = page(0..200, 7);
    let run = async |page: &Look, looks: &[Look]| {
        *d.feed.hashes.lock().unwrap() = page.tiles.0.to_vec();
        d.take();
        let p = plan(
            json!([{"type": "click", "x": 10, "y": 10}, {"type": "wait", "ms": 1},
                {"type": "click", "x": 100, "y": 100, "count": 2}, {"type": "type", "text": "20"}]),
            json!({"space": "screen"}),
        )
        .unwrap();
        let (base, blinks) = (
            Base {
                armed: false,
                ..seen.base()
            },
            Blinks::new(),
        );
        let sight = Sight {
            base: &base,
            blinks: &blinks,
            looks,
        };
        let acted = d
            .desk
            .act_with(p, Return::None, Some(sight), None, None, None, None, || {})
            .await
            .unwrap();
        let inputs: Vec<Got> = d.take();
        (acted, inputs.contains(&Got::P(100, 100, 1, None)))
    };
    let looks = [form.clone(), list.clone()];
    // Back on the list, which it saw: the act goes on.
    let (acted, pressed) = run(&list, &looks).await;
    assert_eq!((acted.actions, acted.stopped, pressed), (4, None, true));
    // On a page it never saw: neither the second click nor what follows it goes, and the act
    // says where it stopped.
    let (acted, pressed) = run(&page(0..200, 8), &looks).await;
    assert_eq!((acted.actions, pressed), (2, false));
    assert_eq!(acted.stopped.as_deref(), Some(UNSEEN));
    // Without a look to go by (REST's), it runs as it is.
    let (acted, pressed) = run(&page(0..200, 8), &[]).await;
    assert_eq!((acted.actions, acted.stopped, pressed), (4, None, true));
}

/// A character VNC may have no key for is let go once, ahead of the typing, so that the server
/// makes its key before the press.
#[test]
fn a_character_with_no_key_is_named_before_it_is_typed() {
    let p = plan(json!([{"type": "type", "text": "2×2×é"}]), json!({})).unwrap();
    let tap = |sym| [Op::Key(sym, true), Op::Key(sym, false)];
    let mut want = vec![
        Op::Key(0xd7, false),
        Op::Key(0xe9, false),
        Op::Wait(NEW_KEY_MS),
    ];
    for sym in [0x32, 0xd7, 0x32, 0xd7, 0xe9] {
        want.extend(tap(sym));
    }
    assert_eq!(p.ops, want);
    // Every key of the US layout is there, and RDP takes any character.
    let p = plan(json!([{"type": "type", "text": "a~\n\t"}]), json!({})).unwrap();
    assert!(!p.ops.contains(&Op::Wait(NEW_KEY_MS)));
    let act = args(json!([{"type": "type", "text": "×"}]), json!({}));
    let screen = (1920, 1080);
    let p = compile(&act, screen, DEFAULT_PROFILE, None, Keys::Rdp, CAP).unwrap();
    assert_eq!(p.ops, tap(0xd7));
}

/// A typed field's blank ends when the screen's size changes,
/// when what is around it is nowhere, and with nothing around it to tell, when more than half the
/// tiles around it change, or when every tile of the field and one around it change; never for
/// what shows in the field alone. While what is around it is found, the field is there, moved
/// with it, whatever changed in it or beside it.
#[test]
fn a_field_is_gone_when_what_is_around_it_changes() {
    let screen = (1920, 1080);
    let field = Rect {
        x: 70,
        y: 70,
        width: 100,
        height: 10,
    };
    let (cols, rows) = salsa_ipc::frame::grid(screen.0, screen.1);
    let hashes = vec![7u64; cols * rows];
    let mut own_set = crate::settle::TileSet::empty(screen);
    own_set.add_rect(field);
    let own: Vec<usize> = (0..hashes.len()).filter(|&i| own_set.contains(i)).collect();
    assert_eq!(own.len(), 2);
    let around = ring(field, screen);
    assert_eq!(around.len(), 10);
    let mut blank = Blank {
        typing: 1,
        field,
        screen,
        own: own.iter().map(|&i| (i, 7)).collect(),
        ring: around.iter().map(|&i| (i, 7)).collect(),
        around: None,
        pinned: true,
        moved: (0, 0),
        inks: Vec::new(),
    };
    let with = |changed: &[usize]| {
        let mut h = hashes.clone();
        for &i in changed {
            h[i] += 1;
        }
        h
    };
    const HERE: Option<(i32, i32)> = Some((0, 0));
    assert_eq!(blank.place(screen, &hashes, None), HERE);
    assert_eq!(
        blank.place((1280, 720), &hashes, None),
        None,
        "another size"
    );
    // The field alone: its dots, the secret shown, more text.
    assert_eq!(blank.place(screen, &with(&own), None), HERE);
    assert_eq!(blank.place(screen, &with(&own[..1]), None), HERE);
    // Half the tiles around it: not yet; more than half: gone.
    assert_eq!(blank.place(screen, &with(&around[..5]), None), HERE);
    assert_eq!(blank.place(screen, &with(&around[..6]), None), None);
    // Every tile of the field and one around it (a terminal's lines scrolled it away): gone; part
    // of the field and one around it: not.
    let all = with(&[own.clone(), vec![around[0]]].concat());
    assert_eq!(blank.place(screen, &all, None), None);
    assert_eq!(blank.place(screen, &with(&[own[0], around[0]]), None), HERE);
    // What is around it: in place, the field is; one line up (a terminal scrolled), it is there,
    // the best-matched place first; nowhere (the page went, or the line scrolled off), it is
    // gone, whatever the tiles say (those below a terminal's last line never change).
    assert_eq!(blank.place(screen, &hashes, Some(&[(0, 0)])), HERE);
    assert_eq!(
        blank.place(screen, &hashes, Some(&[(0, -13), (0, 0)])),
        Some((0, -13))
    );
    assert_eq!(blank.place(screen, &hashes, Some(&[])), None);
    // Found where it was, nothing in it or beside it ends it (a browser form's
    // answer printed under its field, the focus ring gone; its follow-up: the password shown,
    // the text selected, which change every tile of the field).
    assert_eq!(blank.place(screen, &with(&around), Some(&[(0, 0)])), HERE);
    let both = with(&[own.clone(), around.clone()].concat());
    assert_eq!(blank.place(screen, &both, Some(&[(0, 0)])), HERE);
    assert_eq!(
        blank.place((1280, 720), &hashes, Some(&[(0, 0)])),
        None,
        "another size"
    );
    // Where it is now: moved, clipped to the screen; nowhere when off it.
    assert_eq!(blank.now(), Some(field));
    blank.moved = (0, -13);
    assert_eq!(blank.now(), Some(Rect { y: 57, ..field }));
    blank.moved = (1900 - 70, -75);
    assert_eq!(
        blank.now(),
        Some(Rect {
            x: 1900,
            y: 0,
            width: 20,
            height: 5,
        })
    );
    blank.moved = (0, -80);
    assert_eq!(blank.now(), None);
}

/// The open on Windows Server 2022 taking a disconnected session back (lab server2022): its
/// logon screen's frames, then its surface deleted between frames (salsa frame's blank `Done`
/// under the same frame), the logon's notification, 2.9 s of black, then the desktop. The open
/// settles on the desktop, 2 s after it, not on the black once it has been still for 2 s.
#[tokio::test(start_paused = true)]
async fn the_open_on_windows_waits_out_the_black_before_the_desktop() {
    let d = played(true);
    d.feed.screen.logon(false, Instant::now());
    d.desk.first_picture().await.unwrap();
    let t0 = Instant::now();
    let desk = d.desk.clone();
    let open = tokio::spawn(async move { desk.opening(CAP).await });
    for ms in [100, 150, 400] {
        tokio::time::sleep_until(t0 + Duration::from_millis(ms)).await;
        d.feed.done(&[3, 4]);
    }
    tokio::time::sleep_until(t0 + Duration::from_millis(500)).await;
    d.feed.recomposed_blank();
    tokio::time::sleep_until(t0 + Duration::from_millis(830)).await;
    d.feed.screen.logon(true, Instant::now());
    d.feed.composed.send_modify(|_| {});
    tokio::time::sleep_until(t0 + Duration::from_millis(3400)).await;
    assert!(!open.is_finished(), "settled on the black");
    d.feed.done(&(0..tile_count()).collect::<Vec<_>>());
    let settled = open.await.unwrap().unwrap().expect("the open's settle");
    assert!(settled.settled && settled.changed);
    assert_eq!(settled.waited_ms, 5400, "2 s after the desktop");
}

/// The agent's calls hold its rdp desktop's ack floor off. The open holds full rate from
/// the session's start to its first picture, and while its settle runs; an act from its turn to
/// the end of its settle, or to 1 s after its last input when it takes no screen; an observe while
/// it settles. An observe that doesn't settle holds nothing.
#[tokio::test(start_paused = true)]
async fn desktop_calls_hold_full_rate() {
    let d = played(true);
    let rate = d.feed.screen.full_rate.clone();
    assert_eq!(rate.holds(), 1, "the open, from the session's start");
    d.desk.first_picture().await.unwrap();
    assert_eq!(rate.holds(), 0, "until its first picture");
    // The open's settle holds it while it settles.
    let desk = d.desk.clone();
    let open = tokio::spawn(async move { desk.opening(CAP).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rate.holds(), 1, "while the open settles");
    assert!(open.await.unwrap().unwrap().is_some());
    assert_eq!(rate.holds(), 0);
    tokio::time::sleep(Duration::from_secs(5)).await;

    // An act that returns a screen: held from its turn while it settles.
    let p = plan(json!([{"type": "click", "x": 1, "y": 1}]), json!({})).unwrap();
    let feed = changes(&d, &[100, 250]);
    let desk = d.desk.clone();
    let act = tokio::spawn(async move { desk.act(p, Return::Screenshot).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rate.holds(), 1, "while it settles");
    act.await.unwrap().unwrap();
    feed.await.unwrap();
    assert_eq!(rate.holds(), 0, "let go with its screen");

    // An act that takes no screen: until 1 s after its last input.
    let p = plan(json!([{"type": "click", "x": 2, "y": 2}]), json!({})).unwrap();
    d.desk.act(p, Return::None).await.unwrap();
    let last = d.log.lock().unwrap().last().expect("its input").1;
    assert_eq!(rate.holds(), 1);
    tokio::time::sleep_until(last + Duration::from_millis(999)).await;
    assert_eq!(rate.holds(), 1);
    tokio::time::sleep_until(last + Duration::from_millis(1001)).await;
    assert_eq!(rate.holds(), 0);

    // An observe's settle; and an observe without one.
    let settling = ObserveArgs {
        settle: Some(SettleArgs::default()),
        ..ObserveArgs::default()
    };
    let desk = d.desk.clone();
    let observe = tokio::spawn(async move { desk.observe(&settling, CAP).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rate.holds(), 1, "while it settles");
    observe.await.unwrap().unwrap();
    assert_eq!(rate.holds(), 0);
    let seen = d.desk.observe(&ObserveArgs::default(), CAP).await.unwrap();
    assert_eq!(rate.holds(), 0);

    // An act checked against a base: held from its turn, so through its stale check's drain
    // (the screen changed just before it, so the drain waits), before its inputs may go.
    tokio::time::sleep(Duration::from_secs(5)).await;
    d.feed.done(&[0]);
    let p = plan(json!([{"type": "key", "keys": "a"}]), json!({})).unwrap();
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (desk, flag) = (d.desk.clone(), started.clone());
    let act = tokio::spawn(async move {
        let base = seen.base();
        desk.act_with(
            p,
            Return::None,
            Some(Sight {
                base: &base,
                blinks: &Blinks::new(),
                looks: &[],
            }),
            None,
            None,
            None,
            None,
            || {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !started.load(std::sync::atomic::Ordering::SeqCst),
        "still in its drain"
    );
    assert_eq!(rate.holds(), 1, "held through its drain");
    act.await.unwrap().unwrap();
    assert!(started.load(std::sync::atomic::Ordering::SeqCst));
}

/// The tiles `active` of a 1920x1080 screen, by index.
fn tile_set(active: &[usize]) -> TileSet {
    let mut set = TileSet::empty((1920, 1080));
    for &i in active {
        set.add_rect(Rect {
            x: (i % 30) as u16 * 64,
            y: (i / 30) as u16 * 64,
            width: 64,
            height: 64,
        });
    }
    set
}

/// A look on a 1920x1080 screen at `frame`: tile `i`'s hash `tiles[i]`, the tiles `active` active.
fn look(frame: u64, tiles: Vec<u64>, active: &[usize]) -> Base {
    Base {
        frame,
        screen: (1920, 1080),
        tiles: Tiles(Arc::new(tiles)),
        active: tile_set(active),
        armed: true,
        sha256: None,
        mime_type: None,
    }
}

/// The step a confirmation binds in a lane that saw `looks`, against the screen `now` with the
/// tiles `active` active.
fn bound_after(looks: &[Base], now: &[u64], active: &[usize]) -> String {
    let memory = crate::mcp::once::Memory::default();
    for l in looks {
        memory.saw(None, l.clone());
    }
    bound_of(&memory, now, active)
}

fn bound_of(memory: &crate::mcp::once::Memory, now: &[u64], active: &[usize]) -> String {
    memory.bound_step(
        None,
        crate::desktop::Now {
            screen: (1920, 1080),
            tiles: now,
            active: &tile_set(active),
        },
    )
}

/// A newer look is the same screen for a confirmation's
/// step when no tile changed but those active at it (a blinking caret's); a change of a still tile,
/// of a tile active only before (a spinner that stopped on something new), or of the size isn't.
#[test]
fn a_look_that_changed_only_active_tiles_animates_into_the_same_screen() {
    let n = tile_count();
    let mut blinked = vec![0; n];
    blinked[33] = 1;
    let old = look(1, vec![0; n], &[]);
    let same = |newer: Base| {
        let now = newer.tiles.0.to_vec();
        let active: Vec<usize> = (0..n).filter(|&i| newer.active.contains(i)).collect();
        let step = bound_after(&[old.clone(), newer.clone()], &now, &active);
        assert!(step == "0.1.0" || step == format!("0.{}.0", newer.frame));
        step == "0.1.0"
    };
    assert!(same(look(2, vec![0; n], &[])), "unchanged");
    assert!(same(look(2, blinked.clone(), &[33])), "a caret");
    assert!(!same(look(2, blinked.clone(), &[34])), "a still tile");
    assert!(
        bound_after(
            &[look(1, vec![0; n], &[33]), look(2, blinked.clone(), &[])],
            &blinked,
            &[]
        ) == "0.2.0",
        "active only before"
    );
    let mut smaller = look(2, vec![0; n], &[]);
    smaller.screen = (1280, 720);
    assert_eq!(
        bound_after(&[old.clone(), smaller], &vec![0; n], &[]),
        "0.2.0",
        "another size"
    );
}

/// A confirmation's step is compared
/// look by look with the look that last counted, not with the one before, and with the screen when
/// it is read. A caret that blinks on, off and on over three looks leaves it; a banner seen while it
/// flickered counts once it settled on something new: seen again so, or by the time the step is
/// read, though a look caught it as it settles.
#[test]
fn a_change_seen_while_active_and_again_settled_moves_a_confirmations_step() {
    let n = tile_count();
    let (caret, banner) = (33, 40);
    let with = |changes: &[(usize, u64)]| {
        let mut tiles = vec![0; n];
        for &(i, h) in changes {
            tiles[i] = h;
        }
        tiles
    };
    let memory = crate::mcp::once::Memory::default();
    memory.saw(None, look(1, with(&[]), &[]));
    assert_eq!(bound_of(&memory, &with(&[]), &[]), "0.1.0");
    memory.saw(None, look(2, with(&[(caret, 1)]), &[caret]));
    memory.saw(None, look(3, with(&[]), &[caret]));
    memory.saw(None, look(4, with(&[(caret, 1)]), &[caret]));
    assert_eq!(
        bound_of(&memory, &with(&[]), &[caret]),
        "0.1.0",
        "a caret blinking"
    );
    assert_eq!(memory.step(None), "0.4.0", "the step the agent sees");

    // The banner flickers (active), and the look shows it as it settles; the next shows it the same
    // once only the caret blinks: no change from the look before, but one from the one that counted.
    let settled = with(&[(banner, 9), (caret, 1)]);
    memory.saw(None, look(5, settled.clone(), &[caret, banner]));
    assert_eq!(
        bound_of(&memory, &settled, &[caret, banner]),
        "0.1.0",
        "seen while it was active"
    );
    assert_eq!(
        bound_of(&memory, &settled, &[caret]),
        "0.5.0",
        "read once it settled"
    );
    assert_eq!(
        bound_of(&memory, &settled, &[]),
        "0.5.0",
        "read once it settled and the caret stopped"
    );
    memory.saw(None, look(6, with(&[(banner, 9)]), &[caret]));
    assert_eq!(
        bound_of(&memory, &settled, &[caret]),
        "0.6.0",
        "seen again once it settled"
    );
    memory.saw(None, look(7, settled.clone(), &[caret]));
    assert_eq!(
        bound_of(&memory, &settled, &[caret]),
        "0.6.0",
        "the caret again"
    );

    // Seen only settled.
    memory.saw(None, look(8, with(&[(banner, 3)]), &[caret]));
    assert_eq!(bound_of(&memory, &with(&[(banner, 3)]), &[caret]), "0.8.0");
}

/// A caret the agent saw blinking in
/// both its states stops blinking (Chromium's, a minute after the last input) in either, and
/// that is no newer screen for a confirmation's step: read once it stopped, or after a look at it
/// stopped. A tile seen blinking only in a state other than the counted look's, and settled in it,
/// is: as far as the looks tell, it changed and settled, as a banner does.
#[test]
fn a_caret_seen_blinking_then_stopped_leaves_a_confirmations_step() {
    let n = tile_count();
    let caret = 33;
    let showing = |state: u64| {
        let mut tiles = vec![0; n];
        tiles[caret] = state;
        tiles
    };
    let (off, on) = (0, 1);
    // The look that counted caught it off; looks while it blinks catch it off, then on.
    let blinking = [
        look(1, showing(off), &[]),
        look(2, showing(off), &[caret]),
        look(3, showing(on), &[caret]),
    ];
    for stopped in [off, on] {
        assert_eq!(
            bound_after(&blinking, &showing(stopped), &[caret]),
            "0.1.0",
            "blinking"
        );
        assert_eq!(
            bound_after(&blinking, &showing(stopped), &[]),
            "0.1.0",
            "stopped {stopped}, read so"
        );
        let mut looked = blinking.to_vec();
        looked.push(look(4, showing(stopped), &[]));
        assert_eq!(
            bound_after(&looked, &showing(stopped), &[]),
            "0.1.0",
            "stopped {stopped}, seen so"
        );
        // Then a still tile changes, and the agent sees it.
        let mut moved = showing(stopped);
        moved[34] = 5;
        looked.push(look(5, moved.clone(), &[]));
        assert_eq!(bound_after(&looked, &moved, &[]), "0.5.0", "a still tile");
    }
    // Stopped in a third state: something new.
    assert_eq!(bound_after(&blinking, &showing(7), &[]), "0.3.0");
    let mut looked = blinking.to_vec();
    looked.push(look(4, showing(7), &[]));
    assert_eq!(bound_after(&looked, &showing(7), &[]), "0.4.0");

    // Seen only on (blinking), never back off as the counted look showed it, and stopped on.
    let seen_on = [
        look(1, showing(off), &[]),
        look(2, showing(on), &[caret]),
        look(3, showing(on), &[caret]),
    ];
    assert_eq!(bound_after(&seen_on, &showing(on), &[caret]), "0.1.0");
    assert_eq!(
        bound_after(&seen_on, &showing(off), &[]),
        "0.1.0",
        "back off"
    );
    assert_eq!(
        bound_after(&seen_on, &showing(on), &[]),
        "0.3.0",
        "settled on"
    );
}

/// The look that counts is the type act's own result,
/// which drew the user name's caret, on, before it blinked (so not active). The looks after it
/// catch the caret only off, or catch both its states in the other of its two pictures (a pixel
/// beside Chromium's caret on dev-vnc is one of two whites), and it stops off: no newer screen for
/// a confirmation's step. A caret the counted look didn't draw (the look before showed it so too),
/// seen and stopped so, still is: as far as the looks tell, it changed and settled.
#[test]
fn a_caret_the_counted_look_drew_blinks_in_its_state_there() {
    let n = tile_count();
    let caret = 33;
    let showing = |state: u64| {
        let mut tiles = vec![0; n];
        tiles[caret] = state;
        tiles
    };
    // Its pictures: on and off, each with the pixel beside it in one white or the other.
    let (on, off, on_b, off_b) = (1, 2, 3, 4);
    // The click into the user name (no caret there yet), then the type act's result.
    let typed = [look(1, showing(0), &[]), look(2, showing(on), &[])];
    for (seen, stopped) in [
        (vec![off, off], off),
        (vec![off_b, off_b], off_b),
        (vec![off_b, on_b], off_b),
    ] {
        let mut looks = typed.to_vec();
        for (k, &state) in seen.iter().enumerate() {
            looks.push(look(3 + k as u64, showing(state), &[caret]));
        }
        assert_eq!(
            bound_after(&looks, &showing(stopped), &[]),
            "0.2.0",
            "seen {seen:?}, stopped {stopped}"
        );
    }
    // The look before showed it on too: the counted look didn't draw it.
    let mut looks = vec![look(1, showing(on), &[]), look(2, showing(on), &[])];
    looks.push(look(3, showing(off), &[caret]));
    looks.push(look(4, showing(off), &[caret]));
    assert_eq!(bound_after(&looks, &showing(off), &[]), "0.4.0");
    // The counted look drew it, but it never blinked after: a change that settled.
    let mut looks = typed.to_vec();
    looks.push(look(3, showing(off), &[]));
    assert_eq!(bound_after(&looks, &showing(off), &[]), "0.3.0");
}

/// What a hold's screen shows in place
/// of the counted look's, in tiles not active then (a spell checker's underline, drawn after the
/// type act's screen), is no newer screen for a confirmation's step once a look shows it; a look
/// that shows those tiles otherwise (a person typing into the field after the hold) is, as is one
/// showing a tile that was active at the hold settled as the hold caught it.
#[test]
fn what_a_holds_screen_showed_is_no_newer_screen_for_its_step() {
    let n = tile_count();
    let (name, spinner) = (33, 34);
    let showing = |underline: u64, spun: u64| {
        let mut tiles = vec![0; n];
        tiles[name] = underline;
        tiles[spinner] = spun;
        tiles
    };
    let hold = |memory: &crate::mcp::once::Memory, tiles: &[u64], active: &[usize]| {
        let active = tile_set(active);
        let now = crate::desktop::Now {
            screen: (1920, 1080),
            tiles,
            active: &active,
        };
        memory.learn(None, now, &crate::desktop::Blinks::new());
    };
    let typed = look(1, showing(0, 0), &[]);
    let underlined = showing(5, 0);

    let memory = crate::mcp::once::Memory::default();
    memory.saw(None, typed.clone());
    hold(&memory, &underlined, &[]);
    assert_eq!(bound_of(&memory, &underlined, &[]), "0.1.0", "at the hold");
    memory.saw(None, look(2, underlined.clone(), &[]));
    assert_eq!(
        bound_of(&memory, &underlined, &[]),
        "0.1.0",
        "a look shows it"
    );
    assert_eq!(memory.step(None), "0.2.0", "the step the agent sees");
    memory.saw(None, look(3, showing(6, 0), &[]));
    assert_eq!(
        bound_of(&memory, &showing(6, 0), &[]),
        "0.3.0",
        "a person's change after the hold"
    );

    // Without the hold's screen, the look that shows it is newer.
    assert_eq!(
        bound_after(
            &[typed.clone(), look(2, underlined.clone(), &[])],
            &underlined,
            &[]
        ),
        "0.2.0"
    );

    // A tile active at the hold isn't learned: settled as the hold caught it, it is newer.
    let memory = crate::mcp::once::Memory::default();
    memory.saw(None, typed.clone());
    hold(&memory, &showing(0, 7), &[spinner]);
    memory.saw(None, look(2, showing(0, 7), &[]));
    assert_eq!(bound_of(&memory, &showing(0, 7), &[]), "0.2.0");

    // Learned by the counted look only: a newer counted look forgets it.
    let memory = crate::mcp::once::Memory::default();
    memory.saw(None, typed);
    hold(&memory, &underlined, &[]);
    memory.saw(None, look(2, showing(0, 9), &[]));
    memory.saw(None, look(3, showing(5, 9), &[]));
    assert_eq!(bound_of(&memory, &showing(5, 9), &[]), "0.3.0");
}

/// What a hold's watch saw a tile come back from is a
/// state it blinks in, as a look's sight of it active is: a caret seen by the looks only off,
/// whose on the watch saw, stops off and leaves a confirmation's step.
#[test]
fn a_holds_watch_teaches_the_lane_what_blinks() {
    let n = tile_count();
    let caret = 33;
    let showing = |state: u64| {
        let mut tiles = vec![0; n];
        tiles[caret] = state;
        tiles
    };
    let (on, off) = (1, 2);
    let memory = crate::mcp::once::Memory::default();
    memory.saw(None, look(1, showing(on), &[]));
    memory.saw(None, look(2, showing(on), &[]));
    let watched: crate::desktop::Blinks = [(caret, vec![on, off])].into();
    let (held, quiet) = (showing(on), tile_set(&[]));
    let hold = |screen: (u16, u16)| crate::desktop::Now {
        screen,
        tiles: &held,
        active: &quiet,
    };
    memory.learn(None, hold((1280, 720)), &watched);
    assert!(memory.blinks(None, (1920, 1080)).is_empty(), "another size");
    memory.learn(None, hold((1920, 1080)), &watched);
    assert_eq!(memory.blinks(None, (1920, 1080))[&caret], [on, off]);
    memory.saw(None, look(3, showing(off), &[caret]));
    assert_eq!(bound_of(&memory, &showing(off), &[]), "0.1.0");
    // Without the watch, the counted on was never seen blinking.
    assert_eq!(
        bound_after(
            &[
                look(1, showing(on), &[]),
                look(2, showing(on), &[]),
                look(3, showing(off), &[caret])
            ],
            &showing(off),
            &[]
        ),
        "0.3.0"
    );
}
