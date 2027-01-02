//! Hub tests: watchers of an agent's desktop and of a tty job, the lease holder's
//! input, and the pointer's position. The hubs are real; their adapter and display processes
//! are played ([`super::testing`]).

use std::sync::Arc;
use std::time::Duration;

use salsa_control::Principal;
use salsa_ipc::encode::ToEncode;
use salsa_ipc::{KeyAction, KeyInput, PointerInput, ToAdapter};
use salsa_proto::control::{CloseReason, Egress, LeaseState, Role};
use serde_json::json;

use super::testing::{Conn, PlayedHub, positions, settle};
use super::*;
use crate::AppState;
use crate::lease::Op;

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const JOB: &str = "j-0123456789abcdef01234567";

/// `--dev` with dev-ssh.
pub(super) async fn dev_state(dir: &std::path::Path) -> AppState {
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    crate::test_state(dev_config(dir), supervisor).await
}

/// [`dev_state`]'s config.
fn dev_config(dir: &std::path::Path) -> crate::EdgeConfig {
    let target = salsa_control::inventory::TargetInput {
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
        name: "dev-ssh".into(),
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
        tags: Vec::new(),
    }
    .check()
    .unwrap()
    .target;
    crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        targets: crate::config::Config {
            targets: vec![target],
            ..crate::config::Config::default()
        },
        dev: true,
        session_linger: Duration::from_secs(60),
        ..crate::EdgeConfig::default()
    }
}

/// A watcher joins `hub` over `egress`: its slot, and its connection's end.
pub(crate) async fn join(hub: &Hub, egress: Egress) -> (Attach, Conn) {
    let (conn, link) = Conn::new();
    let attach = hub.join("jkt".into(), link, egress).await.expect("joined");
    (attach, conn)
}

pub(super) fn lease_of(e: &ConnEvent) -> Option<(LeaseState, Role)> {
    match e {
        ConnEvent::Lease { state, role, .. } => Some((*state, *role)),
        _ => None,
    }
}

fn closed_of(e: &ConnEvent) -> Option<CloseReason> {
    match e {
        ConnEvent::Closed(c) => Some(c.reason),
        _ => None,
    }
}

/// The watch rung's holds among `encoded`: an agent's desktop has no other.
fn holds(encoded: &[ToEncode]) -> Vec<bool> {
    super::video_tests::holds_of(encoded, salsa_ipc::encode::Rung::Watch)
}

fn key(keysym: u32, down: bool) -> ToAdapter {
    ToAdapter::KeySym {
        keysym,
        down,
        code: None,
    }
}

fn pointer(x: u16, y: u16, buttons: u8) -> ToAdapter {
    ToAdapter::Pointer(PointerInput {
        x,
        y,
        buttons,
        wheel: None,
        relative: None,
    })
}

async fn from(hub: &Hub, viewer: &str, message: ToAdapter) {
    hub.send(Cmd::Viewer {
        viewer_id: viewer.to_owned(),
        message: Box::new(message),
    })
    .await;
}

#[tokio::test]
async fn watchers_join_an_agent_desktop_by_its_handle() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let (ssh, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let h = agent.handle.clone();
    // No rung runs before a watcher. salsa frame has a picture.
    assert_eq!(played.encoded(), []);
    super::video_tests::done(&played, 1).await;

    // Who: the principal whose agent it is; not another; not an ssh session's handle, nor a job
    // of a desktop's.
    assert!(
        crate::watch::find(&state, &Principal::Dev, &h)
            .await
            .is_some()
    );
    let bob = Principal::User("u-000000000000000000000002".into());
    assert!(crate::watch::find(&state, &bob, &h).await.is_none());
    assert!(crate::watch::join_hub(&state, &bob, &h).await.is_err());
    assert!(
        crate::watch::find(&state, &Principal::Dev, &ssh.handle)
            .await
            .is_none()
    );
    assert!(
        crate::watch::find(&state, &Principal::Dev, &format!("{h}/{JOB}"))
            .await
            .is_none()
    );
    assert!(
        crate::watch::find(&state, &Principal::Dev, "sh-000000000000000000000000")
            .await
            .is_none()
    );
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &h)
        .await
        .unwrap();
    assert!(hub.same(&played.hub));

    // A V watcher: a viewer, which hears the lease first; then a still, and the watch rung
    // starts for it, whose first access unit is a key frame.
    let (a, mut ca) = join(&hub, Egress::V).await;
    assert_eq!((a.role, a.channel), (Role::Viewer, DISPLAY));
    assert_eq!(
        lease_of(&ca.next().await),
        Some((LeaseState::Agent, Role::Viewer))
    );
    settle(&hub).await;
    assert_eq!(played.encoded(), [], "the still first");
    let asks = super::video_tests::still_asks(&mut played);
    assert_eq!(asks.len(), 1);
    super::video_tests::answer_still(&played, asks[0], 1).await;
    assert_eq!(
        played.encoded(),
        [ToEncode::Start {
            rung: salsa_ipc::encode::Rung::Watch,
            level: salsa_ipc::encode::Level::Full
        }]
    );
    super::video_tests::rung_key(&played, salsa_ipc::encode::Rung::Watch, 1).await;
    use super::video_tests::V;
    use salsa_proto::video::StillReason;
    assert_eq!(
        super::video_tests::v_of(&ca.take()),
        [V::Still(StillReason::Join, 1), V::Config, V::Frame(1, true)],
        "a still before the key frame"
    );
    // A rects watcher: the adapter's refresh; the lease first too, then the participant list:
    // both watchers, viewers, each `you` its own.
    let (b, mut cb) = join(&hub, Egress::Rects).await;
    assert_eq!(
        lease_of(&cb.next().await),
        Some((LeaseState::Agent, Role::Viewer))
    );
    let listed = |e: ConnEvent| match e {
        ConnEvent::Watchers(w) => Some((w.count, w.numbers.clone(), w.roles.clone(), w.you)),
        _ => None,
    };
    assert_eq!(
        listed(cb.next().await),
        Some((2, vec![1, 2], vec![Role::Viewer, Role::Viewer], 2)),
        "Watchers right after Lease"
    );
    assert_eq!(
        listed(ca.next().await),
        Some((2, vec![1, 2], vec![Role::Viewer, Role::Viewer], 1))
    );
    settle(&hub).await;
    // (salsa frame's Done above went to the adapter as FramesDone first.)
    let mut sent = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        sent.push(m);
    }
    assert!(
        sent.iter()
            .any(|m| matches!(m, ToAdapter::AddViewer { viewer_id } if *viewer_id == b.viewer_id)),
        "{sent:?}"
    );

    // The V watcher's connection drops: the hold is back. It resumes by the handle: the lease
    // first, its role as the lease says, and the hold lifts.
    hub.send(Cmd::Detach {
        viewer_id: a.viewer_id.clone(),
        generation: a.generation,
    })
    .await;
    settle(&hub).await;
    assert_eq!(holds(&played.encoded()), [true]);
    let resumed = crate::watch::resume_hub(&state, &Principal::Dev, &h)
        .await
        .unwrap();
    assert!(resumed.same(&hub));
    assert!(crate::watch::resume_hub(&state, &bob, &h).await.is_none());
    let (mut ca, link) = Conn::new();
    let a2 = resumed
        .resume(a.viewer_id.clone(), "jkt".into(), 0, Egress::V, None, link)
        .await
        .unwrap()
        .0;
    assert_eq!(a2.role, Role::Viewer);
    assert_eq!(
        lease_of(&ca.next().await),
        Some((LeaseState::Agent, Role::Viewer))
    );
    settle(&hub).await;
    assert_eq!(holds(&played.encoded()), [false]);
    // A resume of the holder's slot is the controller's.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    hub.send(Cmd::Detach {
        viewer_id: a.viewer_id.clone(),
        generation: a2.generation,
    })
    .await;
    let (mut ca, link) = Conn::new();
    let a3 = hub
        .resume(a.viewer_id.clone(), "jkt".into(), 0, Egress::V, None, link)
        .await
        .unwrap()
        .0;
    assert_eq!(a3.role, Role::Controller);
    assert_eq!(
        lease_of(&ca.next().await),
        Some((LeaseState::Person, Role::Controller))
    );
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    assert_eq!(holds(&played.encoded()), [true, false]);

    // The last V watcher's Close holds the encoder again.
    hub.send(Cmd::Close {
        viewer_id: a.viewer_id.clone(),
        generation: a3.generation,
    })
    .await;
    settle(&hub).await;
    assert_eq!(holds(&played.encoded()), [true]);

    // The agent's session ends it: each attached watcher hears client_closed.
    hub.send(Cmd::Stop).await;
    let reasons: Vec<_> = {
        let mut got = Vec::new();
        loop {
            let e = cb.next().await;
            if let Some(r) = closed_of(&e) {
                got.push(r);
                break got;
            }
        }
    };
    assert_eq!(reasons, [CloseReason::ClientClosed]);

    // A hub that ends for its own reason tells its watchers that reason.
    let (_agent2, played2) = state.agents.insert_watched_desk("dev", "desk");
    let (_, mut cc) = join(&played2.hub, Egress::V).await;
    played2.events.send(Event::Exited(None)).await.unwrap();
    let reason = loop {
        if let Some(r) = closed_of(&cc.next().await) {
            break r;
        }
    };
    assert_eq!(reason, CloseReason::AdapterFailed);
}

