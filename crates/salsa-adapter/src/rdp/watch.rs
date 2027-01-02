//! `salsa rdp probe`'s connection: it connects to an rdp target as a
//! session does and watches its graphics for a while, with a display model of the caller's in
//! place of the edge and `salsa frame`.
//!
//! Everything a session uses is used here, and nothing is copied: [`connect::config`] and
//! [`connect::connect`] (the pin before any credential), [`gfx::Relay`] and [`gfx::Translator`]
//! with the same capability sets, and the active stage with its reactivation ([`stage`]). What
//! differs: no input is sent, each GFX frame is acknowledged as soon as the caller's model has
//! it, and the relay may have a tap, for a recording ([`super::sgfx`]).
//!
//! With [`Watch::epoch`] it re-advertises once, when half its time has
//! passed since the pipeline opened, through the session's own `NewEpoch` code
//! ([`gfx::Translator::readvertise`]), and notes what followed ([`EpochSeen`]). With
//! [`Watch::epoch_profile`] the re-advertise names another profile's sets.
//!
//! With [`Watch::window`] it measures W, the GFX frames a host sends
//! unacknowledged before it waits: a quarter of the way through its time it stops acking, for 3 s
//! or until no frame has ended for 1 s after one did, then sends every owed ack, in order, in one
//! write ([`WindowSeen`]).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_tokio::split_tokio_framed;
use salsa_ipc::{FailCode, NamedSecret, RdpTarget};
use salsa_proto::display::{DisplayMessage, EpochReason, FrameRate};

use super::stage::{self, Ended, Stage, Writer};
use super::{GFX_TIMEOUT, OPEN_TIMEOUT, connect, gfx, open_timeout, pin_mismatch};
use crate::recorder::lock;
use crate::{Failure, fail};

/// The probe opens no Display Control channel: it reports the size the host
/// gives, and never asks for another.
pub const PROBE_DISPLAY_CONTROL: bool = false;

/// What to watch.
pub struct Watch {
    pub target: RdpTarget,
    /// The target's vaulted password, which goes to CredSSP alone and is zeroized when it ends.
    /// The probe logs in with NTLM vault targets only, and tls ones (xrdp
    /// hosts: the password in the Client Info PDU).
    pub password: NamedSecret,
    /// `Ntlm` or `Tls`.
    pub auth: salsa_ipc::RdpAuth,
    /// The target's logon: Restricted Admin or delegation.
    pub logon: salsa_ipc::RdpLogon,
    /// The desktop to ask for.
    pub size: (u16, u16),
    /// How long to watch once the graphics pipeline is open.
    pub time: Duration,
    /// Where each message of the graphics channel goes first, for a recording.
    pub tap: Option<gfx::Tap>,
    /// Re-advertise once, half-way through the time, to see whether the host resets
    /// in-channel.
    pub epoch: bool,
    /// The profile whose capability sets it advertises, as a session would.
    pub profile: gfx::GfxProfile,
    /// The profile whose sets the re-advertise names (`--epoch-profile`);
    /// [`Self::profile`] unless asked otherwise.
    pub epoch_profile: gfx::GfxProfile,
    /// Hold acks back once, to measure W.
    pub window: bool,
}

/// How long the hold lasts at most, and the quiet that ends it sooner.
pub const WINDOW_HOLD: Duration = Duration::from_secs(3);
pub const WINDOW_QUIET: Duration = Duration::from_secs(1);

/// What the hold saw.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WindowSeen {
    /// From the pipeline's opening to the hold's start; `None` when the watch ended first.
    pub held_at: Option<Duration>,
    /// The hold's length (to the watch's end, if it ended during the hold).
    pub held: Option<Duration>,
    /// The most GFX frames unacknowledged at any moment of the hold.
    pub w: u64,
    /// The hold ended because no frame came for [`WINDOW_QUIET`] after one did: the host waited.
    pub stalled: bool,
    /// From the release to the next frame's end; `None` if none came before the watch ended.
    pub resumed: Option<Duration>,
}

impl WindowSeen {
    /// The report's `window`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "held_at_ms": ms(self.held_at),
            "held_ms": ms(self.held),
            "w": self.w,
            "stalled": self.stalled,
            "resumed_ms": ms(self.resumed),
        })
    }
}

/// What the adapter's code refused, as the watch's end.
fn broken(b: gfx::Broken) -> End {
    End::Failed((b.code, b.detail))
}

