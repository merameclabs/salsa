//! A person's RDP session's sound: RDPSND, through `ironrdp-rdpsnd`, with
//! the host's PCM made into 20 ms Opus frames for the edge, or the host's AAC passed through.
//!
//! - **The channels** exist in a person's session alone: an agent's, and `salsa rdp probe`'s
//!   connection, have none, and keep `INFO_NOAUDIOPLAYBACK` ([`super::connect::config`]). RDPSND
//!   comes two ways, and the host picks: the static channel ([`Sound`]), and the dynamic
//!   `AUDIO_PLAYBACK_DVC` with `AUDIO_PLAYBACK_LOSSY_DVC` ([`SoundDvcs`]), which Windows 8 and
//!   later use alone, never falling back to the static one (Windows Server
//!   2025 asked for them again and again, and closed the first when the second was refused).
//!   The formats are negotiated on the first; the second carries only waves, unconfirmed. Each
//!   takes the same PDUs as the static channel, and all feed the one [`Audio`].
//! - **Formats** ([`choose`]): the host's `WAVE_FORMAT_PCM` of 16 bits, 1 or 2 channels and
//!   8,000–48,000 Hz, 48 kHz stereo first, then 44.1 kHz stereo, then by rate from the highest,
//!   stereo before mono. Before them, when the person who opened the session plays AAC-LC
//!   (`OpenRdp.audio_aac`), the host's `WAVE_FORMAT_AAC_MS` of 1 or 2 channels at a rate AAC
//!   numbers up to 48 kHz, in the host's order: Windows offers eight, 44.1 kHz stereo at 16 to 192 kbit/s, and
//!   picks one for each wave. Nothing else: no ADPCM. A host that offers none leaves the session
//!   silent, and nothing fails.
//! - **AAC passthrough:** each AAC wave is one raw AAC-LC access unit (no ADTS header, as Windows
//!   Server 2025 sends it, with no format data), sent at once as `FromAdapter::Audio` with `aac`,
//!   the AudioSpecificConfig the format's rate and channels make, numbered on the Opus frames'
//!   `seq`. Nothing is decoded or encoded. An empty wave is skipped; one over
//!   [`MAX_AAC_FRAME`] bytes is dropped. A PCM wave after AAC, or AAC after PCM, ends the other's
//!   sound first.
//! - **Training** ([`Around`]): FreeRDP 3's server, and so gnome-remote-desktop, skips the Training
//!   PDU and sends its first wave right after the client's formats, where the crate waits for
//!   a Training and stops the channel. When a Wave or `Wave2` comes between the server's Formats
//!   and any Training, the adapter hands the crate a Training of its own first, and drops the crate's
//!   Training Confirm. A server that sends a Training sees no difference.
//! - **The samples:** little-endian signed 16-bit, interleaved; a mono format's go to both
//!   channels. They are resampled to 48 kHz ([`super::resample`]) when the format's rate differs,
//!   with state that carries across waves and restarts at a new negotiation.
//! - **Opus** (libopus through `opus` = 0.4.0): 48 kHz stereo, `RESTRICTED_LOWDELAY`, 96 kbit/s
//!   VBR, 20 ms frames (960 samples a channel). Each full frame is encoded and sent at once as
//!   `FromAdapter::Audio`, `seq` from 1. A partial frame waits for the next wave, and goes out
//!   filled with silence when none comes within [`IDLE_FLUSH`] ([`Audio::tick`]), at a new
//!   negotiation, or at a Close PDU. `seq` runs on across all of them.
//! - **Wave Confirm** is the crate's, timed by the adapter's monotonic clock, with
//!   `playback_latency()` the controller's last `AudioDelay` plus the samples waiting in the
//!   partial frame: each confirm says when its wave is heard, as far as the gateway knows.
//! - **Volume and Pitch** are ignored: the page's Mute is the page's. A malformed RDPSND PDU is
//!   ignored, not fatal.
//! - **The recording**: each frame encoded is recorded first, as an `audio`
//!   record holding its `OpusFrame{seq, opus}` (no `red`), timed when it is sent, whether or not a
//!   viewer asked for sound; an AAC frame as its `AacFrame{seq, aac, config}`.
//!
//! What the encoder takes is bounded by the waves: each wave's samples are encoded as they come,
//! and at most one partial frame waits.