#[tokio::test]
async fn only_the_lease_holder_drives_a_watched_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let (a, mut ca) = join(&hub, Egress::V).await;
    let (b, mut cb) = join(&hub, Egress::V).await;
    settle(&hub).await;
    let _ = played.inputs();

    // While the agent holds the lease, a watcher's input reaches nothing.
    from(&hub, &a.viewer_id, key(0x61, true)).await;
    from(&hub, &b.viewer_id, pointer(1, 1, 1)).await;
    settle(&hub).await;
    assert!(played.inputs().is_empty());

    // A takes over: it is the controller, B a viewer, each told so.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    let ea = ca.take();
    let eb = cb.take();
    assert_eq!(
        ea.iter().filter_map(lease_of).next_back(),
        Some((LeaseState::Person, Role::Controller))
    );
    assert_eq!(
        eb.iter().filter_map(lease_of).next_back(),
        Some((LeaseState::Person, Role::Viewer))
    );
    // The holder's input is forwarded; the other's dropped.
    from(&hub, &a.viewer_id, key(0xffe1, true)).await;
    from(&hub, &a.viewer_id, key(0x61, true)).await;
    from(&hub, &a.viewer_id, key(0x61, false)).await;
    from(
        &hub,
        &a.viewer_id,
        ToAdapter::Scancode {
            code: 0x1d,
            down: true,
        },
    )
    .await;
    from(&hub, &a.viewer_id, pointer(5, 6, 1)).await;
    from(&hub, &b.viewer_id, key(0x62, true)).await;
    from(&hub, &b.viewer_id, pointer(9, 9, 4)).await;
    settle(&hub).await;
    assert_eq!(
        played.inputs(),
        [
            key(0xffe1, true),
            key(0x61, true),
            key(0x61, false),
            ToAdapter::Scancode {
                code: 0x1d,
                down: true
            },
            pointer(5, 6, 1),
        ]
    );

    // The lease moves (a pause): the holder's held keys and button are released, newest first,
    // and its input that arrives after is dropped.
    agent.lease.op(Op::Pause, "dev").await;
    from(&hub, &a.viewer_id, key(0x63, true)).await;
    settle(&hub).await;
    assert_eq!(
        played.inputs(),
        [
            ToAdapter::Scancode {
                code: 0x1d,
                down: false
            },
            key(0xffe1, false),
            pointer(5, 6, 0),
        ]
    );
    assert_eq!(
        ca.take().iter().filter_map(lease_of).next_back(),
        Some((LeaseState::Paused, Role::Viewer))
    );

    // B takes over and is the only one whose input goes; then the hand-back's counts: A's
    // presses (Shift, a, the scancode, a button) and B's (a key).
    agent.lease.take_over("dev", &b.viewer_id).await.unwrap();
    from(&hub, &a.viewer_id, key(0x64, true)).await;
    from(&hub, &b.viewer_id, key(0x65, true)).await;
    from(&hub, &b.viewer_id, key(0x65, false)).await;
    settle(&hub).await;
    assert_eq!(played.inputs(), [key(0x65, true), key(0x65, false)]);
    agent.lease.op(Op::HandBack, "dev").await;
    let (view, summary) = agent.lease.wait_returned(tokio::time::Instant::now()).await;
    assert_eq!(view.state, LeaseState::Agent);
    let summary = summary.unwrap();
    assert_eq!(summary["key_presses"], 4);
    assert_eq!(summary["pointer_presses"], 1);
    assert_eq!(summary["pastes"], 0);
    assert_eq!(summary["took_control"], true);
    // The summary holds counts, never a key.
    let text = summary.to_string();
    for k in ["65", "keysym", "0x"] {
        assert!(!text.contains(k), "{text}");
    }
    // The agent's own input is never gated by the hub.
    hub.input(key(0x66, true)).await;
    settle(&hub).await;
    assert_eq!(played.inputs(), [key(0x66, true)]);
    // The holder's Close releases the lease.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    hub.send(Cmd::Close {
        viewer_id: a.viewer_id.clone(),
        generation: a.generation,
    })
    .await;
    let start = std::time::Instant::now();
    while agent.lease.view().state != LeaseState::Paused {
        assert!(start.elapsed() < Duration::from_secs(5), "never released");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(agent.lease.view().epoch, 6);
}