/// A duration in ms, to 0.1 ms.
fn ms(d: Option<Duration>) -> Option<f64> {
    d.map(|d| (d.as_secs_f64() * 10_000.0).round() / 10.0)
}

/// Where the hold is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// Not started.
    Waiting,
    /// Since `since`; the latest frame end during it, if any.
    Holding {
        since: Instant,
        last_end: Option<Instant>,
    },
    /// Released at `at`.
    Released { at: Instant },
}

/// The `--window` hold, on the caller's clock: when it starts and ends,
/// which acks may go, and what it saw. The watch drives it; so do its tests.
#[derive(Debug, Clone)]
pub struct Window {
    hold: Hold,
    pub seen: WindowSeen,
}

impl Default for Window {
    fn default() -> Self {
        Self::new()
    }
}

impl Window {
    pub fn new() -> Self {
        Self {
            hold: Hold::Waiting,
            seen: WindowSeen::default(),
        }
    }

    /// Whether acks are held now.
    pub fn holding(&self) -> bool {
        matches!(self.hold, Hold::Holding { .. })
    }

    /// When the hold next changes, for a watch whose pipeline opened at `opened` and that
    /// watches for `time`: its start a quarter of the way through, then its end, after
    /// [`WINDOW_HOLD`], or [`WINDOW_QUIET`] after a frame's end during it. `None` once released.
    pub fn due(&self, opened: Instant, time: Duration) -> Option<Instant> {
        match self.hold {
            Hold::Waiting => Some(opened + time / 4),
            Hold::Holding { since, last_end } => Some(match last_end {
                Some(end) => (since + WINDOW_HOLD).min(end + WINDOW_QUIET),
                None => since + WINDOW_HOLD,
            }),
            Hold::Released { .. } => None,
        }
    }

    /// At [`Self::due`]: starts the hold, or ends it. True when it ended: every owed ack may go.
    pub fn step(&mut self, now: Instant, opened: Instant, unacked: usize) -> bool {
        match self.hold {
            Hold::Waiting => {
                self.hold = Hold::Holding {
                    since: now,
                    last_end: None,
                };
                self.seen.held_at = Some(now.saturating_duration_since(opened));
                self.seen.w = unacked as u64;
                false
            }
            Hold::Holding { since, last_end } => {
                self.hold = Hold::Released { at: now };
                self.seen.held = Some(now.saturating_duration_since(since));
                self.seen.stalled = last_end.is_some() && now < since + WINDOW_HOLD;
                true
            }
            Hold::Released { .. } => false,
        }
    }

    /// GFX frames ended at `now`, with `unacked` frames now owed their acks.
    pub fn frames_ended(&mut self, now: Instant, unacked: usize) {
        match &mut self.hold {
            Hold::Holding { last_end, .. } => {
                *last_end = Some(now);
                self.seen.w = self.seen.w.max(unacked as u64);
            }
            Hold::Released { at } => {
                if self.seen.resumed.is_none() {
                    self.seen.resumed = Some(now.saturating_duration_since(*at));
                }
            }
            Hold::Waiting => {}
        }
    }

    /// The acks that may go now: none while holding, and otherwise every one the translator owes
    /// for frames the model has, in order, each with its QoE ack.
    pub fn take_acks(
        &self,
        translator: &mut gfx::Translator,
        frames_done: u64,
    ) -> Vec<ironrdp_egfx::pdu::GfxPdu> {
        if self.holding() {
            return Vec::new();
        }
        translator.take_acks(frames_done, 0, 0, true)
    }

    /// The watch ended at `now`: a hold still on lasted until then, and sends nothing more.
    pub fn ended(&mut self, now: Instant) {
        if let Hold::Holding { since, .. } = self.hold {
            self.seen.held = Some(now.saturating_duration_since(since));
        }
    }
}

/// What followed the re-advertise.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EpochSeen {
    /// From the pipeline's opening to the re-advertise; `None` when the watch ended first.
    pub readvertised: Option<Duration>,
    /// From the re-advertise to its confirm, and the version that confirm names.
    pub confirm: Option<Duration>,
    pub caps: Option<&'static str>,
    /// Whether a `ResetGraphics` followed the confirm; `None` when nothing came.
    pub reset: Option<bool>,
    /// From the re-advertise to the new epoch's first frame end; `None` without a reset.
    pub repaint: Option<Duration>,
    /// The profile the re-advertise asked as, and whether the confirm that
    /// answered allows AVC (it has no `AVC_DISABLED`); both `None` when no confirm came.
    pub profile: Option<&'static str>,
    pub avc: Option<bool>,
}

