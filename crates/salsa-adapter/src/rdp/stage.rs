//! The connected RDP session's active stage: IronRDP's `ActiveStage`, the server's PDUs through
//! it, and a reactivation followed to its end. A session ([`super::Serve`]) and
//! `salsa rdp probe` ([`super::watch`]) both read the server through this, so the probe follows a
//! host exactly as a session would.
//!
//! - **Reactivation:** after a Deactivate All, the io channel's PDUs go to IronRDP's activation
//!   sequence until it is finalized, and other PDUs to the active stage. The graphics channel and
//!   its state carry on. The sequence is driven as a connect's is ([`reactivate`]): after each of
//!   the server's PDUs, every step of the client's own that waits for none goes at once, so the
//!   client's Synchronize, Control and Font List follow its Confirm Active without a word from
//!   the server. xrdp says nothing after its Demand Active until it has them (its
//!   `libxrdp_reset`, at every change of the desktop's size), where Windows and FreeRDP's
//!   servers speak first.
//! - **IronRDP's framebuffer** is 1 × 1: nothing here draws in it. The graphics pipeline's
//!   commands go to the relay ([`super::gfx`]), and the adapter decodes nothing (D1).

use std::time::Duration;

use ironrdp_connector::connection_activation::{
    ConnectionActivationFactory, ConnectionActivationSequence, ConnectionActivationState,
};
use ironrdp_connector::{ConnectionResult, Sequence as _};
use ironrdp_core::{MonotonicInstant, WriteBuf};
use ironrdp_dvc::DrdynvcClient;
use ironrdp_egfx::pdu::GfxPdu;
use ironrdp_pdu::Action;
use ironrdp_pdu::input::fast_path::FastPathInputEvent;
use ironrdp_pdu::mcs::{DisconnectProviderUltimatum, DisconnectReason, McsMessage};
use ironrdp_pdu::rdp::capability_sets::InputFlags;
use ironrdp_pdu::rdp::session_info::ServerAutoReconnect;
use ironrdp_pdu::x224::X224;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_svc::ChannelFlags;
use ironrdp_tokio::FramedWrite as _;
use ironrdp_tokio::bytes::BytesMut;
use salsa_ipc::FailCode;

use super::autodetect::{Autodetect, Intercepted};
use super::bulk::{Bulk, SLICE};
use super::clip::{self, Admit, Guard};
use super::drive::{self, DriveChannel};
use super::sound::{self, Sound};
use super::{connect, cursor, dvc, input};
use crate::{Failure, fail};

/// The most steps of its own a (re)activation takes after one PDU of the server's: the Confirm
/// Active's four (Synchronize, Control Cooperate, Request Control, Font List), and room.
const OWN_STEPS: usize = 8;

/// The most put together of a message on a static channel whose messages are short: one of
/// DRDYNVC's is at most 1,600 bytes (MS-RDPEDYC 2.2.3), and this leaves room for a host that
/// fills a whole chunk, of up to 16,256.
const MAX_SMALL: usize = 64 * 1024;

/// One PDU of the server's through a reactivation's `sequence`, then every step of the client's
/// own that waits for no PDU, as IronRDP's connector is driven at a connect (its
/// `next_pdu_hint`: none where the client is to send). The frames to write, in order; a Confirm
/// Active says it supports auto-reconnect, as the connect's does ([`connect::auto_reconnect_supported`]).
pub(super) fn reactivate(
    sequence: &mut ConnectionActivationSequence,
    frame: &[u8],
    at: Option<MonotonicInstant>,
) -> ironrdp_connector::ConnectorResult<Vec<Vec<u8>>> {
    let mut frames = Vec::new();
    let mut buf = WriteBuf::new();
    if sequence.step(frame, at, &mut buf)?.size().is_some() {
        let confirm = connect::auto_reconnect_supported(buf.filled());
        frames.push(confirm.unwrap_or_else(|| buf.filled().to_vec()));
    }
    for _ in 0..OWN_STEPS {
        if sequence.next_pdu_hint().is_some() || sequence.state().is_terminal() {
            break;
        }
        let mut buf = WriteBuf::new();
        if sequence.step_no_input(&mut buf)?.size().is_some() {
            frames.push(buf.filled().to_vec());
        }
    }
    Ok(frames)
}