#[tokio::test(start_paused = true)]
async fn cursor_position_reaches_viewers_at_most_every_33_ms() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (_agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let (_, mut watcher) = join(&hub, Egress::V).await;
    settle(&hub).await;
    watcher.take();

    // The agent moves the pointer every 5 ms for 500 ms; the watcher's queue is read every
    // 1 ms, so each position's time is known to 1 ms.
    let start = tokio::time::Instant::now();
    let mut got: Vec<((u16, u16), Duration)> = Vec::new();
    for t in 0..600u16 {
        if t < 500 && t % 5 == 0 {
            let i = t / 5;
            hub.input(pointer(i, 2 * i, 0)).await;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
        let _ = played.inputs();
        for p in positions(&watcher.take()) {
            got.push((p, start.elapsed()));
        }
    }
    // One at most every 33 ms (to the 1 ms the reading allows), 16 or 17 in all, and the last
    // one is where the pointer ended.
    assert!((15..=18).contains(&got.len()), "{got:?}");
    for w in got.windows(2) {
        assert!(
            w[1].1 - w[0].1 >= POSITION_EVERY - Duration::from_millis(1),
            "{got:?}"
        );
    }
    assert_eq!(got.last().unwrap().0, (99, 198));
    // A pointer event that doesn't move it sends nothing.
    hub.input(pointer(99, 198, 1)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(positions(&watcher.take()).is_empty());

    // A viewer that attaches gets the last position, after the lease.
    let (_, mut late) = join(&hub, Egress::V).await;
    settle(&hub).await;
    let events = late.take();
    assert!(lease_of(&events[0]).is_some());
    assert_eq!(positions(&events), [(99, 198)]);
}

/// A viewer isn't told where its own input put the pointer: its page draws the session's pointer
/// only while it doesn't control, and each `CursorPosition` it was sent as it dragged was a packet
/// down and an acknowledgement back up. Every other viewer is told, the one who moved it too of
/// where an agent's input put it, and of where it left it once it controls no longer.
#[tokio::test(start_paused = true)]
async fn a_viewer_is_not_told_where_its_own_input_put_the_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let (a, mut holder) = join(&hub, Egress::V).await;
    let (_, mut watcher) = join(&hub, Egress::V).await;
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    holder.take();
    watcher.take();

    // The holder drags: the watcher follows the pointer, and the holder hears nothing of it.
    for i in 1..=10u16 {
        from(&hub, &a.viewer_id, pointer(10 * i, 5 * i, 1)).await;
        tokio::time::sleep(Duration::from_millis(40)).await;
        let _ = played.inputs();
    }
    settle(&hub).await;
    assert_eq!(positions(&holder.take()), []);
    let seen = positions(&watcher.take());
    assert_eq!(seen.len(), 10, "{seen:?}");
    assert_eq!(seen.last(), Some(&(100, 50)));

    // Where an agent's input puts it, everyone is told: the holder too, even of the place it
    // had put it itself.
    hub.input(pointer(100, 50, 1)).await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    settle(&hub).await;
    assert_eq!(positions(&holder.take()), [(100, 50)]);
    hub.input(pointer(7, 8, 0)).await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    settle(&hub).await;
    assert_eq!(positions(&holder.take()), [(7, 8)]);
    assert_eq!(positions(&watcher.take()), [(100, 50), (7, 8)]);

    // The holder moves it again and hands back: it draws the session's pointer from here, and
    // is told where it left it, after the Lease that says it controls no longer.
    from(&hub, &a.viewer_id, pointer(300, 200, 0)).await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    settle(&hub).await;
    assert_eq!(positions(&holder.take()), []);
    assert_eq!(positions(&watcher.take()), [(300, 200)]);
    agent.lease.op(Op::HandBack, "dev").await;
    settle(&hub).await;
    let events = holder.take();
    assert_eq!(positions(&events), [(300, 200)]);
    let lease_at = events.iter().position(|e| lease_of(e).is_some());
    let told_at = events
        .iter()
        .position(|e| !positions(std::slice::from_ref(e)).is_empty());
    assert!(lease_at.is_some() && lease_at < told_at, "{events:?}");
    // Once, not at every change of the lease after it.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    assert_eq!(positions(&holder.take()), []);
    assert_eq!(positions(&watcher.take()), []);
}

/// The holder's connection drops (its tab closed or reloaded): it keeps its slot, and the lease,
/// for `--session-linger` (60 s here), a `Resume` keeping both; then its slot goes, which
/// releases the lease. An agent's desktop never lingers, so nothing else would end the take-over.
#[tokio::test(start_paused = true)]
async fn a_dropped_holder_releases_the_lease_after_the_linger() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut played) = state.agents.insert_watched_desk("dev", "desk");
    let hub = played.hub.clone();
    let (a, _ca) = join(&hub, Egress::V).await;
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    let drop_conn = |generation| Cmd::Detach {
        viewer_id: a.viewer_id.clone(),
        generation,
    };

    // Dropped, then resumed within the linger: the lease stays, and its clock starts again.
    hub.send(drop_conn(a.generation)).await;
    tokio::time::sleep(Duration::from_secs(50)).await;
    assert_eq!(
        agent.lease.view().holder.as_deref(),
        Some(a.viewer_id.as_str())
    );
    let (_cb, link) = Conn::new();
    let back = hub
        .resume(a.viewer_id.clone(), "jkt".into(), 0, Egress::V, None, link)
        .await
        .expect("resumed")
        .0;
    assert_eq!(back.role, Role::Controller);
    tokio::time::sleep(Duration::from_secs(50)).await;
    settle(&hub).await;
    assert_eq!(agent.lease.view().state, LeaseState::Person);

    // Dropped again: still the holder's at 59 s; at 60 s its slot goes and the lease is
    // released (paused), with the epoch's step.
    hub.send(drop_conn(back.generation)).await;
    tokio::time::sleep(Duration::from_secs(59)).await;
    settle(&hub).await;
    assert_eq!(agent.lease.view().state, LeaseState::Person);
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    settle(&hub).await;
    let view = agent.lease.view();
    assert_eq!((view.state, view.epoch), (LeaseState::Paused, 2));
    assert!(hub.watching(&a.viewer_id).await.is_none());
    assert!(
        hub.resume(
            a.viewer_id.clone(),
            "jkt".into(),
            0,
            Egress::V,
            None,
            Conn::new().1
        )
        .await
        .is_err()
    );
    let _ = played.inputs();

    // A holder that lost the lease while away has no deadline: a later take-over by another
    // watcher isn't undone.
    let (b, _cb) = join(&hub, Egress::V).await;
    agent.lease.take_over("dev", &b.viewer_id).await.unwrap();
    hub.send(Cmd::Detach {
        viewer_id: b.viewer_id.clone(),
        generation: b.generation,
    })
    .await;
    settle(&hub).await;
    agent.lease.op(Op::HandBack, "dev").await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    settle(&hub).await;
    assert_eq!(agent.lease.view().state, LeaseState::Agent);
}