use std::borrow::Cow;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_dvc::{DvcClientProcessor, DvcMessage, DvcProcessor};
use ironrdp_pdu::PduResult;
use ironrdp_pdu::gcc::ChannelName;
use ironrdp_rdpsnd::client::{Clock, Rdpsnd, RdpsndClientHandler, RdpsndDvc, RdpsndDvcState};
use ironrdp_rdpsnd::pdu::{AudioFormat, PitchPdu, ServerAudioOutputPdu, VolumePdu};
use ironrdp_svc::{CompressionCondition, SvcClientProcessor, SvcMessage, SvcProcessor};
use salsa_ipc::{AudioFrame, FromAdapter};

use super::resample::{OUT_RATE, Resampler};
use salsa_proto::audio::{AacFrame, AudioMessage, MAX_AAC_FRAME, OpusFrame, aac_lc_config};
use salsa_rec::kind;

use crate::recorder::{Recorder, lock};

/// The largest message let through on RDPSND's static channel: a PDU there gives the length of its
/// body in 16 bits.
pub const MAX_MESSAGE: usize = 128 * 1024;

/// Samples a channel in one 20 ms frame at 48 kHz.
pub const FRAME: usize = 960;
/// A partial frame goes out, filled with silence, when no wave has come for this long.
pub const IDLE_FLUSH: Duration = Duration::from_millis(100);
/// The encoder's bit rate.
pub const BITRATE: i32 = 96_000;
/// `WAVE_FORMAT_PCM`.
pub const TAG_PCM: u16 = 0x0001;
/// `WAVE_FORMAT_AAC_MS`: AAC-LC, one raw access unit a wave.
pub const TAG_AAC: u16 = 0xA106;

/// RDPSND's message types (MS-RDPEA 2.2.1), as `Sound` reads them.
const SNDC_WAVE: u8 = 0x02;
const SNDC_TRAINING: u8 = 0x06;
const SNDC_FORMATS: u8 = 0x07;
const SNDC_WAVE2: u8 = 0x0D;
/// A Training of the client's own: timestamp 0, no data.
const ASSUMED_TRAINING: [u8; 8] = [SNDC_TRAINING, 0, 4, 0, 0, 0, 0, 0];
/// A pre-version-8 Wave PDU this long (its header and WaveInfo) has its data in the next PDU,
/// which has no header (MS-RDPEA 2.2.3.3 and 2.2.3.4).
const WAVE_INFO_LEN: usize = 16;

/// A format's numbers, as the dev stats show them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub tag: u16,
    pub channels: u16,
    pub rate: u32,
    pub bits: u16,
}

impl Format {
    pub fn of(f: &AudioFormat) -> Self {
        Self {
            tag: wave_format_tag(f),
            channels: f.n_channels,
            rate: f.n_samples_per_sec,
            bits: f.bits_per_sample,
        }
    }

    fn json(self) -> serde_json::Value {
        serde_json::json!({
            "tag": self.tag,
            "channels": self.channels,
            "rate": self.rate,
            "bits": self.bits,
        })
    }

    /// One the session takes: 16-bit PCM, 1 or 2 channels, 8,000–48,000 Hz.
    fn taken(self) -> bool {
        self.tag == TAG_PCM
            && self.bits == 16
            && matches!(self.channels, 1 | 2)
            && (8_000..=48_000).contains(&self.rate)
    }

    /// The AudioSpecificConfig of an AAC format the session takes: 1 or 2 channels at a rate AAC
    /// numbers, up to 48,000 Hz (what the page and the recording's MP4 play). `None` for any other
    /// format.
    fn aac_config(self) -> Option<[u8; 2]> {
        (self.tag == TAG_AAC && self.rate <= 48_000)
            .then(|| aac_lc_config(self.rate, self.channels))
            .flatten()
    }
}

/// A format's `wFormatTag`: the crate keeps it private, so it is read from the format's encoding,
/// whose first two bytes it is.
fn wave_format_tag(f: &AudioFormat) -> u16 {
    match ironrdp_core::encode_vec(f) {
        Ok(bytes) if bytes.len() >= 2 => u16::from_le_bytes([bytes[0], bytes[1]]),
        _ => 0,
    }
}