impl EpochSeen {
    /// The report's `epoch`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "readvertised_ms": ms(self.readvertised),
            "confirm_ms": ms(self.confirm),
            "caps": self.caps,
            "reset": self.reset,
            "repaint_ms": ms(self.repaint),
            "profile": self.profile,
            "avc": self.avc,
        })
    }
}

/// Why the watch stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// It watched for its time.
    Time,
    /// The server closed the connection.
    Closed,
    /// The adapter's code refused something: the code, and what came (never pixels).
    Failed(Failure),
    /// The caller's model refused a display message: what it said.
    Display(String),
}

/// What the watch saw.
#[derive(Debug)]
pub struct Watched {
    pub end: End,
    /// The time watched, from the first `CapabilitiesConfirm`: zero if none came.
    pub watched: Duration,
    /// From the TCP connect to the first `CapabilitiesConfirm`, and to the first `EndFrame`.
    pub connect: Option<Duration>,
    pub first_frame: Option<Duration>,
    /// The last `ResetGraphics`' size.
    pub desktop: Option<(u16, u16)>,
    /// The most GFX frames that ended within any one second.
    pub fps_max: u64,
    /// The GFX counts, once the graphics pipeline opened.
    pub gfx: Option<gfx::GfxCounts>,
    /// With [`Watch::epoch`]: what followed the re-advertise.
    pub epoch: Option<EpochSeen>,
    /// With [`Watch::window`]: what the hold saw.
    pub window: Option<WindowSeen>,
    /// xrdp hosts: the host draws without the graphics pipeline, and what its
    /// Bitmap Updates held. `None` for a host whose pipeline opened, or that drew nothing.
    pub legacy: Option<super::legacy::LegacyCounts>,
    /// The host named Windows in its Demand Active ([`connect::server_is_windows`]): a
    /// `ResetGraphics` after the re-advertise's confirm is its own, not an answer.
    pub windows: bool,
}

impl Watched {
    /// A watch that ended with `end` and saw nothing: the graphics pipeline never opened.
    pub fn unopened(end: End) -> Self {
        Self {
            end,
            watched: Duration::ZERO,
            connect: None,
            first_frame: None,
            desktop: None,
            fps_max: 0,
            gfx: None,
            epoch: None,
            window: None,
            legacy: None,
            windows: false,
        }
    }

    /// Whether the host drew: its graphics pipeline opened, or it drew without one.
    fn opened(&self) -> bool {
        self.gfx.is_some() || self.legacy.is_some()
    }

    /// The report's `ended`: `time`, `closed`, `unsupported`, `protocol` or `display` once the
    /// graphics pipeline opened; the adapter's code before, such as `certificate_mismatch`.
    pub fn ended(&self) -> &'static str {
        let opened = self.opened();
        match &self.end {
            End::Time => "time",
            End::Display(_) => "display",
            End::Closed if opened => "closed",
            End::Closed => FailCode::TargetClosed.as_str(),
            End::Failed((FailCode::TargetUnsupported, _)) if opened => "unsupported",
            End::Failed((FailCode::TargetProtocol, _)) if opened => "protocol",
            End::Failed((code, _)) => code.as_str(),
        }
    }

    /// The report's `detail`: none for `time`, and otherwise what the adapter or the model said.
    pub fn detail(&self) -> Option<String> {
        match &self.end {
            End::Time => None,
            End::Closed if self.opened() => Some("the RDP server closed the connection".to_owned()),
            End::Closed => Some(
                "the RDP server closed the connection before the graphics pipeline opened"
                    .to_owned(),
            ),
            End::Failed((_, detail)) | End::Display(detail) => Some(detail.clone()),
        }
    }
}

/// Connects on `tcp`, which was connected at `started`, and watches until the time is up, the
/// server goes away, or something is refused. Every display message the translator emits goes to
/// `display`, the caller's model, in order; an `Err` from it ends the watch.
pub async fn watch(
    tcp: tokio::net::TcpStream,
    started: Instant,
    watch: Watch,
    display: &mut dyn FnMut(&DisplayMessage) -> Result<(), String>,
) -> Watched {
    let mut watching = Watching {
        started,
        time: watch.time,
        inbox: Arc::default(),
        translator: gfx::Translator::with_profile(watch.profile),
        opened: None,
        frames_done: 0,
        rate: FrameRate::default(),
        readvertised_at: None,
        reset_seen: false,
        epoch_profile: watch.epoch_profile,
        window: watch.window.then(Window::new),
        legacy: None,
        desktop: watch.size,
        seen: Watched::unopened(End::Time),
    };
    if watch.epoch {
        watching.seen.epoch = Some(EpochSeen::default());
    }
    let end = watching.run(tcp, watch, display).await;
    let mut seen = watching.seen;
    if let Some(mut window) = watching.window {
        window.ended(Instant::now());
        seen.window = Some(window.seen);
    }
    seen.end = end;
    if let Some(opened) = watching.opened {
        seen.watched = opened.elapsed();
        match watching.legacy {
            Some(legacy) => seen.legacy = Some(legacy.counts),
            None => seen.gfx = Some(watching.translator.counts),
        }
    }
    seen
}