/// A watch session's played adapter: its `Open`, what the hub sends it, and its events.
type Opened = (ToAdapter, mpsc::Receiver<ToAdapter>, mpsc::Sender<Event>);

#[tokio::test]
async fn a_tty_job_is_watched_through_a_watch_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(
        JOB,
        "bash -i",
        salsa_ipc::TtySize {
            cols: 100,
            rows: 30,
        },
    );
    let h = agent.handle.clone();
    // Each watch session's adapter is played: its Open, and the hub's messages.
    let opens: Arc<std::sync::Mutex<Vec<Opened>>> = Arc::default();
    let seen = opens.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |open: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            seen.lock().unwrap().push((open.clone(), adapter, events));
            session
        }))
    });

    // An unknown job, or a job that isn't a tty job, is unknown_session; so is another's.
    let id = format!("{h}/{JOB}");
    for bad in [
        format!("{h}/j-ffffffffffffffffffffffff"),
        format!("{h}/nonsense"),
        format!("sh-000000000000000000000000/{JOB}"),
    ] {
        assert_eq!(
            crate::watch::join_hub(&state, &Principal::Dev, &bad)
                .await
                .unwrap_err(),
            "unknown_session"
        );
    }
    let bob = Principal::User("u-000000000000000000000002".into());
    assert_eq!(
        crate::watch::join_hub(&state, &bob, &id).await.unwrap_err(),
        "unknown_session"
    );
    assert!(opens.lock().unwrap().is_empty());

    // Concurrent joins open one watch session: an Open with the job, at its size, owned by the
    // person.
    let (one, two) = tokio::join!(
        crate::watch::join_hub(&state, &Principal::Dev, &id),
        crate::watch::join_hub(&state, &Principal::Dev, &id),
    );
    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(one.same(&two));
    assert_eq!(one.owner(), "dev");
    let (open, mut adapter, events) = {
        let mut opens = opens.lock().unwrap();
        assert_eq!(opens.len(), 1);
        opens.pop().unwrap()
    };
    match open {
        ToAdapter::Open {
            cols, rows, watch, ..
        } => assert_eq!((cols, rows, watch.as_deref()), (100, 30, Some(JOB))),
        other => panic!("not an Open: {other:?}"),
    }
    // Its watchers: viewers on channel 3, the lease first.
    let (a, mut ca) = join(&one, Egress::V).await;
    let (b, mut cb) = join(&one, Egress::V).await;
    assert_eq!((a.role, a.channel), (Role::Viewer, TERMINAL));
    assert_eq!(
        lease_of(&ca.next().await),
        Some((LeaseState::Agent, Role::Viewer))
    );
    assert_eq!(
        lease_of(&cb.next().await),
        Some((LeaseState::Agent, Role::Viewer))
    );
    // Another join shares it.
    let three = crate::watch::join_hub(&state, &Principal::Dev, &id)
        .await
        .unwrap();
    assert!(three.same(&one));
    assert_eq!(opens.lock().unwrap().len(), 0);

    // A takes over (the take-over names the job); its keys, paste and mouse reach the adapter
    // and count, and its Resize too (watching in depth: the holder resizes the job); its
    // Appearance never does; B's keys never do.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    let k = |text: &str, action| {
        ToAdapter::Key(KeyInput {
            seq: None,
            key: text.into(),
            code: "KeyX".into(),
            mods: 0,
            text: Some(text.into()),
            action,
        })
    };
    while adapter.try_recv().is_ok() {}
    from(&one, &a.viewer_id, k("l", KeyAction::Press)).await;
    from(&one, &a.viewer_id, k("l", KeyAction::Release)).await;
    from(
        &one,
        &a.viewer_id,
        ToAdapter::Paste {
            text: "s\r".into(),
            seq: None,
        },
    )
    .await;
    from(&one, &a.viewer_id, ToAdapter::Resize { cols: 80, rows: 24 }).await;
    from(
        &one,
        &a.viewer_id,
        ToAdapter::Appearance(crate::swp::appearance(None, None)),
    )
    .await;
    from(&one, &b.viewer_id, k("x", KeyAction::Press)).await;
    settle(&one).await;
    let mut got = Vec::new();
    while let Ok(m) = adapter.try_recv() {
        got.push(m);
    }
    assert_eq!(
        got,
        [
            k("l", KeyAction::Press),
            k("l", KeyAction::Release),
            ToAdapter::Paste {
                text: "s\r".into(),
                seq: None
            },
            ToAdapter::Resize { cols: 80, rows: 24 },
        ]
    );
    // It ends with the agent's session: its watchers hear client_closed, and the lease its slot
    // held is released.
    agent.lease.end_watches().await;
    let reason = loop {
        if let Some(r) = closed_of(&cb.next().await) {
            break r;
        }
    };
    assert_eq!(reason, CloseReason::ClientClosed);
    let start = std::time::Instant::now();
    while agent.lease.view().state != LeaseState::Paused {
        assert!(start.elapsed() < Duration::from_secs(5), "never released");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    agent.lease.op(Op::HandBack, "dev").await;
    let (_, summary) = agent.lease.wait_returned(tokio::time::Instant::now()).await;
    assert_eq!(
        summary.unwrap()["job"],
        json!(JOB),
        "the summary names the job its watch held"
    );
    drop(events);
    // The next join opens a new watch session.
    let again = crate::watch::join_hub(&state, &Principal::Dev, &id)
        .await
        .unwrap();
    assert!(!again.same(&one));
    assert_eq!(opens.lock().unwrap().len(), 1);
    let _: Option<PlayedHub> = None;
}