/// How long the graceful disconnect may take: the adapter exits within 2 s of `Shutdown`.
const DISCONNECT_TIMEOUT: Duration = Duration::from_millis(500);
/// The most bytes that wait for the host while it is still read ([`Stage::behind`]).
const MAX_BACKLOG: usize = 16 * 1024 * 1024;

pub type Stream = connect::Tls<tokio::net::TcpStream>;
pub type Reader = ironrdp_tokio::TokioFramed<tokio::io::ReadHalf<Stream>>;
pub type Writer = ironrdp_tokio::TokioFramed<tokio::io::WriteHalf<Stream>>;

/// How serving the connection ended.
#[derive(Debug)]
pub enum Ended {
    /// `Shutdown`, the recorder, or the edge went away; or the probe's time was up.
    Stopped,
    /// The server closed the connection or disconnected.
    TargetClosed,
    /// The session must end with this code.
    Failed(Failure),
}

/// How a session ended that the server disconnected for `reason`. IronRDP gives the server's error
/// info as its description alone.
pub(super) fn terminated(reason: &str) -> Ended {
    use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode};
    let elsewhere =
        ErrorInfo::ProtocolIndependentCode(ProtocolIndependentCode::DisconnectedByOtherconnection);
    if reason == elsewhere.description() {
        return Ended::Failed(fail(
            FailCode::SignedInElsewhere,
            "the target's account signed in from somewhere else, which ended this session",
        ));
    }
    Ended::TargetClosed
}

/// What one round of serving decided.
pub type Step<T = ()> = Result<T, Ended>;

/// What one PDU from the server left for whoever serves the connection.
#[derive(Debug, Default)]
pub struct Framed {
    /// The PDU belonged to a reactivation: the active stage didn't see it.
    pub reactivating: bool,
    /// The reactivation finished with this PDU.
    pub reactivated: bool,
    /// The pointer the server set, if it set one.
    pub pointer: Option<cursor::Pointer>,
    /// The server ended the connection with this PDU: what the graphics relay queued before it
    /// is still served first.
    pub ended: Option<Ended>,
    /// The PDU began a clipboard message too large to read: it was dropped, unread.
    pub clip_too_large: bool,
    /// The PDU was the Save Session Info logon notification.
    pub logged_on: bool,
    /// A legacy host's bitmaps, surface bits and frame ends that the PDU completed, in order
    /// ([`super::legacy`]).
    pub drawn: Vec<super::legacy::Drawn>,
    /// The PDU held a drawing update, or a fragment of one: a host that draws without the
    /// graphics pipeline.
    pub drawing: bool,
    /// The desktop's size, when a reactivation finished with this PDU.
    pub desktop: Option<(u16, u16)>,
    /// The host's Auto-Reconnect Cookie, from a Save Session Info PDU: what an ARC reconnect
    /// presents ([`super::reconnect`]).
    pub cookie: Option<ServerAutoReconnect>,
}