/// The watch ends as the stage's serving does: its time is up when the stage is stopped.
impl From<Ended> for End {
    fn from(ended: Ended) -> Self {
        match ended {
            Ended::Stopped => Self::Time,
            Ended::TargetClosed => Self::Closed,
            Ended::Failed(failure) => Self::Failed(failure),
        }
    }
}

struct Watching {
    started: Instant,
    time: Duration,
    inbox: Arc<Mutex<gfx::Inbox>>,
    translator: gfx::Translator,
    /// When the first `CapabilitiesConfirm` came.
    opened: Option<tokio::time::Instant>,
    /// The newest SWP frame the caller's model has.
    frames_done: u64,
    /// The GFX frames that ended within the last second, and the most at once: `fps_max`.
    rate: FrameRate,
    /// When the re-advertise went, and whether its `Epoch` has started.
    readvertised_at: Option<Instant>,
    reset_seen: bool,
    /// The profile the re-advertise asks as.
    epoch_profile: gfx::GfxProfile,
    /// The hold, with `--window`.
    window: Option<Window>,
    /// xrdp hosts: the display stream of a host that draws without the graphics pipeline, from
    /// its first Bitmap Update, and the desktop it draws on.
    legacy: Option<super::legacy::Legacy>,
    desktop: (u16, u16),
    seen: Watched,
}