/// After a `login` or `2fa` request, the output a tty
/// job writes while a person who took it over holds it is withheld from the agent's reads: from
/// its size before the take-over to its size after the holder left, open while they hold it. A
/// take-over with no request, or a `captcha` one, withholds nothing.
#[tokio::test]
async fn a_person_s_typing_after_a_login_request_is_withheld_from_the_agent() {
    use salsa_ipc::{JobRequest, JobView, WriteJob};
    use salsa_proto::control::RequestKind;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    // Its adapter's sizes are 100, 200, 300…
    let (agent, log) = state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(
        JOB,
        "bash -i",
        salsa_ipc::TtySize {
            cols: 100,
            rows: 30,
        },
    );
    let opens: Arc<std::sync::Mutex<Vec<Opened>>> = Arc::default();
    let seen = opens.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |open: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            seen.lock().unwrap().push((open.clone(), adapter, events));
            session
        }))
    });
    let id = format!("{}/{JOB}", agent.handle);
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &id)
        .await
        .unwrap();
    let (a, _ca) = join(&hub, Egress::V).await;
    let (b, _cb) = join(&hub, Egress::V).await;
    let lease = &agent.lease;
    let read = |view| {
        JobRequest::Write(WriteJob {
            job: JOB.into(),
            chars: String::new(),
            eof: false,
            signal: None,
            offset: 0,
            yield_ms: 0,
            max_output_tokens: 100,
            view,
            withheld: Vec::new(),
        })
    };
    let sizes = || {
        log.lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("size "))
            .count()
    };

    // No request: nothing is withheld, and no size is read.
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    lease.op(Op::HandBack, "dev").await;
    let r = agent.call(read(JobView::Stream)).await.unwrap();
    assert!(r.withheld.is_empty());
    assert_eq!(sizes(), 0);
    // A captcha request: nor then.
    lease
        .request("dev", RequestKind::Captcha, "pick the bridges", 600_000)
        .await
        .unwrap();
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    lease.op(Op::HandBack, "dev").await;
    assert!(lease.withheld(JOB).await.unwrap().is_empty());
    assert_eq!(sizes(), 0);

    // A login request: from the size before the take-over, open while the person holds it.
    lease
        .request("dev", RequestKind::Login, "sign in to the bank", 600_000)
        .await
        .unwrap();
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    assert_eq!(lease.withheld(JOB).await.unwrap(), [(100, u64::MAX)]);
    // Another watcher of the job takes it over: the same range goes on.
    lease.take_over("dev", &b.viewer_id).await.unwrap();
    assert_eq!(lease.withheld(JOB).await.unwrap(), [(100, u64::MAX)]);
    assert_eq!(sizes(), 1);
    // The hand-back ends it at the size as the holder leaves: already when the agent hears of
    // it, so no call of the agent's comes before its end.
    let mut changes = lease.subscribe();
    let heard = tokio::spawn({
        let lease = agent.lease.clone();
        async move {
            changes
                .wait_for(|v| v.state == LeaseState::Agent)
                .await
                .unwrap();
            lease.withheld(JOB).await.unwrap()
        }
    });
    lease.op(Op::HandBack, "dev").await;
    assert_eq!(heard.await.unwrap(), [(100, 200)]);
    assert_eq!(lease.withheld(JOB).await.unwrap(), [(100, 200)]);
    // Every read of the job carries it, and its result says so: the REST and MCP JSON, and the
    // MCP text.
    let r = agent.call(read(JobView::Stream)).await.unwrap();
    assert_eq!(r.withheld, [(100, 200)]);
    assert!(
        log.lock()
            .unwrap()
            .contains(&format!("write {JOB} withheld [(100, 200)]"))
    );
    let sc = crate::api::result_json(&r);
    assert_eq!(sc["withheld"], json!([{"from": 100, "to": 200}]));
    let text = crate::mcp::tools::body("shell_write", sc.as_object().unwrap());
    assert!(
        text.contains("[salsa: the output bytes 100 to 200 came while a person held this job for your login or 2fa request: each shows as *]"),
        "{text}"
    );

    // A 2fa request: a second range, ended by the holder's leaving (released, not handed back).
    lease
        .request(
            "dev",
            RequestKind::TwoFa,
            "the code from the phone",
            600_000,
        )
        .await
        .unwrap();
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    assert_eq!(
        lease.withheld(JOB).await.unwrap(),
        [(100, 200), (300, u64::MAX)]
    );
    lease.released(&a.viewer_id).await;
    assert_eq!(lease.view().state, LeaseState::Paused);
    assert_eq!(lease.withheld(JOB).await.unwrap(), [(100, 200), (300, 400)]);
    let r = agent.call(read(JobView::Screen)).await.unwrap();
    assert_eq!(r.withheld, [(100, 200), (300, 400)]);
    lease.op(Op::HandBack, "dev").await;
    assert_eq!(sizes(), 4);
    drop(opens);
}

/// A read that started before a person took the job
/// over for a `2fa` or `login` request (the agent's `wait_event` on it after `request_human`), and
/// is answered while they hold it or after they hand it back, gets the person's output withheld
/// all the same: its answer is read again, at once and with no input, with the lease's ranges.
#[tokio::test]
async fn a_read_waiting_across_a_take_over_hides_the_person_s_typing() {
    use salsa_ipc::{JobRequest, JobResult, JobStatus, JobView, WriteJob};
    use salsa_proto::control::RequestKind;
    type Held = (
        WriteJob,
        tokio::sync::oneshot::Sender<Result<JobResult, crate::api::ApiError>>,
    );
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, mut rx) = state.agents.insert_test_agent_with(
        "dev",
        "",
        "dev-ssh",
        crate::random_id::<12>("sh-"),
        None,
        None,
    );
    agent.note_tty_job(
        JOB,
        "bash -i",
        salsa_ipc::TtySize {
            cols: 100,
            rows: 30,
        },
    );
    // The stand-in adapter: sizes 100, 200, 300…; a read that waits (`yield_ms` > 0) is handed
    // to the test to answer; one that doesn't is answered at once, with what it withheld, and
    // logged with its input.
    let result = |head: &str, withheld: Vec<(u64, u64)>| JobResult {
        job: JOB.into(),
        status: JobStatus::Running,
        exit_code: None,
        timed_out: false,
        offset: 0,
        next_offset: 1000,
        head: head.into(),
        tail: String::new(),
        omitted: None,
        screen: None,
        withheld,
    };
    let (held_tx, mut held) = tokio::sync::mpsc::unbounded_channel::<Held>();
    let log: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let seen = log.clone();
    tokio::spawn(async move {
        let mut size = 0;
        while let Some(cmd) = rx.recv().await {
            let crate::agent::Cmd::Job { request, reply, .. } = cmd else {
                continue;
            };
            match request {
                JobRequest::Size { .. } => {
                    size += 100;
                    let _ = reply.send(Ok(JobResult {
                        offset: size,
                        next_offset: size,
                        ..result("", Vec::new())
                    }));
                }
                JobRequest::Write(w) if w.yield_ms > 0 => held_tx.send((w, reply)).unwrap(),
                JobRequest::Write(w) => {
                    seen.lock().unwrap().push(format!(
                        "read {} {:?} chars {:?} withheld {:?}",
                        w.offset, w.view, w.chars, w.withheld
                    ));
                    let _ = reply.send(Ok(result("starred", w.withheld)));
                }
                JobRequest::Run { .. } | JobRequest::Resize { .. } => {}
            }
        }
    });
    let opens: Arc<std::sync::Mutex<Vec<Opened>>> = Arc::default();
    let seen = opens.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |open: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            seen.lock().unwrap().push((open.clone(), adapter, events));
            session
        }))
    });
    let id = format!("{}/{JOB}", agent.handle);
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &id)
        .await
        .unwrap();
    let (a, _ca) = join(&hub, Egress::V).await;
    let lease = &agent.lease;
    let wait = |view, chars: &str| WriteJob {
        job: JOB.into(),
        chars: chars.into(),
        eof: false,
        signal: None,
        offset: 7,
        yield_ms: 60_000,
        max_output_tokens: 100,
        view,
        withheld: Vec::new(),
    };
    // The adapter's answer to the read that waited: the person's typing in the clear.
    let clear = |reply: tokio::sync::oneshot::Sender<_>| {
        reply
            .send(Ok(result("echo CODE918273", Vec::new())))
            .unwrap()
    };

    // request_human 2fa, then wait_event on the job: the person takes over, types and hands
    // back while it waits.
    lease
        .request("dev", RequestKind::TwoFa, "the code", 600_000)
        .await
        .unwrap();
    let call = tokio::spawn({
        let agent = agent.clone();
        async move {
            agent
                .call(JobRequest::Write(wait(JobView::Stream, "")))
                .await
        }
    });
    let (w, reply) = held.recv().await.unwrap();
    assert!(w.withheld.is_empty());
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    lease.op(Op::HandBack, "dev").await;
    assert_eq!(lease.withheld(JOB).await.unwrap(), [(100, 200)]);
    clear(reply);
    let r = call.await.unwrap().unwrap();
    assert_eq!(
        (r.head.as_str(), &r.withheld[..]),
        ("starred", &[(100, 200)][..])
    );
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["read 7 Stream chars \"\" withheld [(100, 200)]"]
    );

    // A shell_write that waits, answered while the person still holds the job: read again with
    // the range open, and its input isn't written twice.
    log.lock().unwrap().clear();
    lease
        .request("dev", RequestKind::Login, "sign in", 600_000)
        .await
        .unwrap();
    let call = tokio::spawn({
        let agent = agent.clone();
        async move {
            agent
                .call(JobRequest::Write(wait(JobView::Screen, "ls\r")))
                .await
        }
    });
    let (w, reply) = held.recv().await.unwrap();
    assert_eq!(w.withheld, [(100, 200)]);
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    clear(reply);
    let r = call.await.unwrap().unwrap();
    assert_eq!(r.withheld, [(100, 200), (300, u64::MAX)]);
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["read 7 Screen chars \"\" withheld [(100, 200), (300, 18446744073709551615)]"]
    );
    lease.op(Op::HandBack, "dev").await;

    // A read whose ranges didn't change meanwhile is answered as it was: no second read.
    log.lock().unwrap().clear();
    let call = tokio::spawn({
        let agent = agent.clone();
        async move {
            agent
                .call(JobRequest::Write(wait(JobView::Stream, "")))
                .await
        }
    });
    let (w, reply) = held.recv().await.unwrap();
    assert_eq!(w.withheld, [(100, 200), (300, 400)]);
    reply.send(Ok(result("own", w.withheld))).unwrap();
    assert_eq!(call.await.unwrap().unwrap().head, "own");
    assert!(log.lock().unwrap().is_empty());
    drop(opens);
}

