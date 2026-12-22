//! What `probe desktop --audio` heard: channel 7's frames, how they came,
//! their `red` copies, and the sound itself, decoded with libopus as the page decodes it. AAC
//! passthrough's `AacFrame`s (`--audio-aac`) are counted, with their config, and not decoded. And
//! `rec sound`: where a desktop recording's sound starts, from its `audio` records decoded the same
//! way (the oracle of the forensic replay's sound at every speed).

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// Samples a channel in one 20 ms frame at 48 kHz.
const FRAME: usize = 960;
/// The decoded sound's start the measure leaves out.
const SKIP_MS: usize = 200;
/// Below this peak the sound is silence: no frequency.
const QUIET: f32 = 1.0 / 64.0;

/// The frames received.
#[derive(Debug, Default)]
pub struct Heard {
    pub asked: bool,
    datagrams: u64,
    stream: u64,
    max_datagram: usize,
    red: u64,
    /// Each frame's packet, and the `red` that came with it, by seq.
    packets: BTreeMap<u64, Vec<u8>>,
    reds: BTreeMap<u64, Vec<u8>>,
    /// AAC passthrough: the `AacFrame`s, their bytes, and the last config, in hex.
    aac_frames: u64,
    aac_bytes: u64,
    aac_config: Option<String>,
}

impl Heard {
    /// One `OpusFrame`: as a datagram of `bytes`, or on the stream.
    pub fn frame(
        &mut self,
        seq: u64,
        opus: Vec<u8>,
        red: Option<Vec<u8>>,
        datagram: Option<usize>,
    ) {
        match datagram {
            Some(bytes) => {
                self.datagrams += 1;
                self.max_datagram = self.max_datagram.max(bytes);
            }
            None => self.stream += 1,
        }
        if let Some(red) = red {
            self.red += 1;
            self.reds.insert(seq, red);
        }
        self.packets.insert(seq, opus);
    }

    /// One `AacFrame` of `len` bytes of AAC: as a datagram of `bytes`, or on the stream.
    pub fn aac_frame(&mut self, len: usize, config: &[u8], datagram: Option<usize>) {
        match datagram {
            Some(bytes) => {
                self.datagrams += 1;
                self.max_datagram = self.max_datagram.max(bytes);
            }
            None => self.stream += 1,
        }
        self.aac_frames += 1;
        self.aac_bytes += len as u64;
        self.aac_config = Some(config.iter().map(|b| format!("{b:02x}")).collect());
    }

    /// The report: `{"asked", "frames", "datagrams", "stream", "max_datagram", "seq_first",
    /// "seq_last", "gaps", "red", "red_matches", "recovered", "freq_hz", "peak", "aac_frames",
    /// "aac_bytes", "aac_config"}`: `frames` and the seqs and gaps count the Opus frames alone,
    /// `datagrams` and `stream` both kinds.
    pub fn json(&self) -> Value {
        let first = self.packets.keys().next().copied();
        let last = self.packets.keys().next_back().copied();
        // Each frame's `red` against the frame before, when that one came too.
        let red_matches = self
            .reds
            .iter()
            .filter(|(seq, red)| {
                seq.checked_sub(1)
                    .and_then(|before| self.packets.get(&before))
                    .is_some_and(|p| p == *red)
            })
            .count();
        // The stream in order: a missing frame from the next one's `red`, else a gap.
        let (mut gaps, mut recovered) = (0u64, 0u64);
        let mut order: Vec<Option<&Vec<u8>>> = Vec::new();
        if let (Some(first), Some(last)) = (first, last) {
            for seq in first..=last {
                let packet = self.packets.get(&seq).or_else(|| {
                    let red = self.reds.get(&(seq + 1));
                    if red.is_some() {
                        recovered += 1;
                    }
                    red
                });
                if packet.is_none() {
                    gaps += 1;
                }
                order.push(packet);
            }
        }
        let (freq_hz, peak) = measure(&decode(&order));
        json!({
            "asked": self.asked,
            "frames": self.datagrams + self.stream - self.aac_frames,
            "datagrams": self.datagrams,
            "stream": self.stream,
            "max_datagram": self.max_datagram,
            "seq_first": first,
            "seq_last": last,
            "gaps": gaps,
            "red": self.red,
            "red_matches": red_matches,
            "recovered": recovered,
            "freq_hz": freq_hz,
            "peak": peak,
            "aac_frames": self.aac_frames,
            "aac_bytes": self.aac_bytes,
            "aac_config": self.aac_config,
        })
    }
}