/// The formats the client takes from the server's list, in its order of preference:
/// with `aac`, the host's AAC first, in its order.
pub fn choose(server: &[AudioFormat], aac: bool) -> Vec<AudioFormat> {
    let passed: Vec<AudioFormat> = server
        .iter()
        .filter(|f| aac && Format::of(f).aac_config().is_some())
        .cloned()
        .collect();
    let mut taken: Vec<&AudioFormat> = server.iter().filter(|f| Format::of(f).taken()).collect();
    let rank = |f: &AudioFormat| match (f.n_samples_per_sec, f.n_channels) {
        (48_000, 2) => 0,
        (44_100, 2) => 1,
        _ => 2,
    };
    taken.sort_by_key(|f| {
        (
            rank(f),
            std::cmp::Reverse(f.n_samples_per_sec),
            std::cmp::Reverse(f.n_channels),
        )
    });
    passed
        .into_iter()
        .chain(taken.into_iter().cloned())
        .collect()
}

/// The session's sound: the encoder, its framing, and the stats. [`Sound`], the channel, and the
/// session's timer and dev stats share it.
#[derive(Clone)]
pub struct Audio {
    shared: Arc<Mutex<Shared>>,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Audio")
    }
}

struct Shared {
    out: Sender<FromAdapter>,
    /// The session's recorder, which takes each frame before the edge does.
    recorder: Option<Recorder>,
    /// The person who opened it plays AAC: the host's AAC is taken first, and passed through.
    aac: bool,
    /// `None` if libopus couldn't make one: the session is silent.
    encoder: Option<opus::Encoder>,
    resampler: Option<Resampler>,
    /// The partial frame: interleaved stereo at 48 kHz, fewer than 2 × [`FRAME`] samples.
    pending: Vec<f32>,
    /// When the last wave came, while a partial frame waits.
    last_wave: Option<Instant>,
    seq: u64,
    delay_ms: u16,
    // The dev stats.
    offered: Vec<Format>,
    format: Option<Format>,
    assumed_training: bool,
    waves: u64,
    confirms: u64,
    frames: u64,
    aac_frames: u64,
    bytes: u64,
}

impl Audio {
    /// The session's sound, whose frames go to `recorder` and then to `out`.
    pub fn new(out: Sender<FromAdapter>, recorder: Option<Recorder>) -> Self {
        let encoder = match encoder() {
            Ok(encoder) => Some(encoder),
            Err(e) => {
                tracing::error!("an Opus encoder: {e}; the session has no sound");
                None
            }
        };
        Self {
            shared: Arc::new(Mutex::new(Shared {
                out,
                recorder,
                aac: false,
                encoder,
                resampler: None,
                pending: Vec::with_capacity(2 * FRAME),
                last_wave: None,
                seq: 0,
                delay_ms: 0,
                offered: Vec::new(),
                format: None,
                assumed_training: false,
                waves: 0,
                confirms: 0,
                frames: 0,
                aac_frames: 0,
                bytes: 0,
            })),
        }
    }

    /// AAC passthrough: the host's AAC is taken before its PCM (`OpenRdp.audio_aac`).
    pub fn with_aac(self, aac: bool) -> Self {
        lock(&self.shared).aac = aac;
        self
    }

    /// The static channel, for the connector.
    pub fn channel(&self) -> Sound {
        let start = Instant::now();
        self.channel_timed(Box::new(move || start.elapsed()))
    }

    /// As [`Audio::channel`], with `clock` measuring how long a wave is held before its confirm
    /// (the tests hold it still, as the time to encode a wave is the machine's, not the code's).
    pub(crate) fn channel_timed(&self, clock: Clock) -> Sound {
        let handler = Handler {
            audio: self.clone(),
        };
        Sound {
            inner: Rdpsnd::new(Box::new(handler)).with_clock(clock),
            around: Around::new(self.clone()),
        }
    }

    /// The dynamic channels, for the DRDYNVC client ([`super::drdynvc`]).
    pub fn dvc_channels(&self) -> SoundDvcs {
        let clock = Instant::now();
        let handler = Handler {
            audio: self.clone(),
        };
        SoundDvcs {
            state: RdpsndDvcState::new(Box::new(handler))
                .with_clock(Box::new(move || clock.elapsed())),
            audio: self.clone(),
        }
    }

