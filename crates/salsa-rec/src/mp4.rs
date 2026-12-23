//! A desktop recording's video as an MP4: what auditors play by default, and what
//! `salsa recording export --format mp4` writes.
//!
//! [`Muxer`] takes the samples of a sandboxed replay of the recording (`salsa replay`): access
//! units of AV1 (temporal units) or of H.264 (Annex B: what a server built with its H.264
//! encoder made, and every recording made before AV1), a few a second with a key frame at least
//! every 60 s, and the session's 20 ms Opus frames. It writes their bytes to a scratch file as they come, and [`Muxer::finish`]
//! writes one MP4 with its index first, so that a player seeks it by range requests:
//!
//! - `ftyp`, then `moov`, then one `mdat` (always a 64-bit size);
//! - track 1, the video: `av01` with the first key frame's sequence header in its `av1C`
//!   (temporal delimiters are dropped from the samples), or `avc1` with the first IDR's SPS and
//!   PPS in its `avcC` (parameter sets are dropped from the samples); a millisecond timescale, a
//!   sample per chunk, and every key frame in `stss`. Its first sample starts at 0, its last
//!   lasts until the recording's end;
//! - track 2, the sound, only when the recording has some: `Opus` with its `dOps` (stereo, 48 kHz,
//!   no pre-skip), a frame per 20 ms from 0. A frame goes in the 20 ms slot its time names, or
//!   after the last one if that slot is taken; the slots between are filled with a silent frame,
//!   whose three bytes are stored once.
//! - or (AAC passthrough), when the recording's first sound is AAC: `mp4a` with its `esds` (the
//!   AudioSpecificConfig the frames carry), at the stream's rate, a frame per 1,024 samples from
//!   0, slotted and filled with AAC-LC's silent frame the same way. Its sound stays the first
//!   frame's: a later frame of the other codec, or of another config, is left out.
//!
//! Every input is checked: a sample that is out of order, too large or not a key frame where one
//! is needed is an error, and nothing is written.

use std::io::{Read, Seek, SeekFrom, Write};

/// The kinds of the records `salsa replay` sends (`salsa_frame::replay`), which
/// [`from_replay`] muxes. Each is `t_us` (8 bytes), `kind` (1), `len` (4) and the payload, as a
/// recording's records are.
pub mod out {
    /// The video's coded size, width and height, two bytes each, then its codec, a byte
    /// ([`AV1`]); without the fifth byte the video is H.264, as every record made before it
    /// was. Once, before the first access unit.
    pub const SIZE: u8 = 1;
    /// An access unit shown from `t_us`: a byte, 1 for a key frame, then the access unit: an AV1
    /// temporal unit, or an H.264 one in Annex B.
    pub const VIDEO: u8 = 2;
    /// [`SIZE`]'s codec byte: H.264 (what four bytes mean too), and AV1.
    pub const H264: u8 = 0;
    pub const AV1: u8 = 1;
    /// One 20 ms Opus frame recorded at `t_us`.
    pub const AUDIO: u8 = 3;
    /// The end: `t_us` is the recording's last record's time. Nothing follows.
    pub const END: u8 = 4;
    /// AAC passthrough: one AAC-LC access unit recorded at `t_us`: its AudioSpecificConfig's
    /// length (a byte), the config, then the access unit.
    pub const AAC: u8 = 5;
}

/// The video's timescale: milliseconds.
pub const VIDEO_TIMESCALE: u32 = 1000;
/// The sound's timescale, and its frame: 20 ms at 48 kHz.
pub const AUDIO_TIMESCALE: u32 = 48_000;
pub const AUDIO_FRAME: u32 = 960;
/// A 20 ms stereo CELT frame that decodes to silence: the gaps between the session's frames.
pub const SILENT_FRAME: [u8; 3] = [0xFC, 0xFF, 0xFE];
/// The largest access unit, and the largest Opus frame (RFC 6716's 1,275 bytes, and a TOC).
pub const MAX_ACCESS_UNIT: usize = 16 * 1024 * 1024;
pub const MAX_OPUS: usize = 1_276;
/// The largest picture side.
pub const MAX_SIDE: u16 = 8192;
/// Samples a channel in an AAC-LC frame: the AAC track's sample duration.
pub const AAC_FRAME: u32 = 1024;
/// The largest AAC access unit: 6,144 bits a channel, two channels.
pub const MAX_AAC: usize = 1536;
/// The longest AudioSpecificConfig, as `AacFrame.config` carries it: the `esds`'s descriptors
/// give their lengths in one byte.
pub const MAX_AAC_CONFIG: usize = 16;
/// AAC-LC frames that decode to silence, stereo and mono (a channel pair, or a single channel,
/// with no spectral data): the gaps between an AAC session's frames.
pub const SILENT_AAC_STEREO: [u8; 9] = [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80];
pub const SILENT_AAC_MONO: [u8; 4] = [0x01, 0x40, 0x20, 0x07];

/// What a finished MP4 holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Made {
    pub bytes: u64,
    pub width: u16,
    pub height: u16,
    pub duration_ms: u64,
    pub video_samples: u32,
    pub key_samples: u32,
    /// Opus (or AAC) frames, the silent ones included; 0 when the recording has no sound.
    pub audio_samples: u32,
}

/// The sound's track: Opus, or AAC with its AudioSpecificConfig, rate and channels.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sound {
    Opus,
    Aac {
        config: Vec<u8>,
        rate: u32,
        channels: u16,
    },
}

impl Sound {
    /// The track's timescale and sample duration.
    fn timing(&self) -> (u32, u32) {
        match self {
            Sound::Opus => (AUDIO_TIMESCALE, AUDIO_FRAME),
            Sound::Aac { rate, .. } => (*rate, AAC_FRAME),
        }
    }
}

/// An AAC-LC AudioSpecificConfig's rate and channels: object type 2, an indexed rate of 8 to
/// 48 kHz, 1 or 2 channels; else `None`.
fn aac_lc(config: &[u8]) -> Option<(u32, u16)> {
    const RATES: [u32; 12] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000,
    ];
    let [a, b, ..] = *config else { return None };
    let object = a >> 3;
    let index = usize::from(((a & 0x07) << 1) | (b >> 7));
    let channels = u16::from((b >> 3) & 0x0f);
    let rate = *RATES.get(index)?;
    (object == 2 && rate <= 48_000 && matches!(channels, 1 | 2)).then_some((rate, channels))
}

/// The video's codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// AV1: each sample a temporal unit, its OBUs with their sizes.
    Av1,
    /// H.264: each sample an access unit in Annex B.
    H264,
}

impl Codec {
    /// The codec a [`out::SIZE`] record's fifth byte names.
    pub fn of(byte: u8) -> Option<Self> {
        match byte {
            out::H264 => Some(Self::H264),
            out::AV1 => Some(Self::Av1),
            _ => None,
        }
    }

    /// Its byte in a [`out::SIZE`] record.
    pub fn byte(self) -> u8 {
        match self {
            Self::H264 => out::H264,
            Self::Av1 => out::AV1,
        }
    }
}

/// What an AV1 stream's first key frame says of it, for its `av1C`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Av1Config {
    /// The sequence header OBU, whole.
    sequence: Vec<u8>,
    profile: u8,
    level: u8,
    tier: u8,
    high_bitdepth: bool,
    monochrome: bool,
}

#[derive(Debug, Clone, Copy)]
struct VideoSample {
    offset: u64,
    size: u32,
    t_ms: u64,
    key: bool,
}

/// Builds an MP4 from a replay's samples. See the module's docs.
pub struct Muxer<S> {
    scratch: S,
    /// The bytes written to the scratch so far.
    len: u64,
    size: Option<(u16, u16)>,
    codec: Codec,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    av1: Option<Av1Config>,
    video: Vec<VideoSample>,
    /// Each Opus (or AAC) frame's offset and size in the scratch.
    audio: Vec<(u64, u32)>,
    /// The sound's track, the first frame's.
    sound: Option<Sound>,
    /// The silent frame's offset, once it is stored.
    silent: Option<u64>,
}

impl<S: Read + Write + Seek> Muxer<S> {
    /// A muxer that keeps the samples' bytes in `scratch`, an empty file of its own.
    pub fn new(scratch: S) -> Self {
        Self {
            scratch,
            len: 0,
            size: None,
            codec: Codec::H264,
            sps: None,
            pps: None,
            av1: None,
            video: Vec::new(),
            audio: Vec::new(),
            sound: None,
            silent: None,
        }
    }