/// The active stage, and a reactivation in progress.
pub struct Stage {
    /// The session's id for the log; empty for the probe, which logs nothing.
    id: String,
    stage: ActiveStage,
    /// IronRDP's framebuffer, which nothing here draws in: 1 × 1.
    image: DecodedImage,
    io_channel_id: u16,
    user_channel_id: u16,
    /// The share's id, which a reactivation may change: share data PDUs carry it.
    share_id: u32,
    /// The server's General capability set has `suppressOutputSupport`.
    suppress_output_support: bool,
    activation: ConnectionActivationFactory,
    /// A Deactivate All's reactivation in progress.
    reactivating: Option<ConnectionActivationSequence>,
    /// The clipboard channel's guard, when the session has that channel.
    clip_guard: Option<Guard>,
    /// The clipboard's channel, when the session has it.
    clip_channel: Option<u16>,
    /// The drive's channel and its guard, when the session has one.
    drive_channel: Option<u16>,
    drive_guard: Option<Guard>,
    /// The sound's channel, and RDPDR's in a session with sound and no drive: a message too large
    /// for either is dropped.
    small_guards: Vec<Guard>,
    /// What of the files' channels waits to be written ([`bulk`](super::bulk)).
    bulk: Bulk,
    /// Data for a dynamic channel that isn't open is dropped ([`dvc`]).
    dvc_guard: Option<dvc::Guard>,
    /// And a message there that is longer than any ends the session.
    dvc_size: Option<Guard>,
    /// The server's input capabilities have `INPUT_FLAG_UNICODE`: it takes Unicode key events.
    unicode_input: bool,
    /// And `INPUT_FLAG_MOUSE_RELATIVE`: it takes relative mouse events (pointer lock).
    relative_input: bool,
    /// The continuous autodetect requests, answered from the person's link.
    autodetect: Autodetect,
    /// The fast path's drawing updates, taken out before IronRDP sees them (legacy hosts).
    splitter: super::legacy::Splitter,
}

impl Stage {
    /// `clip_max` is the largest clipboard message the session's policy lets through
    /// ([`super::clip::Clip::max_message`]).
    pub fn new(id: &str, result: ConnectionResult, clip_max: usize) -> Self {
        let ConnectionResult {
            io_channel_id,
            user_channel_id,
            message_channel_id,
            share_id,
            static_channels,
            enable_server_pointer,
            pointer_software_rendering,
            activation_factory,
            compression_type,
            input_flags,
            suppress_output_support,
            ..
        } = result;
        let clip_channel =
            static_channels.get_channel_id_by_type::<ironrdp_cliprdr::CliprdrClient>();
        let clip_guard = clip_channel.map(|channel| Guard::new(channel, clip_max));
        let drive_channel = static_channels.get_channel_id_by_type::<DriveChannel>();
        let drive_guard = drive_channel.map(|channel| Guard::new(channel, drive::MAX_MESSAGE));
        // With no sound to play, nothing on its channel is put together.
        let small_guards = [
            (
                static_channels.get_channel_id_by_type::<Sound>(),
                sound::MAX_MESSAGE,
            ),
            (
                static_channels.get_channel_id_by_type::<drive::NoSound>(),
                0,
            ),
            (
                static_channels.get_channel_id_by_type::<ironrdp_rdpdr::Rdpdr>(),
                MAX_SMALL,
            ),
        ]
        .into_iter()
        .filter_map(|(channel, max)| Some(Guard::new(channel?, max)))
        .collect();
        let dvc_size = static_channels
            .get_channel_id_by_type::<DrdynvcClient>()
            .map(|channel| Guard::new(channel, MAX_SMALL));
        let dvc_guard = static_channels
            .get_channel_id_by_type::<DrdynvcClient>()
            .map(dvc::Guard::new);
        let autodetect = Autodetect::new(message_channel_id, user_channel_id);
        let stage = ActiveStageBuilder {
            static_channels,
            user_channel_id,
            io_channel_id,
            message_channel_id,
            share_id,
            compression_type,
            enable_server_pointer,
            pointer_software_rendering,
        }
        .build();
        Self {
            id: id.to_owned(),
            stage,
            image: DecodedImage::new(
                ironrdp_graphics::image_processing::PixelFormat::RgbA32,
                1,
                1,
            ),
            io_channel_id,
            user_channel_id,
            share_id,
            suppress_output_support,
            activation: activation_factory,
            reactivating: None,
            clip_guard,
            clip_channel,
            drive_channel,
            drive_guard,
            small_guards,
            bulk: Bulk::default(),
            dvc_guard,
            dvc_size,
            unicode_input: input_flags.contains(InputFlags::UNICODE),
            relative_input: input_flags.contains(InputFlags::MOUSE_RELATIVE),
            autodetect,
            splitter: super::legacy::Splitter::default(),
        }
    }