    /// The controller's playout delay (`ToAdapter::AudioDelay`).
    pub fn set_delay(&self, ms: u16) {
        lock(&self.shared).delay_ms = ms;
    }

    /// When a partial frame is due to go out filled with silence.
    pub fn deadline(&self) -> Option<Instant> {
        lock(&self.shared).last_wave.map(|at| at + IDLE_FLUSH)
    }

    /// Sends the partial frame, filled with silence, if no wave has come for [`IDLE_FLUSH`].
    pub fn tick(&self, now: Instant) {
        let mut shared = lock(&self.shared);
        if shared.last_wave.is_some_and(|at| now >= at + IDLE_FLUSH) {
            shared.flush();
        }
    }

    /// The dev stats' `audio`.
    pub fn json(&self) -> serde_json::Value {
        let s = lock(&self.shared);
        serde_json::json!({
            "offered": s.offered.iter().map(|f| f.json()).collect::<Vec<_>>(),
            "format": s.format.map(Format::json),
            "assumed_training": s.assumed_training,
            "waves": s.waves,
            "confirms": s.confirms,
            "frames": s.frames,
            "aac": s.aac,
            "aac_frames": s.aac_frames,
            "bytes": s.bytes,
            "delay_ms": s.delay_ms,
        })
    }
}

/// 48 kHz stereo, low delay (CELT alone), 96 kbit/s VBR.
fn encoder() -> Result<opus::Encoder, opus::Error> {
    let mut encoder = opus::Encoder::new(
        OUT_RATE,
        opus::Channels::Stereo,
        opus::Application::LowDelay,
    )?;
    encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
    encoder.set_vbr(true)?;
    Ok(encoder)
}

impl Shared {
    /// One wave's samples, in `format`.
    fn wave(&mut self, format: Format, data: &[u8]) {
        self.waves += 1;
        self.format = Some(format);
        if let Some(config) = format.aac_config() {
            self.aac_wave(config, data);
            return;
        }
        if !format.taken() {
            tracing::warn!(
                ?format,
                "ignoring a wave in a format the session didn't take"
            );
            return;
        }
        let stereo = format.channels == 2;
        let frames: Vec<[f32; 2]> = data
            .chunks_exact(usize::from(format.channels) * 2)
            .map(|frame| {
                let left = f32::from(i16::from_le_bytes([frame[0], frame[1]])) / 32768.0;
                let right = if stereo {
                    f32::from(i16::from_le_bytes([frame[2], frame[3]])) / 32768.0
                } else {
                    left
                };
                [left, right]
            })
            .collect();
        let mut out = Vec::new();
        if format.rate == OUT_RATE {
            self.resampler = None;
            out.extend(frames.iter().flat_map(|f| *f));
        } else {
            if self.resampler.as_ref().map(Resampler::rate) != Some(format.rate) {
                self.resampler = Some(Resampler::new(format.rate));
            }
            if let Some(r) = &mut self.resampler {
                r.process(&frames, &mut out);
            }
        }
        self.push(&out);
        self.last_wave = (!self.pending.is_empty()).then(Instant::now);
    }

    /// One AAC wave: its access unit, passed through as it came.
    fn aac_wave(&mut self, config: [u8; 2], data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if data.len() > MAX_AAC_FRAME {
            tracing::warn!(
                bytes = data.len(),
                "ignoring an AAC wave over {MAX_AAC_FRAME} bytes"
            );
            return;
        }
        // The PCM before it ends first: its partial frame goes out ahead of this one.
        if self.last_wave.is_some() || self.resampler.is_some() {
            self.close();
        }
        self.seq += 1;
        self.frames += 1;
        self.aac_frames += 1;
        self.bytes += data.len() as u64;
        if let Some(r) = &self.recorder {
            let message = AudioMessage::AacFrame(AacFrame {
                seq: self.seq,
                aac: data.to_vec(),
                config: config.to_vec(),
            });
            r.push(r.t_us(Instant::now()), kind::AUDIO, message.encode());
        }
        let _ = self.out.send(FromAdapter::Audio(AudioFrame {
            seq: self.seq,
            data: data.to_vec(),
            aac: Some(config.to_vec()),
        }));
    }