    /// The video's size, before its first sample: the coded picture's, even and at most
    /// [`MAX_SIDE`]; and its codec. The same again is accepted; another isn't.
    pub fn video_size(&mut self, width: u16, height: u16, codec: Codec) -> Result<(), String> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(format!("a video of {width} × {height}"));
        }
        match self.size {
            Some(s) if s != (width, height) => Err(format!(
                "the video's size changed from {} × {} to {width} × {height}",
                s.0, s.1
            )),
            Some(_) if self.codec != codec => Err("the video's codec changed".into()),
            _ => {
                self.size = Some((width, height));
                self.codec = codec;
                Ok(())
            }
        }
    }

    /// The video's size and codec from a [`out::SIZE`] record's payload: four bytes (H.264), or
    /// five.
    pub fn video_size_record(&mut self, payload: &[u8]) -> Result<(), String> {
        let (size, codec) = match *payload {
            [w0, w1, h0, h1] => ([w0, w1, h0, h1], Some(Codec::H264)),
            [w0, w1, h0, h1, codec] => ([w0, w1, h0, h1], Codec::of(codec)),
            _ => return Err(format!("a video size of {} bytes", payload.len())),
        };
        let codec = codec.ok_or("a video of a codec this build doesn't know")?;
        self.video_size(
            u16::from_be_bytes([size[0], size[1]]),
            u16::from_be_bytes([size[2], size[3]]),
            codec,
        )
    }

    /// An access unit of the video's codec shown from `t_ms`: later than the one before, and a
    /// key frame (with its sequence header, or its SPS and PPS) if it is the first.
    pub fn video(&mut self, t_ms: u64, key: bool, access_unit: &[u8]) -> Result<(), String> {
        if self.size.is_none() {
            return Err("a video sample before the video's size".into());
        }
        if access_unit.len() > MAX_ACCESS_UNIT {
            return Err(format!("an access unit of {} bytes", access_unit.len()));
        }
        if let Some(last) = self.video.last()
            && t_ms <= last.t_ms
        {
            return Err(format!(
                "a video sample at {t_ms} ms after one at {} ms",
                last.t_ms
            ));
        }
        if self.video.is_empty() && !key {
            return Err("the first video sample isn't a key frame".into());
        }
        let sample = match self.codec {
            Codec::Av1 => self.av1_sample(t_ms, access_unit)?,
            Codec::H264 => self.avc_sample(t_ms, access_unit)?,
        };
        let offset = self.store(&sample)?;
        self.video.push(VideoSample {
            offset,
            size: sample.len() as u32,
            t_ms,
            key,
        });
        Ok(())
    }

    /// An AV1 temporal unit as its sample: its OBUs but the temporal delimiters, which an MP4's
    /// samples go without. The first sequence header is kept for the `av1C`.
    fn av1_sample(&mut self, t_ms: u64, unit: &[u8]) -> Result<Vec<u8>, String> {
        let mut sample = Vec::with_capacity(unit.len());
        let mut picture = false;
        for obu in obus(unit) {
            let obu = obu.map_err(|e| format!("the temporal unit at {t_ms} ms: {e}"))?;
            match obu.kind {
                OBU_TEMPORAL_DELIMITER => continue,
                OBU_SEQUENCE_HEADER if self.av1.is_none() => {
                    self.av1 = Some(
                        av1_config(obu.whole, obu.payload)
                            .map_err(|e| format!("the sequence header at {t_ms} ms: {e}"))?,
                    );
                }
                OBU_FRAME | OBU_FRAME_HEADER => picture = true,
                _ => {}
            }
            sample.extend_from_slice(obu.whole);
        }
        if !picture {
            return Err(format!("the temporal unit at {t_ms} ms has no picture"));
        }
        if self.av1.is_none() {
            return Err("the first key frame has no sequence header".into());
        }
        Ok(sample)
    }

    /// An H.264 access unit in Annex B as its sample: each NAL unit after its length, the
    /// parameter sets (kept for the `avcC`) and the delimiters left out.
    fn avc_sample(&mut self, t_ms: u64, annex_b: &[u8]) -> Result<Vec<u8>, String> {
        let mut sample = Vec::with_capacity(annex_b.len() + 16);
        for nal in nal_units(annex_b) {
            match nal[0] & 0x1f {
                7 => {
                    if nal.len() < 4 {
                        return Err("an SPS of fewer than 4 bytes".into());
                    }
                    self.sps.get_or_insert_with(|| nal.to_vec());
                }
                8 => {
                    self.pps.get_or_insert_with(|| nal.to_vec());
                }
                // Access unit delimiters say nothing an MP4 doesn't.
                9 => {}
                _ => {
                    sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    sample.extend_from_slice(nal);
                }
            }
        }
        if sample.is_empty() {
            return Err(format!("the access unit at {t_ms} ms has no picture"));
        }
        if self.sps.is_none() || self.pps.is_none() {
            return Err("the first key frame has no SPS and PPS".into());
        }
        Ok(sample)
    }

    /// An Opus frame of 20 ms recorded at `t_us`.
    pub fn audio(&mut self, t_us: u64, opus: &[u8]) -> Result<(), String> {
        if opus.is_empty() || opus.len() > MAX_OPUS {
            return Err(format!("an Opus frame of {} bytes", opus.len()));
        }
        self.sound_sample(t_us, Sound::Opus, opus)
    }

    /// AAC passthrough: an AAC-LC access unit recorded at `t_us`, with its stream's
    /// AudioSpecificConfig.
    pub fn aac(&mut self, t_us: u64, config: &[u8], au: &[u8]) -> Result<(), String> {
        if au.is_empty() || au.len() > MAX_AAC {
            return Err(format!("an AAC frame of {} bytes", au.len()));
        }
        let Some((rate, channels)) = aac_lc(config).filter(|_| config.len() <= MAX_AAC_CONFIG)
        else {
            return Err(format!("an AAC frame whose config is {config:02x?}"));
        };
        let sound = Sound::Aac {
            config: config.to_vec(),
            rate,
            channels,
        };
        self.sound_sample(t_us, sound, au)
    }

    /// A frame of `sound` at `t_us`, in the slot its time names or after the last; the slots
    /// between filled with silence. One of another sound than the first frame's is left out.
    fn sound_sample(&mut self, t_us: u64, sound: Sound, data: &[u8]) -> Result<(), String> {
        let first = self.sound.get_or_insert_with(|| sound.clone());
        if *first != sound {
            return Ok(());
        }
        let (timescale, frame) = sound.timing();
        let silence: &[u8] = match &sound {
            Sound::Opus => &SILENT_FRAME,
            Sound::Aac { channels: 1, .. } => &SILENT_AAC_MONO,
            Sound::Aac { .. } => &SILENT_AAC_STEREO,
        };
        // The slot whose start is nearest: `t_us` in samples, over the frame's.
        let samples = u128::from(t_us) * u128::from(timescale);
        let per = u128::from(frame) * 1_000_000;
        let slot = ((samples + per / 2) / per) as u64;
        while (self.audio.len() as u64) < slot {
            let silent = match self.silent {
                Some(at) => at,
                None => {
                    let at = self.store(silence)?;
                    self.silent = Some(at);
                    at
                }
            };
            self.audio.push((silent, silence.len() as u32));
        }
        let offset = self.store(data)?;
        self.audio.push((offset, data.len() as u32));
        Ok(())
    }

    fn store(&mut self, bytes: &[u8]) -> Result<u64, String> {
        let at = self.len;
        self.scratch
            .write_all(bytes)
            .map_err(|e| format!("writing the scratch file: {e}"))?;
        self.len += bytes.len() as u64;
        Ok(at)
    }

    /// Writes the MP4 to `out`: its last video sample lasts until `end_ms`, the recording's
    /// end. An MP4 needs a picture: a recording that showed none has no video.
    pub fn finish(mut self, end_ms: u64, out: &mut impl Write) -> Result<Made, String> {
        let config = match (self.codec, &self.av1, &self.sps, &self.pps) {
            (Codec::Av1, Some(av1), _, _) => Some(Config::Av1(av1)),
            (Codec::H264, _, Some(sps), Some(pps)) => Some(Config::Avc { sps, pps }),
            _ => None,
        };
        let (Some((width, height)), Some(config)) = (self.size, config) else {
            return Err("the recording shows no picture".into());
        };
        let last = self.video.last().expect("a picture means a sample").t_ms;
        let duration_ms = end_ms.max(last + 1);
        let ftyp = ftyp(self.codec);
        let layout = Layout {
            width,
            height,
            config,
            video: &self.video,
            audio: &self.audio,
            sound: self.sound.as_ref().unwrap_or(&Sound::Opus),
            duration_ms,
        };
        // co64's entries are all 8 bytes, so the moov's size doesn't depend on where mdat is.
        let size = layout.moov(0).len() as u64;
        let base = ftyp.len() as u64 + size + 16;
        let moov = layout.moov(base);
        let io = |e: std::io::Error| format!("writing the MP4: {e}");
        out.write_all(&ftyp).map_err(io)?;
        out.write_all(&moov).map_err(io)?;
        out.write_all(&1u32.to_be_bytes()).map_err(io)?;
        out.write_all(b"mdat").map_err(io)?;
        out.write_all(&(16 + self.len).to_be_bytes()).map_err(io)?;
        self.scratch
            .seek(SeekFrom::Start(0))
            .map_err(|e| format!("reading the scratch file: {e}"))?;
        let copied = std::io::copy(&mut (&mut self.scratch).take(self.len), out).map_err(io)?;
        if copied != self.len {
            return Err("the scratch file is shorter than what was written to it".into());
        }
        Ok(Made {
            bytes: base + self.len,
            width,
            height,
            duration_ms,
            video_samples: self.video.len() as u32,
            key_samples: self.video.iter().filter(|s| s.key).count() as u32,
            audio_samples: self.audio.len() as u32,
        })
    }
}