    /// The session's autodetect: its link, its report, and the answers that wait.
    pub fn autodetect(&mut self) -> &mut Autodetect {
        &mut self.autodetect
    }

    /// When the next autodetect answer that waits is due.
    pub fn autodetect_next(&self) -> Option<std::time::Instant> {
        self.autodetect.due()
    }

    /// Writes the autodetect answers due by now.
    pub async fn autodetect_due(&mut self, writer: &mut Writer) -> Step {
        for answer in self.autodetect.take_due(std::time::Instant::now()) {
            write(writer, &answer).await?;
        }
        Ok(())
    }

    /// Whether the server takes Unicode keyboard events.
    pub fn unicode_input(&self) -> bool {
        self.unicode_input
    }

    /// Whether the server takes relative mouse events.
    pub fn relative_input(&self) -> bool {
        self.relative_input
    }

    /// The session's clipboard processor, if the clipboard channel was attached.
    pub fn cliprdr(&mut self) -> Option<&mut ironrdp_cliprdr::CliprdrClient> {
        self.stage.get_svc_processor_mut()
    }

    /// Writes clipboard-channel messages to the server, or has them wait behind a file's bytes.
    pub async fn send_clip(
        &mut self,
        messages: Vec<ironrdp_svc::SvcMessage>,
        writer: &mut Writer,
    ) -> Step {
        let encoded = self
            .stage
            .process_svc_processor_messages::<ironrdp_cliprdr::CliprdrClient>(messages.into())
            .map_err(|e| {
                Ended::Failed(fail(
                    FailCode::Internal,
                    format!("encoding a clipboard message: {e}"),
                ))
            })?;
        self.send_on(self.clip_channel, encoded, writer).await
    }

    /// Writes the drive's messages to the server, or has them wait behind a file's bytes.
    pub async fn send_drive(
        &mut self,
        messages: Vec<ironrdp_svc::SvcMessage>,
        writer: &mut Writer,
    ) -> Step {
        let encoded = self
            .stage
            .process_svc_processor_messages::<DriveChannel>(messages.into())
            .map_err(|e| {
                Ended::Failed(fail(
                    FailCode::Internal,
                    format!("encoding a drive message: {e}"),
                ))
            })?;
        self.send_on(self.drive_channel, encoded, writer).await
    }

    /// Writes a static channel's encoded messages: at once, unless they are long, or some of its
    /// own wait already ([`Self::write_bulk`]).
    async fn send_on(
        &mut self,
        channel: Option<u16>,
        encoded: Vec<u8>,
        writer: &mut Writer,
    ) -> Step {
        match channel {
            Some(channel) if encoded.len() > SLICE || self.bulk.holds(channel) => {
                self.bulk.push(channel, encoded);
                Ok(())
            }
            _ if encoded.is_empty() => Ok(()),
            _ => write(writer, &encoded).await,
        }
    }

    /// The bytes of files that wait to be written.
    pub fn backlog(&self) -> usize {
        self.bulk.len()
    }

    /// A host that asks and doesn't read: it is read no more until it has taken some of its answers.
    pub fn behind(&self) -> bool {
        self.bulk.len() > MAX_BACKLOG
    }

    /// Whether [`Self::write_bulk`] has something to write. Nothing goes while the server
    /// reactivates.
    pub fn bulk_waits(&self) -> bool {
        !self.bulk.is_empty() && self.reactivating.is_none()
    }

    /// Writes the next slice of what waits.
    pub async fn write_bulk(&mut self, writer: &mut Writer) -> Step {
        match self.bulk.next() {
            Some(slice) => write(writer, &slice).await,
            None => Ok(()),
        }
    }

