//! Hubs whose adapter and display processes a test plays: what the hub sends
//! them comes out of receivers, and the test sends the adapter's events.

use std::cell::RefCell;

use salsa_ipc::encode::ToEncode;

use super::*;

/// Makes a played session from the adapter's first message.
pub(crate) type PlayWatch = Box<dyn FnMut(&ToAdapter) -> Session>;

thread_local! {
    /// Makes [`open_watch`]'s session instead of the supervisor: given the adapter's first
    /// message, a played session (a `#[tokio::test]` runs on one thread).
    pub(crate) static PLAYED_WATCH: RefCell<Option<PlayWatch>> = RefCell::new(None);
    /// The `[recording] audit_track` of the desktops this thread's tests make next.
    pub(crate) static AUDIT_TRACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the desktops this thread's tests make next are kept for the next edge, as a
    /// person's on a target of the inventory is.
    pub(crate) static KEEPABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The `[recording] checkpoints` of the desktops this thread's tests make next.
    pub(crate) static CHECKPOINTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the lean desktops this thread's tests make next launched lean for want of a place
    /// in the frame budget.
    pub(crate) static LEAN_FOR_ROOM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The GFX profile of the desktops this thread's tests make next; none by default.
    pub(crate) static PROFILE: std::cell::Cell<Option<GfxProfile>> = const { std::cell::Cell::new(None) };
    /// Whether the agents' desktops this thread's tests make next are rdp ones, and whether their
    /// hubs force `Epoch`s; vnc ones by default.
    pub(crate) static AGENT_RDP: std::cell::Cell<Option<crate::epochs::RdpEpochs>> = const { std::cell::Cell::new(None) };
    /// Whether the floor of the agents' desktops this thread's tests make next is a vnc one's, on
    /// its adapter's requests; an rdp one's by default, on its acks.
    pub(crate) static ON_REQUESTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A hub the test plays.
pub(crate) struct PlayedHub {
    pub(crate) hub: Hub,
    /// What the hub sends the adapter.
    pub(crate) adapter: mpsc::Receiver<ToAdapter>,
    /// The adapter's events.
    pub(crate) events: mpsc::Sender<Event>,
    pub(crate) encode: Option<mpsc::UnboundedReceiver<ToEncode>>,
    /// What the hub sends `salsa frame`, where the helper doesn't return it apart.
    pub(crate) frame: Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
    /// An agent's desktop's side.
    pub(crate) agent: Option<AgentLink>,
    /// The played display's [`crate::display::DisplayLink::id`], which its failures name; 0
    /// with none.
    pub(crate) link: u64,
}

impl PlayedHub {
    /// What the hub sent the adapter so far, input only (pointer, keys, scancodes, terminal
    /// input).
    pub(crate) fn inputs(&mut self) -> Vec<ToAdapter> {
        let mut out = Vec::new();
        while let Ok(m) = self.adapter.try_recv() {
            if matches!(
                m,
                ToAdapter::Pointer(_)
                    | ToAdapter::KeySym { .. }
                    | ToAdapter::Scancode { .. }
                    | ToAdapter::Sync { .. }
                    | ToAdapter::Key(_)
                    | ToAdapter::Paste { .. }
                    | ToAdapter::Mouse(_)
                    | ToAdapter::Focus(_)
                    | ToAdapter::Resize { .. }
                    | ToAdapter::DesktopResize { .. }
                    | ToAdapter::Appearance(_)
            ) {
                out.push(m);
            }
        }
        out
    }

    /// What the hub sent `salsa encode` so far.
    pub(crate) fn encoded(&mut self) -> Vec<ToEncode> {
        let mut out = Vec::new();
        if let Some(rx) = self.encode.as_mut() {
            while let Ok(m) = rx.try_recv() {
                out.push(m);
            }
        }
        out
    }
}

fn audited(audit: Arc<crate::audit::Audit>) -> Audited {
    Audited {
        audit,
        db: None,
        target: "t".into(),
        ssh_user: String::new(),
    }
}

/// An agent's open vnc desktop session's hub (an rdp one under [`AGENT_RDP`]), as [`open_agent`]
/// makes one, watched under `lease`, on a target whose clipboard policy is `clipboard`: its encoder
/// held, and no slot. With `floor`, a desktop's ack floor ([`ON_REQUESTS`]), `floor` saying whether its
/// recording is paced.
pub(crate) fn agent_desktop(
    audit: Arc<crate::audit::Audit>,
    lease: Arc<crate::lease::Lease>,
    grace: Duration,
    clipboard: ClipboardPolicy,
    floor: Option<bool>,
) -> PlayedHub {
    let (display, frame, encode) = crate::display::DisplayLink::played();
    let link = display.id;
    let (mut session, adapter, events) = Session::played(Some(display));
    session.opened = true;
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let rdp = AGENT_RDP.with(std::cell::Cell::get);
    let hub = Hub::new(tx, "dev", rdp.is_some(), false);
    let gate = Gate::new(clipboard);
    let mut task = HubTask::new(session, hub.clone(), rx, audited(audit), true, Some(gate));
    task.epochs_mode = rdp.unwrap_or_default();
    task.epochs = crate::epochs::Epochs::new(Instant::now(), task.epochs_mode);
    let (events_tx, agent_events) = mpsc::unbounded_channel();
    let (composed_tx, composed) = watch::channel(None);
    let screen = Arc::new(crate::settle::Screen::default());
    task.floor = floor.map(|paced| {
        if ON_REQUESTS.with(std::cell::Cell::get) {
            crate::hub_floor::Floor::on_requests(paced, &screen.full_rate)
        } else {
            crate::hub_floor::Floor::new(paced, screen.full_rate.subscribe())
        }
    });
    task.alive = (rdp.is_none() && floor.is_some()).then(|| screen.alive.questions());
    task.agent = Some(AgentSide {
        events: events_tx,
        composed: composed_tx,
        screen: screen.clone(),
    });
    task.watched = Some(Watched::new(lease, None, grace));
    tokio::spawn(task.run(String::new()));
    PlayedHub {
        hub,
        adapter,
        events,
        encode: Some(encode),
        frame: Some(frame),
        agent: Some(AgentLink {
            events: agent_events,
            composed,
            screen,
        }),
        link,
    }
}

/// A tls target's rdp desktop session's hub, as
/// [`open`] or (`agent`) [`open_agent`] makes one, not opened yet: its adapter, played, says
/// nothing until the test does, and its sign-in holds the `Opened` it sends. A person's has its
/// opener's slot attached with `egress` on `link`; an agent's has none. The frame receiver gets
/// what the hub sends `salsa frame`.
pub(crate) fn tls_desktop(
    audit: Arc<crate::audit::Audit>,
    egress: Egress,
    link: Link,
    agent: bool,
) -> (
    PlayedHub,
    String,
    mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>,
) {
    let (display, frame, encode) = crate::display::DisplayLink::played();
    let link_id = display.id;
    let (session, adapter, events) = Session::played(Some(display));
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let hub = Hub::new(tx, "dev", true, false);
    let gate = Gate::new(ClipboardPolicy::from_mode("off").expect("off is a mode"));
    let mut task = HubTask::new(session, hub.clone(), rx, audited(audit), true, Some(gate));
    task.signin = Some(super::signin::SignIn::default());
    task.next_number = 2;
    let controller = if agent { String::new() } else { viewer_id() };
    let agent = agent.then(|| {
        let (events_tx, agent_events) = mpsc::unbounded_channel();
        let (composed_tx, composed) = watch::channel(None);
        let screen = Arc::new(crate::settle::Screen::default());
        task.agent = Some(AgentSide {
            events: events_tx,
            composed: composed_tx,
            screen: screen.clone(),
        });
        AgentLink {
            events: agent_events,
            composed,
            screen,
        }
    });
    if agent.is_none() {
        task.slots = HashMap::from([(
            controller.clone(),
            Slot::new(Role::Controller, "key".into(), (1, link), true, egress, 1),
        )]);
    }
    tokio::spawn(task.run(controller.clone()));
    (
        PlayedHub {
            hub,
            adapter,
            events,
            encode: Some(encode),
            frame: None,
            agent,
            link: link_id,
        },
        controller,
        frame,
    )
}

/// A person's rdp desktop session's hub, as [`open`] makes one, opened: `full`, with its
/// display processes played, or `lean`, without; its opener's slot attached with `egress` on
/// `link`. The frame receiver gets what the hub sends `salsa frame`.
pub(crate) async fn rdp_desktop(
    audit: Arc<crate::audit::Audit>,
    lean: bool,
    egress: Egress,
    link: Link,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    rdp_desktop_lingering(audit, lean, egress, link, Duration::from_secs(60)).await
}

/// [`rdp_desktop`], lingering `linger` without a viewer.
pub(crate) async fn rdp_desktop_lingering(
    audit: Arc<crate::audit::Audit>,
    lean: bool,
    egress: Egress,
    link: Link,
    linger: Duration,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    rdp_desktop_opened(audit, lean, egress, link, linger, Vec::new()).await
}

/// [`rdp_desktop_lingering`], whose adapter sends `before` (a `Login`, say) before `Opened`.
pub(crate) async fn rdp_desktop_opened(
    audit: Arc<crate::audit::Audit>,
    lean: bool,
    egress: Egress,
    link: Link,
    linger: Duration,
    before: Vec<FromAdapter>,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    let off = crate::epochs::RdpEpochs::Off;
    rdp_desktop_with(audit, lean, egress, link, linger, before, off).await
}

/// [`rdp_desktop_opened`] of a host whose readiness is `epochs`; the others' makes no `Epoch`
/// (`Off`).
pub(crate) async fn rdp_desktop_with(
    audit: Arc<crate::audit::Audit>,
    lean: bool,
    egress: Egress,
    link: Link,
    linger: Duration,
    before: Vec<FromAdapter>,
    epochs: crate::epochs::RdpEpochs,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    desktop_with(
        true, audit, lean, egress, link, linger, before, epochs, None, None,
    )
    .await
}

/// A person's lean rdp desktop whose host resets in-channel, opened over
/// passthrough on `link`: a joiner promotes it. Its first promotion's display processes are
/// played ([`PlayedHub::frame`] and its encoder's); a later one finds none, and fails. With
/// `ledger`, the promotion takes a place in it.
pub(crate) async fn promotable_desktop(
    audit: Arc<crate::audit::Audit>,
    link: Link,
    ledger: Option<Arc<crate::budget::Ledger>>,
) -> (PlayedHub, String) {
    let (display, frame, encode) = crate::display::DisplayLink::played();
    let link_id = display.id;
    let (mut played, controller, _) = desktop_with(
        true,
        audit,
        true,
        Egress::Passthrough,
        link,
        Duration::from_secs(60),
        Vec::new(),
        crate::epochs::RdpEpochs::InChannel,
        None,
        Some((display, ledger)),
    )
    .await;
    played.frame = Some(frame);
    played.encode = Some(encode);
    played.link = link_id;
    (played, controller)
}

/// [`rdp_desktop_with`], of an rdp target or (`rdp` false) a vnc one.
#[allow(clippy::too_many_arguments)]
async fn desktop_with(
    rdp: bool,
    audit: Arc<crate::audit::Audit>,
    lean: bool,
    egress: Egress,
    link: Link,
    linger: Duration,
    before: Vec<FromAdapter>,
    epochs: crate::epochs::RdpEpochs,
    budget: Option<crate::budget::Place>,
    promote: Option<(
        crate::display::DisplayLink,
        Option<Arc<crate::budget::Ledger>>,
    )>,
) -> (
    PlayedHub,
    String,
    Option<mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>>,
) {
    let mut link_id = 0;
    let (display, frame) = if lean {
        (None, None)
    } else {
        let (display, frame, encode) = crate::display::DisplayLink::played();
        link_id = display.id;
        (Some((display, encode)), Some(frame))
    };
    let (display, encode) = match display {
        Some((d, e)) => (Some(d), Some(e)),
        None => (None, None),
    };
    let (mut session, adapter, events) = Session::played(display);
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let mut hub = Hub::new(tx, "dev", rdp, lean);
    let ledger = match promote {
        Some((display, ledger)) => {
            session.played_display = Some(display);
            hub.promotable = true;
            ledger
        }
        None => None,
    };
    let gate = Gate::new(ClipboardPolicy::from_mode("off").expect("off is a mode"));
    let id = session.id.clone();
    let mut task = HubTask::new(session, hub.clone(), rx, audited(audit), true, Some(gate));
    task.linger = linger;
    task.epochs_mode = person_epochs(rdp, true, epochs);
    task.promote.ledger = ledger;
    task.promote.for_room = lean && LEAN_FOR_ROOM.with(std::cell::Cell::get);
    task.next_number = 2;
    task.set_budget(budget);
    task.keepable = KEEPABLE.with(std::cell::Cell::get);
    task.audit_track = !lean && AUDIT_TRACK.with(std::cell::Cell::get);
    task.checkpoints = !lean && CHECKPOINTS.with(std::cell::Cell::get);
    task.profile = PROFILE.with(std::cell::Cell::get);
    let registry = task.registry.clone();
    let controller = viewer_id();
    // Served as `open` serves it: a vnc opener that asks for passthrough gets V.
    let (served, _) = open_served(rdp, egress, RdpClass::Full, false).unwrap_or((egress, lean));
    let mut opener = Slot::new(Role::Controller, "key".into(), (1, link), true, served, 1);
    opener.asked = egress;
    task.slots = HashMap::from([(controller.clone(), opener)]);
    tokio::spawn(task.run(controller.clone()));
    // The adapter opens the session: it is audited, and the opener hears `Opened`. The hub reads
    // its commands and the adapter's events in either order, so this waits until it has handled
    // `Opened` (the session is in its registry): a test's commands then come after it.
    for message in before {
        events
            .send(Event::Message(message))
            .await
            .expect("the hub runs");
    }
    events
        .send(Event::Message(FromAdapter::Opened))
        .await
        .expect("the hub runs");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !registry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&id)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the hub didn't open"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    (
        PlayedHub {
            hub,
            adapter,
            events,
            encode,
            frame: None,
            agent: None,
            link: link_id,
        },
        controller,
        frame,
    )
}