/// How far past the recording's last record a replay's sample may be: the grid's last picture.
pub const PAST_END_US: u64 = 1_000_000;

/// Muxes what a replay sends on `input` (its [`out`] records, up to [`out::END`]) into an MP4
/// written to `mp4`, keeping the samples in `scratch` meanwhile. `end_us` is the recording's last
/// record's time ([`crate::Verified::t_last_us`]): the replay is decoding what the target sent,
/// so what it sends is checked as untrusted, and a sample later than [`PAST_END_US`] after it,
/// which would make the sound's silent slots up to its time, is refused. A replay that ends early,
/// sends a record it shouldn't or a sample the muxer refuses is an error.
pub fn from_replay<S: Read + Write + Seek>(
    input: &mut impl Read,
    scratch: S,
    mp4: &mut impl Write,
    end_us: u64,
) -> Result<Made, String> {
    let mut muxer = Muxer::new(scratch);
    let mut payload = Vec::new();
    loop {
        let mut head = [0u8; crate::RECORD_HEAD];
        input
            .read_exact(&mut head)
            .map_err(|e| format!("the replay ended early: {e}"))?;
        let t_us = u64::from_be_bytes(head[..8].try_into().expect("8 bytes"));
        let len = u32::from_be_bytes(head[9..].try_into().expect("4 bytes")) as usize;
        if t_us > end_us.saturating_add(PAST_END_US) {
            return Err(format!(
                "the replay sent a record at {t_us} µs, past the recording's end at {end_us} µs"
            ));
        }
        if len > MAX_ACCESS_UNIT + 1 {
            return Err(format!("the replay sent a record of {len} bytes"));
        }
        payload.resize(len, 0);
        input
            .read_exact(&mut payload)
            .map_err(|e| format!("the replay ended early: {e}"))?;
        match head[8] {
            out::SIZE => muxer.video_size_record(&payload)?,
            out::VIDEO if len > 1 => muxer.video(t_us / 1000, payload[0] == 1, &payload[1..])?,
            out::AUDIO => muxer.audio(t_us, &payload)?,
            out::AAC if len > 1 && 1 + usize::from(payload[0]) < len => {
                let (config, au) = payload[1..].split_at(usize::from(payload[0]));
                muxer.aac(t_us, config, au)?;
            }
            out::END if len == 0 => return muxer.finish(t_us / 1000, mp4),
            k => {
                return Err(format!(
                    "the replay sent a record of kind {k} and {len} bytes"
                ));
            }
        }
    }
}

/// How long after the display's first `FrameEnd` the audit track's size may be recorded: `salsa
/// frame` composes the picture, and samples it on its next half second.
pub const AUDIT_START_US: u64 = 5_000_000;
/// The longest an audit track may go without a sample: its minute's IDR, and some slack.
pub const AUDIT_GAP_US: u64 = 70_000_000;

/// A recording's audit track (`crate::kind::AUDIT`) muxed into its video as the recording is
/// read, with no replay: what auditors play, at once. It is used only when it is whole, and
/// says why not otherwise, so that the caller replays the display stream instead:
///
/// - the track's size is recorded within [`AUDIT_START_US`] of the display's first `FrameEnd`
///   ([`Self::frame_end`]), and once only (a second means its `salsa frame` started again);
/// - no sample is further than [`AUDIT_GAP_US`] from the one before, or from the recording's end;
/// - the recording lost no records, and the track didn't stop (its `END`).
///
/// Its first picture is shown from the recording's start, as the [`Muxer`] shows a first sample.
/// The sound is the caller's ([`Self::audio`]): it reads the `audio` records' Opus frames.
pub struct AuditTrack<S> {
    muxer: Muxer<S>,
    /// The display's first `FrameEnd`.
    first_frame_us: Option<u64>,
    /// The track's last record.
    last_us: Option<u64>,
    /// The last access unit's time, in ms: each is shown from a later one.
    last_ms: Option<u64>,
}

impl<S: Read + Write + Seek> AuditTrack<S> {
    /// A track that keeps its samples in `scratch`, an empty file of its own.
    pub fn new(scratch: S) -> Self {
        Self {
            muxer: Muxer::new(scratch),
            first_frame_us: None,
            last_us: None,
            last_ms: None,
        }
    }

    /// Whether the recording has an audit track so far: its size was recorded.
    pub fn started(&self) -> bool {
        self.last_us.is_some()
    }

    /// A display `FrameEnd` record at `t_us`.
    pub fn frame_end(&mut self, t_us: u64) -> Result<(), String> {
        self.first_frame_us.get_or_insert(t_us);
        self.at(t_us)
    }

    /// An `audio` record's Opus frame.
    pub fn audio(&mut self, t_us: u64, opus: &[u8]) -> Result<(), String> {
        self.at(t_us)?;
        self.muxer.audio(t_us, opus)
    }

    /// Any other record of the recording, in stored order.
    pub fn record(&mut self, t_us: u64, kind: u8, payload: &[u8]) -> Result<(), String> {
        self.at(t_us)?;
        let at_s = t_us as f64 / 1e6;
        match (kind, payload) {
            (crate::kind::LOST, _) => Err(format!("the recording lost records at {at_s:.1} s")),
            (crate::kind::AUDIT, [out::SIZE, size @ ..]) if matches!(size.len(), 4 | 5) => {
                if self.last_us.is_some() {
                    return Err(format!("the audit track started again at {at_s:.1} s"));
                }
                self.muxer.video_size_record(size)?;
                self.last_us = Some(t_us);
                Ok(())
            }
            (crate::kind::AUDIT, [out::VIDEO, key, au @ ..]) if self.last_us.is_some() => {
                let t_ms = match self.last_ms {
                    Some(last) => (t_us / 1000).max(last + 1),
                    None => t_us / 1000,
                };
                self.muxer.video(t_ms, *key == 1, au)?;
                self.last_ms = Some(t_ms);
                self.last_us = Some(t_us);
                Ok(())
            }
            (crate::kind::AUDIT, [out::END]) => {
                Err(format!("the audit track stopped at {at_s:.1} s"))
            }
            (crate::kind::AUDIT, _) => Err(format!(
                "an audit record at {at_s:.1} s out of its place: {} bytes",
                payload.len()
            )),
            _ => Ok(()),
        }
    }

    /// The track's rules at a record of `t_us`: started in time, and no gap.
    fn at(&self, t_us: u64) -> Result<(), String> {
        match (self.last_us, self.first_frame_us) {
            (Some(last), _) if t_us > last + AUDIT_GAP_US => Err(format!(
                "the audit track has no sample from {:.1} s to {:.1} s",
                last as f64 / 1e6,
                t_us as f64 / 1e6
            )),
            (None, Some(first)) if t_us > first + AUDIT_START_US => Err(format!(
                "the recording has no audit track from its first picture at {:.1} s",
                first as f64 / 1e6
            )),
            _ => Ok(()),
        }
    }

    /// Writes the MP4 to `out`, the recording having ended (or been read so far) at `end_us`.
    pub fn finish(self, end_us: u64, out: &mut impl Write) -> Result<Made, String> {
        if self.last_ms.is_none() {
            return Err("the recording has no audit track".into());
        }
        self.at(end_us)?;
        self.muxer.finish(end_us / 1000, out)
    }
}

/// The NAL units of an Annex B access unit, each without its start code and trailing zeros.
pub fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&s| s - 3)
        .chain(std::iter::once(data.len()))
        .collect();
    starts.into_iter().zip(ends).filter_map(move |(s, e)| {
        let mut e = e;
        while e > s && data[e - 1] == 0 {
            e -= 1;
        }
        (e > s).then(|| &data[s..e])
    })
}