/// The left channel, decoded in order: a gap is 20 ms of silence, and a packet that doesn't decode
/// is too.
fn decode(order: &[Option<&Vec<u8>>]) -> Vec<f32> {
    let Ok(mut decoder) = opus::Decoder::new(48_000, opus::Channels::Stereo) else {
        return Vec::new();
    };
    let mut left = Vec::with_capacity(order.len() * FRAME);
    let mut out = vec![0f32; 2 * FRAME];
    for packet in order {
        let n = match packet {
            Some(p) => decoder.decode_float(p, &mut out, false).unwrap_or(0),
            None => 0,
        };
        if n == 0 {
            left.extend(std::iter::repeat_n(0.0, FRAME));
            continue;
        }
        left.extend(out[..2 * n].iter().step_by(2));
    }
    left
}

/// A sound's measures, over everything after the first 200 ms: upward zero crossings a
/// second, 0 while the peak is under 1/64; and the peak.
pub fn measure(left: &[f32]) -> (f64, f64) {
    let skip = SKIP_MS * 48;
    let Some(rest) = left.get(skip..).filter(|r| r.len() > 1) else {
        return (0.0, 0.0);
    };
    let peak = rest.iter().fold(0f32, |m, s| m.max(s.abs()));
    if peak < QUIET {
        return (0.0, f64::from(peak));
    }
    let ups = rest
        .windows(2)
        .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
        .count();
    let hz = ups as f64 * 48_000.0 / rest.len() as f64;
    (
        (hz * 10.0).round() / 10.0,
        (f64::from(peak) * 1000.0).round() / 1000.0,
    )
}

/// Samples below [`QUIET`] in a row before a loud one is an onset: 100 ms.
const ONSET_QUIET_SAMPLES: usize = 100 * 48;

/// The onsets of a recording's sound: its `OpusFrame`s, each with its record's time in µs, decoded
/// in order with libopus (a missing seq is 20 ms of quiet, a packet that doesn't decode too). An
/// onset is a left-channel sample of 1/64 or more after 100 ms or more below it (the recording's
/// start counts as quiet), at its record's time plus its place in the frame, in ms to 0.1.
pub fn onsets(frames: &[(u64, u64, Vec<u8>)]) -> Vec<f64> {
    let Ok(mut decoder) = opus::Decoder::new(48_000, opus::Channels::Stereo) else {
        return Vec::new();
    };
    let mut out = vec![0f32; 2 * FRAME];
    let mut quiet = ONSET_QUIET_SAMPLES;
    let mut found = Vec::new();
    let mut last: Option<u64> = None;
    for (t_us, seq, packet) in frames {
        if let Some(l) = last {
            let missing = seq.saturating_sub(l + 1).min(50) as usize;
            quiet = (quiet + missing * FRAME).min(ONSET_QUIET_SAMPLES);
        }
        last = Some(*seq);
        let n = decoder.decode_float(packet, &mut out, false).unwrap_or(0);
        if n == 0 {
            quiet = (quiet + FRAME).min(ONSET_QUIET_SAMPLES);
            continue;
        }
        for (i, s) in out[..2 * n].iter().step_by(2).enumerate() {
            if s.abs() >= QUIET {
                if quiet >= ONSET_QUIET_SAMPLES {
                    let ms = *t_us as f64 / 1000.0 + i as f64 / 48.0;
                    found.push((ms * 10.0).round() / 10.0);
                }
                quiet = 0;
            } else if quiet < ONSET_QUIET_SAMPLES {
                quiet += 1;
            }
        }
    }
    found
}