/// A `Lease` event: its state, role, and its request's kind and reason.
type LeaseEvent = (LeaseState, Role, Option<(&'static str, String)>);

/// A `Lease` event's state, role and request.
fn asked_of(e: &ConnEvent) -> Option<LeaseEvent> {
    match e {
        ConnEvent::Lease { state, role, asked } => Some((
            *state,
            *role,
            asked
                .as_ref()
                .map(|a| (a.kind.as_str(), a.reason.to_string())),
        )),
        _ => None,
    }
}

/// `--dev`'s page's `agent_session_list`: `{"items": [SESSION…], "next_cursor"}`.
async fn session_list(state: &AppState) -> serde_json::Value {
    let uri: axum::http::Uri = "/api/v1/me/agent-sessions".parse().unwrap();
    let answer = crate::me_approvals_api::sessions(state, &Principal::Dev, &uri)
        .await
        .unwrap();
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}

/// The next `Lease` event `conn` gets.
async fn next_lease(conn: &mut Conn) -> LeaseEvent {
    loop {
        if let Some(l) = asked_of(&conn.next().await) {
            return l;
        }
    }
}

#[tokio::test]
async fn human_requests_are_audited_and_shown_to_watchers() {
    use salsa_proto::control::RequestKind;
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, played) = state.agents.insert_watched_desk("dev", "desk");
    let lease = &agent.lease;
    let (a, mut ca) = join(&played.hub, Egress::V).await;
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Agent, Role::Viewer, None)
    );
    let reason = "<b>Sign in</b> to the bank".to_owned();
    let login = Some(("login", reason.clone()));

    // A new request: the watcher's Lease has its kind and reason with the pause.
    let asked = lease
        .request("dev", RequestKind::Login, &reason, 600_000)
        .await
        .expect("no person holds the lease");
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Paused, Role::Viewer, login.clone())
    );
    // SESSION's request is the open one.
    let list = session_list(&state).await;
    let session = &list["items"][0];
    let keys: Vec<&String> = session.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "handle",
            "agent",
            "agent_name",
            "target",
            "kind",
            "created",
            "lease",
            "watch",
            "jobs",
            "request",
            "suspended",
            "suspended_reason"
        ]
    );
    assert_eq!(session["request"], asked.request.json());
    // The audit's entry, exactly.
    state.audit.written().await;
    let entries: Vec<_> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "session.human_request")
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (entries[0].actor.as_str(), entries[0].subject.as_str()),
        ("dev", agent.session_id().as_str())
    );
    assert_eq!(
        entries[0].detail,
        json!({"handle": agent.handle, "request": asked.request.id, "kind": "login",
            "reason": reason, "timeout_ms": 600_000})
    );

    // Taken: still open; done: gone, with the hand-back.
    lease.take_over("dev", &a.viewer_id).await.unwrap();
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Person, Role::Controller, login.clone())
    );
    lease.op(Op::HandBack, "dev").await;
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Agent, Role::Viewer, None)
    );
    let list = session_list(&state).await;
    assert_eq!(list["items"][0]["request"], serde_json::Value::Null);

    // A request while paused changes no lease, and a Lease goes all the same; so does its expiry,
    // which leaves a person's pause as it is.
    lease.op(Op::Pause, "dev").await;
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Paused, Role::Viewer, None)
    );
    let asked = lease
        .request("dev", RequestKind::TwoFa, "Enter the code", 10_000)
        .await
        .expect("no person holds the lease");
    assert_eq!(
        next_lease(&mut ca).await,
        (
            LeaseState::Paused,
            Role::Viewer,
            Some(("2fa", "Enter the code".into()))
        )
    );
    lease.expire(&asked.request.id).await;
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Paused, Role::Viewer, None)
    );
    lease.op(Op::HandBack, "dev").await;
    assert_eq!(
        next_lease(&mut ca).await,
        (LeaseState::Agent, Role::Viewer, None)
    );
    // Nothing else came: one Lease per change.
    settle(&played.hub).await;
    assert!(ca.take().iter().all(|e| asked_of(e).is_none()));

    // A tty job's watch session: its watchers hear the request too.
    let (ssh, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    ssh.note_tty_job(JOB, "bash -i", salsa_ipc::TtySize { cols: 80, rows: 24 });
    // The watch session's adapter is played; its ends are kept for the test's length.
    let opens: Arc<std::sync::Mutex<Vec<Opened>>> = Arc::default();
    let kept = opens.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |open: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            kept.lock().unwrap().push((open.clone(), adapter, events));
            session
        }))
    });
    let watch = crate::watch::join_hub(&state, &Principal::Dev, &format!("{}/{JOB}", ssh.handle))
        .await
        .unwrap();
    let (_, mut cj) = join(&watch, Egress::V).await;
    assert_eq!(
        next_lease(&mut cj).await,
        (LeaseState::Agent, Role::Viewer, None)
    );
    ssh.lease
        .request("dev", RequestKind::Approval, "Approve the deploy", 600_000)
        .await
        .expect("no person holds the lease");
    assert_eq!(
        next_lease(&mut cj).await,
        (
            LeaseState::Paused,
            Role::Viewer,
            Some(("approval", "Approve the deploy".into()))
        )
    );
    assert_eq!(opens.lock().unwrap().len(), 1);
}