/// The video's decoder configuration.
#[derive(Clone, Copy)]
enum Config<'a> {
    Av1(&'a Av1Config),
    Avc { sps: &'a [u8], pps: &'a [u8] },
}

/// AV1's OBU types that the muxer tells apart.
const OBU_SEQUENCE_HEADER: u8 = 1;
const OBU_TEMPORAL_DELIMITER: u8 = 2;
const OBU_FRAME_HEADER: u8 = 3;
const OBU_FRAME: u8 = 6;

/// One OBU of a temporal unit: its type, its bytes whole (header, size and payload) and its
/// payload.
struct Obu<'a> {
    kind: u8,
    whole: &'a [u8],
    payload: &'a [u8],
}

/// The OBUs of an AV1 temporal unit in the low-overhead format: each has its size.
fn obus(mut data: &[u8]) -> impl Iterator<Item = Result<Obu<'_>, String>> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let mut next = || -> Result<Obu<'_>, String> {
            let header = data[0];
            if header & 0x80 != 0 {
                return Err("an OBU whose forbidden bit is set".into());
            }
            if header & 0x02 == 0 {
                return Err("an OBU without its size".into());
            }
            let mut at = if header & 0x04 != 0 { 2 } else { 1 };
            // leb128, at most 8 bytes.
            let mut size = 0u64;
            for i in 0..8 {
                let byte = *data.get(at).ok_or("an OBU cut short in its size")?;
                at += 1;
                size |= u64::from(byte & 0x7f) << (7 * i);
                if byte & 0x80 == 0 {
                    break;
                }
                if i == 7 {
                    return Err("an OBU size of more than 8 bytes".into());
                }
            }
            let end = usize::try_from(size)
                .ok()
                .and_then(|size| at.checked_add(size))
                .filter(|end| *end <= data.len())
                .ok_or("an OBU longer than its temporal unit")?;
            let obu = Obu {
                kind: header >> 3 & 0x0f,
                whole: &data[..end],
                payload: &data[at..end],
            };
            data = &data[end..];
            Ok(obu)
        };
        let obu = next();
        if obu.is_err() {
            data = &[];
        }
        Some(obu)
    })
}

/// Reads an AV1 sequence header's bits, most significant first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn f(&mut self, n: u32) -> Result<u32, String> {
        let mut value = 0;
        for _ in 0..n {
            let byte = *self
                .data
                .get(self.at / 8)
                .ok_or("a sequence header cut short")?;
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    fn flag(&mut self) -> Result<bool, String> {
        Ok(self.f(1)? == 1)
    }

    /// uvlc(): a count of leading zeros, a one, then that many bits.
    fn uvlc(&mut self) -> Result<(), String> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 32 {
                return Err("a sequence header's uvlc of over 32 bits".into());
            }
        }
        if zeros < 32 {
            self.f(zeros)?;
        }
        Ok(())
    }
}

/// What a sequence header OBU (`whole`, with `payload` its payload) says for the `av1C`: its
/// profile, its first operating point's level and tier, its bit depth and whether it is
/// monochrome. The Main profile only (4:2:0), which is what Salsa's streams are.
fn av1_config(whole: &[u8], payload: &[u8]) -> Result<Av1Config, String> {
    let mut b = Bits {
        data: payload,
        at: 0,
    };
    let profile = b.f(3)? as u8;
    if profile != 0 {
        return Err(format!("an AV1 stream of profile {profile}"));
    }
    let _still_picture = b.flag()?;
    let reduced = b.flag()?;
    let (mut level, mut tier) = (0, 0);
    let mut decoder_model = None;
    if reduced {
        level = b.f(5)? as u8;
    } else {
        if b.flag()? {
            // timing_info()
            b.f(32)?;
            b.f(32)?;
            if b.flag()? {
                b.uvlc()?;
            }
            if b.flag()? {
                // decoder_model_info()
                let delay_bits = b.f(5)? + 1;
                b.f(32)?;
                b.f(5)?;
                b.f(5)?;
                decoder_model = Some(delay_bits);
            }
        }
        let initial_display_delay = b.flag()?;
        let points = b.f(5)? + 1;
        for i in 0..points {
            b.f(12)?;
            let l = b.f(5)? as u8;
            let t = if l > 7 { b.f(1)? as u8 } else { 0 };
            if i == 0 {
                (level, tier) = (l, t);
            }
            if let Some(bits) = decoder_model
                && b.flag()?
            {
                b.f(bits)?;
                b.f(bits)?;
                b.f(1)?;
            }
            if initial_display_delay && b.flag()? {
                b.f(4)?;
            }
        }
    }
    let (width_bits, height_bits) = (b.f(4)? + 1, b.f(4)? + 1);
    b.f(width_bits)?;
    b.f(height_bits)?;
    if !reduced && b.flag()? {
        // Frame ids.
        b.f(4)?;
        b.f(3)?;
    }
    // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter.
    b.f(3)?;
    if !reduced {
        // enable_interintra_compound, enable_masked_compound, enable_warped_motion,
        // enable_dual_filter.
        b.f(4)?;
        let order_hint = b.flag()?;
        if order_hint {
            // enable_jnt_comp, enable_ref_frame_mvs.
            b.f(2)?;
        }
        // seq_choose_screen_content_tools: the tools are the frames' choice (2), or forced.
        let screen_content = if b.flag()? { 2 } else { b.f(1)? };
        if screen_content > 0 && !b.flag()? {
            // seq_force_integer_mv.
            b.f(1)?;
        }
        if order_hint {
            b.f(3)?;
        }
    }
    // enable_superres, enable_cdef, enable_restoration.
    b.f(3)?;
    // color_config(), as far as the av1C goes: the Main profile is 8 or 10 bits, 4:2:0 or
    // monochrome.
    let high_bitdepth = b.flag()?;
    let monochrome = b.flag()?;
    Ok(Av1Config {
        sequence: whole.to_vec(),
        profile,
        level,
        tier,
        high_bitdepth,
        monochrome,
    })
}

struct Layout<'a> {
    width: u16,
    height: u16,
    config: Config<'a>,
    video: &'a [VideoSample],
    audio: &'a [(u64, u32)],
    sound: &'a Sound,
    duration_ms: u64,
}