    /// Adds samples at 48 kHz, and sends every frame they fill.
    fn push(&mut self, mut samples: &[f32]) {
        while !samples.is_empty() {
            let take = (2 * FRAME - self.pending.len()).min(samples.len());
            self.pending.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.pending.len() == 2 * FRAME {
                self.send_frame();
            }
        }
    }

    /// Encodes the full frame waiting, and sends it.
    fn send_frame(&mut self) {
        let mut packet = [0u8; salsa_proto::audio::MAX_OPUS_PACKET];
        let encoded = self
            .encoder
            .as_mut()
            .map(|e| e.encode_float(&self.pending, &mut packet));
        self.pending.clear();
        match encoded {
            Some(Ok(len)) => {
                self.seq += 1;
                self.frames += 1;
                self.bytes += len as u64;
                let frame = AudioFrame {
                    seq: self.seq,
                    data: packet[..len].to_vec(),
                    aac: None,
                };
                if let Some(r) = &self.recorder {
                    let message = AudioMessage::OpusFrame(OpusFrame {
                        seq: frame.seq,
                        opus: frame.data.clone(),
                        red: None,
                    });
                    r.push(r.t_us(Instant::now()), kind::AUDIO, message.encode());
                }
                let _ = self.out.send(FromAdapter::Audio(frame));
            }
            Some(Err(e)) => tracing::warn!("encoding an Opus frame: {e}"),
            None => {}
        }
    }

    /// The end of a sound: what the resampler holds, then the partial frame filled with silence.
    fn flush(&mut self) {
        let mut tail = Vec::new();
        if let Some(r) = &mut self.resampler {
            r.drain(&mut tail);
        }
        if !self.pending.is_empty() || tail.iter().any(|s| *s != 0.0) {
            self.push(&tail);
            if !self.pending.is_empty() {
                self.pending.resize(2 * FRAME, 0.0);
                self.send_frame();
            }
        }
        self.last_wave = None;
    }

    /// A new negotiation, or a Close PDU: the sound ends, and the resampler starts again.
    fn close(&mut self) {
        self.flush();
        self.resampler = None;
    }

    /// The samples waiting in the partial frame, as a duration.
    fn pending_time(&self) -> Duration {
        Duration::from_micros((self.pending.len() / 2) as u64 * 1_000_000 / u64::from(OUT_RATE))
    }
}

/// The crate's handler: it hands each wave to [`Audio`].
#[derive(Debug)]
struct Handler {
    audio: Audio,
}

impl RdpsndClientHandler for Handler {
    fn get_formats(&self) -> &[AudioFormat] {
        &[]
    }

    fn choose_formats(&self, server: &[AudioFormat]) -> Vec<AudioFormat> {
        let mut shared = lock(&self.audio.shared);
        shared.offered = server.iter().map(Format::of).collect();
        choose(server, shared.aac)
    }

    fn wave(&mut self, format: &AudioFormat, _ts: u32, data: Cow<'_, [u8]>) {
        lock(&self.audio.shared).wave(Format::of(format), &data);
    }

    fn playback_latency(&self) -> Duration {
        let shared = lock(&self.audio.shared);
        Duration::from_millis(u64::from(shared.delay_ms)) + shared.pending_time()
    }

    fn set_volume(&mut self, _volume: VolumePdu) {}

    fn set_pitch(&mut self, _pitch: PitchPdu) {}

    fn close(&mut self) {
        lock(&self.audio.shared).close();
    }
}

/// What the adapter does around the crate's client, on either channel: a Training of its own
/// for a server that skips one, the confirms counted, and a malformed PDU ignored.
#[derive(Debug)]
struct Around {
    audio: Audio,
    /// The server's Formats came, and no Training or wave since.
    awaiting_training: bool,
    /// The next PDU is a pre-version-8 Wave's data, with no header.
    bare_next: bool,
}

impl Around {
    fn new(audio: Audio) -> Self {
        Self {
            audio,
            awaiting_training: false,
            bare_next: false,
        }
    }

