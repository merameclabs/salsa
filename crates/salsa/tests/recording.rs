//! Recording terminal sessions end to end: a session on the test sshd is recorded in the
//! spool, and `salsa recording` verifies and exports it.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::{Env, STEP};

fn salsa(env: &Env, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_salsa"))
        .arg("recording")
        .args(args)
        .arg("--state-dir")
        .arg(&env.state)
        .output()
        .unwrap()
}

#[tokio::test]
async fn terminal_sessions_are_recorded_and_verified() {
    let env = Env::start();
    let mut term = env.shell().await;
    let id = term.session_id.clone();
    // Enough output that the file's middle is in a segment, not the header.
    term.type_text("seq 1 3000; printf 'REC-%s\\n' DONE\r")
        .await
        .unwrap();
    term.wait_text("REC-DONE", STEP).await.unwrap();
    term.type_text("exit\r").await.unwrap();
    term.wait_closed(STEP).await.unwrap();

    // Complete once the adapter has written its end.
    let start = Instant::now();
    let verified = loop {
        let out = salsa(&env, &["verify", &id, "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if out.status.success() && v["state"] == "complete" {
            break v;
        }
        assert!(start.elapsed() < STEP, "never complete: {v} {out:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(verified["ok"], true);
    assert!(verified["output_bytes"].as_u64().unwrap() > 0);
    assert_eq!(verified["input_bytes"], 0);
    let text = salsa(&env, &["verify", &id]);
    assert!(text.status.success());
    let line = String::from_utf8(text.stdout).unwrap();
    assert!(line.starts_with(&format!("{id}: complete: ")), "{line}");

    // The files: 0700 and 0600, sealed.
    let spool = env.state.join("spool");
    let file = spool.join(format!("{id}.rec"));
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&spool), mode(&file)), (0o700, 0o600));
    let bytes = std::fs::read(&file).unwrap();
    assert!(
        !bytes.windows(8).any(|w| w == b"REC-DONE"),
        "the output is in the clear"
    );

    // The exports: the output, opened first and the shell's exit last; and the cast.
    let jsonl = salsa(&env, &["export", &id, "--format", "jsonl"]);
    assert!(jsonl.status.success(), "{jsonl:?}");
    let lines: Vec<serde_json::Value> = String::from_utf8(jsonl.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["header"]["recording"], id.as_str());
    assert_eq!(lines[1]["event"], "opened");
    let end = &lines[lines.len() - 2];
    assert_eq!(
        (&end["event"], &end["reason"], &end["exit_status"]),
        (&"end".into(), &"exit".into(), &0.into())
    );
    assert_eq!(lines[lines.len() - 1]["end"]["state"], "complete");
    use base64::Engine as _;
    let output: Vec<u8> = lines
        .iter()
        .filter(|l| l["kind"] == "output")
        .flat_map(|l| {
            base64::engine::general_purpose::STANDARD
                .decode(l["data"].as_str().unwrap())
                .unwrap()
        })
        .collect();
    assert!(output.windows(10).any(|w| w == b"REC-DONE\r\n"));
    let cast = salsa(&env, &["export", &id]);
    assert!(cast.status.success());
    let cast = String::from_utf8(cast.stdout).unwrap();
    let head: serde_json::Value = serde_json::from_str(cast.lines().next().unwrap()).unwrap();
    assert_eq!(
        (head["version"].clone(), head["width"].clone()),
        (2.into(), 80.into())
    );
    assert!(cast.contains("REC-DONE"));

    // A flipped byte: verify exits 1, naming the segment.
    let mut flipped = bytes.clone();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 1;
    std::fs::write(&file, &flipped).unwrap();
    let out = salsa(&env, &["verify", &id]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.starts_with(&format!("salsa recording: {id}: ")),
        "{err}"
    );
    assert!(err.contains(": segment "), "{err}");
    let out = salsa(&env, &["export", &id]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}

/// A person's terminal open when `salsa serve` alone gets SIGTERM (as `docker compose stop` sends
/// it) has its recording's row ended in the store, with its length and size, by the time the
/// server has exited: the node may never start again to write it.
#[tokio::test]
async fn a_clean_stop_ends_an_open_sessions_row() {
    let mut env = Env::start();
    let mut term = env.shell().await;
    let id = term.session_id.clone();
    term.type_text("seq 1 300\r").await.unwrap();
    term.wait_text("300", STEP).await.unwrap();

    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(env.server.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = env.server.try_wait().unwrap() {
            break status;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "still running 2 s after SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "exit status {status}");

    let store = salsa_control::store::Store::open(&env.state).unwrap();
    let row = store.recording(&id).unwrap().expect("the session's row");
    let end = row.end.expect("the row ended as the server stopped");
    assert!(end.bytes > 0 && end.duration_ms > 0, "{end:?}");
}

/// A complete desktop recording of `id` in `state`'s spool, in one segment: `records` (µs, kind,
/// payload).
fn desktop_recording(state: &std::path::Path, id: &str, records: &[(u64, u8, Vec<u8>)]) {
    use salsa_rec::{DataKey, Header, HeaderKey, Sealer, SegmentMeta};
    std::fs::create_dir_all(state.join("keys")).unwrap();
    let rk = salsa_keys::RecordingKey::open_or_create(state).unwrap().0;
    let (key, wrapped) = rk.new_data_key(id).unwrap();
    let header = Header {
        recording: id.into(),
        kind: salsa_rec::DESKTOP_KIND.into(),
        target: "dev-vnc".into(),
        ssh_user: String::new(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-12-04T12:00:00Z".into(),
        cols: 0,
        rows: 0,
        mode: "best_effort".into(),
        input: false,
        freeze_after_s: 30,
        key: HeaderKey {
            alg: "A256GCM".into(),
            kek: rk.kek().into(),
            wrapped: salsa_rec::encode_wrapped(&wrapped),
        },
    };
    let mut file = header.to_bytes();
    let key = DataKey::from_bytes(key.as_slice()).unwrap();
    let mut sealer = Sealer::new(&key, salsa_rec::sha256(&file));
    let mut plain = Vec::new();
    for (t, k, p) in records {
        salsa_rec::encode_record(&mut plain, *t, *k, p);
    }
    let meta = SegmentMeta {
        t_first_us: records[0].0,
        t_last_us: records[records.len() - 1].0,
        records: records.len() as u32,
        last: true,
    };
    sealer.seal(&plain, meta, &mut file);
    let spool = state.join("spool");
    std::fs::create_dir_all(&spool).unwrap();
    std::fs::write(salsa_rec::recording_path(&spool, id), file).unwrap();
}

/// A desktop recording's video, decoded again by `salsa replay` and muxed into an MP4,
/// with its sound; audited; and refused for a terminal recording or a changed one.
#[test]
fn a_desktop_recording_exports_as_an_mp4() {
    use salsa_proto::display::{DisplayMessage, EpochReason};
    use salsa_rec::kind;

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_salsa"))
            .arg("recording")
            .args(args)
            .arg("--state-dir")
            .arg(&state)
            .output()
            .unwrap()
    };
    let d = |m: DisplayMessage| (kind::DISPLAY, m.encode());
    let mut records = Vec::new();
    for (t, (k, p)) in [
        (
            100_000,
            d(DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            }),
        ),
        (
            100_000,
            d(DisplayMessage::Layout {
                width: 64,
                height: 48,
            }),
        ),
        (
            100_000,
            d(DisplayMessage::CreateSurface {
                surface: 1,
                width: 64,
                height: 48,
            }),
        ),
        (
            100_000,
            d(DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            }),
        ),
        (100_000, d(DisplayMessage::FrameBegin { frame: 1 })),
        (
            100_000,
            d(DisplayMessage::SolidFill {
                surface: 1,
                color: [200, 30, 30],
                rects: vec![0, 0, 64, 48],
            }),
        ),
        (100_000, d(DisplayMessage::FrameEnd { frame: 1 })),
        (
            300_000,
            (
                kind::AUDIO,
                salsa_proto::audio::AudioMessage::OpusFrame(salsa_proto::audio::OpusFrame {
                    seq: 1,
                    opus: vec![0xFC, 0xFF, 0xFE],
                    red: None,
                })
                .encode(),
            ),
        ),
        (2_400_000, d(DisplayMessage::FrameBegin { frame: 2 })),
        (
            2_400_000,
            d(DisplayMessage::SolidFill {
                surface: 1,
                color: [30, 30, 200],
                rects: vec![0, 0, 32, 48],
            }),
        ),
        (2_400_000, d(DisplayMessage::FrameEnd { frame: 2 })),
    ] {
        records.push((t, k, p));
    }
    let id = "s-73a0000000000000000000a1";
    desktop_recording(&state, id, &records);

    // With RUST_LOG=info, salsa replay says it decoded in salsa frame's sandbox.
    let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["recording", "export", id, "--format", "mp4", "--state-dir"])
        .arg(&state)
        .env("RUST_LOG", "info")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let applied = stderr
        .lines()
        .find(|l| l.contains("sandbox applied"))
        .unwrap_or_else(|| panic!("no sandbox line: {stderr}"));
    assert!(
        applied.contains("process=frame") && applied.contains(id) && applied.contains("seccomp=on"),
        "{applied}"
    );
    let mp4 = out.stdout;
    // ftyp, moov (the index first), mdat; two tracks, the video's and the sound's.
    let mut names = Vec::new();
    let mut at = 0;
    while at < mp4.len() {
        let mut size = u32::from_be_bytes(mp4[at..at + 4].try_into().unwrap()) as usize;
        if size == 1 {
            size = u64::from_be_bytes(mp4[at + 8..at + 16].try_into().unwrap()) as usize;
        }
        names.push(String::from_utf8_lossy(&mp4[at + 4..at + 8]).into_owned());
        at += size;
    }
    assert_eq!(names, ["ftyp", "moov", "mdat"]);
    assert_eq!(at, mp4.len());
    let has = |name: &[u8]| mp4.windows(name.len()).filter(|w| w == &name).count();
    assert_eq!(has(b"trak"), 2);
    // The video is AV1 (salsa replay's libaom, in that sandbox).
    assert_eq!((has(b"av1C"), has(b"avcC"), has(b"dOps")), (1, 0, 1));

    // Audited, with its format.
    let audit = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["audit", "list", "--json", "--state-dir"])
        .arg(&state)
        .output()
        .unwrap();
    let audit = String::from_utf8_lossy(&audit.stdout);
    assert!(
        audit.contains("recording.exported") && audit.contains("\"mp4\""),
        "{audit}"
    );

    // A changed recording exports nothing.
    let path = salsa_rec::recording_path(&state.join("spool"), id);
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 20;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let out = run(&["export", id, "--format", "mp4"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}

/// The audit track recorded at the source: a desktop recording with a whole one exports its video
/// muxed from it, with no replay; one whose track has a gap is replayed, and says why.
#[test]
fn a_recording_with_an_audit_track_exports_without_a_replay() {
    use salsa_proto::display::{DisplayMessage, EpochReason};
    use salsa_rec::kind;

    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let d = |m: DisplayMessage| (kind::DISPLAY, m.encode());
    let idr = [
        &[2u8, 1][..],
        &[0, 0, 0, 1, 0x67, 0x42, 0xC0, 0x1F, 0xAA],
        &[0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80],
        &[0, 0, 1, 0x65, 7, 7, 7],
    ]
    .concat();
    let mut records: Vec<(u64, u8, Vec<u8>)> = vec![
        (
            100_000,
            d(DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start,
            }),
        ),
        (
            100_000,
            d(DisplayMessage::Layout {
                width: 64,
                height: 48,
            }),
        ),
        (
            100_000,
            d(DisplayMessage::CreateSurface {
                surface: 1,
                width: 64,
                height: 48,
            }),
        ),
        (
            100_000,
            d(DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            }),
        ),
        (100_000, d(DisplayMessage::FrameBegin { frame: 1 })),
        (
            100_000,
            d(DisplayMessage::SolidFill {
                surface: 1,
                color: [200, 30, 30],
                rects: vec![0, 0, 64, 48],
            }),
        ),
        (100_000, d(DisplayMessage::FrameEnd { frame: 1 })),
        (600_000, (kind::AUDIT, vec![1, 0, 64, 0, 48])),
        (600_000, (kind::AUDIT, idr.clone())),
        (
            2_400_000,
            (
                kind::AUDIT,
                [&[2u8, 0][..], &[0, 0, 1, 0x41, 9, 9]].concat(),
            ),
        ),
    ]
    .into_iter()
    .map(|(t, (k, p))| (t, k, p))
    .collect();
    let whole = "s-73b0000000000000000000a1";
    desktop_recording(&state, whole, &records);
    // The same, with no sample for more than 70 s before its end.
    records.push((
        80_000_000,
        kind::EVENT,
        br#"{"event":"end","reason":"closed"}"#.to_vec(),
    ));
    let gap = "s-73b0000000000000000000a2";
    desktop_recording(&state, gap, &records);

    let export = |id: &str| {
        Command::new(env!("CARGO_BIN_EXE_salsa"))
            .args(["recording", "export", id, "--format", "mp4", "--state-dir"])
            .arg(&state)
            .env("RUST_LOG", "info")
            .output()
            .unwrap()
    };
    let out = export(whole);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("{whole}: its video is muxed from its audit track")),
        "{stderr}"
    );
    assert!(
        !stderr.contains("sandbox applied"),
        "no replay ran: {stderr}"
    );
    let mp4 = out.stdout;
    assert_eq!(&mp4[4..8], b"ftyp");
    let has = |name: &[u8]| mp4.windows(name.len()).filter(|w| w == &name).count();
    // Its two pictures, the first a key frame: the size is the track's.
    assert_eq!((has(b"trak"), has(b"avcC"), has(b"stss")), (1, 1, 1));
    assert_eq!(has(&[0, 0x40, 0, 0x30]), 1, "64 x 48 in avc1");

    let out = export(gap);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains("its audit track isn't whole (the audit track has no sample from 2.4 s to 80.0 s): replaying it"),
        "{stderr}"
    );
    assert!(stderr.contains("sandbox applied"), "a replay ran: {stderr}");
}