impl Layout<'_> {
    fn moov(&self, base: u64) -> Vec<u8> {
        let tracks = if self.audio.is_empty() { 1 } else { 2 };
        let mut body = mvhd(self.duration_ms, tracks + 1);
        body.extend(self.video_trak(base));
        if !self.audio.is_empty() {
            body.extend(self.audio_trak(base));
        }
        boxed(b"moov", &body)
    }

    fn video_trak(&self, base: u64) -> Vec<u8> {
        let first = self.video[0].t_ms;
        // Each sample lasts until the next; the first from 0, the last until the end.
        let mut durations: Vec<u32> = self
            .video
            .windows(2)
            .map(|w| clamp32(w[1].t_ms - w[0].t_ms))
            .collect();
        let last = self.video[self.video.len() - 1].t_ms;
        durations.push(clamp32(self.duration_ms - last));
        durations[0] = durations[0].saturating_add(clamp32(first));
        let keys: Vec<u32> = (1..)
            .zip(self.video)
            .filter(|(_, s)| s.key)
            .map(|(n, _)| n)
            .collect();
        let sizes: Vec<u32> = self.video.iter().map(|s| s.size).collect();
        let offsets: Vec<u64> = self.video.iter().map(|s| base + s.offset).collect();
        let mut stbl = stsd(&match self.config {
            Config::Av1(av1) => self.av01(av1),
            Config::Avc { sps, pps } => self.avc1(sps, pps),
        });
        stbl.extend(stts(&durations));
        stbl.extend(full(b"stss", 0, 0, &u32s(&keys, true)));
        stbl.extend(stsc());
        stbl.extend(stsz(&sizes));
        stbl.extend(co64(&offsets));
        let mut minf = full(b"vmhd", 0, 1, &[0; 8]);
        minf.extend(dinf());
        minf.extend(boxed(b"stbl", &stbl));
        let mut mdia = mdhd(VIDEO_TIMESCALE, self.duration_ms);
        mdia.extend(hdlr(b"vide", "Salsa desktop"));
        mdia.extend(boxed(b"minf", &minf));
        let mut trak = tkhd(1, self.duration_ms, false, self.width, self.height);
        trak.extend(boxed(b"mdia", &mdia));
        boxed(b"trak", &trak)
    }

    /// AV1's sample entry (AV1 Codec ISO Media File Format Binding, 2.2 and 2.3): `av01` with
    /// its `av1C`, the stream's profile, level, tier and sample format, then its sequence header.
    fn av01(&self, av1: &Av1Config) -> Vec<u8> {
        let mut av1c = vec![
            // marker and version 1.
            0x81,
            av1.profile << 5 | av1.level & 0x1f,
            // seq_tier_0, high_bitdepth, twelve_bit (0), monochrome, the Main profile's 4:2:0
            // subsampling, and a chroma sample position that isn't said.
            av1.tier << 7
                | u8::from(av1.high_bitdepth) << 6
                | u8::from(av1.monochrome) << 4
                | 0b1100,
            // No initial presentation delay.
            0,
        ];
        av1c.extend(&av1.sequence);
        let mut b = self.visual_sample_entry();
        b.extend(boxed(b"av1C", &av1c));
        boxed(b"av01", &b)
    }

    fn avc1(&self, sps: &[u8], pps: &[u8]) -> Vec<u8> {
        let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
        avcc.extend((sps.len() as u16).to_be_bytes());
        avcc.extend(sps);
        avcc.push(1);
        avcc.extend((pps.len() as u16).to_be_bytes());
        avcc.extend(pps);
        let mut b = self.visual_sample_entry();
        b.extend(boxed(b"avcC", &avcc));
        boxed(b"avc1", &b)
    }

    /// A visual sample entry's fields, before its codec's configuration box.
    fn visual_sample_entry(&self) -> Vec<u8> {
        let mut b = sample_entry_head();
        b.extend([0; 16]); // pre_defined, reserved, pre_defined[3]
        b.extend(self.width.to_be_bytes());
        b.extend(self.height.to_be_bytes());
        b.extend(0x0048_0000u32.to_be_bytes());
        b.extend(0x0048_0000u32.to_be_bytes());
        b.extend(0u32.to_be_bytes());
        b.extend(1u16.to_be_bytes());
        b.extend([0; 32]); // compressorname
        b.extend(0x0018u16.to_be_bytes());
        b.extend((-1i16).to_be_bytes());
        b
    }

    fn audio_trak(&self, base: u64) -> Vec<u8> {
        let (timescale, frame) = self.sound.timing();
        let samples = self.audio.len() as u32;
        let duration = u64::from(samples) * u64::from(frame);
        let duration_ms = duration * 1000 / u64::from(timescale);
        let sizes: Vec<u32> = self.audio.iter().map(|a| a.1).collect();
        let offsets: Vec<u64> = self.audio.iter().map(|a| base + a.0).collect();
        let entry = match self.sound {
            Sound::Opus => opus_entry(),
            Sound::Aac {
                config,
                rate,
                channels,
            } => aac_entry(config, *rate, *channels),
        };
        let mut stbl = stsd(&entry);
        stbl.extend(full(
            b"stts",
            0,
            0,
            &[
                1u32.to_be_bytes(),
                samples.to_be_bytes(),
                frame.to_be_bytes(),
            ]
            .concat(),
        ));
        stbl.extend(stsc());
        stbl.extend(stsz(&sizes));
        stbl.extend(co64(&offsets));
        let mut minf = full(b"smhd", 0, 0, &[0; 4]);
        minf.extend(dinf());
        minf.extend(boxed(b"stbl", &stbl));
        let mut mdia = mdhd(timescale, duration);
        mdia.extend(hdlr(b"soun", "Salsa sound"));
        mdia.extend(boxed(b"minf", &minf));
        let mut trak = tkhd(2, duration_ms, true, 0, 0);
        trak.extend(boxed(b"mdia", &mdia));
        boxed(b"trak", &trak)
    }
}

fn clamp32(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

fn boxed(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 8);
    b.extend(((body.len() + 8) as u32).to_be_bytes());
    b.extend(name);
    b.extend(body);
    b
}

fn full(name: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 4);
    b.extend(((u32::from(version) << 24) | (flags & 0x00ff_ffff)).to_be_bytes());
    b.extend(body);
    boxed(name, &b)
}

/// A count, then the values; or the values alone.
fn u32s(values: &[u32], counted: bool) -> Vec<u8> {
    let mut b = Vec::with_capacity(values.len() * 4 + 4);
    if counted {
        b.extend((values.len() as u32).to_be_bytes());
    }
    for v in values {
        b.extend(v.to_be_bytes());
    }
    b
}

fn ftyp(codec: Codec) -> Vec<u8> {
    match codec {
        Codec::Av1 => boxed(b"ftyp", b"isom\0\0\x02\0isomiso2av01mp41"),
        Codec::H264 => boxed(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41"),
    }
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn mvhd(duration_ms: u64, next_track: u32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend([0; 8]); // creation and modification times
    b.extend(VIDEO_TIMESCALE.to_be_bytes());
    b.extend(clamp32(duration_ms).to_be_bytes());
    b.extend(0x0001_0000u32.to_be_bytes()); // rate 1.0
    b.extend(0x0100u16.to_be_bytes()); // volume 1.0
    b.extend([0; 10]);
    b.extend(u32s(&MATRIX, false));
    b.extend([0; 24]);
    b.extend(next_track.to_be_bytes());
    full(b"mvhd", 0, 0, &b)
}

fn tkhd(id: u32, duration_ms: u64, audio: bool, width: u16, height: u16) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend([0; 8]);
    b.extend(id.to_be_bytes());
    b.extend([0; 4]);
    b.extend(clamp32(duration_ms).to_be_bytes());
    b.extend([0; 8]);
    b.extend(0u16.to_be_bytes()); // layer
    b.extend(u16::from(audio).to_be_bytes()); // alternate group
    b.extend((if audio { 0x0100u16 } else { 0 }).to_be_bytes());
    b.extend([0; 2]);
    b.extend(u32s(&MATRIX, false));
    b.extend((u32::from(width) << 16).to_be_bytes());
    b.extend((u32::from(height) << 16).to_be_bytes());
    full(b"tkhd", 0, 3, &b)
}

fn mdhd(timescale: u32, duration: u64) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend([0; 8]);
    b.extend(timescale.to_be_bytes());
    b.extend(clamp32(duration).to_be_bytes());
    b.extend(0x55C4u16.to_be_bytes()); // und
    b.extend([0; 2]);
    full(b"mdhd", 0, 0, &b)
}

fn hdlr(kind: &[u8; 4], name: &str) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend(kind);
    b.extend([0; 12]);
    b.extend(name.as_bytes());
    b.push(0);
    full(b"hdlr", 0, 0, &b)
}

fn dinf() -> Vec<u8> {
    let url = full(b"url ", 0, 1, &[]);
    let mut dref = 1u32.to_be_bytes().to_vec();
    dref.extend(url);
    boxed(b"dinf", &full(b"dref", 0, 0, &dref))
}

/// A visual or audio sample entry's first 8 bytes: reserved, then data_reference_index 1.
fn sample_entry_head() -> Vec<u8> {
    vec![0, 0, 0, 0, 0, 0, 0, 1]
}

fn stsd(entry: &[u8]) -> Vec<u8> {
    let mut b = 1u32.to_be_bytes().to_vec();
    b.extend(entry);
    full(b"stsd", 0, 0, &b)
}

/// The durations, run-length coded.
fn stts(durations: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durations {
        match runs.last_mut() {
            Some((n, last)) if *last == d => *n += 1,
            _ => runs.push((1, d)),
        }
    }
    let mut b = (runs.len() as u32).to_be_bytes().to_vec();
    for (n, d) in runs {
        b.extend(n.to_be_bytes());
        b.extend(d.to_be_bytes());
    }
    full(b"stts", 0, 0, &b)
}

/// A sample per chunk.
fn stsc() -> Vec<u8> {
    full(b"stsc", 0, 0, &u32s(&[1, 1, 1, 1], false))
}

fn stsz(sizes: &[u32]) -> Vec<u8> {
    let mut b = 0u32.to_be_bytes().to_vec();
    b.extend(u32s(sizes, true));
    full(b"stsz", 0, 0, &b)
}

fn co64(offsets: &[u64]) -> Vec<u8> {
    let mut b = (offsets.len() as u32).to_be_bytes().to_vec();
    for o in offsets {
        b.extend(o.to_be_bytes());
    }
    full(b"co64", 0, 0, &b)
}

/// `Opus` with its `dOps` (the Opus-in-ISOBMFF mapping): stereo at 48 kHz, mapping family 0.
fn opus_entry() -> Vec<u8> {
    let mut b = sample_entry_head();
    b.extend([0; 8]); // reserved
    b.extend(2u16.to_be_bytes()); // channelcount
    b.extend(16u16.to_be_bytes()); // samplesize
    b.extend([0; 4]); // pre_defined, reserved
    b.extend((AUDIO_TIMESCALE << 16).to_be_bytes());
    let mut dops = vec![0, 2];
    dops.extend(0u16.to_be_bytes()); // pre-skip
    dops.extend(AUDIO_TIMESCALE.to_be_bytes());
    dops.extend(0i16.to_be_bytes()); // output gain
    dops.push(0); // channel mapping family
    b.extend(boxed(b"dOps", &dops));
    boxed(b"Opus", &b)
}