impl Watching {
    async fn run(
        &mut self,
        tcp: tokio::net::TcpStream,
        watch: Watch,
        display: &mut dyn FnMut(&DisplayMessage) -> Result<(), String>,
    ) -> End {
        // The connection and then the GFX wait share it, a pause of the whole VM not counted.
        let mut deadline = crate::pause::Deadline::after(OPEN_TIMEOUT);
        let Watch {
            target,
            password,
            auth,
            logon,
            size,
            tap,
            ..
        } = watch;
        let relay = match tap {
            Some(tap) => gfx::Relay::tapped(self.inbox.clone(), tap),
            None => gfx::Relay::new(self.inbox.clone()),
        }
        .with_profile(watch.profile);
        let opening = async {
            let _ = tcp.set_nodelay(true);
            let local = tcp.local_addr().map_err(|e| {
                connect::ConnectFailure::Failed(fail(
                    FailCode::TargetUnreachable,
                    format!("the connected socket: {e}"),
                ))
            })?;
            let config = connect::config(&target, size.0, size.1, false, None, None);
            let login = super::credssp::Login {
                auth,
                logon,
                account: super::credssp::Account::vault(&target, password.value)
                    .map_err(connect::ConnectFailure::Failed)?,
            };
            let channels = connect::Channels {
                drdynvc: super::drdynvc(relay, PROBE_DISPLAY_CONTROL, None),
                cliprdr: None,
                rdpsnd: None,
                drive: None,
            };
            connect::connect(
                tcp,
                local,
                &target,
                config,
                channels,
                login,
                None::<super::credssp::NoKdc>,
                &super::redirect::Redirection::None,
                None,
            )
            .await
        };
        let connected = match deadline.within(opening).await {
            Ok(Ok(connected)) => connected,
            Ok(Err(connect::ConnectFailure::Mismatch { presented })) => {
                return End::Failed(pin_mismatch(&presented));
            }
            Ok(Err(connect::ConnectFailure::Failed(failure))) => return End::Failed(failure),
            // The probe dials nothing once its sandbox is on:
            // a broker's session host is probed as a target of its own.
            Ok(Err(connect::ConnectFailure::Redirected(pdu))) => {
                return End::Failed(super::redirect::unfollowed_by_probe(&pdu));
            }
            Err(_) => return End::Failed(open_timeout(false)),
        };
        self.seen.windows = connected.windows;
        self.desktop = (
            connected.result.desktop_size.width,
            connected.result.desktop_size.height,
        );
        // A watch connects with no clipboard channel: its guard is never used.
        let mut stage = Stage::new("", connected.result, super::clip::MAX_MESSAGE);
        let (mut reader, mut writer) = split_tokio_framed(connected.framed);
        let mut gfx_deadline = crate::pause::Deadline::after(GFX_TIMEOUT);
        let mut early = connected.early.into_iter();
        let end = loop {
            // What came during the connection sequence, first.
            let frame = match early.next() {
                Some(frame) => Ok(frame),
                None => {
                    // Until the pipeline opens: the graphics channel within its time of
                    // activation, then the first `CapabilitiesConfirm` by the deadline, as a
                    // session waits. Then the time to watch.
                    let opening = self.opened.is_none();
                    let gfx_waited = opening && lock(&self.inbox).channel_id.is_none();
                    let until = self.opened.map(|opened| opened + self.time);
                    // The re-advertise, half-way through the time.
                    let readvertise_at = self
                        .opened
                        .filter(|_| self.wants_readvertise())
                        .map(|opened| opened + self.time / 2);
                    // The hold's start, a quarter of the way through, then its end.
                    let hold_at = self.hold_at();
                    tokio::select! {
                        biased;
                        () = super::sleep_until_some(until) => Err(Ended::Stopped),
                        failure = super::open_expired(
                            &mut deadline,
                            &mut gfx_deadline,
                            gfx_waited,
                        ), if opening => Err(Ended::Failed(failure)),
                        () = super::sleep_until_some(readvertise_at) => {
                            match self.readvertise(&mut stage, &mut writer).await {
                                Ok(()) => continue,
                                Err(end) => break end,
                            }
                        }
                        () = super::sleep_until_some(hold_at) => {
                            match self.hold_step(&mut stage, &mut writer).await {
                                Ok(()) => continue,
                                Err(end) => break end,
                            }
                        }
                        frame = stage::read(&mut reader) => frame,
                    }
                }
            };
            let step = match frame {
                Ok((action, frame, at)) => {
                    self.frame(&mut stage, action, &frame, at, &mut writer, display)
                        .await
                }
                Err(ended) => Err(ended.into()),
            };
            if let Err(end) = step {
                break end;
            }
        };
        if end != End::Closed {
            // The server is still there: a graceful disconnect. The probe held no input.
            stage.disconnect(&mut writer, &[]).await;
        }
        end
    }