/// Resizing a watched tty job's terminal: the lease holder's `Resize` reaches the watch session's
/// adapter, and the agent's session, whose adapter resizes the job on the target, and which lists
/// the job (and opens its next watch) at the new size. A watcher's resize while the agent holds
/// the lease, or another's while a person holds it, changes nothing; a size it already has
/// reaches the agent's session once.
#[tokio::test]
async fn the_lease_holder_resizes_a_watched_tty_job_and_no_one_else_does() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (agent, log) = state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(JOB, "bash -i", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let opens: Arc<std::sync::Mutex<Vec<mpsc::Receiver<ToAdapter>>>> = Arc::default();
    let seen = opens.clone();
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = events.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |_: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            seen.lock().unwrap().push(adapter);
            kept.lock().unwrap().push(events);
            session
        }))
    });
    let id = format!("{}/{JOB}", agent.handle);
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &id)
        .await
        .unwrap();
    let mut adapter = opens.lock().unwrap().pop().unwrap();
    let (a, _ca) = join(&hub, Egress::V).await;
    let (b, _cb) = join(&hub, Egress::V).await;
    let mut resizes = || {
        let mut got = Vec::new();
        while let Ok(m) = adapter.try_recv() {
            if let ToAdapter::Resize { cols, rows } = m {
                got.push((cols, rows));
            }
        }
        got
    };
    let resize = |cols, rows| ToAdapter::Resize { cols, rows };
    let resized = || {
        log.lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("resize "))
            .cloned()
            .collect::<Vec<_>>()
    };
    let listed = || {
        let j = &agent.tty_jobs()[0];
        (j.cols, j.rows)
    };
    // The agent's session handles its commands in order: one more after the resizes.
    let handled = || async {
        agent
            .call(salsa_ipc::JobRequest::Size { job: JOB.into() })
            .await
            .unwrap();
    };

    // The agent holds the lease: a watcher's resize changes nothing.
    from(&hub, &a.viewer_id, resize(120, 40)).await;
    settle(&hub).await;
    handled().await;
    assert_eq!(resizes(), []);
    assert_eq!(resized(), Vec::<String>::new());
    assert_eq!(listed(), (80, 24));

    // A takes over: B's resize changes nothing; A's resizes the job, its watch and its listing.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    from(&hub, &b.viewer_id, resize(60, 20)).await;
    from(&hub, &a.viewer_id, resize(120, 40)).await;
    from(&hub, &a.viewer_id, resize(120, 40)).await;
    settle(&hub).await;
    handled().await;
    assert_eq!(resizes(), [(120, 40), (120, 40)]);
    assert_eq!(resized(), [format!("resize {JOB} 120x40")]);
    assert_eq!(listed(), (120, 40));

    // Handed back, the job keeps its size (its next watch session opens at its listed one).
    agent.lease.op(Op::HandBack, "dev").await;
    from(&hub, &a.viewer_id, resize(100, 30)).await;
    settle(&hub).await;
    handled().await;
    assert_eq!(resizes(), []);
    assert_eq!(listed(), (120, 40));
    drop(events);
}

/// Watching in depth, through a tty job's watch session: the hub tells its adapter who holds the
/// lease at each change (`Holder`, for the holder's typeahead), and only the holder's input that
/// reaches the hub puts `--lease-idle` off; another watcher's, which the hub drops, doesn't.
#[tokio::test(start_paused = true)]
async fn a_watch_session_hears_its_holder_whose_input_puts_the_timeout_off() {
    let dir = tempfile::tempdir().unwrap();
    let config = crate::EdgeConfig {
        lease_idle: Duration::from_secs(10),
        ..dev_config(dir.path())
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(JOB, "bash -i", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let adapters: Arc<std::sync::Mutex<Vec<mpsc::Receiver<ToAdapter>>>> = Arc::default();
    let seen = adapters.clone();
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = events.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |_: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            seen.lock().unwrap().push(adapter);
            kept.lock().unwrap().push(events);
            session
        }))
    });
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &format!("{}/{JOB}", agent.handle))
        .await
        .unwrap();
    let mut adapter = adapters.lock().unwrap().pop().unwrap();
    let (a, _ca) = join(&hub, Egress::V).await;
    let (b, _cb) = join(&hub, Egress::V).await;
    let mut holders = || {
        let mut got = Vec::new();
        while let Ok(m) = adapter.try_recv() {
            if let ToAdapter::Holder { viewer_id } = m {
                got.push(viewer_id);
            }
        }
        got
    };
    let key = |text: &str| {
        ToAdapter::Key(KeyInput {
            seq: Some(1),
            key: text.into(),
            code: "KeyX".into(),
            mods: 0,
            text: Some(text.into()),
            action: KeyAction::Press,
        })
    };

    // A takes over: the adapter hears it is A's.
    agent.lease.take_over("dev", &a.viewer_id).await.unwrap();
    settle(&hub).await;
    assert_eq!(holders(), [Some(a.viewer_id.clone())]);
    // A types at 6 s, which puts the timeout off until 16 s; B's keys at 12 s reach nothing and
    // put off nothing.
    tokio::time::sleep(Duration::from_secs(6)).await;
    from(&hub, &a.viewer_id, key("l")).await;
    settle(&hub).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    from(&hub, &b.viewer_id, key("x")).await;
    settle(&hub).await;
    assert_eq!(agent.lease.view().state, LeaseState::Person);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while agent.lease.view().state != LeaseState::Agent {
        assert!(tokio::time::Instant::now() < deadline, "never timed out");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Timed out: the adapter hears no one holds it.
    settle(&hub).await;
    assert_eq!(holders(), [None]);
    drop(events);
}

/// A policy whose permit of `actions` is `@require_observer`, on every target.
fn require_observer(state: &AppState, actions: &str) {
    crate::policy_tests::set_policy(
        state,
        &format!(
            "@id(\"watched\") @require_observer permit (principal, action in [{actions}], resource);"
        ),
    );
}