    /// The files' static channel `frame` came on, if it is one: what it is answered with goes
    /// behind what waits there.
    fn file_channel(&self, action: Action, frame: &[u8]) -> Option<u16> {
        if action != Action::X224 || (self.clip_channel, self.drive_channel) == (None, None) {
            return None;
        }
        let ctx = ironrdp_pdu::mcs::decode_send_data_indication(frame).ok()?;
        let channel = Some(ctx.channel_id);
        channel.filter(|_| channel == self.clip_channel || channel == self.drive_channel)
    }

    /// Whether the server takes Suppress Output PDUs.
    pub fn suppress_output_support(&self) -> bool {
        self.suppress_output_support
    }

    /// A Suppress Output PDU, as bytes for the server.
    pub fn encode_suppress_output(
        &self,
        pdu: ironrdp_pdu::rdp::suppress_output::SuppressOutputPdu,
    ) -> Step<Vec<u8>> {
        super::suppress::encode(self.user_channel_id, self.io_channel_id, self.share_id, pdu)
            .map_err(|e| {
                Ended::Failed(fail(
                    FailCode::Internal,
                    format!("encoding Suppress Output: {e}"),
                ))
            })
    }

    /// Frame Acknowledge PDUs for a legacy host's frames, in order, as
    /// bytes for the server.
    pub fn encode_frame_acks(&self, ids: &[u32]) -> Step<Vec<u8>> {
        use ironrdp_pdu::codecs::rfx::FrameAcknowledgePdu;
        use ironrdp_pdu::rdp::headers::{ShareDataPdu, encode_share_data};
        let mut buf = ironrdp_core::WriteBuf::new();
        for &frame_id in ids {
            encode_share_data(
                self.user_channel_id,
                self.io_channel_id,
                self.share_id,
                ShareDataPdu::FrameAcknowledge(FrameAcknowledgePdu { frame_id }),
                &mut buf,
            )
            .map_err(|e| {
                Ended::Failed(fail(
                    FailCode::Internal,
                    format!("encoding Frame Acknowledge: {e}"),
                ))
            })?;
        }
        Ok(buf.into_inner())
    }

    /// Whether a reactivation is in progress: input waits for its end.
    pub fn reactivating(&self) -> bool {
        self.reactivating.is_some()
    }

