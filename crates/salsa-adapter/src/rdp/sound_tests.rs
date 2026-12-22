//! RDPSND and Opus, against the crate's own PDUs.

use std::borrow::Cow;
use std::sync::mpsc::{Receiver, channel};

use ironrdp_rdpsnd::pdu::{
    AudioFormat, ClientAudioOutputPdu, ServerAudioFormatPdu, ServerAudioOutputPdu, TrainingPdu,
    Version, Wave2Pdu,
};

use super::*;

/// A format with any tag, read from its wire form (the crate keeps the tag's number private).
fn format(tag: u16, channels: u16, rate: u32, bits: u16) -> AudioFormat {
    let align = channels * bits / 8;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&tag.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    bytes.extend_from_slice(&align.to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    ironrdp_core::decode(&bytes).expect("a format")
}

const AAC: u16 = 0xA106;
const ADPCM: u16 = 0x0002;

fn pdu(p: &ServerAudioOutputPdu<'_>) -> Vec<u8> {
    ironrdp_core::encode_vec(p).expect("encodes")
}

fn formats(formats: Vec<AudioFormat>) -> Vec<u8> {
    pdu(&ServerAudioOutputPdu::AudioFormat(ServerAudioFormatPdu {
        version: Version::V8,
        formats,
    }))
}

fn training() -> Vec<u8> {
    pdu(&ServerAudioOutputPdu::Training(TrainingPdu {
        timestamp: 77,
        data: Vec::new(),
    }))
}

fn wave2(timestamp: u16, block_no: u8, data: &[u8]) -> Vec<u8> {
    pdu(&ServerAudioOutputPdu::Wave2(Wave2Pdu {
        timestamp,
        format_no: 0,
        block_no,
        audio_timestamp: 0,
        data: Cow::Borrowed(data),
    }))
}

/// The client's answers, decoded, by kind.
fn answers(messages: Vec<SvcMessage>) -> Vec<ClientAudioOutputPdu> {
    messages
        .iter()
        .map(|m| {
            let bytes = m.encode_unframed_pdu().expect("encodes");
            ironrdp_core::decode::<ClientAudioOutputPdu>(&bytes).expect("a client PDU")
        })
        .collect()
}

fn kind(p: &ClientAudioOutputPdu) -> &'static str {
    match p {
        ClientAudioOutputPdu::AudioFormat(_) => "formats",
        ClientAudioOutputPdu::QualityMode(_) => "quality",
        ClientAudioOutputPdu::TrainingConfirm(_) => "training confirm",
        ClientAudioOutputPdu::WaveConfirm(_) => "confirm",
    }
}

