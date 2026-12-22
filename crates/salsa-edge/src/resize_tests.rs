//! The resize edge tests at the hub: `Open.scale` from the decoder to `OpenRdp.scale`, and a
//! `Resize` in an agent's desktop session, which no one's page may resize. The path of a person's
//! `Resize` through a real edge, from its controller alone, is in `tests/desktop.rs`.

use salsa_ipc::{ClipboardPolicy, GfxProfile, NamedSecret, Secret, ToAdapter};
use salsa_proto::control::Egress;

use super::testing::{Conn, settle};
use super::{Cmd, Hub, desktop_opening, open_message};
use crate::lease::Op;

/// The adapter's first message for an rdp `Open` with `scale`, a person's or (`agent`) an
/// agent's: [`desktop_opening`], then [`open_message`], as `swp.rs` and `agent.rs` call them.
fn rdp_open(scale: Option<u16>, agent: bool) -> ToAdapter {
    let mut password = Some(NamedSecret {
        name: "desk-pw".into(),
        value: Secret::new(b"pw".to_vec()),
    });
    let opening = desktop_opening(
        &super::keyboard_tests::target(salsa_control::inventory::TargetKind::Rdp),
        &mut password,
        (2560, 1600),
        ClipboardPolicy::from_mode("off").unwrap(),
        GfxProfile::Text,
        None,
        scale,
        60,
    )
    .unwrap();
    open_message(opening, password, "v-1", agent, None)
}

/// `OpenRdp.scale` is `Open.scale` for a person's rdp session, and `None` for an
/// agent's, whatever it is handed. The size goes as it came, in device pixels.
#[test]
fn open_scale_reaches_a_persons_rdp_adapter_and_never_an_agents() {
    let scale_of = |m: ToAdapter| match m {
        ToAdapter::OpenRdp {
            scale,
            width,
            height,
            ..
        } => {
            assert_eq!((width, height), (2560, 1600));
            scale
        }
        other => panic!("expected OpenRdp, got {other:?}"),
    };
    for scale in [Some(100), Some(150), Some(200), Some(500), None] {
        assert_eq!(
            scale_of(rdp_open(scale, false)),
            scale,
            "a person's {scale:?}"
        );
        assert_eq!(
            scale_of(rdp_open(scale, true)),
            None,
            "an agent's {scale:?}"
        );
    }
}

async fn from(hub: &Hub, viewer: &str, message: ToAdapter) {
    hub.send(Cmd::Viewer {
        viewer_id: viewer.to_owned(),
        message: Box::new(message),
    })
    .await;
}

fn resize(width: u16) -> ToAdapter {
    ToAdapter::DesktopResize {
        width,
        height: 800,
        scale: 100,
    }
}

/// An agent's desktop keeps the size its observations use. A `Resize` from a watcher
/// that holds the lease, or from one that doesn't, reaches nothing, while the holder's keys do.
/// A person's rdp desktop forwards its controller's.
#[tokio::test]
async fn desktop_resize_never_reaches_an_agents_desktop_even_from_its_lease_holder() {
    let dir = tempfile::tempdir().unwrap();
    let state = super::watch_tests::dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let (conn, link) = Conn::new();
    let a = hub
        .join("jkt".into(), link, Egress::V)
        .await
        .expect("joined");
    let _conn = conn;
    settle(&hub).await;
    let _ = played.inputs();
    // While the agent holds the lease.
    from(&hub, &a.viewer_id, resize(1200)).await;
    settle(&hub).await;
    assert!(played.inputs().is_empty());
    // A takes over: its key goes, its Resize doesn't.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    let key = ToAdapter::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    };
    from(&hub, &a.viewer_id, resize(1400)).await;
    from(&hub, &a.viewer_id, key.clone()).await;
    from(&hub, &a.viewer_id, resize(1600)).await;
    settle(&hub).await;
    assert_eq!(played.inputs(), [key]);
    agent.lease.op(Op::HandBack, "dev").await;

    // A person's rdp desktop: its controller's goes to the adapter as it came.
    let (conn, link) = Conn::new();
    let (mut person, controller, _) =
        super::testing::rdp_desktop(state.audit.clone(), false, Egress::V, link).await;
    let _conn = conn;
    settle(&person.hub).await;
    let _ = person.inputs();
    from(&person.hub, &controller, resize(1400)).await;
    settle(&person.hub).await;
    assert_eq!(person.inputs(), [resize(1400)]);
}