/// A played display a restart gets: its id, and what the hub sends its `salsa frame` and its
/// `salsa encode`.
pub(crate) struct NextDisplay {
    pub(crate) id: u64,
    pub(crate) frame: mpsc::UnboundedReceiver<salsa_ipc::frame::ToFrame>,
    pub(crate) encode: mpsc::UnboundedReceiver<ToEncode>,
}

/// A person's full desktop session's hub, opened, as [`vnc_desktop`] (or, `rdp`, an rdp one
/// whose target resets as `epochs` says), whose display, when it fails, restarts as the next
/// one: its opener's slot attached with `egress` on `link`.
pub(crate) async fn restartable_desktop(
    audit: Arc<crate::audit::Audit>,
    rdp: bool,
    epochs: crate::epochs::RdpEpochs,
    egress: Egress,
    link: Link,
) -> (PlayedHub, String, NextDisplay) {
    let (display, frame, encode) = crate::display::DisplayLink::played();
    let next = NextDisplay {
        id: display.id,
        frame,
        encode,
    };
    let (mut played, controller, frame) = desktop_with(
        rdp,
        audit,
        false,
        egress,
        link,
        Duration::from_secs(60),
        Vec::new(),
        epochs,
        None,
        Some((display, None)),
    )
    .await;
    played.frame = frame;
    (played, controller, next)
}

