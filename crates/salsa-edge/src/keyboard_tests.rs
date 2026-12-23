//! The keyboard's edge tests: the layout an rdp session connects with, from `Open.keyboard` to
//! `OpenRdp.keyboard`, and the wire's list of ids against IPC's table. The `Sync` path through a
//! real edge is in `tests/desktop.rs`.

use salsa_ipc::layout::KeyboardLayout;
use salsa_ipc::{ClipboardPolicy, GfxProfile, NamedSecret, Secret, ToAdapter};
use salsa_proto::control::{KEYBOARD_LAYOUTS, Open};

use super::{Opening, desktop_opening, open_message};

/// An rdp or vnc target, as the inventory checks one (and `resize_tests.rs`).
pub(super) fn target(kind: salsa_control::inventory::TargetKind) -> crate::config::Target {
    use salsa_control::inventory::TargetKind;
    let rdp = kind == TargetKind::Rdp;
    salsa_control::inventory::TargetInput {
        group: None,
        client: false,
        client_of: None,
        cert_sha256: rdp.then(|| "01".repeat(32)),
        cert_ca: None,
        clipboard: None,
        clipboard_max_bytes: None,
        clipboard_formats: None,
        clipboard_max_image_bytes: None,
        files: None,
        class: None,
        audio: None,
        session_hosts: Vec::new(),
        // An NTLM target: NTLM is an opt-in.
        rdp_login: salsa_control::inventory::RdpLoginInput {
            auth: rdp.then(|| "ntlm".into()),
            ..Default::default()
        },
        name: "desk".into(),
        kind,
        host: Some("127.0.0.1".into()),
        port: Some(if rdp { 3389 } else { 5900 }),
        url: None,
        headers: Vec::new(),
        user: if rdp { "u".into() } else { String::new() },
        host_key_sha256: None,
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: Some("desk-pw".into()),
        osc52: None,
        osc8_schemes: None,
        roles: Vec::new(),
        tags: Vec::new(),
    }
    .check()
    .unwrap()
    .target
}

/// The adapter's first message for an `Open` of `kind` asking for `keyboard`, a person's or
/// (`agent`) an agent's, through the edge's own steps: [`crate::swp::open_keyboard`] (or `None`,
/// as `agent.rs` passes), [`desktop_opening`], then [`open_message`].
pub(crate) fn adapter_open(
    kind: salsa_control::inventory::TargetKind,
    keyboard: Option<&str>,
    agent: bool,
) -> ToAdapter {
    let open = Open {
        video: Some(salsa_proto::video::VideoCodecs::ALL),
        target: "desk".into(),
        keyboard: keyboard.map(String::from),
        ..Open::default()
    };
    let layout = if agent {
        None
    } else {
        crate::swp::open_keyboard(&open)
    };
    let mut password = Some(NamedSecret {
        name: "desk-pw".into(),
        value: Secret::new(b"pw".to_vec()),
    });
    let opening = desktop_opening(
        &target(kind),
        &mut password,
        (1024, 768),
        ClipboardPolicy::from_mode("off").unwrap(),
        GfxProfile::Text,
        layout,
        None,
        60,
    )
    .unwrap();
    if let Opening::Rdp { keyboard, .. } = &opening {
        assert_eq!(*keyboard, layout);
    }
    open_message(opening, password, "v-1", agent, None)
}

/// An `Open` of an rdp target with `keyboard` `de` gives `OpenRdp.keyboard`
/// `Some(De)`; without it, `None`; an agent's open, `None`, whatever it is handed. A vnc target
/// ignores it.
#[test]
fn rdp_open_carries_the_keyboard_layout() {
    use salsa_control::inventory::TargetKind::{Rdp, Vnc};
    let keyboard_of = |m: ToAdapter| match m {
        ToAdapter::OpenRdp { keyboard, .. } => keyboard,
        other => panic!("expected OpenRdp, got {other:?}"),
    };
    assert_eq!(
        keyboard_of(adapter_open(Rdp, Some("de"), false)),
        Some(KeyboardLayout::De)
    );
    assert_eq!(keyboard_of(adapter_open(Rdp, None, false)), None);
    for layout in KeyboardLayout::ALL {
        assert_eq!(
            keyboard_of(adapter_open(Rdp, Some(layout.id()), false)),
            Some(layout)
        );
    }
    // An agent's session connects with US.
    assert_eq!(keyboard_of(adapter_open(Rdp, Some("de"), true)), None);
    let mut password = Some(NamedSecret {
        name: "desk-pw".into(),
        value: Secret::new(b"pw".to_vec()),
    });
    let handed = desktop_opening(
        &target(Rdp),
        &mut password,
        (1024, 768),
        ClipboardPolicy::from_mode("off").unwrap(),
        GfxProfile::Text,
        Some(KeyboardLayout::Jp),
        None,
        60,
    )
    .unwrap();
    assert_eq!(
        keyboard_of(open_message(handed, password, "v-1", true, None)),
        None,
        "an agent's open drops a layout it was handed"
    );
    // A vnc target opens as before.
    assert!(matches!(
        adapter_open(Vnc, Some("de"), false),
        ToAdapter::OpenVnc { .. }
    ));
    // Only the decoder's ids name a layout: anything else (which the decoder refuses) is none.
    for other in ["xx", "", "DE", "ja"] {
        let open = Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: "desk".into(),
            keyboard: Some(other.into()),
            ..Open::default()
        };
        assert_eq!(crate::swp::open_keyboard(&open), None, "{other:?}");
    }
}

/// `salsa-proto` and `salsa-ipc` don't depend on each other, so their lists of ids are
/// held equal here, where both are seen.
#[test]
fn keyboard_layout_ids_match_the_wire() {
    assert_eq!(
        KeyboardLayout::ALL.map(KeyboardLayout::id),
        KEYBOARD_LAYOUTS
    );
    for id in KEYBOARD_LAYOUTS {
        assert_eq!(
            KeyboardLayout::from_id(id).map(KeyboardLayout::id),
            Some(id)
        );
    }
}

/// A broker target's session hosts reach `OpenRdp.session_hosts`, each with
/// its pin as bytes, for a person's session and an agent's alike; a target without any has none.
#[test]
fn rdp_open_carries_a_broker_s_session_hosts() {
    use salsa_control::inventory::TargetKind::Rdp;
    let mut broker = target(Rdp);
    broker.rdp_session_hosts = vec![
        salsa_control::rdp_session_hosts::SessionHost::parse(
            "l",
            &format!("rdsh1.corp.example={}", "ab".repeat(32)),
            3389,
        )
        .unwrap(),
    ];
    for (t, want) in [
        (
            broker,
            vec![salsa_ipc::RdpSessionHost {
                host: "rdsh1.corp.example".into(),
                port: 3389,
                cert_sha256: [0xab; 32],
            }],
        ),
        (target(Rdp), Vec::new()),
    ] {
        for agent in [false, true] {
            let mut password = Some(NamedSecret {
                name: "desk-pw".into(),
                value: Secret::new(b"pw".to_vec()),
            });
            let opening = desktop_opening(
                &t,
                &mut password,
                (1024, 768),
                ClipboardPolicy::from_mode("off").unwrap(),
                GfxProfile::Text,
                None,
                None,
                60,
            )
            .unwrap();
            match open_message(opening, password, "v-1", agent, None) {
                ToAdapter::OpenRdp { session_hosts, .. } => assert_eq!(session_hosts, want),
                other => panic!("expected OpenRdp, got {other:?}"),
            }
        }
    }
}