    /// One PDU from the server: the stage's answers are written, and the rest is returned.
    pub async fn frame(
        &mut self,
        action: Action,
        frame: &[u8],
        at: Option<MonotonicInstant>,
        writer: &mut Writer,
    ) -> Step<Framed> {
        // The continuous autodetect requests are answered from the person's link, not by
        // IronRDP from the target leg's.
        match self
            .autodetect
            .frame(action, frame, std::time::Instant::now())
        {
            Intercepted::Pass => {}
            Intercepted::Answered(answer) => {
                if let Some(answer) = answer {
                    write(writer, &answer).await?;
                }
                return Ok(Framed::default());
            }
        }
        if self.reactivating.is_some() && action == Action::X224 && self.on_io_channel(frame) {
            return self.reactivation_step(frame, at, writer).await;
        }
        // The clipboard channel's chunks are bounded before IronRDP reassembles them: a message
        // declared too large is dropped unread.
        if action == Action::X224
            && let Some(guard) = &mut self.clip_guard
        {
            match guard.admit(frame) {
                Admit::Pass => {}
                Admit::Drop => return Ok(Framed::default()),
                Admit::TooLarge { data_response } => {
                    if data_response && let Some(cliprdr) = self.cliprdr() {
                        clip::fail_data_response(cliprdr);
                    }
                    return Ok(Framed {
                        clip_too_large: true,
                        ..Framed::default()
                    });
                }
                Admit::Violation => {
                    return Err(Ended::Failed(fail(
                        FailCode::TargetProtocol,
                        "the RDP server's clipboard message outgrew its declared length",
                    )));
                }
            }
        }
        if action == Action::X224
            && self
                .small_guards
                .iter_mut()
                .any(|guard| guard.admit(frame) != Admit::Pass)
        {
            return Ok(Framed::default());
        }
        // The drive's too: a write too large to put together goes to it in parts, and any other
        // request as large is refused.
        if action == Action::X224
            && let Some(guard) = &mut self.drive_guard
        {
            let verdict = guard.admit(frame);
            let chunk = || {
                let ctx = ironrdp_pdu::mcs::decode_send_data_indication(frame).ok()?;
                Some(ctx.user_data)
            };
            let drive = self.stage.get_svc_processor_mut::<DriveChannel>();
            match verdict {
                Admit::Pass => {}
                Admit::Drop => {
                    if let (Some(drive), Some(chunk)) = (drive, chunk()) {
                        drive.go_on_large(chunk);
                    }
                    return Ok(Framed::default());
                }
                Admit::TooLarge { .. } => {
                    if let (Some(drive), Some(chunk)) = (drive, chunk())
                        && !drive.begin_large(chunk)
                        && let Some(refusal) = chunk.get(8..).and_then(drive::refuse)
                    {
                        self.send_drive(vec![refusal], writer).await?;
                    }
                    return Ok(Framed::default());
                }
                Admit::Violation => {
                    return Err(Ended::Failed(fail(
                        FailCode::TargetProtocol,
                        "the RDP server's drive message outgrew its declared length",
                    )));
                }
            }
        }
        // Data for a dynamic channel the client refused, or never had, is dropped: IronRDP would
        // end the session on it.
        if action == Action::X224
            && let Some(guard) = &mut self.dvc_guard
        {
            let stage = &mut self.stage;
            let open = |id| {
                stage
                    .get_svc_processor::<DrdynvcClient>()
                    .is_some_and(|d| dvc::open(d, id))
            };
            if !guard.admit(frame, open) {
                return Ok(Framed::default());
            }
        }
        if action == Action::X224
            && let Some(guard) = &mut self.dvc_size
            && guard.admit(frame) != Admit::Pass
        {
            return Err(Ended::Failed(fail(
                FailCode::TargetProtocol,
                "the RDP server sent a dynamic channel message longer than any",
            )));
        }
        // A legacy host's drawing updates come out of the fast path here: IronRDP would decode
        // them (D1). What else the PDU held goes on. The slow path's Bitmap Updates (xrdp hosts)
        // come out whole.
        let mut framed = Framed::default();
        if action == Action::X224
            && let Some(drawn) =
                super::legacy::slow_path(frame, self.io_channel_id).map_err(super::failed)?
        {
            framed.drawn = drawn;
            framed.drawing = true;
            return Ok(framed);
        }
        let rest;
        let frame = if action == Action::FastPath {
            let split = self.splitter.split(frame).map_err(super::failed)?;
            framed.drawn = split.drawn;
            framed.drawing = split.drawing;
            match split.rest {
                None => frame,
                Some(r) if r.is_empty() => return Ok(framed),
                Some(r) => {
                    rest = r;
                    &rest[..]
                }
            }
        } else {
            frame
        };
        let channel = self.file_channel(action, frame);
        let outputs = self
            .stage
            .process(&mut self.image, action, frame, at)
            .map_err(|e| {
                Ended::Failed(fail(
                    FailCode::TargetProtocol,
                    format!("the RDP server's PDU: {}", e.report()),
                ))
            })?;
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(bytes) => {
                    self.send_on(channel, bytes, writer).await?;
                }
                ActiveStageOutput::PointerDefault => {
                    framed.pointer = Some(cursor::Pointer::Default);
                }
                ActiveStageOutput::PointerHidden => framed.pointer = Some(cursor::Pointer::Hidden),
                ActiveStageOutput::PointerBitmap(p) => {
                    framed.pointer = Some(cursor::Pointer::Bitmap(p));
                }
                ActiveStageOutput::Terminate(reason) => {
                    tracing::info!(session = %self.id, reason = %reason.description(), "the RDP server disconnected");
                    framed.ended = Some(terminated(&reason.description()));
                }
                ActiveStageOutput::DeactivateAll => {
                    tracing::debug!(session = %self.id, "deactivate all: reactivating");
                    self.reactivating = Some(self.activation.create());
                }
                ActiveStageOutput::ServerRedirection(_) => {
                    framed.ended = Some(Ended::Failed(fail(
                        FailCode::TargetUnsupported,
                        "the RDP server redirected the session once it was open, which Salsa doesn't follow (a broker's redirect at the login is followed to its session hosts)",
                    )));
                }
                // What Windows says of the sign-in after CredSSP, for the log alone: it reports a
                // refused one (Restricted Admin for a non-administrator) with neither, so a
                // session ends on neither.
                ActiveStageOutput::LogonErrors(errors) => {
                    tracing::info!(session = %self.id, notice = ?errors.error_type, data = ?errors.error_data, "rdp logon notice");
                }
                ActiveStageOutput::SaveSessionInfo {
                    logon_complete: true,
                } => {
                    tracing::info!(session = %self.id, "rdp logon complete");
                    framed.logged_on = true;
                }
                ActiveStageOutput::AutoReconnectCookie(cookie) => {
                    tracing::info!(session = %self.id, logon_id = cookie.logon_id, "rdp auto-reconnect cookie");
                    framed.cookie = Some(cookie);
                }
                _ => {}
            }
        }
        Ok(framed)
    }

    /// Whether an X.224 frame is on the io channel: the activation sequence's.
    fn on_io_channel(&self, frame: &[u8]) -> bool {
        ironrdp_pdu::mcs::decode_send_data_indication(frame)
            .is_ok_and(|ctx| ctx.channel_id == self.io_channel_id)
    }

    /// One io-channel PDU of a reactivation.
    async fn reactivation_step(
        &mut self,
        frame: &[u8],
        at: Option<MonotonicInstant>,
        writer: &mut Writer,
    ) -> Step<Framed> {
        let sequence = self.reactivating.as_mut().expect("reactivating");
        let frames = reactivate(sequence, frame, at).map_err(|e| {
            Ended::Failed(fail(
                FailCode::TargetProtocol,
                format!("the RDP server's reactivation: {}", e.report()),
            ))
        })?;
        for frame in &frames {
            write(writer, frame).await?;
        }
        let mut framed = Framed {
            reactivating: true,
            ..Framed::default()
        };
        match sequence.connection_activation_state() {
            ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                input_flags,
                static_channel_chunk_size,
                enable_server_pointer,
                pointer_software_rendering,
                suppress_output_support,
                ..
            } => {
                if !self.stage.reactivate(
                    self.io_channel_id,
                    self.user_channel_id,
                    share_id,
                    enable_server_pointer,
                    pointer_software_rendering,
                    static_channel_chunk_size,
                ) {
                    return Err(Ended::Failed(fail(
                        FailCode::TargetProtocol,
                        "the RDP server's reactivation: an invalid channel chunk size",
                    )));
                }
                self.reactivating = None;
                self.unicode_input = input_flags.contains(InputFlags::UNICODE);
                self.relative_input = input_flags.contains(InputFlags::MOUSE_RELATIVE);
                self.share_id = share_id;
                self.suppress_output_support = suppress_output_support;
                tracing::info!(
                    session = %self.id,
                    width = desktop_size.width,
                    height = desktop_size.height,
                    "rdp reactivated"
                );
                framed.reactivated = true;
                framed.desktop = Some((desktop_size.width, desktop_size.height));
                Ok(framed)
            }
            ConnectionActivationState::Redirected { .. } => Err(Ended::Failed(fail(
                FailCode::TargetUnsupported,
                "the RDP server redirected the session once it was open, which Salsa doesn't follow (a broker's redirect at the login is followed to its session hosts)",
            ))),
            _ => Ok(framed),
        }
    }

    /// The Display Control channel's caps, once the host sent them: `None` before, and
    /// in a session without the channel.
    pub fn display_control_caps(&self) -> Option<super::disp::Caps> {
        self.stage
            .display_control_capabilities()
            .map(|c| super::disp::Caps {
                monitors: c.max_num_monitors(),
                area: c.max_monitor_area(),
            })
    }

    /// A monitor layout for `size` on the Display Control channel ([`super::disp::encode_layout`]),
    /// as bytes for the server: through the active stage, as the graphics channel's PDUs go.
    pub fn encode_display_layout(&mut self, size: super::disp::Size) -> Step<Vec<u8>> {
        use ironrdp_displaycontrol::client::DisplayControlClient;
        let failed = |e: &dyn std::fmt::Display| {
            Ended::Failed(fail(
                FailCode::Internal,
                format!("encoding a monitor layout: {e}"),
            ))
        };
        let svc = {
            let Some(dvc) = self.stage.get_dvc::<DisplayControlClient>() else {
                return Err(failed(&"the Display Control channel isn't open"));
            };
            super::disp::encode_layout(dvc.processor(), dvc.channel_id(), size)
                .map_err(|e| failed(&e))?
        };
        self.stage.encode_dvc_messages(svc).map_err(|e| failed(&e))
    }

    /// Client GFX PDUs for the graphics channel (acks, and a re-advertise), as bytes for
    /// the server.
    pub fn encode_gfx(
        &mut self,
        channel_id: u32,
        pdus: impl IntoIterator<Item = GfxPdu>,
    ) -> Step<Vec<u8>> {
        let messages: Vec<ironrdp_dvc::DvcMessage> = pdus
            .into_iter()
            .map(|pdu| Box::new(pdu) as ironrdp_dvc::DvcMessage)
            .collect();
        let failed = |e: &dyn std::fmt::Display| {
            Ended::Failed(fail(FailCode::Internal, format!("encoding GFX PDUs: {e}")))
        };
        let svc = ironrdp_dvc::encode_dvc_messages(channel_id, messages, ChannelFlags::empty())
            .map_err(|e| failed(&e))?;
        self.stage.encode_dvc_messages(svc).map_err(|e| failed(&e))
    }

    /// The connection's end from this side: `release` (the input still held, for a session whose
    /// server takes input now), then a graceful disconnect (MCS Disconnect Provider Ultimatum),
    /// within [`DISCONNECT_TIMEOUT`].
    pub async fn disconnect(&mut self, writer: &mut Writer, release: &[FastPathInputEvent]) {
        let ultimatum = ironrdp_core::encode_vec(&X224(McsMessage::DisconnectProviderUltimatum(
            DisconnectProviderUltimatum::from_reason(DisconnectReason::UserRequested),
        )));
        let _ = tokio::time::timeout(DISCONNECT_TIMEOUT, async {
            if self.reactivating.is_none() {
                for frame in input::encode(release) {
                    writer.write_all(&frame).await?;
                }
            }
            if let Ok(ultimatum) = ultimatum {
                writer.write_all(&ultimatum).await?;
            }
            std::io::Result::Ok(())
        })
        .await;
    }
}

/// The server's next PDU. Its going away (a close, or a reset: its process killed, say) is
/// [`Ended::TargetClosed`].
pub async fn read(reader: &mut Reader) -> Step<(Action, BytesMut, Option<MonotonicInstant>)> {
    match reader.read_pdu().await {
        Ok((action, frame)) => Ok((action, frame, reader.last_read_at())),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
            ) =>
        {
            Err(Ended::TargetClosed)
        }
        Err(e) => Err(Ended::Failed(fail(
            FailCode::TargetProtocol,
            format!("reading from the RDP server: {e}"),
        ))),
    }
}

/// Writes one frame to the server; a failed write ends the session as the server's close.
pub async fn write(writer: &mut Writer, frame: &[u8]) -> Step {
    writer
        .write_all(frame)
        .await
        .map_err(|_| Ended::TargetClosed)
}