    /// One PDU from the server: through the stage, the relay's queue through the translator into
    /// the caller's model, then the acks the model's frames allow.
    async fn frame(
        &mut self,
        stage: &mut Stage,
        action: ironrdp_pdu::Action,
        frame: &[u8],
        at: Option<ironrdp_core::MonotonicInstant>,
        writer: &mut Writer,
        display: &mut dyn FnMut(&DisplayMessage) -> Result<(), String>,
    ) -> Result<(), End> {
        let framed = stage.frame(action, frame, at, writer).await?;
        if let (Some(legacy), Some((width, height))) = (&mut self.legacy, framed.desktop) {
            for m in legacy.resize(width, height).map_err(broken)? {
                self.legacy_display(&m, display)?;
            }
        }
        if framed.reactivating {
            return Ok(());
        }
        if let Some((width, height)) = framed.desktop {
            self.desktop = (width, height);
        }
        // A legacy host (xrdp hosts): its bitmaps into the caller's model, as a session's, and
        // never the graphics pipeline after them.
        self.legacy_draw(framed.drawing, framed.drawn, display)?;
        if let Some(legacy) = &mut self.legacy {
            // Its frame markers are acknowledged as soon as the caller's model has their frames.
            let acks = legacy.take_acks(legacy.frame(), true);
            if !acks.is_empty() && !stage.reactivating() {
                let encoded = stage.encode_frame_acks(&acks)?;
                stage::write(writer, &encoded).await?;
            }
            if lock(&self.inbox).channel_id.is_some() {
                return Err(End::Failed((
                    FailCode::TargetProtocol,
                    "the RDP server opened the graphics pipeline after drawing without it".into(),
                )));
            }
            if let Some(ended) = framed.ended {
                return Err(ended.into());
            }
            return Ok(());
        }
        // Everything the relay queued is translated now: a recording holds exactly the messages
        // that were translated, whenever the watch stops.
        let mut outs = Vec::new();
        let frames_before = self.translator.counts.frames;
        let relayed = gfx::drain(&self.inbox, &mut self.translator, &mut outs);
        let now = Instant::now();
        for out in outs {
            match out {
                // The probe's model is salsa frame's: it draws RemoteFX too.
                gfx::Out::FramedOnly => {}
                gfx::Out::Opened { .. } => {
                    self.opened = Some(tokio::time::Instant::now());
                    self.seen.connect = Some(self.started.elapsed());
                }
                gfx::Out::Confirmed { caps } => {
                    if let (Some(at), Some(seen)) = (self.readvertised_at, &mut self.seen.epoch)
                        && seen.confirm.is_none()
                    {
                        seen.confirm = Some(now.duration_since(at));
                        seen.caps = Some(gfx::version_name(caps));
                        // The translator checked the confirm as the profile asked for.
                        seen.profile = Some(self.epoch_profile.name());
                        seen.avc = Some(self.translator.counts.avc);
                    }
                }
                gfx::Out::EpochAnswer { started } => {
                    if let Some(seen) = &mut self.seen.epoch
                        && seen.reset.is_none()
                    {
                        seen.reset = Some(started);
                    }
                }
                gfx::Out::Display(m) => {
                    if let DisplayMessage::Layout { width, height } = m {
                        self.seen.desktop = Some((width, height));
                    }
                    display(&m).map_err(End::Display)?;
                    match m {
                        DisplayMessage::Epoch {
                            reason: EpochReason::Reset,
                            ..
                        } => self.reset_seen = true,
                        DisplayMessage::FrameEnd { frame } => {
                            self.frames_done = frame;
                            if self.reset_seen
                                && let (Some(at), Some(seen)) =
                                    (self.readvertised_at, &mut self.seen.epoch)
                                && seen.repaint.is_none()
                            {
                                seen.repaint = Some(now.duration_since(at));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        // A re-advertise whose confirm never came: its frames are acked as usual.
        let _ = self.translator.confirm_expired(now);
        self.count_frames(frames_before);
        relayed.map_err(|broken| End::Failed((broken.code, broken.detail)))?;
        if let Some(ended) = framed.ended {
            return Err(ended.into());
        }
        self.send_acks(stage, writer).await
    }

    /// A PDU's drawing updates (xrdp hosts), as a session's ([`super::legacy`]): the first, before
    /// the graphics pipeline opened, makes the host a legacy one, and the watch's time starts.
    /// After the pipeline opened they are dropped, as a session drops them.
    fn legacy_draw(
        &mut self,
        drawing: bool,
        drawn: Vec<super::legacy::Drawn>,
        display: &mut dyn FnMut(&DisplayMessage) -> Result<(), String>,
    ) -> Result<(), End> {
        if !drawing {
            return Ok(());
        }
        if self.legacy.is_none() {
            if self.opened.is_some() || lock(&self.inbox).channel_id.is_some() {
                return Ok(());
            }
            let (width, height) = self.desktop;
            let (legacy, start) = super::legacy::Legacy::start(width, height).map_err(broken)?;
            self.legacy = Some(legacy);
            self.opened = Some(tokio::time::Instant::now());
            self.seen.connect = Some(self.started.elapsed());
            for m in &start {
                self.legacy_display(m, display)?;
            }
        }
        let legacy = self.legacy.as_mut().expect("made above");
        let frames_before = legacy.frame();
        let messages = legacy.draw(drawn).map_err(broken)?;
        let ended = legacy.frame() - frames_before;
        for m in &messages {
            self.legacy_display(m, display)?;
        }
        if ended > 0 {
            if self.seen.first_frame.is_none() {
                self.seen.first_frame = Some(self.started.elapsed());
            }
            self.rate.ended(Instant::now(), ended);
            self.seen.fps_max = self.rate.max;
        }
        Ok(())
    }

    /// One of a legacy host's display messages into the caller's model.
    fn legacy_display(
        &mut self,
        m: &DisplayMessage,
        display: &mut dyn FnMut(&DisplayMessage) -> Result<(), String>,
    ) -> Result<(), End> {
        if let DisplayMessage::Layout { width, height } = *m {
            self.seen.desktop = Some((width, height));
        }
        display(m).map_err(End::Display)
    }

    /// One ack a GFX frame, in order, once the model has the frame: every ack owed,
    /// in one write.
    async fn send_acks(&mut self, stage: &mut Stage, writer: &mut Writer) -> Result<(), End> {
        // During the hold, the translator keeps owing them.
        let acks = match &self.window {
            Some(window) => window.take_acks(&mut self.translator, self.frames_done),
            None => self.translator.take_acks(self.frames_done, 0, 0, true),
        };
        if acks.is_empty() {
            return Ok(());
        }
        let Some(channel_id) = lock(&self.inbox).channel_id else {
            return Ok(());
        };
        let encoded = stage.encode_gfx(channel_id, acks)?;
        Ok(stage::write(writer, &encoded).await?)
    }

    /// When the hold next changes.
    fn hold_at(&self) -> Option<tokio::time::Instant> {
        let opened = self.opened?.into_std();
        let at = self.window.as_ref()?.due(opened, self.time)?;
        Some(tokio::time::Instant::from_std(at))
    }

    /// Starts the hold, or ends it: then every owed ack goes, in order, in one write.
    async fn hold_step(&mut self, stage: &mut Stage, writer: &mut Writer) -> Result<(), End> {
        let (Some(window), Some(opened)) = (&mut self.window, self.opened) else {
            return Ok(());
        };
        if window.step(Instant::now(), opened.into_std(), self.translator.unacked()) {
            self.send_acks(stage, writer).await?;
        }
        Ok(())
    }

    /// Whether the watch still has its re-advertise to make.
    fn wants_readvertise(&self) -> bool {
        self.seen.epoch.is_some() && self.readvertised_at.is_none()
    }

    /// The re-advertise, through the session's own code. A pipeline that
    /// can't take one has the watch note none.
    async fn readvertise(&mut self, stage: &mut Stage, writer: &mut Writer) -> Result<(), End> {
        let now = Instant::now();
        self.readvertised_at = Some(now);
        let profile = self.epoch_profile;
        let Some(encoded) =
            super::readvertise(&self.inbox, &mut self.translator, stage, profile, now)?
        else {
            return Ok(());
        };
        if let (Some(seen), Some(opened)) = (&mut self.seen.epoch, self.opened) {
            seen.readvertised = Some(opened.elapsed());
        }
        Ok(stage::write(writer, &encoded).await?)
    }

    /// Notes the GFX frames that ended since `before`: the first one's time, and the most within
    /// any one second.
    fn count_frames(&mut self, before: u64) {
        let ended = self.translator.counts.frames.saturating_sub(before);
        if ended == 0 {
            return;
        }
        let now = Instant::now();
        if self.seen.first_frame.is_none() {
            self.seen.first_frame = Some(self.started.elapsed());
        }
        // The hold's latest frame end and W, or the first end after the release.
        if let Some(window) = &mut self.window {
            window.frames_ended(now, self.translator.unacked());
        }
        self.rate.ended(now, ended);
        self.seen.fps_max = self.rate.max;
    }
}

/// A few lines for a person, from a report's JSON (the probe's, or a replay's): the GFX version
/// and the desktop's size; the frames; each codec with its count; the commands seen; and why it
/// ended. `what` names the target, or the recording.
pub fn summary(what: &str, report: &serde_json::Value) -> String {
    use std::fmt::Write as _;
    let gfx = &report["gfx"];
    let mut out = String::new();
    let _ = write!(out, "{what}: ");
    let legacy = &report["legacy"];
    match gfx["caps"].as_str() {
        Some(caps) => {
            let _ = write!(out, "GFX {caps}");
        }
        // xrdp hosts: a legacy host's session is full, served as V.
        None if legacy.is_object() => {
            out.push_str(
                "draws without the graphics pipeline (Bitmap Updates or surface bits: served as V)",
            );
        }
        None => out.push_str("the graphics pipeline didn't open"),
    }
    if let (Some(w), Some(h)) = (
        report["desktop"]["width"].as_u64(),
        report["desktop"]["height"].as_u64(),
    ) {
        let _ = write!(out, ", desktop {w}x{h}");
    }
    out.push('\n');
    if gfx.is_object() {
        let _ = write!(out, "frames: {}", gfx["frames"]);
        if let Some(fps) = report["fps_max"].as_u64() {
            let _ = write!(out, " (at most {fps} in a second)");
        }
        if let Some(messages) = report["messages"].as_u64() {
            let _ = write!(out, " in {messages} messages");
        }
        out.push('\n');
        let list = |counts: &serde_json::Value, bytes: Option<&serde_json::Value>| -> String {
            let Some(counts) = counts.as_object().filter(|c| !c.is_empty()) else {
                return "none".to_owned();
            };
            counts
                .iter()
                .map(|(name, n)| match bytes.and_then(|b| b[name].as_u64()) {
                    Some(bytes) => format!("{name} {n} ({bytes} bytes)"),
                    None => format!("{name} {n}"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let _ = writeln!(
            out,
            "codecs: {}",
            list(&gfx["codecs"], Some(&gfx["codec_bytes"]))
        );
        // The profile advertised, and what the host made of it.
        match (report["profile"].as_str(), gfx["avc"].as_bool()) {
            (Some("video"), Some(true)) => out.push_str("profile: video (the host allows AVC)\n"),
            (Some("video"), _) => out.push_str("profile: video (the host declined AVC)\n"),
            (Some(profile), _) => {
                let _ = writeln!(out, "profile: {profile}");
            }
            (None, _) => {}
        }
        let h264 = &gfx["h264"];
        if let Some(views) = h264["views"].as_u64().filter(|&n| n > 0) {
            let _ = writeln!(
                out,
                "h264: {}, {views} views ({} IDR)",
                h264["codec"].as_str().unwrap_or("?"),
                h264["idr"]
            );
        }
        let _ = writeln!(out, "commands: {}", list(&gfx["commands"], None));
    }
    if legacy.is_object() {
        let bitmaps = &legacy["bitmaps"];
        let _ = write!(out, "frames: {}", legacy["frames"]);
        if let Some(fps) = report["fps_max"].as_u64() {
            let _ = write!(out, " (at most {fps} in a second)");
        }
        let _ = writeln!(
            out,
            "\nbitmaps: interleaved {}, planar {}, uncompressed {} ({} bytes; {} repaints dropped)",
            bitmaps["interleaved"],
            bitmaps["planar"],
            bitmaps["uncompressed"],
            legacy["bytes"],
            legacy["repeats"]
        );
        // RemoteFX and NSCodec.
        let bits = &legacy["surface_bits"];
        let _ = writeln!(
            out,
            "surface bits: remotefx {}, nscodec {} ({} frames acknowledged)",
            bits["remotefx"], bits["nscodec"], legacy["acks"]
        );
    }
    // What followed the re-advertise.
    let epoch = &report["epoch"];
    if epoch.is_object() {
        let caps = epoch["caps"].as_str().unwrap_or("?");
        let ms = epoch["repaint_ms"].as_f64().unwrap_or(f64::NAN);
        match epoch["reset"].as_bool() {
            // Windows doesn't reset on a re-advertise,
            // so a reset that followed one is its own, such as its first logon's.
            Some(true) if report["windows"].as_bool() == Some(true) => {
                let _ = write!(
                    out,
                    "epoch: no in-channel reset ({caps} confirmed; the reset that followed, \
                     repainted in {ms:.0} ms, was Windows' own)"
                );
            }
            Some(true) => {
                let _ = write!(
                    out,
                    "epoch: reset in-channel ({caps}), repainted in {ms:.0} ms"
                );
            }
            Some(false) => {
                let _ = write!(
                    out,
                    "epoch: no in-channel reset ({caps} confirmed, then drawing went on)"
                );
            }
            None => out.push_str("epoch: no answer"),
        }
        // Asked as another profile, what the confirm allowed.
        if let (Some(asked), Some(avc)) = (epoch["profile"].as_str(), epoch["avc"].as_bool())
            && Some(asked) != report["profile"].as_str()
        {
            let allowed = if avc {
                "the confirm allows AVC"
            } else {
                "the confirm keeps AVC_DISABLED"
            };
            let _ = write!(out, "; asked as {asked}: {allowed}");
        }
        out.push('\n');
    }
    // The window.
    let window = &report["window"];
    if window.is_object() {
        let w = window["w"].as_u64().unwrap_or(0);
        let _ = write!(out, "window: {w} frames unacknowledged");
        if window["stalled"].as_bool() == Some(true) {
            out.push_str(", then the host waited");
        } else {
            let held = window["held_ms"].as_f64().unwrap_or(0.0);
            let _ = write!(out, " in {held:.0} ms, and the host didn't wait");
        }
        match window["resumed_ms"].as_f64() {
            Some(resumed) => {
                let _ = writeln!(out, ", resumed in {resumed:.0} ms");
            }
            None => out.push_str(", no frame after the release\n"),
        }
    }
    let _ = write!(out, "ended: {}", report["ended"].as_str().unwrap_or("?"));
    if let Some(detail) = report["detail"].as_str() {
        let _ = write!(out, " ({detail})");
    }
    out.push('\n');
    out
}