/// A person's vnc desktop session's hub, as [`open`] makes one, opened, with its display
/// processes played: its opener's slot attached with `egress` on `link`. The frame receiver is in
/// the [`PlayedHub`].
pub(crate) async fn vnc_desktop(
    audit: Arc<crate::audit::Audit>,
    egress: Egress,
    link: Link,
) -> (PlayedHub, String) {
    vnc_desktop_budgeted(audit, egress, link, None).await
}

/// [`vnc_desktop`], holding `budget`, its place in a frame budget.
pub(crate) async fn vnc_desktop_budgeted(
    audit: Arc<crate::audit::Audit>,
    egress: Egress,
    link: Link,
    budget: Option<crate::budget::Place>,
) -> (PlayedHub, String) {
    let off = crate::epochs::RdpEpochs::Off;
    let linger = Duration::from_secs(60);
    let (mut played, controller, frame) = desktop_with(
        false,
        audit,
        false,
        egress,
        link,
        linger,
        Vec::new(),
        off,
        budget,
        None,
    )
    .await;
    played.frame = frame;
    (played, controller)
}

/// A person's vnc desktop session's hub, opened by `owner` and registered in `registry` (an app
/// state's sessions), with its display processes played: its opener's slot attached on `link`
/// (for the tests of turning a user off).
pub(crate) async fn owned_vnc_desktop(
    audit: Arc<crate::audit::Audit>,
    link: Link,
    owner: &str,
    registry: Registry,
) -> PlayedHub {
    let (display, frame, encode) = crate::display::DisplayLink::played();
    let link_id = display.id;
    let (session, adapter, events) = Session::played(Some(display));
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let hub = Hub::new(tx, owner, false, false);
    let gate = Gate::new(ClipboardPolicy::from_mode("off").expect("off is a mode"));
    let id = session.id.clone();
    let mut task = HubTask::new(session, hub.clone(), rx, audited(audit), true, Some(gate));
    task.linger = Duration::from_secs(60);
    task.next_number = 2;
    task.registry = registry.clone();
    let controller = viewer_id();
    task.slots = HashMap::from([(
        controller.clone(),
        Slot::new(
            Role::Controller,
            "key".into(),
            (1, link),
            true,
            Egress::Rects,
            1,
        ),
    )]);
    tokio::spawn(task.run(controller));
    events
        .send(Event::Message(FromAdapter::Opened))
        .await
        .expect("the hub runs");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !registry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&id)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the hub didn't open"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    PlayedHub {
        hub,
        adapter,
        events,
        encode: Some(encode),
        frame: Some(frame),
        agent: None,
        link: link_id,
    }
}