    /// The answers to `payload` of `crate_client`, the crate's client on this channel; its error
    /// is logged and answered with nothing: a malformed PDU doesn't end the session.
    fn process<M>(
        &mut self,
        payload: &[u8],
        mut crate_client: impl FnMut(&[u8]) -> PduResult<Vec<M>>,
    ) -> Vec<M> {
        let mut inner = |payload: &[u8]| {
            crate_client(payload).unwrap_or_else(|e| {
                tracing::warn!("ignoring an RDPSND PDU: {e}");
                Vec::new()
            })
        };
        if self.bare_next {
            self.bare_next = false;
            let confirms = inner(payload);
            lock(&self.audio.shared).confirms += confirms.len() as u64;
            return confirms;
        }
        let msg_type = payload.first().copied();
        match msg_type {
            Some(SNDC_FORMATS) => self.awaiting_training = true,
            Some(SNDC_TRAINING) => self.awaiting_training = false,
            Some(SNDC_WAVE | SNDC_WAVE2) if self.awaiting_training => {
                // F5: the crate gets the Training the server skipped; its confirm goes nowhere.
                self.awaiting_training = false;
                let _ = inner(&ASSUMED_TRAINING);
                lock(&self.audio.shared).assumed_training = true;
            }
            _ => {}
        }
        if msg_type == Some(SNDC_WAVE) && payload.len() <= WAVE_INFO_LEN {
            // The crate waits for bare data only after a WaveInfo it could decode; it ignores a
            // malformed one, and so must this, or it would take the next PDU (a Formats, say) for
            // wave data and miss it.
            self.bare_next = matches!(
                ironrdp_core::decode::<ServerAudioOutputPdu<'_>>(payload),
                Ok(ServerAudioOutputPdu::Wave(_))
            );
        }
        let answers = inner(payload);
        if matches!(msg_type, Some(SNDC_WAVE | SNDC_WAVE2)) {
            lock(&self.audio.shared).confirms += answers.len() as u64;
        }
        answers
    }
}

/// RDPSND's static channel: the crate's client, with [`Around`].
#[derive(Debug)]
pub struct Sound {
    inner: Rdpsnd,
    around: Around,
}

ironrdp_core::impl_as_any!(Sound);

impl SvcProcessor for Sound {
    fn channel_name(&self) -> ChannelName {
        Rdpsnd::NAME
    }

    fn compression_condition(&self) -> CompressionCondition {
        CompressionCondition::Never
    }

    fn process(&mut self, payload: &[u8]) -> PduResult<Vec<SvcMessage>> {
        Ok(self.around.process(payload, |p| self.inner.process(p)))
    }
}

impl SvcClientProcessor for Sound {}

/// `AUDIO_PLAYBACK_DVC` and `AUDIO_PLAYBACK_LOSSY_DVC`: the crate's state the two share, which
/// makes a [`SoundDvc`] each time the host opens either. A new negotiation starts each time the
/// host opens the first.
#[derive(Debug, Clone)]
pub struct SoundDvcs {
    state: RdpsndDvcState,
    audio: Audio,
}

impl SoundDvcs {
    /// `AUDIO_PLAYBACK_DVC`'s processor.
    pub fn channel(&self) -> SoundDvc {
        SoundDvc {
            inner: self.state.channel(),
            around: Around::new(self.audio.clone()),
        }
    }

    /// `AUDIO_PLAYBACK_LOSSY_DVC`'s processor.
    pub fn lossy_channel(&self) -> SoundDvc {
        SoundDvc {
            inner: self.state.lossy_channel(),
            around: Around::new(self.audio.clone()),
        }
    }
}

/// One of the dynamic channels: the crate's client, with [`Around`].
#[derive(Debug)]
pub struct SoundDvc {
    inner: RdpsndDvc,
    around: Around,
}

ironrdp_core::impl_as_any!(SoundDvc);

impl DvcProcessor for SoundDvc {
    fn channel_name(&self) -> &str {
        self.inner.channel_name()
    }

    fn start(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        self.around = Around::new(self.around.audio.clone());
        self.inner.start(channel_id)
    }

    fn process(&mut self, channel_id: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        Ok(self
            .around
            .process(payload, |p| self.inner.process(channel_id, p)))
    }

    fn close(&mut self, channel_id: u32) {
        self.inner.close(channel_id);
    }
}

impl DvcClientProcessor for SoundDvc {}

#[cfg(test)]
#[path = "sound_tests.rs"]
mod tests;