/// AAC passthrough: `mp4a` with its `esds` (ISO/IEC 14496-1's ES descriptor: MPEG-4 audio, its
/// AudioSpecificConfig as the decoder's specific info).
fn aac_entry(config: &[u8], rate: u32, channels: u16) -> Vec<u8> {
    let mut b = sample_entry_head();
    b.extend([0; 8]); // reserved
    b.extend(channels.to_be_bytes()); // channelcount
    b.extend(16u16.to_be_bytes()); // samplesize
    b.extend([0; 4]); // pre_defined, reserved
    b.extend((rate << 16).to_be_bytes());
    let descriptor = |tag: u8, body: &[u8]| {
        let mut d = vec![tag, body.len() as u8];
        d.extend(body);
        d
    };
    let mut decoder = vec![0x40, 0x15, 0, 0, 0]; // MPEG-4 audio, an audio stream, bufferSizeDB
    decoder.extend(0u32.to_be_bytes()); // maxBitrate
    decoder.extend(0u32.to_be_bytes()); // avgBitrate
    decoder.extend(descriptor(0x05, config));
    let mut es = vec![0, 0, 0]; // ES_ID, flags
    es.extend(descriptor(0x04, &decoder));
    es.extend(descriptor(0x06, &[0x02])); // SLConfig: MP4's predefined
    b.extend(full(b"esds", 0, 0, &descriptor(0x03, &es)));
    boxed(b"mp4a", &b)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// An access unit: SPS, PPS and an IDR slice, or a P slice.
    fn au(key: bool, fill: u8) -> Vec<u8> {
        let mut b = Vec::new();
        if key {
            b.extend([0, 0, 0, 1, 0x67, 0x42, 0xC0, 0x1F, 0xAA]);
            b.extend([0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80]);
            b.extend([0, 0, 1, 0x65, fill, fill, fill]);
        } else {
            b.extend([0, 0, 0, 1, 0x09, 0xF0]);
            b.extend([0, 0, 1, 0x41, fill, fill, 0]);
        }
        b
    }

    /// The boxes at the top of `data`, or inside a box's body: name, body.
    fn boxes(data: &[u8]) -> Vec<(String, &[u8])> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 8 <= data.len() {
            let mut size = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
            let name = String::from_utf8_lossy(&data[i + 4..i + 8]).into_owned();
            let mut head = 8;
            if size == 1 {
                size = u64::from_be_bytes(data[i + 8..i + 16].try_into().unwrap()) as usize;
                head = 16;
            }
            out.push((name, &data[i + head..i + size]));
            i += size;
        }
        assert_eq!(i, data.len(), "the boxes fill their parent exactly");
        out
    }

    fn find<'a>(data: &'a [u8], path: &[&str]) -> &'a [u8] {
        let mut here = data;
        for name in path {
            here = boxes(here)
                .into_iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("no {name}"))
                .1;
        }
        here
    }

    fn be32(b: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn mux(f: impl FnOnce(&mut Muxer<Cursor<Vec<u8>>>), end_ms: u64) -> (Vec<u8>, Made) {
        let mut m = Muxer::new(Cursor::new(Vec::new()));
        f(&mut m);
        let mut out = Vec::new();
        let made = m.finish(end_ms, &mut out).unwrap();
        (out, made)
    }

    #[test]
    fn an_mp4_has_its_index_first_and_every_sample_where_its_offset_says() {
        let (out, made) = mux(
            |m| {
                m.video_size(64, 32, Codec::H264).unwrap();
                m.video(0, true, &au(true, 1)).unwrap();
                m.video(500, false, &au(false, 2)).unwrap();
                m.video(1000, false, &au(false, 3)).unwrap();
                m.video(60_000, true, &au(true, 4)).unwrap();
            },
            61_000,
        );
        let top: Vec<String> = boxes(&out).into_iter().map(|(n, _)| n).collect();
        assert_eq!(top, ["ftyp", "moov", "mdat"]);
        assert_eq!(made.bytes, out.len() as u64);
        assert_eq!(
            (made.video_samples, made.key_samples, made.audio_samples),
            (4, 2, 0)
        );
        assert_eq!(made.duration_ms, 61_000);
        let trak = |p: &[&str]| {
            let mut path = vec!["moov", "trak", "mdia", "minf", "stbl"];
            path.extend(p);
            find(&out, &path).to_vec()
        };
        // Sync samples 1 and 4; durations 500, 500, 59,000 and the last 1,000.
        assert_eq!(trak(&["stss"])[4..], [0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 4]);
        let stts = trak(&["stts"]);
        assert_eq!(be32(&stts, 4), 3);
        assert_eq!(
            (
                be32(&stts, 8),
                be32(&stts, 12),
                be32(&stts, 16),
                be32(&stts, 20)
            ),
            (2, 500, 1, 59_000)
        );
        assert_eq!((be32(&stts, 24), be32(&stts, 28)), (1, 1000));
        // Each sample is length-prefixed NALs at its offset, without its SPS, PPS or AUD.
        let stsz = trak(&["stsz"]);
        let co64 = trak(&["co64"]);
        let sample = |n: usize| {
            let size = be32(&stsz, 12 + 4 * n) as usize;
            let at = u64::from_be_bytes(co64[8 + 8 * n..16 + 8 * n].try_into().unwrap()) as usize;
            out[at..at + size].to_vec()
        };
        assert_eq!(sample(0), [0, 0, 0, 4, 0x65, 1, 1, 1]);
        assert_eq!(sample(1), [0, 0, 0, 3, 0x41, 2, 2]);
        assert_eq!(sample(3), [0, 0, 0, 4, 0x65, 4, 4, 4]);
        // The avcC holds the SPS and PPS; the sample entry the size.
        let stsd = trak(&["stsd"]);
        let avc1 = &stsd[8..];
        assert_eq!(&avc1[4..8], b"avc1");
        assert_eq!(u16::from_be_bytes([avc1[32], avc1[33]]), 64);
        assert_eq!(u16::from_be_bytes([avc1[34], avc1[35]]), 32);
        let avcc = boxes(&avc1[8 + 78..]);
        assert_eq!(avcc[0].0, "avcC");
        assert_eq!(
            avcc[0].1,
            [
                1, 0x42, 0xC0, 0x1F, 0xFF, 0xE1, 0, 5, 0x67, 0x42, 0xC0, 0x1F, 0xAA, 1, 0, 4, 0x68,
                0xCE, 0x3C, 0x80
            ]
        );
    }

    #[test]
    fn the_first_sample_starts_at_zero_and_sound_fills_its_gaps_with_silence() {
        let (out, made) = mux(
            |m| {
                m.video_size(16, 16, Codec::H264).unwrap();
                m.video(1200, true, &au(true, 1)).unwrap();
                m.audio(40_000, &[0xFC, 1, 2]).unwrap();
                // Late by 3 ms: still slot 3.
                m.audio(63_000, &[0xFC, 3]).unwrap();
                // Early: its slot (3) is taken, and it goes next.
                m.audio(50_000, &[0xFC, 4]).unwrap();
            },
            2000,
        );
        assert_eq!(made.audio_samples, 5);
        let traks: Vec<&[u8]> = boxes(find(&out, &["moov"]))
            .into_iter()
            .filter(|(n, _)| n == "trak")
            .map(|(_, b)| b)
            .collect();
        assert_eq!(traks.len(), 2);
        let video_stts = find(traks[0], &["mdia", "minf", "stbl", "stts"]);
        assert_eq!(
            (
                be32(video_stts, 4),
                be32(video_stts, 8),
                be32(video_stts, 12)
            ),
            (1, 1, 2000)
        );
        let stbl = find(traks[1], &["mdia", "minf", "stbl"]);
        let stsz = find(stbl, &["stsz"]);
        let sizes: Vec<u32> = (0..5).map(|n| be32(stsz, 12 + 4 * n)).collect();
        assert_eq!(sizes, [3, 3, 3, 2, 2]);
        let co64 = find(stbl, &["co64"]);
        let at = |n: usize| u64::from_be_bytes(co64[8 + 8 * n..16 + 8 * n].try_into().unwrap());
        // The silent frame is stored once.
        assert_eq!(at(0), at(1));
        assert_eq!(out[at(0) as usize..at(0) as usize + 3], SILENT_FRAME);
        assert_eq!(out[at(2) as usize..at(2) as usize + 3], [0xFC, 1, 2]);
        let stts = find(stbl, &["stts"]);
        assert_eq!((be32(stts, 8), be32(stts, 12)), (5, AUDIO_FRAME));
        assert!(find(stbl, &["stsd"]).windows(4).any(|w| w == b"dOps"));
    }

    /// AAC passthrough: a recording whose sound is AAC gets an `mp4a` track at the stream's rate,
    /// a sample per 1,024 samples in the slot its time names, the gaps filled with AAC's silent
    /// frame; an Opus frame after it is left out, and a bad config is refused.
    #[test]
    fn an_aac_recordings_sound_is_an_mp4a_track() {
        let asc = [0x12, 0x10];
        let (out, made) = mux(
            |m| {
                m.video_size(16, 16, Codec::H264).unwrap();
                m.video(0, true, &au(true, 1)).unwrap();
                // Slot 2 starts at 46.4 ms: 47 ms is in it.
                m.aac(47_000, &asc, &[0x21, 1, 2]).unwrap();
                m.aac(70_000, &asc, &[0x21, 3]).unwrap();
                m.audio(90_000, &[0xFC, 9]).unwrap();
                assert!(m.aac(95_000, &[0x2a, 0x10], &[0x21]).is_err());
                assert!(m.aac(95_000, &asc, &[]).is_err());
                let long = [[0x12, 0x10].as_slice(), &[0; MAX_AAC_CONFIG - 1]].concat();
                assert!(m.aac(95_000, &long, &[0x21]).is_err());
            },
            1000,
        );
        assert_eq!(made.audio_samples, 4);
        let traks: Vec<&[u8]> = boxes(find(&out, &["moov"]))
            .into_iter()
            .filter(|(n, _)| n == "trak")
            .map(|(_, b)| b)
            .collect();
        let mdhd = find(traks[1], &["mdia", "mdhd"]);
        assert_eq!(be32(mdhd, 12), 44_100);
        let stbl = find(traks[1], &["mdia", "minf", "stbl"]);
        let stsz = find(stbl, &["stsz"]);
        let sizes: Vec<u32> = (0..4).map(|n| be32(stsz, 12 + 4 * n)).collect();
        assert_eq!(sizes, [9, 9, 3, 2]);
        let co64 = find(stbl, &["co64"]);
        let at = |n: usize| u64::from_be_bytes(co64[8 + 8 * n..16 + 8 * n].try_into().unwrap());
        assert_eq!(at(0), at(1));
        assert_eq!(out[at(0) as usize..at(0) as usize + 9], SILENT_AAC_STEREO);
        assert_eq!(out[at(2) as usize..at(2) as usize + 3], [0x21, 1, 2]);
        let stts = find(stbl, &["stts"]);
        assert_eq!((be32(stts, 8), be32(stts, 12)), (4, AAC_FRAME));
        let stsd = find(stbl, &["stsd"]);
        assert!(stsd.windows(4).any(|w| w == b"mp4a"));
        // The esds ends with the config, then SLConfig's predefined 2.
        let esds = stsd.windows(4).position(|w| w == b"esds").unwrap();
        assert!(
            stsd[esds..]
                .windows(5)
                .any(|w| w == [0x05, 2, 0x12, 0x10, 0x06])
        );
        // Through a replay's records: kind 5 is the config's length, the config, the unit.
        let mut input = Vec::new();
        let mut record = |t_us: u64, kind: u8, payload: &[u8]| {
            input.extend(t_us.to_be_bytes());
            input.push(kind);
            input.extend((payload.len() as u32).to_be_bytes());
            input.extend(payload);
        };
        record(0, out::SIZE, &[0, 16, 0, 16]);
        let mut key = vec![1];
        key.extend(au(true, 1));
        record(0, out::VIDEO, &key);
        record(0, out::AAC, &[2, 0x12, 0x10, 0x21, 7]);
        record(500_000, out::END, &[]);
        let mut mp4 = Vec::new();
        let made = from_replay(
            &mut input.as_slice(),
            Cursor::new(Vec::new()),
            &mut mp4,
            500_000,
        )
        .unwrap();
        assert_eq!(made.audio_samples, 1);
    }

    #[test]
    fn samples_out_of_order_or_without_a_key_frame_are_refused() {
        let mut m = Muxer::new(Cursor::new(Vec::new()));
        assert!(m.video(0, true, &au(true, 1)).is_err(), "no size yet");
        m.video_size(16, 16, Codec::H264).unwrap();
        assert!(m.video_size(32, 16, Codec::H264).is_err());
        assert!(m.video(0, false, &au(false, 1)).is_err(), "not a key frame");
        m.video(10, true, &au(true, 1)).unwrap();
        assert!(m.video(10, false, &au(false, 1)).is_err(), "not later");
        assert!(
            m.video(20, false, &[0, 0, 1, 0x09, 0xF0]).is_err(),
            "no picture"
        );
        assert!(m.audio(0, &[]).is_err());
        assert!(m.audio(0, &[0; MAX_OPUS + 1]).is_err());
        assert!(
            Muxer::new(Cursor::new(Vec::new()))
                .finish(10, &mut Vec::new())
                .is_err(),
            "no picture at all"
        );
        assert!(
            Muxer::new(Cursor::new(Vec::new()))
                .video_size(0, 16, Codec::H264)
                .is_err()
        );
        assert!(
            Muxer::new(Cursor::new(Vec::new()))
                .video_size(MAX_SIDE + 1, 16, Codec::H264)
                .is_err()
        );
    }

    /// Three AV1 temporal units of a 64 × 48 stream, as libaom makes them: a key frame and two
    /// more.
    fn av1_units() -> Vec<(bool, Vec<u8>)> {
        let mut encoder = salsa_aom::Encoder::new(&salsa_aom::Config {
            width: 64,
            height: 48,
            fps: 2.0,
            bitrate: 500_000,
            layers: 1,
            threads: 1,
            speed: 10,
            min_quantizer: 0,
            max_quantizer: 63,
            color: salsa_aom::Color::Bt709Full,
        })
        .unwrap();
        (0..3u8)
            .map(|n| {
                let y: Vec<u8> = (0..64 * 48)
                    .map(|i| ((i % 64) as u8).wrapping_mul(3).wrapping_add(n * 40))
                    .collect();
                let c = vec![128u8; 32 * 24];
                let planes = salsa_aom::Planes {
                    y: &y,
                    u: &c,
                    v: &c,
                    strides: (64, 32, 32),
                    width: 64,
                    height: 48,
                };
                let unit = encoder.encode(planes, u64::from(n) * 500, false).unwrap();
                (unit.key, unit.data)
            })
            .collect()
    }

    /// An AV1 video: `av01` with the key frame's sequence header in its `av1C`, each sample its
    /// temporal unit without the temporal delimiter, and what a decoder shows of the samples
    /// what it shows of the temporal units.
    #[test]
    fn an_av1_video_is_an_av01_track_with_its_sequence_header() {
        let units = av1_units();
        assert_eq!(
            units.iter().map(|u| u.0).collect::<Vec<_>>(),
            [true, false, false]
        );
        let (out, made) = mux(
            |m| {
                m.video_size_record(&[0, 64, 0, 48, out::AV1]).unwrap();
                for (n, (key, unit)) in units.iter().enumerate() {
                    m.video(n as u64 * 500, *key, unit).unwrap();
                }
            },
            2_000,
        );
        assert_eq!((made.width, made.height), (64, 48));
        assert_eq!((made.video_samples, made.key_samples), (3, 1));
        assert_eq!(find(&out, &["ftyp"]), b"isom\0\0\x02\0isomiso2av01mp41");
        let path = |name: &'static str| ["moov", "trak", "mdia", "minf", "stbl", name];
        let stsd = find(&out, &path("stsd"));
        // One entry, an av01 visual sample entry of 64 × 48 whose one box is the av1C.
        assert_eq!(be32(stsd, 4), 1);
        let entry = &boxes(&stsd[8..])[0];
        assert_eq!(entry.0, "av01");
        assert_eq!(entry.1[24..28], [0, 64, 0, 48]);
        let inner = boxes(&entry.1[78..]);
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0].0, "av1C");
        let av1c = inner[0].1;
        // Version 1; the Main profile at level 2.0; the main tier, 8 bits, 4:2:0.
        assert_eq!(av1c[..4], [0x81, 0x00, 0x0C, 0x00]);
        // Then the sequence header OBU, which the key frame's sample still begins with.
        let sequence = &av1c[4..];
        assert_eq!(sequence[0] >> 3 & 0x0f, OBU_SEQUENCE_HEADER);
        let sizes = find(&out, &path("stsz"));
        let offsets = find(&out, &path("co64"));
        let mut decoder = salsa_aom::Decoder::new().unwrap();
        let mut whole = salsa_aom::Decoder::new().unwrap();
        for (n, (_, unit)) in units.iter().enumerate() {
            let size = be32(sizes, 12 + 4 * n) as usize;
            let at = u64::from_be_bytes(offsets[8 + 8 * n..16 + 8 * n].try_into().unwrap());
            let sample = &out[at as usize..at as usize + size];
            // The temporal unit less its temporal delimiter (two bytes).
            assert_eq!(unit[0] >> 3 & 0x0f, OBU_TEMPORAL_DELIMITER);
            assert_eq!(sample, &unit[2..], "sample {n}");
            assert_eq!(
                decoder.decode(sample).unwrap(),
                whole.decode(unit).unwrap(),
                "sample {n}"
            );
        }
        assert!(sample_starts_with(&out, &path("co64"), sequence));
        assert_eq!(find(&out, &path("stss"))[4..], [0, 0, 0, 1, 0, 0, 0, 1]);
    }

    /// Whether the first sample begins with `bytes`.
    fn sample_starts_with(out: &[u8], co64: &[&str], bytes: &[u8]) -> bool {
        let offsets = find(out, co64);
        let at = u64::from_be_bytes(offsets[8..16].try_into().unwrap()) as usize;
        out[at..].starts_with(bytes)
    }

    /// What isn't an AV1 temporal unit the muxer can keep is refused, and so is a video size
    /// record of a codec it doesn't know.
    #[test]
    fn av1_samples_that_dont_parse_are_refused() {
        let units = av1_units();
        let key = &units[0].1;
        let av1 = || {
            let mut m = Muxer::new(Cursor::new(Vec::new()));
            m.video_size(64, 48, Codec::Av1).unwrap();
            m
        };
        // Cut short, inside an OBU.
        let err = av1().video(0, true, &key[..key.len() - 3]).unwrap_err();
        assert!(err.contains("longer than its temporal unit"), "{err}");
        // An OBU without its size, and one with the forbidden bit.
        let mut unsized_ = key.clone();
        unsized_[0] &= !0x02;
        assert!(
            av1()
                .video(0, true, &unsized_)
                .unwrap_err()
                .contains("without its size")
        );
        let mut forbidden = key.clone();
        forbidden[0] |= 0x80;
        assert!(
            av1()
                .video(0, true, &forbidden)
                .unwrap_err()
                .contains("forbidden")
        );
        // A first sample that is no key frame's: it has no sequence header.
        let err = av1().video(0, true, &units[1].1).unwrap_err();
        assert!(err.contains("no sequence header"), "{err}");
        // Only a temporal delimiter: no picture.
        let err = av1().video(0, true, &key[..2]).unwrap_err();
        assert!(err.contains("no picture"), "{err}");
        // H.264 where AV1 was said, and AV1 where H.264 was.
        assert!(av1().video(0, true, &au(true, 1)).is_err());
        let mut m = Muxer::new(Cursor::new(Vec::new()));
        m.video_size(64, 48, Codec::H264).unwrap();
        assert!(m.video(0, true, key).is_err());
        // The codec is the size record's fifth byte; four bytes are H.264's.
        let mut m = Muxer::new(Cursor::new(Vec::new()));
        m.video_size_record(&[0, 64, 0, 48]).unwrap();
        assert!(
            m.video_size(64, 48, Codec::Av1).is_err(),
            "the codec changed"
        );
        m.video(0, true, &au(true, 1)).unwrap();
        let mut m = Muxer::new(Cursor::new(Vec::new()));
        assert!(m.video_size_record(&[0, 64, 0, 48, 9]).is_err());
        assert!(m.video_size_record(&[0, 64, 0]).is_err());
        assert_eq!(Codec::of(Codec::Av1.byte()), Some(Codec::Av1));
        assert_eq!(Codec::of(Codec::H264.byte()), Some(Codec::H264));
    }

    #[test]
    fn nal_units_split_on_both_start_codes() {
        let data = [
            0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3, 0,
        ];
        let nals: Vec<&[u8]> = nal_units(&data).collect();
        assert_eq!(nals, [&[0x67, 1][..], &[0x68, 2], &[0x65, 3]]);
    }

    /// An audit record's payload.
    fn audit(kind: u8, rest: &[u8]) -> Vec<u8> {
        [&[kind][..], rest].concat()
    }

    fn sized() -> Vec<u8> {
        audit(out::SIZE, &[0, 64, 0, 32])
    }

    fn sample(key: bool, fill: u8) -> Vec<u8> {
        audit(out::VIDEO, &[&[u8::from(key)][..], &au(key, fill)].concat())
    }

    /// A track fed `records` (s, kind, payload; kind 0 for a display `FrameEnd`), finished at
    /// `end_s`.
    fn track(records: &[(f64, u8, Vec<u8>)], end_s: f64) -> Result<Made, String> {
        let us = |s: f64| (s * 1e6) as u64;
        let mut t = AuditTrack::new(Cursor::new(Vec::new()));
        for (s, kind, payload) in records {
            match kind {
                0 => t.frame_end(us(*s))?,
                _ => t.record(us(*s), *kind, payload)?,
            }
        }
        t.finish(us(end_s), &mut Vec::new())
    }

    #[test]
    fn a_whole_audit_track_is_muxed_and_the_rest_says_why_not() {
        use crate::kind::{AUDIT, EVENT, LOST};
        let whole = vec![
            (0.2, 0, Vec::new()),
            (0.9, AUDIT, sized()),
            (0.9, AUDIT, sample(true, 1)),
            // Two in one millisecond: the second is shown a millisecond later.
            (0.9, AUDIT, sample(false, 2)),
            (60.9, AUDIT, sample(true, 3)),
            (61.0, EVENT, b"{}".to_vec()),
        ];
        let made = track(&whole, 125.0).unwrap();
        assert_eq!((made.width, made.height), (64, 32));
        assert_eq!((made.video_samples, made.key_samples), (3, 2));
        assert_eq!(made.duration_ms, 125_000);

        let not = |records: Vec<(f64, u8, Vec<u8>)>, end: f64| track(&records, end).unwrap_err();
        // Past the last sample's minute, and some.
        assert!(not(whole.clone(), 131.0).contains("no sample from 60.9 s to 131.0 s"));
        // None at all, or none soon after the first picture: read no further than that.
        assert_eq!(not(vec![], 5.0), "the recording has no audit track");
        let late = vec![(1.0, 0, Vec::new()), (6.5, AUDIT, sized())];
        assert!(not(late, 7.0).contains("no audit track from its first picture at 1.0 s"));
        // salsa frame started again: a second size.
        let mut again = whole.clone();
        again.push((62.0, AUDIT, sized()));
        assert!(not(again, 63.0).contains("started again at 62.0 s"));
        // Stopped, or the recording lost records.
        let mut stopped = whole.clone();
        stopped.push((62.0, AUDIT, audit(out::END, &[])));
        assert!(not(stopped, 63.0).contains("stopped at 62.0 s"));
        let mut lost = whole.clone();
        lost.insert(3, (1.0, LOST, b"{}".to_vec()));
        assert!(not(lost, 63.0).contains("lost records at 1.0 s"));
        // An access unit before the size.
        let early = vec![(0.2, AUDIT, sample(true, 1))];
        assert!(not(early, 1.0).contains("out of its place"));
        // The muxer's own rules: the first sample is a key frame.
        let delta = vec![(0.2, AUDIT, sized()), (0.5, AUDIT, sample(false, 1))];
        assert!(not(delta, 1.0).contains("isn't a key frame"));

        // An AV1 track: its size record names the codec, and its samples are temporal units.
        let units = av1_units();
        let av1 =
            |key: bool, unit: &[u8]| audit(out::VIDEO, &[&[u8::from(key)][..], unit].concat());
        let track_av1 = vec![
            (0.2, 0, Vec::new()),
            (0.9, AUDIT, audit(out::SIZE, &[0, 64, 0, 48, out::AV1])),
            (0.9, AUDIT, av1(true, &units[0].1)),
            (1.4, AUDIT, av1(false, &units[1].1)),
            (1.9, AUDIT, av1(false, &units[2].1)),
        ];
        let made = track(&track_av1, 30.0).unwrap();
        assert_eq!((made.width, made.height), (64, 48));
        assert_eq!((made.video_samples, made.key_samples), (3, 1));
        // A size record of a codec this build doesn't know, or of no size.
        let unknown = vec![(0.2, AUDIT, audit(out::SIZE, &[0, 64, 0, 48, 7]))];
        assert!(not(unknown, 1.0).contains("a codec this build doesn't know"));
        let short = vec![(0.2, AUDIT, audit(out::SIZE, &[0, 64, 0]))];
        assert!(not(short, 1.0).contains("out of its place"));
    }
}