/// `ms` of a 1 kHz tone at 44,100 Hz stereo, a quarter of full scale, from frame `from`.
fn tone(from: u64, ms: u64) -> Vec<u8> {
    let n = ms * 44_100 / 1000;
    let mut bytes = Vec::new();
    for i in from..from + n {
        let s = (0.25 * 32767.0 * (std::f64::consts::TAU * 1000.0 * i as f64 / 44_100.0).sin())
            .round() as i16;
        bytes.extend_from_slice(&s.to_le_bytes());
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    bytes
}

fn session() -> (Audio, Sound, Receiver<FromAdapter>) {
    let (out, rx) = channel();
    let audio = Audio::new(out, None);
    let sound = audio.channel();
    (audio, sound, rx)
}

fn frames(rx: &Receiver<FromAdapter>) -> Vec<AudioFrame> {
    rx.try_iter()
        .map(|m| match m {
            FromAdapter::Audio(frame) => frame,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

#[test]
fn rdpsnd_advertises_pcm_48k_then_44k_stereo_first() {
    let pcm = |channels, rate| format(TAG_PCM, channels, rate, 16);
    let server = vec![
        format(AAC, 2, 44_100, 16),
        pcm(1, 22_050),
        format(ADPCM, 2, 44_100, 4),
        pcm(2, 22_050),
        format(TAG_PCM, 2, 44_100, 8),
        pcm(1, 48_000),
        pcm(2, 44_100),
        pcm(2, 8_000),
        pcm(2, 96_000),
        pcm(1, 44_100),
        pcm(2, 48_000),
        pcm(2, 32_000),
        format(TAG_PCM, 2, 48_000, 24),
        pcm(3, 48_000),
        pcm(2, 7_999),
    ];
    let chosen: Vec<(u16, u32)> = choose(&server, false)
        .iter()
        .map(|f| (f.n_channels, f.n_samples_per_sec))
        .collect();
    assert_eq!(
        chosen,
        [
            (2, 48_000),
            (2, 44_100),
            (1, 48_000),
            (1, 44_100),
            (2, 32_000),
            (2, 22_050),
            (1, 22_050),
            (2, 8_000),
        ]
    );
    assert!(
        choose(&server, false)
            .iter()
            .all(|f| Format::of(f).tag == TAG_PCM)
    );
    // A server with no such format: none advertised, and nothing fails.
    assert!(
        choose(
            &[format(AAC, 2, 44_100, 16), format(ADPCM, 2, 22_050, 4)],
            false
        )
        .is_empty()
    );

    // Through the channel: the formats PDU names what `choose` chose, and the dev stats hold the
    // server's list as it came.
    let (audio, mut sound, _rx) = session();
    let sent = answers(sound.process(&formats(server.clone())).unwrap());
    let ClientAudioOutputPdu::AudioFormat(client) = &sent[0] else {
        panic!("{sent:?}");
    };
    assert_eq!(client.formats, choose(&server, false));
    let json = audio.json();
    assert_eq!(json["offered"].as_array().unwrap().len(), server.len());
    assert_eq!(
        json["offered"][0],
        serde_json::json!({"tag": 41222, "channels": 2, "rate": 44100, "bits": 16})
    );
    assert_eq!(json["format"], serde_json::Value::Null);
}

#[test]
fn rdpsnd_plays_a_wave_that_comes_before_any_training() {
    let server = || vec![format(AAC, 2, 44_100, 16), format(TAG_PCM, 2, 44_100, 16)];
    // F5: Formats, then a Wave2 with no Training between.
    let (audio, mut sound, rx) = session();
    let mut sent = answers(sound.process(&formats(server())).unwrap());
    sent.extend(answers(
        sound.process(&wave2(500, 1, &tone(0, 50))).unwrap(),
    ));
    assert_eq!(
        sent.iter().map(kind).collect::<Vec<_>>(),
        ["formats", "quality", "confirm"]
    );
    let ClientAudioOutputPdu::WaveConfirm(confirm) = &sent[2] else {
        unreachable!()
    };
    assert_eq!(confirm.block_no, 1);
    let json = audio.json();
    assert_eq!(json["assumed_training"], true);
    assert_eq!(
        (json["waves"].as_u64(), json["confirms"].as_u64()),
        (Some(1), Some(1))
    );
    assert_eq!(
        json["format"],
        serde_json::json!({"tag": 1, "channels": 2, "rate": 44100, "bits": 16})
    );
    // The wave reached the encoder: 50 ms makes two frames.
    assert_eq!(frames(&rx).len(), 2);
    // Later waves play on, with no second Training.
    sent = answers(sound.process(&wave2(550, 2, &tone(2205, 50))).unwrap());
    assert_eq!(sent.iter().map(kind).collect::<Vec<_>>(), ["confirm"]);

    // A server that sends a Training: nothing is added.
    let (audio, mut sound, rx) = session();
    let mut sent = answers(sound.process(&formats(server())).unwrap());
    sent.extend(answers(sound.process(&training()).unwrap()));
    sent.extend(answers(
        sound.process(&wave2(500, 1, &tone(0, 50))).unwrap(),
    ));
    assert_eq!(
        sent.iter().map(kind).collect::<Vec<_>>(),
        ["formats", "quality", "training confirm", "confirm"]
    );
    assert_eq!(audio.json()["assumed_training"], false);
    assert_eq!(frames(&rx).len(), 2);

    // A malformed PDU is ignored, and the channel goes on.
    let (_audio, mut sound, _rx) = session();
    assert!(sound.process(&[0x07, 0, 0xff, 0xff, 1]).unwrap().is_empty());
    assert!(sound.process(&[]).unwrap().is_empty());
    let sent = answers(sound.process(&formats(server())).unwrap());
    assert_eq!(sent.len(), 2);

    // A short malformed Wave, which the crate ignores, doesn't make the next PDU wave data: a new
    // Formats is still seen, and its first Wave2 still gets the Training the server skipped.
    let (_audio, mut sound, _rx) = session();
    answers(sound.process(&formats(server())).unwrap());
    answers(sound.process(&wave2(500, 1, &tone(0, 50))).unwrap());
    assert!(
        sound
            .process(&[SNDC_WAVE, 0, 4, 0, 1, 2])
            .unwrap()
            .is_empty()
    );
    let sent = answers(sound.process(&formats(server())).unwrap());
    assert_eq!(
        sent.iter().map(kind).collect::<Vec<_>>(),
        ["formats", "quality"]
    );
    let sent = answers(sound.process(&wave2(600, 2, &tone(0, 50))).unwrap());
    assert_eq!(sent.iter().map(kind).collect::<Vec<_>>(), ["confirm"]);
}

#[test]
fn rdp_audio_is_20_ms_opus_frames_in_order_with_the_tail_flushed() {
    let (audio, mut sound, rx) = session();
    sound
        .process(&formats(vec![format(TAG_PCM, 2, 44_100, 16)]))
        .unwrap();
    // Ten 50 ms waves, as the shadow server sends them, and a last one of 10 ms: 510 ms,
    // 25 frames and a half.
    for k in 0..10u64 {
        sound
            .process(&wave2(k as u16 * 50, k as u8, &tone(k * 2205, 50)))
            .unwrap();
    }
    sound.process(&wave2(500, 10, &tone(22_050, 10))).unwrap();
    let mut got = frames(&rx);
    assert_eq!(got.len(), 25, "full frames only");
    // A partial frame waits for the next wave, then goes out 100 ms after the last one, filled
    // with silence.
    let deadline = audio.deadline().expect("a partial frame waits");
    audio.tick(deadline - Duration::from_millis(50));
    assert!(frames(&rx).is_empty());
    audio.tick(deadline);
    got.extend(frames(&rx));
    assert_eq!(got.len(), 26);
    assert!(audio.deadline().is_none());
    assert_eq!(
        got.iter().map(|f| f.seq).collect::<Vec<_>>(),
        (1..=26).collect::<Vec<_>>()
    );
    let json = audio.json();
    assert_eq!(json["frames"], 26);
    assert_eq!(
        json["bytes"].as_u64(),
        Some(got.iter().map(|f| f.data.len() as u64).sum())
    );
    // Each is 20 ms of Opus at 48 kHz stereo, and together they decode to the tone.
    let mut decoder = opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap();
    let mut pcm = Vec::new();
    for frame in &got {
        assert!((1..=1275).contains(&frame.data.len()));
        assert_eq!(
            opus::packet::get_nb_samples(&frame.data, 48_000).unwrap(),
            FRAME
        );
        let mut out = vec![0f32; 2 * FRAME];
        let n = decoder.decode_float(&frame.data, &mut out, false).unwrap();
        assert_eq!(n, FRAME);
        pcm.extend_from_slice(&out);
    }
    let left: Vec<f32> = pcm.iter().step_by(2).copied().collect();
    // Past the encoder's start, and before the tail's silence.
    let steady = &left[2_400..22_800];
    let ups = steady
        .windows(2)
        .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
        .count();
    let hz = ups as f64 * 48_000.0 / steady.len() as f64;
    assert!((hz - 1000.0).abs() < 10.0, "{hz} Hz");
    let peak = steady.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((0.2..=0.3).contains(&peak), "peak {peak}");
    // The last frame ends in silence: the 480 samples after the tone, less the codec's delay.
    let tail = &left[left.len() - 200..];
    assert!(tail.iter().all(|s| s.abs() < 0.02), "a silent tail");

    // A new sound runs `seq` on.
    sound.process(&wave2(600, 11, &tone(0, 50))).unwrap();
    assert_eq!(frames(&rx).first().map(|f| f.seq), Some(27));
    // A new negotiation flushes the partial frame.
    sound
        .process(&formats(vec![format(TAG_PCM, 2, 44_100, 16)]))
        .unwrap();
    assert_eq!(frames(&rx).len(), 1);
    assert!(audio.deadline().is_none());
}

#[test]
fn rdp_wave_confirm_adds_the_page_delay() {
    let confirm = |sound: &mut Sound, timestamp: u16, block: u8| -> u16 {
        let sent = answers(
            sound
                .process(&wave2(timestamp, block, &tone(0, 40)))
                .unwrap(),
        );
        let [ClientAudioOutputPdu::WaveConfirm(c)] = &sent[..] else {
            panic!("{sent:?}");
        };
        c.timestamp
    };
    // A clock held still: the time spent encoding a wave before its confirm, which the crate
    // adds too, is the machine's (over 20 ms on a slowed vCPU), not what this test is about.
    let (out, _rx) = channel();
    let audio = Audio::new(out, None);
    let mut sound = audio.channel_timed(Box::new(|| Duration::ZERO));
    sound
        .process(&formats(vec![format(TAG_PCM, 2, 44_100, 16)]))
        .unwrap();
    // Before any AudioDelay: the server's timestamp, plus what waits in the partial frame.
    let before = confirm(&mut sound, 1000, 1);
    assert!(before.wrapping_sub(1000) <= 20, "{before}");
    audio.set_delay(120);
    assert_eq!(audio.json()["delay_ms"], 120);
    let after = confirm(&mut sound, 65_500, 2);
    let added = after.wrapping_sub(65_500);
    assert!((120..=140).contains(&added), "{added}");
}

/// Each frame sent is recorded first, as an `audio` record holding its
/// `OpusFrame` with the same `seq` and Opus and no `red`.
#[test]
fn rdp_sound_frames_are_recorded_as_audio_records() {
    use crate::recorder::tests::{ID, KEY, capture_hooks, recording};
    use salsa_ipc::RecordingMode;

    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _edge, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let (out, rx) = channel();
    let audio = Audio::new(out, Some(r.clone()));
    let mut sound = audio.channel();
    sound
        .process(&formats(vec![format(TAG_PCM, 2, 44_100, 16)]))
        .unwrap();
    for k in 0..4u64 {
        sound
            .process(&wave2(k as u16 * 50, k as u8, &tone(k * 2205, 50)))
            .unwrap();
    }
    // Its end flushes the partial frame.
    drop((sound, audio));
    let sent = frames(&rx);
    assert!(sent.len() >= 10, "{} frames", sent.len());
    r.end(Instant::now(), &crate::recorder::End::Closed);
    drop(r);
    done.recv_timeout(Duration::from_secs(5)).unwrap();

    let data = std::fs::read(&path).unwrap();
    let mut recorded = Vec::new();
    salsa_rec::verify(
        &data,
        ID,
        |_| Ok(salsa_rec::DataKey::from_bytes(&KEY).unwrap()),
        |rec| {
            if rec.kind == salsa_rec::kind::AUDIO {
                recorded.push((rec.t_us, rec.payload.to_vec()));
            }
        },
    )
    .unwrap();
    assert_eq!(recorded.len(), sent.len());
    for ((_, payload), frame) in recorded.iter().zip(&sent) {
        let want = AudioMessage::OpusFrame(OpusFrame {
            seq: frame.seq,
            opus: frame.data.clone(),
            red: None,
        });
        assert_eq!(*payload, want.encode());
        match AudioMessage::decode(payload).unwrap() {
            AudioMessage::OpusFrame(f) => {
                assert_eq!((f.seq, &f.opus, f.red), (frame.seq, &frame.data, None))
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(recorded.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(
        sent.iter().map(|f| f.seq).collect::<Vec<_>>(),
        (1..=sent.len() as u64).collect::<Vec<_>>()
    );
}

/// AAC passthrough: a session whose opener plays AAC advertises the host's AAC formats first, in
/// the host's order, then its PCM as before; one that doesn't, PCM alone. An AAC format of another
/// channel count, at a rate AAC doesn't number, or above 48 kHz, isn't taken.
#[test]
fn rdpsnd_advertises_the_hosts_aac_first_when_the_opener_plays_it() {
    let aac = |rate, avg: u32| {
        let mut f = format(AAC, 2, rate, 16);
        f.n_avg_bytes_per_sec = avg;
        f
    };
    let server = vec![
        aac(44_100, 24_000),
        aac(44_100, 12_000),
        format(TAG_PCM, 2, 44_100, 16),
        format(AAC, 6, 44_100, 16),
        aac(44_000, 16_000),
        // 96 kHz AAC-LC: neither the page nor the recording's MP4 plays it.
        aac(96_000, 24_000),
        format(ADPCM, 2, 44_100, 4),
        aac(44_100, 2_000),
    ];
    let chosen: Vec<(u16, u32, u32)> = choose(&server, true)
        .iter()
        .map(|f| {
            (
                Format::of(f).tag,
                f.n_samples_per_sec,
                f.n_avg_bytes_per_sec,
            )
        })
        .collect();
    assert_eq!(
        chosen,
        [
            (AAC, 44_100, 24_000),
            (AAC, 44_100, 12_000),
            (AAC, 44_100, 2_000),
            (TAG_PCM, 44_100, 176_400),
        ]
    );
    assert!(
        choose(&server, false)
            .iter()
            .all(|f| Format::of(f).tag == TAG_PCM)
    );
}

/// AAC passthrough, as Windows Server 2025 sends it: each wave one raw AAC-LC access unit, sent on
/// at once with the config its format makes (44.1 kHz stereo: 12 10), numbered on the Opus
/// frames' `seq` and recorded as an `AacFrame`. An empty wave is skipped, and one over the
/// largest access unit dropped. A PCM wave between AAC waves sends its Opus, flushed before the
/// next AAC, and the numbers run on.
#[test]
fn rdpsnd_passes_the_hosts_aac_through_unchanged() {
    use crate::recorder::tests::{ID, KEY, capture_hooks, recording};
    use salsa_ipc::RecordingMode;

    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _edge, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let (out, rx) = channel();
    let audio = Audio::new(out, Some(r.clone())).with_aac(true);
    let mut sound = audio.channel_timed(Box::new(|| Duration::ZERO));
    let wave = |format_no: u8, block_no: u8, data: &[u8]| {
        pdu(&ServerAudioOutputPdu::Wave2(Wave2Pdu {
            timestamp: u16::from(block_no) * 23,
            format_no: u16::from(format_no),
            block_no,
            audio_timestamp: 0,
            data: Cow::Borrowed(data),
        }))
    };
    let sent = answers(
        sound
            .process(&formats(vec![
                format(AAC, 2, 44_100, 16),
                format(TAG_PCM, 2, 44_100, 16),
            ]))
            .unwrap(),
    );
    let ClientAudioOutputPdu::AudioFormat(client) = &sent[0] else {
        panic!("{sent:?}");
    };
    assert_eq!(Format::of(&client.formats[0]).tag, AAC);
    sound.process(&training()).unwrap();
    // Two access units, an empty wave, one too long, PCM, and AAC again.
    let au = |n: usize, b: u8| {
        let mut v = vec![b; n];
        v[0] = 0x21;
        v
    };
    sound.process(&wave(0, 1, &au(280, 1))).unwrap();
    sound.process(&wave(0, 2, &au(316, 2))).unwrap();
    sound.process(&wave(0, 3, &[])).unwrap();
    sound
        .process(&wave(0, 4, &au(MAX_AAC_FRAME + 1, 3)))
        .unwrap();
    let got = frames(&rx);
    assert_eq!(
        got.iter()
            .map(|f| (f.seq, f.data.clone(), f.aac.clone()))
            .collect::<Vec<_>>(),
        [
            (1, au(280, 1), Some(vec![0x12, 0x10])),
            (2, au(316, 2), Some(vec![0x12, 0x10])),
        ]
    );
    assert!(audio.deadline().is_none(), "nothing waits after AAC");
    sound.process(&wave(1, 5, &tone(0, 30))).unwrap();
    sound.process(&wave(0, 6, &au(300, 4))).unwrap();
    let got = frames(&rx);
    assert_eq!(
        got.iter()
            .map(|f| (f.seq, f.aac.is_some()))
            .collect::<Vec<_>>(),
        [(3, false), (4, false), (5, true)],
        "30 ms of PCM: one whole Opus frame and the rest flushed, then the AAC"
    );
    let json = audio.json();
    assert_eq!(json["aac"], true);
    assert_eq!(
        (json["waves"].as_u64(), json["frames"].as_u64()),
        (Some(6), Some(5))
    );
    assert_eq!(json["aac_frames"], 3);
    assert_eq!(json["format"]["tag"], 41222);
    drop((sound, audio));
    r.end(Instant::now(), &crate::recorder::End::Closed);
    drop(r);
    done.recv_timeout(Duration::from_secs(5)).unwrap();

    let data = std::fs::read(&path).unwrap();
    let mut recorded = Vec::new();
    salsa_rec::verify(
        &data,
        ID,
        |_| Ok(salsa_rec::DataKey::from_bytes(&KEY).unwrap()),
        |rec| {
            if rec.kind == salsa_rec::kind::AUDIO {
                recorded.push(AudioMessage::decode(rec.payload).unwrap());
            }
        },
    )
    .unwrap();
    let names: Vec<(&str, u64)> = recorded
        .iter()
        .map(|m| match m {
            AudioMessage::OpusFrame(f) => ("opus", f.seq),
            AudioMessage::AacFrame(f) => ("aac", f.seq),
        })
        .collect();
    assert_eq!(
        names,
        [("aac", 1), ("aac", 2), ("opus", 3), ("opus", 4), ("aac", 5)]
    );
    assert_eq!(
        recorded[0],
        AudioMessage::AacFrame(AacFrame {
            seq: 1,
            aac: au(280, 1),
            config: vec![0x12, 0x10],
        })
    );
}

/// A DRDYNVC Create Request for channel `id` (1-byte id), and a Data PDU and a Close on it.
fn dvc_create(id: u8, name: &str) -> Vec<u8> {
    let mut pdu = vec![0x10, id];
    pdu.extend_from_slice(name.as_bytes());
    pdu.push(0);
    pdu
}

fn dvc_data(id: u8, payload: &[u8]) -> Vec<u8> {
    let mut pdu = vec![0x30, id];
    pdu.extend_from_slice(payload);
    pdu
}

/// Windows sends its sound on `AUDIO_PLAYBACK_DVC` and
/// `AUDIO_PLAYBACK_LOSSY_DVC`, never on the static channel, and closes and opens them again (at
/// the logon). A person's session's DRDYNVC client takes both each time they open: the Formats and
/// the Training on the first, waves on either, all into the one `Audio`.
#[test]
fn rdp_sound_comes_on_the_audio_dvcs_each_time_the_host_opens_them() {
    let (out, rx) = channel();
    let audio = Audio::new(out, None);
    let inbox = Arc::new(Mutex::new(super::super::gfx::Inbox::default()));
    let relay = super::super::gfx::Relay::new(inbox);
    let mut client = super::super::drdynvc(relay, true, Some(audio.dvc_channels()));
    let server = || vec![format(AAC, 2, 44_100, 16), format(TAG_PCM, 2, 44_100, 16)];
    client.process(&[0x50, 0x00, 0x01, 0x00]).unwrap();
    for round in 0..2u16 {
        client
            .process(&dvc_create(16, "AUDIO_PLAYBACK_DVC"))
            .unwrap();
        client
            .process(&dvc_create(17, "AUDIO_PLAYBACK_LOSSY_DVC"))
            .unwrap();
        assert!(super::super::dvc::open(&client, 16), "round {round}");
        assert!(super::super::dvc::open(&client, 17), "round {round}");
        assert!(
            !client
                .process(&dvc_data(16, &formats(server())))
                .unwrap()
                .is_empty()
        );
        assert!(
            !client
                .process(&dvc_data(16, &training()))
                .unwrap()
                .is_empty()
        );
        // A wave on each: the first is confirmed, the lossy one isn't (MS-RDPEA 3.2.5.2.1.6).
        let t = 1000 * round;
        assert!(
            !client
                .process(&dvc_data(16, &wave2(t, 1, &tone(0, 20))))
                .unwrap()
                .is_empty()
        );
        client
            .process(&dvc_data(17, &wave2(t + 20, 2, &tone(882, 20))))
            .unwrap();
        let json = audio.json();
        assert_eq!(
            json["format"],
            serde_json::json!({"tag": 1, "channels": 2, "rate": 44100, "bits": 16}),
            "round {round}"
        );
        assert_eq!(json["assumed_training"], false);
        assert_eq!(json["waves"].as_u64(), Some(2 * u64::from(round + 1)));
        assert_eq!(json["confirms"].as_u64(), Some(u64::from(round + 1)));
        // The host closes both, as Windows does at the logon.
        client.process(&[0x40, 16]).unwrap();
        client.process(&[0x40, 17]).unwrap();
        assert!(!super::super::dvc::open(&client, 16));
    }
    // 80 ms of waves, resampled to 48 kHz: at least three 20 ms frames, `seq` from 1.
    let sent = frames(&rx);
    assert!(sent.len() >= 3, "{}", sent.len());
    assert_eq!(sent[0].seq, 1);
}