/// A connection's end of a link.
pub(crate) struct Conn {
    pub(crate) events: mpsc::UnboundedReceiver<ConnEvent>,
    /// The bytes the hub counts queued for this connection (a test sets it to play congestion).
    pub(crate) queued: Arc<Gauge>,
    /// The link's sound frames not yet taken, which this takes away from as a connection does.
    audio_queued: Arc<AtomicU64>,
}

impl Conn {
    pub(crate) fn new() -> (Self, Link) {
        let (tx, events) = mpsc::unbounded_channel();
        let audio_queued = Arc::new(AtomicU64::new(0));
        let queued: Arc<Gauge> = Arc::default();
        let link = Link {
            events: tx,
            queued: queued.clone(),
            transport: crate::hub::Transport::default(),
            audio: None,
            audio_queued: audio_queued.clone(),
            name: "dev".into(),
            live: false,
            embed: None,
            unlisted: false,
            owner: false,
            video_received: false,
            exact: false,
            screen: false,
            exact_zstd: false,
            video: salsa_proto::video::VideoCodecs::ALL,
        };
        (
            Self {
                events,
                queued,
                audio_queued,
            },
            link,
        )
    }

    /// A WebTransport connection's: the watch rung's droppable access units come to it for
    /// frame streams of their own (README §3a).
    pub(crate) fn webtransport() -> (Self, Link) {
        let (conn, link) = Self::new();
        (
            conn,
            Link {
                transport: crate::hub::Transport::WebTransport {
                    path: Arc::default(),
                    frame_streams: Arc::default(),
                },
                ..link
            },
        )
    }