/// Recordings leave the node: with `[storage]`, a privileged session's
/// recording is in the bucket within 10 s of its output, whole once the session ends, under Object
/// Lock; deleted from the spool, `salsa recording fetch` puts it back from the bucket, and it
/// verifies with its anchors.
#[tokio::test(flavor = "multi_thread")]
async fn recordings_leave_the_node_for_a_locked_bucket() {
    use salsa_dev::s3::{self, FakeS3};
    let bucket = FakeS3::start().await.unwrap();
    let files = tempfile::tempdir().unwrap();
    let (ca, secret) = (files.path().join("ca.pem"), files.path().join("secret"));
    std::fs::write(&ca, &bucket.ca_pem).unwrap();
    std::fs::write(&secret, format!("{}\n", s3::SECRET)).unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    let storage = format!(
        "[storage]\nbucket_url = \"{}\"\nregion = \"{}\"\naccess_key_id = \"{}\"\n\
         secret_access_key_file = \"{}\"\nretain = \"1d\"\nprefix = \"gw1/\"\nca_file = \"{}\"\n",
        bucket.url,
        s3::REGION,
        s3::ACCESS_KEY_ID,
        secret.display(),
        ca.display()
    );
    let env = Env::start_with_config(&format!("[recording]\nmode = \"fail_closed\"\n\n{storage}"));
    let config = files.path().join("salsa.toml");
    std::fs::write(&config, &storage).unwrap();
    let mut term = env.shell().await;
    let id = term.session_id.clone();
    let file = env.state.join("spool").join(format!("{id}.rec"));
    let in_bucket = || -> Vec<u8> {
        bucket
            .latest()
            .into_iter()
            .filter(|(k, _)| k.starts_with(&format!("gw1/recordings/{id}/")))
            .flat_map(|(_, v)| v)
            .collect()
    };
    term.type_text("printf 'UP-%s\\n' ONE\r").await.unwrap();
    term.wait_text("UP-ONE", STEP).await.unwrap();
    // The output is sealed within a quarter second; the bucket has it within 10 s.
    let seen = Instant::now();
    loop {
        let (spool, held) = (std::fs::read(&file).unwrap(), in_bucket());
        if !held.is_empty() && held == spool {
            break;
        }
        assert!(
            seen.elapsed() < Duration::from_secs(10),
            "the bucket holds {} of the spool's {} bytes",
            held.len(),
            spool.len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    term.type_text("exit\r").await.unwrap();
    term.wait_closed(STEP).await.unwrap();
    let start = Instant::now();
    loop {
        let out = salsa(&env, &["uploads"]);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if text.contains("1 recordings whole in the bucket") {
            assert!(text.contains("Object Lock on"), "{text}");
            break;
        }
        assert!(start.elapsed() < STEP, "never whole in the bucket: {text}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let whole = std::fs::read(&file).unwrap();
    assert_eq!(in_bucket(), whole);
    for (key, versions) in bucket.versions() {
        assert_eq!(
            versions[0].lock_mode.as_deref(),
            Some("COMPLIANCE"),
            "{key}"
        );
    }
    let fetch = |extra: &[&str]| {
        let mut args = vec!["fetch", id.as_str(), "--config"];
        let config = config.to_str().unwrap();
        args.push(config);
        args.extend_from_slice(extra);
        salsa(&env, &args)
    };
    let out = fetch(&[]);
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("the spool's copy holds the bucket's"),
        "{out:?}"
    );
    let out = salsa(&env, &["uploads", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (v["bucket"].as_str(), v["done"].as_u64(), v["error"].clone()),
        (Some(bucket.url.as_str()), Some(1), serde_json::Value::Null)
    );
    // `--out FILE` writes the bucket's copy to a new file, and never over one.
    let copy = files.path().join("copy.rec");
    let out = fetch(&["--out", copy.to_str().unwrap()]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read(&copy).unwrap(), whole);
    let out = fetch(&["--out", copy.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("creating"));
    // The attacker comes after the anchorer has held every segment: the anchorer has no key and
    // hashes what the file holds at its tick (every 5 s), so a last segment still unanchored when
    // it is changed would be anchored changed, and the bucket's copy put back would then disagree
    // with its anchor.
    let start = Instant::now();
    loop {
        let out = salsa(&env, &["verify", &id, "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if v["state"] == "complete" && v["anchored_segments"] == v["segments"] {
            break;
        }
        assert!(start.elapsed() < STEP, "never wholly anchored: {v} {out:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // A root attacker changes the spool's copy, or cuts it: fetch says so.
    let mut changed = whole.clone();
    let at = whole.len() - 10;
    changed[at] ^= 1;
    std::fs::write(&file, &changed).unwrap();
    let out = fetch(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains(&format!("differs from the bucket's at byte {at}")),
        "{out:?}"
    );
    std::fs::write(&file, &whole[..whole.len() - 10]).unwrap();
    let out = fetch(&[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("it was cut"));
    // Someone with the uploader's key puts a key of their own beside the parts: it is named and
    // left out.
    let stray = format!("gw1/recordings/{id}/{:020}", 7);
    bucket.overwrite(&stray, b"forged");
    // And deletes it: fetch puts the bucket's back, which verifies, anchors and all.
    std::fs::remove_file(&file).unwrap();
    let out = fetch(&[]);
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(&format!("{stray} isn't one of the parts")),
        "{out:?}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), whole);
    let out = salsa(&env, &["verify", &id, "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (v["ok"].clone(), v["state"].clone()),
        (true.into(), "complete".into()),
        "{v}"
    );
}

/// `salsa recording list` reads the recordings' index, every node's, and the
/// spool's recordings it doesn't hold yet: one of this spool's as its row says; one of this node's
/// whose file is gone `missing`; another node's that hasn't ended `live`; one whose node an admin
/// removed since `removed`, ended or not, and its verify says so; one of the spool's with no row
/// from its file; one whose header can't be read `invalid`, last.
#[test]
fn the_list_reads_the_index_and_the_spool_it_doesn_t_hold() {
    use salsa_control::recordings::{RecordingEnd, RecordingRow};
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let id = |n: u8| format!("s-{n:024x}");
    let event = |t| {
        (
            t,
            salsa_rec::kind::EVENT,
            br#"{"event":"end","reason":"closed"}"#.to_vec(),
        )
    };
    desktop_recording(&state, &id(1), &[event(1000), event(3_000_000)]);
    desktop_recording(&state, &id(2), &[event(1000), event(4_000_000)]);
    std::fs::write(
        state.join("spool").join(format!("{}.rec", id(9))),
        b"not a recording",
    )
    .unwrap();
    std::fs::write(state.join("node"), r#"{"name":"n1","id":"x"}"#).unwrap();
    let row = |n: u8, node: &str, started_at: &str, end: Option<RecordingEnd>| RecordingRow {
        id: id(n),
        node: node.into(),
        kind: "terminal".into(),
        target: "dev-ssh".into(),
        principal: "dev".into(),
        user: None,
        started_at: started_at.into(),
        end,
    };
    let ended = Some(RecordingEnd {
        complete: true,
        duration_ms: 777,
        bytes: 55,
    });
    let mut store = salsa_control::store::Store::open(&state).unwrap();
    store
        .put_recordings(&[
            // In the spool and the index: as its row says.
            row(1, "n1", "2026-12-04T12:00:00Z", ended),
            row(3, "n1", "2026-12-05T12:00:00Z", ended),
            row(4, "n2", "2026-12-06T12:00:00Z", None),
            // Node n3's, which an admin removed after: one it ended, one its stop left open.
            row(5, "n3", "2026-12-03T12:00:00Z", ended),
            row(6, "n3", "2026-12-03T11:00:00Z", None),
        ])
        .unwrap();
    // n3 started, stopped and removed (`salsa node remove`) now, after its two started.
    let n3 = salsa_control::nodes::Starting {
        name: "n3".into(),
        id: "dir-3".into(),
        machine: "m".into(),
        address: "127.0.0.1:8003".into(),
        version: "0.1.0".into(),
        key: salsa_control::nodes::PublicKey {
            kid: "nk-dir-3".into(),
            public_key: vec![3; 32],
        },
    };
    store.node_start(&n3, 0).unwrap();
    store.node_stopped("n3", "dir-3").unwrap();
    store.node_remove("n3", false).unwrap().unwrap();
    drop(store);
    let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["recording", "list", "--json", "--state-dir"])
        .arg(&state)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let got: Vec<(String, String, Option<u64>)> = v["recordings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_owned(),
                r["state"].as_str().unwrap().to_owned(),
                r["duration_ms"].as_u64(),
            )
        })
        .collect();
    let want = |n: u8, state: &str, ms: Option<u64>| (id(n), state.to_owned(), ms);
    assert_eq!(
        got,
        [
            want(4, "live", Some(0)),
            want(3, "missing", Some(777)),
            // Two with one start: the id orders them.
            want(2, "complete", Some(4000)),
            want(1, "complete", Some(777)),
            want(5, "removed", Some(777)),
            want(6, "removed", Some(0)),
            want(9, "invalid", None),
        ]
    );
    // Verifying one says where it was.
    let out = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["recording", "verify", &id(5), "--state-dir"])
        .arg(&state)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("was on node n3, which was removed (salsa node remove)"),
        "{stderr}"
    );
    let text = Command::new(env!("CARGO_BIN_EXE_salsa"))
        .args(["recording", "list", "--state-dir"])
        .arg(&state)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.starts_with("ID "), "{text}");
    assert_eq!(text.lines().count(), 8, "{text}");
}