/// A slot's page says it is `state` (`Visibility`), and the hub has taken it.
async fn page_is(hub: &Hub, slot: &Attach, state: Visibility) {
    hub.send(Cmd::Visibility {
        viewer_id: slot.viewer_id.clone(),
        generation: slot.generation,
        state,
    })
    .await;
    settle(hub).await;
}

/// require_observer on a desktop, over MCP and REST: an act the policy allows only while a person
/// watches is `observer_required` (retryable, audited `unobserved`, nothing sent to the desktop)
/// while no one watches the session; it works once a person's tab is attached; hiding that tab
/// (`Visibility` hidden, or away) brings the refusal back, and showing it lifts it; so does the
/// tab's connection going. An agent's own live view, whatever it says, and an admin's unlisted
/// watch are no observer. What the permit doesn't name (`observe`) never waits.
#[tokio::test]
async fn an_act_waits_for_a_person_watching_in_a_visible_tab() {
    use crate::desktop::testing::Got;
    use crate::lease::tests::{call, entries, ok, refused, rest};
    let dir = tempfile::tempdir().unwrap();
    let mut state = crate::lease::tests::dev_state(dir.path()).await;
    let token = crate::oauth::testing::TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    require_observer(
        &state,
        "Salsa::Action::\"pointer\", Salsa::Action::\"keyboard\"",
    );
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    // The session's own hub, as an agent's desktop has: its watchers attach to it.
    let off = salsa_ipc::ClipboardPolicy::from_mode("off").unwrap();
    let watched = testing::agent_desktop(
        state.audit.clone(),
        agent.lease.clone(),
        Duration::from_secs(60),
        off,
        None,
    );
    let hub = watched.hub.clone();
    agent.lease.add_hub(hub.clone());
    let h = agent.handle.clone();
    // Each act is a new one (another x): one sent again as it was would replay its result, and
    // decide nothing.
    let acts = std::sync::atomic::AtomicU16::new(0);
    let act = || {
        let x = 50 + acts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        call(
            &state,
            "act",
            json!({"handle": h, "return": "none", "space": "screen",
                "actions": [{"type": "move", "x": x, "y": 50}]}),
        )
    };
    let moved = || {
        played
            .take()
            .iter()
            .any(|g| matches!(g, Got::P(_, 50, 0, None)))
    };

    // No one watches: refused, with what to do, and nothing reaches the desktop.
    let result = act().await;
    let sc = refused(&result, "observer_required");
    assert_eq!(sc["retryable"], true);
    let message = sc["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("only while a person watches session {h}"))
            && message.contains("(required by watched)"),
        "{message}"
    );
    assert!(!moved());
    let (status, body) = rest(
        &app,
        &token,
        "POST",
        &format!("/sessions/{h}/act"),
        Some(
            json!({"actions": [{"type": "move", "x": 40, "y": 50}], "return": "none",
            "space": "screen"}),
        ),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "observer_required");
    assert_eq!(body["error"]["retryable"], true);
    assert!(!moved());
    let decided = entries(&state, "policy.decided").await;
    let unobserved: Vec<_> = decided
        .iter()
        .filter(|(_, _, d)| d["decision"] == "unobserved")
        .collect();
    assert_eq!(unobserved.len(), 2, "{decided:?}");
    assert_eq!(unobserved[0].2["action"], "pointer");
    assert_eq!(unobserved[0].2["policies"], json!(["allow", "watched"]));
    // Seeing the screen isn't what the permit names.
    ok(&call(&state, "observe", json!({"handle": h})).await);
    played.take();

    // The agent's own live view is no person, and an admin's unlisted watch tells no one.
    let (_live_conn, live) = Conn::live("dev (live view)");
    hub.join("jkt-live".into(), live, Egress::V).await.unwrap();
    let (_unlisted_conn, mut unlisted) = Conn::new();
    unlisted.unlisted = true;
    hub.join("jkt-admin".into(), unlisted, Egress::V)
        .await
        .unwrap();
    refused(&act().await, "observer_required");

    // A person watches, their tab visible: the act goes.
    let (a, _ca) = join(&hub, Egress::V).await;
    ok(&act().await);
    assert!(moved());
    // They hide the tab: refused again; away (hidden a minute) too; shown again, it goes.
    page_is(&hub, &a, Visibility::Hidden).await;
    refused(&act().await, "observer_required");
    page_is(&hub, &a, Visibility::Away).await;
    refused(&act().await, "observer_required");
    assert!(!moved());
    page_is(&hub, &a, Visibility::Visible).await;
    ok(&act().await);
    assert!(moved());
    // Their connection goes (a closed tab, or one SWP's heartbeat gave up on): refused.
    hub.send(Cmd::Detach {
        viewer_id: a.viewer_id.clone(),
        generation: a.generation,
    })
    .await;
    settle(&hub).await;
    refused(&act().await, "observer_required");
    // A watcher over stills, whose `Visibility` the hub only keeps, counts as any does.
    let (b, _cb) = join(&hub, Egress::Stills).await;
    ok(&act().await);
    assert!(moved());
    page_is(&hub, &b, Visibility::Hidden).await;
    refused(&act().await, "observer_required");
    assert!(!moved());
}

/// require_observer on a shell session: the person watches one of its tty jobs, and that watch
/// session's visible tab is the observer of the whole session. A command the policy allows only
/// while watched is refused before anyone watches, runs while the job's tab is visible, and is
/// refused again once it is hidden.
#[tokio::test]
async fn a_watched_tty_job_s_visible_tab_observes_its_session() {
    use crate::lease::tests::{call, ok, refused};
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    require_observer(&state, "Salsa::Action::\"shell.run\"");
    let (agent, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    agent.note_tty_job(JOB, "bash -i", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = events.clone();
    testing::PLAYED_WATCH.with(|p| {
        *p.borrow_mut() = Some(Box::new(move |_: &ToAdapter| {
            let (session, adapter, events) = Session::played(None);
            events
                .try_send(Event::Message(salsa_ipc::FromAdapter::Opened))
                .unwrap();
            kept.lock().unwrap().push((adapter, events));
            session
        }))
    });
    let h = agent.handle.clone();
    // Each command is a new one: one sent again as it was would replay its result.
    let runs = std::sync::atomic::AtomicU16::new(0);
    let run = || {
        let n = runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        call(
            &state,
            "shell_run",
            json!({"handle": h, "cmd": format!("echo {n}")}),
        )
    };

    refused(&run().await, "observer_required");
    let hub = crate::watch::join_hub(&state, &Principal::Dev, &format!("{h}/{JOB}"))
        .await
        .unwrap();
    // The watch session is open, with no one attached yet.
    refused(&run().await, "observer_required");
    let (a, _ca) = join(&hub, Egress::V).await;
    ok(&run().await);
    page_is(&hub, &a, Visibility::Hidden).await;
    refused(&run().await, "observer_required");
    page_is(&hub, &a, Visibility::Visible).await;
    ok(&run().await);
    drop(events);
}