    /// A connection whose principal is listed as `name`.
    pub(crate) fn named(name: &str) -> (Self, Link) {
        let (conn, link) = Self::new();
        (
            conn,
            Link {
                name: name.into(),
                ..link
            },
        )
    }

    /// A live view's connection, from `/swp/live`, listed as `name`.
    pub(crate) fn live(name: &str) -> (Self, Link) {
        let (conn, link) = Self::new();
        (
            conn,
            Link {
                name: name.into(),
                live: true,
                ..link
            },
        )
    }

    /// A connection whose attachment asked for sound.
    pub(crate) fn with_audio() -> (Self, Link) {
        Self::with_codec(salsa_proto::control::AudioCodec::Opus)
    }

    /// A connection whose attachment asked for sound in `codec` (AAC passthrough: `aac`).
    pub(crate) fn with_codec(codec: salsa_proto::control::AudioCodec) -> (Self, Link) {
        let (conn, link) = Self::new();
        (
            conn,
            Link {
                audio: Some(codec),
                ..link
            },
        )
    }

    /// The events the hub sent so far.
    pub(crate) fn take(&mut self) -> Vec<ConnEvent> {
        let mut out = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            out.push(self.took(e));
        }
        out
    }

    /// An event this connection takes: a sound frame leaves its link's count.
    fn took(&self, e: ConnEvent) -> ConnEvent {
        if matches!(e, ConnEvent::Audio(_)) {
            self.audio_queued.fetch_sub(1, Ordering::Relaxed);
        }
        e
    }

    /// The next event, within 5 s.
    pub(crate) async fn next(&mut self) -> ConnEvent {
        let e = tokio::time::timeout(Duration::from_secs(5), self.events.recv())
            .await
            .expect("an event in time")
            .expect("the hub is there");
        self.took(e)
    }
}

/// Waits until the hub has handled everything queued before now: a round trip through it.
pub(crate) async fn settle(hub: &Hub) {
    let _ = hub.watching("nobody").await;
}

/// The cursor positions among a connection's events.
pub(crate) fn positions(events: &[ConnEvent]) -> Vec<(u16, u16)> {
    let mut out = Vec::new();
    for e in events {
        if let ConnEvent::Desktop(messages, _) = e {
            for (channel, payload) in messages {
                if *channel == CURSOR
                    && let Ok(salsa_proto::cursor::CursorMessage::CursorPosition { x, y }) =
                        salsa_proto::cursor::CursorMessage::decode(payload)
                {
                    out.push((x, y));
                }
            }
        }
    }
    out
}