/// `rec sound`: the recording `id`'s `audio` records ([`crate::picture`]'s reader, verified) and
/// their [`onsets`], as `{"recording", "frames", "onsets_ms"}`.
pub fn recorded(state: &std::path::Path, id: &str) -> anyhow::Result<Value> {
    use salsa_proto::audio::AudioMessage;
    let mut frames = Vec::new();
    crate::picture::read_records(state, id, |t_us, kind, payload| {
        if kind == salsa_rec::kind::AUDIO
            && let Ok(AudioMessage::OpusFrame(f)) = AudioMessage::decode(payload)
        {
            frames.push((t_us, f.seq, f.opus));
        }
    })?;
    Ok(json!({"recording": id, "frames": frames.len(), "onsets_ms": onsets(&frames)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_rebuilds_a_lost_frame_and_the_tone_measures() {
        let mut encoder =
            opus::Encoder::new(48_000, opus::Channels::Stereo, opus::Application::LowDelay)
                .unwrap();
        let mut packets = Vec::new();
        for k in 0..50 {
            let pcm: Vec<f32> = (0..FRAME)
                .flat_map(|i| {
                    let t = (k * FRAME + i) as f64 / 48_000.0;
                    let s = (0.25 * (std::f64::consts::TAU * 1000.0 * t).sin()) as f32;
                    [s, s]
                })
                .collect();
            packets.push(encoder.encode_vec_float(&pcm, 1275).unwrap());
        }
        let mut heard = Heard {
            asked: true,
            ..Heard::default()
        };
        for (i, p) in packets.iter().enumerate() {
            let seq = i as u64 + 1;
            let red = (i > 0).then(|| packets[i - 1].clone());
            // Every fifth lost.
            if !seq.is_multiple_of(5) {
                heard.frame(seq, p.clone(), red, Some(p.len() + 20));
            }
        }
        let json = heard.json();
        assert_eq!(json["frames"], 40);
        assert_eq!(json["gaps"], 0);
        assert_eq!(json["recovered"], 9);
        assert_eq!(json["seq_first"], 1);
        assert_eq!(json["seq_last"], 49);
        let hz = json["freq_hz"].as_f64().unwrap();
        assert!((hz - 1000.0).abs() < 10.0, "{hz}");
        let peak = json["peak"].as_f64().unwrap();
        assert!((0.15..=0.35).contains(&peak), "{peak}");
    }

    #[test]
    fn a_recordings_onsets_are_where_its_sound_starts_after_quiet() {
        let mut encoder =
            opus::Encoder::new(48_000, opus::Channels::Stereo, opus::Application::LowDelay)
                .unwrap();
        // 1 s of quiet, 0.5 s of a tone from 1000 ms, 0.5 s of quiet, then the tone again from
        // 2000 ms; frame 80 (at 1600 ms, in the quiet) is missing.
        let loud = |k: usize| (50..75).contains(&k) || k >= 100;
        let mut frames = Vec::new();
        for k in 0..125usize {
            let pcm: Vec<f32> = (0..FRAME)
                .flat_map(|i| {
                    let t = (k * FRAME + i) as f64 / 48_000.0;
                    let s = if loud(k) {
                        (0.25 * (std::f64::consts::TAU * 1000.0 * t).sin()) as f32
                    } else {
                        0.0
                    };
                    [s, s]
                })
                .collect();
            let packet = encoder.encode_vec_float(&pcm, 1275).unwrap();
            if k != 80 {
                // Each record's time is its frame's, with a millisecond of jitter.
                frames.push((
                    (k as u64 * 20 + (k as u64 % 2)) * 1000,
                    k as u64 + 1,
                    packet,
                ));
            }
        }
        let found = onsets(&frames);
        assert_eq!(found.len(), 2, "{found:?}");
        // Opus's look-ahead (LowDelay: 2.5 ms) and the encoder's ramp: within a few ms.
        assert!((found[0] - 1000.0).abs() < 8.0, "{found:?}");
        assert!((found[1] - 2000.0).abs() < 8.0, "{found:?}");
    }
}
