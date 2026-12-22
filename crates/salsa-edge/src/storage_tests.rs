//! The recordings' upload against the stand-in bucket: recordings written
//! by hand into a spool, as the adapter writes them, leave it on the cadence `storage.rs` names,
//! under Object Lock, through an outage and restarts; the upload goes on from what the bucket
//! holds whatever the node's state says (lost, stale, another prefix's, a put whose answer never
//! came), and writes no part twice; and `fetch` reads back each part's first version whatever
//! was written over it.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use salsa_devkit::s3::{self as fake, FakeS3};
use salsa_rec::{DataKey, Header, HeaderKey, Sealer, SegmentMeta, kind};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::config::Storage;
use crate::storage::{self, Cadence, Uploader};

const A: &str = "s-0000000000000000000000a1";
const B: &str = "s-0000000000000000000000b2";

/// A recording being written: its file, and the sealer that appends to it.
struct Writer {
    path: PathBuf,
    sealer: Sealer,
    n: u64,
}

impl Writer {
    fn new(spool: &Path, id: &str, mode: &str) -> Self {
        let header = Header {
            recording: id.into(),
            kind: "terminal".into(),
            target: "dev-ssh".into(),
            ssh_user: "dev".into(),
            principal: "dev".into(),
            user: None,
            started_at: "2026-12-05T12:00:00Z".into(),
            cols: 80,
            rows: 24,
            mode: mode.into(),
            input: false,
            freeze_after_s: 30,
            key: HeaderKey {
                alg: "A256GCM".into(),
                kek: "rk-test".into(),
                wrapped: salsa_rec::encode_wrapped(&[7; salsa_rec::WRAPPED_KEY_BYTES]),
            },
        };
        let bytes = header.to_bytes();
        let path = spool.join(format!("{id}.rec"));
        std::fs::write(&path, &bytes).unwrap();
        let key = DataKey::from_bytes(&[9; 32]).unwrap();
        Self {
            path,
            sealer: Sealer::new(&key, salsa_rec::sha256(&bytes)),
            n: 0,
        }
    }

    /// Appends a segment of `len` bytes of output; `last` ends the recording.
    fn segment(&mut self, len: usize, last: bool) {
        let out = self.seal(len, last);
        self.append(&out);
    }

    /// The next segment's bytes, not yet in the file.
    fn seal(&mut self, len: usize, last: bool) -> Vec<u8> {
        self.n += 1;
        let mut plain = Vec::new();
        salsa_rec::encode_record(&mut plain, self.n, kind::OUTPUT, &vec![b'x'; len]);
        let mut out = Vec::new();
        let meta = SegmentMeta {
            t_first_us: self.n,
            t_last_us: self.n,
            records: 1,
            last,
        };
        self.sealer.seal(&plain, meta, &mut out);
        out
    }

    fn append(&self, bytes: &[u8]) {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.path)
            .unwrap();
        f.write_all(bytes).unwrap();
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.path).unwrap()
    }
}

struct Env {
    bucket: FakeS3,
    dir: tempfile::TempDir,
    config: Storage,
}

impl Env {
    async fn new() -> Self {
        let bucket = FakeS3::start().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        for sub in ["spool", "anchors"] {
            std::fs::create_dir(dir.path().join(sub)).unwrap();
        }
        let config = config(&bucket, dir.path());
        Self {
            bucket,
            dir,
            config,
        }
    }

    fn state(&self) -> &Path {
        self.dir.path()
    }

    fn spool(&self) -> PathBuf {
        self.state().join("spool")
    }

    /// Starts an uploader with `cadence`; it stops when the token is dropped.
    fn start(&self, cadence: Cadence) -> (Arc<Uploader>, tokio_util::sync::DropGuard) {
        let up = Uploader::open(&self.config, self.state(), "test", cadence).unwrap();
        let stop = CancellationToken::new();
        up.start(stop.clone());
        (up, stop.drop_guard())
    }

    /// The bucket's copy of `id` (the anchor log's, with `None`).
    async fn fetched(&self, id: Option<&str>) -> storage::Fetched {
        let bucket = storage::bucket(&self.config, "test").unwrap();
        storage::fetch(&bucket, &self.config.prefix, id)
            .await
            .unwrap()
    }

    /// No key was written twice: the uploader puts no second version over a part of its own.
    fn assert_one_version_each(&self) {
        for (key, versions) in self.bucket.versions() {
            assert_eq!(versions.len(), 1, "{key} has {} versions", versions.len());
        }
    }

    /// `storage.json`.
    fn saved(&self) -> serde_json::Value {
        let path = self.state().join("anchors").join(storage::STATE_FILE);
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
}

/// `[storage]` for the stand-in `bucket`, under the prefix `gw1/`, its CA in `dir`.
pub(crate) fn config(bucket: &FakeS3, dir: &Path) -> Storage {
    let ca = dir.join("ca.pem");
    std::fs::write(&ca, &bucket.ca_pem).unwrap();
    Storage {
        bucket_url: url::Url::parse(&bucket.url).unwrap(),
        region: fake::REGION.into(),
        access_key_id: fake::ACCESS_KEY_ID.into(),
        secret: Some(Arc::new(salsa_control::oidc::ClientSecret::new(
            fake::SECRET.as_bytes().to_vec(),
        ))),
        retain_s: 3600,
        prefix: "gw1/".into(),
        ca_file: Some(ca),
    }
}

/// Quick looks; another recording waits for 64 KiB or 2 s.
pub(crate) fn quick() -> Cadence {
    Cadence {
        tick: Duration::from_millis(50),
        part_bytes: 64 * 1024,
        max_age: Duration::from_secs(2),
        anchors_min_age: Duration::from_millis(200),
    }
}

/// Waits up to `limit` for `f` to hold.
async fn until(limit: Duration, what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < limit, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whole segments only, from the start: what the bucket holds of a recording is a prefix of its
/// file that ends at a segment.
fn joined(bucket: &FakeS3, id: &str) -> Vec<u8> {
    bucket
        .latest()
        .into_iter()
        .filter(|(k, _)| k.starts_with(&format!("gw1/recordings/{id}/")))
        .flat_map(|(_, v)| v)
        .collect()
}

#[tokio::test]
async fn a_privileged_recording_follows_its_file_under_object_lock() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(1000, false);
    let (_up, _stop) = env.start(quick());
    let whole = w.bytes();
    until(storage::PRIVILEGED_LAG, "the first segment", || {
        joined(&env.bucket, A) == whole
    })
    .await;
    // A torn segment stays on the node until it is whole.
    let before = w.bytes().len();
    w.append(&[0; 20]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(joined(&env.bucket, A).len(), before);
    // The writer finishes it: cut the stand-in, and go on with whole segments.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&w.path)
        .unwrap()
        .set_len(before as u64)
        .unwrap();
    for _ in 0..3 {
        w.segment(500, false);
    }
    w.segment(10, true);
    let whole = w.bytes();
    until(storage::PRIVILEGED_LAG, "the whole recording", || {
        joined(&env.bucket, A) == whole
    })
    .await;
    // Every part is locked in compliance mode for [storage] retain.
    let now = salsa_control::store::now();
    for (key, versions) in env.bucket.versions() {
        let v = &versions[0];
        assert_eq!(v.lock_mode.as_deref(), Some("COMPLIANCE"), "{key}");
        let until = v.retain_until.unwrap();
        assert!((now + 3590..=now + 3610).contains(&until), "{key}: {until}");
        // And can't be deleted, or overwritten in place.
        assert_eq!(
            env.bucket.delete_version(&key, &v.id),
            Err("AccessDenied".into())
        );
    }
    // Done: listed in storage-done, and no more looks upload it.
    until(Duration::from_secs(5), "noted done", || {
        std::fs::read_to_string(env.state().join("anchors").join(storage::DONE_FILE))
            .is_ok_and(|t| t == format!("{A}\n"))
    })
    .await;
    let puts = env.bucket.puts();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.bucket.puts(), puts);
    // The bucket's copy is the file.
    let got = env.fetched(Some(A)).await;
    assert_eq!(got.bytes, whole);
    assert!(got.overwritten.is_empty());
    assert_eq!(env.saved()["object_lock"], true);
}

#[tokio::test]
async fn another_recording_waits_for_its_size_its_age_or_its_end() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), B, "best_effort");
    w.segment(1000, false);
    let (_up, _stop) = env.start(quick());
    // Under 64 KiB and younger than 2 s: it waits.
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(joined(&env.bucket, B).is_empty());
    // Its age sends it.
    let whole = w.bytes();
    until(Duration::from_secs(5), "the aged segment", || {
        joined(&env.bucket, B) == whole
    })
    .await;
    // 64 KiB sends at once, in parts of at most 64 KiB that end at segments.
    for _ in 0..5 {
        w.segment(30_000, false);
    }
    let started = Instant::now();
    until(Duration::from_secs(1), "a full part", || {
        joined(&env.bucket, B).len() > whole.len()
    })
    .await;
    assert!(started.elapsed() < Duration::from_secs(1));
    for (key, data) in env.bucket.latest() {
        assert!(data.len() <= 64 * 1024 + 2 * 1024 * 1024, "{key}");
    }
    // Its end sends the rest at once.
    w.segment(10, true);
    let whole = w.bytes();
    until(Duration::from_secs(1), "the end", || {
        joined(&env.bucket, B) == whole
    })
    .await;
}

#[tokio::test]
async fn an_outage_waits_in_the_spool_and_a_restart_resumes() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (up, stop) = env.start(quick());
    let first = w.bytes();
    until(Duration::from_secs(5), "the first segment", || {
        joined(&env.bucket, A) == first
    })
    .await;
    // The bucket goes down: the recording goes on, and waits.
    env.bucket.set_down(true);
    w.segment(100, false);
    w.segment(100, false);
    until(Duration::from_secs(5), "the failure reported", || {
        env.saved()["error"]
            .as_str()
            .is_some_and(|e| e.contains("503"))
    })
    .await;
    assert!(env.saved()["failing_since_ms"].as_u64().is_some());
    assert_eq!(joined(&env.bucket, A), first);
    // A restart while it is down, then the bucket is back: it resumes, sending nothing twice.
    drop(stop);
    drop(up);
    let puts = env.bucket.puts();
    let (_up, _stop) = env.start(quick());
    env.bucket.set_down(false);
    let whole = w.bytes();
    until(Duration::from_secs(10), "the backlog", || {
        joined(&env.bucket, A) == whole
    })
    .await;
    until(Duration::from_secs(5), "the failure cleared", || {
        env.saved()["error"].is_null()
    })
    .await;
    // The state is written after the part is in the bucket.
    until(Duration::from_secs(5), "the part noted", || {
        env.saved()["recordings"][A]["uploaded"] == whole.len()
    })
    .await;
    assert_eq!(env.bucket.puts(), puts + 1, "one part for the backlog");
    env.assert_one_version_each();
}

/// The outage verify found: a restart while the bucket is down (its first look fails), then
/// another. What was noted survives the failed look, what waits is listed, and when the bucket is
/// back the upload goes on from what it holds: no part a second time, and the copy a fetch reads
/// is the whole file.
#[tokio::test]
async fn an_outage_with_two_restarts_goes_on_from_what_the_bucket_holds() {
    let env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n").unwrap();
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (up, stop) = env.start(quick());
    let first = w.bytes();
    until(Duration::from_secs(5), "the first segment", || {
        joined(&env.bucket, A) == first && env.saved()["anchors_uploaded"] == 11
    })
    .await;
    env.bucket.set_down(true);
    w.segment(100, false);
    let failing = |env: &Env| {
        env.saved()["error"]
            .as_str()
            .is_some_and(|e| e.contains("503"))
    };
    until(Duration::from_secs(5), "the failure reported", || {
        failing(&env)
    })
    .await;
    drop(stop);
    drop(up);
    // The first restart: its looks fail, and a session opened meanwhile waits too. What was
    // noted of the first is still there, and both are listed with what waits of them.
    let mut b = Writer::new(&env.spool(), B, "best_effort");
    b.segment(100, false);
    w.segment(100, false);
    let (up, stop) = env.start(quick());
    until(Duration::from_secs(5), "what waits listed", || {
        let saved = env.saved();
        failing(&env)
            && saved["recordings"][A]["uploaded"] == first.len()
            && saved["recordings"][A]["whole"] == w.bytes().len()
            && saved["recordings"][B]["uploaded"] == 0
            && saved["recordings"][B]["whole"] == b.bytes().len()
            && saved["anchors_uploaded"] == 11
    })
    .await;
    let shown = storage::describe(&env.saved());
    for (id, held, file) in [(A, first.len(), w.bytes()), (B, 0, b.bytes())] {
        let line = format!("{id}: {held} of {} bytes in the bucket\n", file.len());
        assert!(shown.contains(&line), "{shown}");
    }
    assert!(shown.contains("failing since 20"), "{shown}");
    drop(stop);
    drop(up);
    // The second, which fails too before the bucket is back.
    let since = env.saved()["failing_since_ms"].clone();
    tokio::time::sleep(Duration::from_millis(2)).await;
    let (_up, _stop) = env.start(quick());
    until(Duration::from_secs(5), "the failure reported again", || {
        let saved = env.saved();
        failing(&env)
            && saved["failing_since_ms"] != since
            && saved["recordings"][A]["uploaded"] == first.len()
    })
    .await;
    env.bucket.set_down(false);
    w.segment(100, true);
    b.segment(100, true);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"{\"line\":2}\n")
        .unwrap();
    let whole = w.bytes();
    until(Duration::from_secs(10), "both whole, and noted so", || {
        joined(&env.bucket, A) == whole && env.saved()["done"] == 2
    })
    .await;
    until(Duration::from_secs(10), "the anchor log", || {
        env.bucket
            .latest()
            .contains_key(&format!("gw1/anchors/{:020}", 11))
    })
    .await;
    env.assert_one_version_each();
    let got = env.fetched(Some(A)).await;
    assert_eq!(got.bytes, whole);
    assert!(got.overwritten.is_empty() && got.stray.is_empty());
    assert_eq!(env.fetched(Some(B)).await.bytes, b.bytes());
    assert_eq!(env.fetched(None).await.bytes, std::fs::read(&log).unwrap());
}

/// The state lost (or older than the bucket: a crash between a put and the state's write), with
/// the recording grown since: the upload goes on from the end of what the bucket holds, and a
/// recording it holds whole is found whole, not sent again.
#[tokio::test]
async fn a_lost_or_stale_state_goes_on_from_what_the_bucket_holds() {
    let env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n").unwrap();
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let mut b = Writer::new(&env.spool(), B, "fail_closed");
    b.segment(100, true);
    let state = env.state().join("anchors").join(storage::STATE_FILE);
    let done = env.state().join("anchors").join(storage::DONE_FILE);
    let (up, stop) = env.start(quick());
    let first = w.bytes();
    until(
        Duration::from_secs(5),
        "one part of A, B whole, the log",
        || {
            joined(&env.bucket, A) == first
                && env.saved()["done"] == 1
                && env.saved()["anchors_uploaded"] == 11
        },
    )
    .await;
    // The state as it is now is the stale one, two parts from here.
    let stale = std::fs::read(&state).unwrap();
    w.segment(100, false);
    let second = w.bytes();
    until(Duration::from_secs(5), "a second part of A", || {
        joined(&env.bucket, A) == second
    })
    .await;
    drop(stop);
    drop(up);
    // Lost: both files gone, and both recordings and the log longer than the bucket's copy.
    std::fs::remove_file(&state).unwrap();
    std::fs::remove_file(&done).unwrap();
    w.segment(100, false);
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    f.write_all(b"{\"line\":2}\n").unwrap();
    let puts = env.bucket.puts();
    let (up, stop) = env.start(quick());
    let third = w.bytes();
    until(
        Duration::from_secs(5),
        "A's third part, B found whole",
        || {
            joined(&env.bucket, A) == third
                && env.saved()["done"] == 1
                && env.saved()["anchors_uploaded"] == 22
        },
    )
    .await;
    assert_eq!(env.bucket.puts(), puts + 2, "A's new part and the log's");
    drop(stop);
    drop(up);
    // Stale: the state from two parts ago.
    std::fs::write(&state, &stale).unwrap();
    w.segment(100, true);
    let whole = w.bytes();
    let (_up, _stop) = env.start(quick());
    until(Duration::from_secs(5), "A whole", || {
        joined(&env.bucket, A) == whole && env.saved()["done"] == 2
    })
    .await;
    assert_eq!(env.bucket.puts(), puts + 3);
    env.assert_one_version_each();
    let got = env.fetched(Some(A)).await;
    assert_eq!(got.bytes, whole);
    assert!(got.overwritten.is_empty() && got.stray.is_empty());
    assert_eq!(env.fetched(None).await.bytes, std::fs::read(&log).unwrap());
}

/// `[storage] prefix` changed and changed back, a restart each time, one session open
/// throughout: under each prefix the upload goes on from what the bucket holds there, for the
/// recordings and the anchor log.
#[tokio::test]
async fn a_prefix_changed_and_changed_back_goes_on_under_each() {
    let mut env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n").unwrap();
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let mut b = Writer::new(&env.spool(), B, "best_effort");
    b.segment(100, true);
    let under = |env: &Env, prefix: &str, id: &str| -> Vec<u8> {
        env.bucket
            .latest()
            .into_iter()
            .filter(|(k, _)| k.starts_with(&format!("{prefix}recordings/{id}/")))
            .flat_map(|(_, v)| v)
            .collect()
    };
    let mut lines = 1;
    for prefix in ["gw1/", "gw2/", "gw1/", "gw2/"] {
        env.config.prefix = prefix.into();
        let (up, stop) = env.start(quick());
        w.segment(100, false);
        lines += 1;
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(format!("{{\"line\":{lines}}}\n").as_bytes())
            .unwrap();
        let so_far = w.bytes();
        until(Duration::from_secs(10), prefix, || {
            let saved = env.saved();
            under(&env, prefix, A) == so_far
                && saved["done"] == 1
                && saved["anchors_uploaded"] == 11 * lines
                && saved["recordings"][A]["uploaded"] == so_far.len()
        })
        .await;
        drop(stop);
        drop(up);
    }
    env.assert_one_version_each();
    for prefix in ["gw1/", "gw2/"] {
        env.config.prefix = prefix.into();
        // gw1's copy ends where its last run did; gw2's is the file.
        let got = env.fetched(Some(A)).await;
        let file = w.bytes();
        assert!(file.starts_with(&got.bytes), "{prefix}");
        assert_eq!(got.bytes.len() == file.len(), prefix == "gw2/");
        assert!(got.overwritten.is_empty() && got.stray.is_empty());
        assert_eq!(env.fetched(Some(B)).await.bytes, b.bytes(), "{prefix}");
        let anchors = env.fetched(None).await;
        assert!(std::fs::read(&log).unwrap().starts_with(&anchors.bytes));
        assert!(anchors.stray.is_empty() && anchors.overwritten.is_empty());
    }
}

/// A put the bucket took whose answer never came (a timeout, a 500): the uploader can't know, so
/// it asks the bucket before the next part, and doesn't send the part again, longer, over itself.
#[tokio::test]
async fn a_put_whose_answer_was_lost_is_not_sent_again() {
    let env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n").unwrap();
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    // The first two puts are taken, and answered 500. By the time the uploader tries again, the
    // recording and the log have grown.
    env.bucket.lose_put_answers(2);
    let (_up, _stop) = env.start(quick());
    until(Duration::from_secs(5), "the first part taken", || {
        env.bucket.puts() >= 1
    })
    .await;
    w.segment(100, false);
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    f.write_all(b"{\"line\":2}\n").unwrap();
    until(
        Duration::from_secs(10),
        "both lost answers, and both files' rest",
        || joined(&env.bucket, A) == w.bytes() && env.saved()["anchors_uploaded"] == 22,
    )
    .await;
    w.segment(100, true);
    let whole = w.bytes();
    until(Duration::from_secs(10), "the whole recording", || {
        joined(&env.bucket, A) == whole && env.saved()["done"] == 1
    })
    .await;
    env.assert_one_version_each();
    assert_eq!(env.fetched(Some(A)).await.bytes, whole);
    assert_eq!(env.fetched(None).await.bytes, std::fs::read(&log).unwrap());
}

/// The bucket gets ahead of what it last listed (a put given up on that arrived after all): the
/// next part's key holds an object already. The conditional put is refused, no second version is
/// written, and the upload goes on from where the bucket is.
#[tokio::test]
async fn a_part_already_in_the_bucket_is_refused_and_not_written_over() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (_up, _stop) = env.start(quick());
    let first = w.bytes();
    until(Duration::from_secs(5), "part one", || {
        joined(&env.bucket, A) == first
    })
    .await;
    // The part that will be next arrives by itself, then the file has it and one more segment.
    let late = w.seal(100, false);
    env.bucket.overwrite(
        &storage::recording_key("gw1/", A, first.len() as u64),
        &late,
    );
    w.append(&late);
    w.segment(100, true);
    let whole = w.bytes();
    until(Duration::from_secs(10), "the whole recording", || {
        joined(&env.bucket, A) == whole && env.saved()["done"] == 1
    })
    .await;
    env.assert_one_version_each();
    assert_eq!(env.bucket.latest().len(), 3);
    assert_eq!(env.fetched(Some(A)).await.bytes, whole);
    // The client's put says which refusal that was.
    let bucket = storage::bucket(&env.config, "test").unwrap();
    let key = storage::recording_key("gw1/", A, 0);
    let until_s = salsa_control::store::now() + 60;
    let refused = bucket.put_locked(&key, b"again".to_vec(), until_s).await;
    assert!(refused.as_ref().is_err_and(|e| e.exists()), "{refused:?}");
    env.assert_one_version_each();
    // Over a delete marker there is no object: the put is taken, as S3 takes it.
    let free = storage::recording_key("gw1/", B, 0);
    env.bucket.delete_marker(&free);
    bucket
        .put_locked(&free, b"new".to_vec(), until_s)
        .await
        .unwrap();
}

/// A recording out of the spool stays in the state while others' uploads rewrite it, and a key
/// someone put at a whole recording's end is no part of it.
#[tokio::test]
async fn a_recording_out_of_the_spool_stays_noted_and_a_key_at_its_end_is_left_out() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (_up, _stop) = env.start(quick());
    let first = w.bytes();
    until(Duration::from_secs(5), "part one", || {
        joined(&env.bucket, A) == first
    })
    .await;
    let away = env.state().join("away.rec");
    std::fs::rename(&w.path, &away).unwrap();
    let mut b = Writer::new(&env.spool(), B, "fail_closed");
    b.segment(100, true);
    let whole = b.bytes();
    until(Duration::from_secs(5), "B whole, A still noted", || {
        let saved = env.saved();
        saved["done"] == 1
            && saved["recordings"][A]["uploaded"] == first.len()
            && saved["recordings"][A]["away"] == true
    })
    .await;
    let line = format!(
        "{A}: {0} of {0} bytes in the bucket, and its file isn't in the spool\n",
        first.len()
    );
    let shown = storage::describe(&env.saved());
    assert!(shown.contains(&line), "{shown}");
    // Someone with the uploader's key adds a key where B ended.
    let forged = storage::recording_key("gw1/", B, whole.len() as u64);
    env.bucket.overwrite(&forged, b"forged");
    let got = env.fetched(Some(B)).await;
    assert_eq!(got.bytes, whole);
    assert_eq!(got.stray, [forged]);
    assert!(got.overwritten.is_empty());
}

#[tokio::test]
async fn a_bucket_without_object_lock_gets_nothing() {
    let env = Env::new().await;
    env.bucket.set_object_lock(false);
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, true);
    let (_up, _stop) = env.start(quick());
    until(Duration::from_secs(5), "the refusal", || {
        env.saved()["error"]
            .as_str()
            .is_some_and(|e| e.contains("no Object Lock"))
    })
    .await;
    assert_eq!(env.bucket.puts(), 0);
    assert_eq!(env.saved()["object_lock"], false);
    // Turned on, it is read again and the recording goes.
    env.bucket.set_object_lock(true);
    let whole = w.bytes();
    until(Duration::from_secs(10), "the recording", || {
        joined(&env.bucket, A) == whole
    })
    .await;
}

#[tokio::test]
async fn the_anchor_log_goes_in_whole_lines() {
    let env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n{\"line\":2}\n{\"li").unwrap();
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (_up, _stop) = env.start(quick());
    until(Duration::from_secs(5), "the whole lines", || {
        env.bucket
            .latest()
            .get("gw1/anchors/00000000000000000000")
            .is_some_and(|d| d == b"{\"line\":1}\n{\"line\":2}\n")
    })
    .await;
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    f.write_all(b"ne\":3}\n").unwrap();
    until(Duration::from_secs(5), "the third line", || {
        env.bucket
            .latest()
            .contains_key(&format!("gw1/anchors/{:020}", 22))
    })
    .await;
    let got = env.fetched(None).await;
    assert_eq!(got.bytes, std::fs::read(&log).unwrap());
}

#[tokio::test]
async fn a_fetch_reads_each_parts_first_version() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (_up, stop) = env.start(quick());
    let first = w.bytes();
    until(Duration::from_secs(5), "part one", || {
        joined(&env.bucket, A) == first
    })
    .await;
    w.segment(100, true);
    let whole = w.bytes();
    until(Duration::from_secs(5), "part two", || {
        joined(&env.bucket, A) == whole
    })
    .await;
    drop(stop);
    // Someone with the uploader's key writes over one part and "deletes" the other.
    let keys: Vec<String> = env.bucket.latest().into_keys().collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    env.bucket.overwrite(&keys[0], b"forged");
    env.bucket.delete_marker(&keys[1]);
    let bucket = storage::bucket(&env.config, "test").unwrap();
    let got = env.fetched(Some(A)).await;
    assert_eq!(got.bytes, whole);
    assert_eq!(got.overwritten, keys);
    // A recording the bucket hasn't comes back empty.
    let none = storage::fetch(&bucket, "gw1/", Some(B)).await.unwrap();
    assert!(none.bytes.is_empty());
}

#[tokio::test]
async fn a_recording_back_in_the_spool_goes_on_from_where_it_was() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    w.segment(100, false);
    let (_up, _stop) = env.start(quick());
    let first = w.bytes();
    until(Duration::from_secs(5), "part one", || {
        joined(&env.bucket, A) == first
    })
    .await;
    // Moved out for a few looks (a restore from the bucket does that), then back, grown.
    let away = env.state().join("away.rec");
    std::fs::rename(&w.path, &away).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::rename(&away, &w.path).unwrap();
    w.segment(100, true);
    let whole = w.bytes();
    until(Duration::from_secs(5), "part two", || {
        joined(&env.bucket, A) == whole
    })
    .await;
    assert_eq!(env.bucket.puts(), 2, "nothing sent twice");
}

/// A long recording's versions come a page at a time (S3 lists 1000), one key's versions
/// sometimes on two pages: a fetch reads them all.
#[tokio::test]
async fn a_fetch_reads_the_list_of_versions_page_by_page() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    let (_up, stop) = env.start(quick());
    for n in 1..=3 {
        w.segment(100, n == 3);
        let so_far = w.bytes();
        until(Duration::from_secs(5), "a part", || {
            joined(&env.bucket, A) == so_far
        })
        .await;
    }
    drop(stop);
    let whole = w.bytes();
    let keys: Vec<String> = env.bucket.latest().into_keys().collect();
    assert_eq!(keys.len(), 3, "{keys:?}");
    env.bucket.overwrite(&keys[0], b"forged");
    env.bucket.overwrite(&keys[1], b"forged");
    env.bucket.delete_marker(&keys[2]);
    for page in [1, 2, 4, 5] {
        env.bucket.set_page(page);
        let got = env.fetched(Some(A)).await;
        assert_eq!(got.bytes, whole, "pages of {page}");
        assert_eq!(got.overwritten, keys, "pages of {page}");
    }
}

/// Whoever holds the uploader's key can put keys of their own beside a recording's parts, and an
/// upload that began again from byte 0 (its state lost) cuts its parts elsewhere: a fetch still
/// reads the parts that run on from byte 0, each one's first version.
#[tokio::test]
async fn a_fetch_leaves_out_keys_that_are_not_its_parts() {
    let env = Env::new().await;
    let mut w = Writer::new(&env.spool(), A, "fail_closed");
    let (_up, stop) = env.start(quick());
    for n in 1..=2 {
        w.segment(100, n == 2);
        let so_far = w.bytes();
        until(Duration::from_secs(5), "a part", || {
            joined(&env.bucket, A) == so_far
        })
        .await;
    }
    drop(stop);
    let whole = w.bytes();
    let dir = format!("gw1/recordings/{A}/");
    let strays = [
        // Inside the first part, past the end, and three that are no offset at all.
        format!("{dir}{:020}", 50),
        format!("{dir}{:020}", whole.len() + 1000),
        format!("{dir}+{:019}", 60),
        format!("{dir}{:019}", 70),
        format!("{dir}notes"),
    ];
    for key in &strays {
        env.bucket.overwrite(key, b"forged");
    }
    let got = env.fetched(Some(A)).await;
    assert_eq!(got.bytes, whole);
    assert!(got.overwritten.is_empty(), "{:?}", got.overwritten);
    let mut named = strays.to_vec();
    named.sort();
    assert_eq!(got.stray, named);
    // A part's own later version is still told apart from a stray key.
    let part = storage::recording_key("gw1/", A, 0);
    env.bucket.overwrite(&part, b"forged");
    let got = env.fetched(Some(A)).await;
    assert_eq!(got.bytes, whole);
    assert_eq!(got.overwritten, [part]);
    assert_eq!(got.stray, named);
}

/// Privileged recordings whose uploads take longer than a look don't hold the others back for as
/// long as they are busy: each look still sends a part of another recording, and the anchor log.
#[tokio::test]
async fn busy_privileged_recordings_do_not_starve_the_others() {
    let env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n").unwrap();
    let mut a = Writer::new(&env.spool(), A, "fail_closed");
    a.segment(100, false);
    let mut b = Writer::new(&env.spool(), B, "best_effort");
    b.segment(100, true);
    let whole = b.bytes();
    // Each PUT takes longer than a look, and the privileged recording has more at every look.
    let cadence = quick();
    env.bucket.set_put_delay(cadence.tick * 3);
    let busy = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(20)).await;
            a.segment(100, false);
        }
    });
    let (_up, _stop) = env.start(cadence);
    until(Duration::from_secs(10), "the other recording", || {
        joined(&env.bucket, B) == whole
    })
    .await;
    until(Duration::from_secs(10), "the anchor log", || {
        env.bucket
            .latest()
            .contains_key("gw1/anchors/00000000000000000000")
    })
    .await;
    assert!(!busy.is_finished());
    busy.abort();
}

/// What the bucket holds under the prefix isn't this host's: an anchor log longer than its own,
/// and of a recording bytes that end at none of its segments. Neither is written over or
/// appended to, each says why, and the other recordings go on.
#[tokio::test]
async fn what_the_bucket_holds_of_another_log_is_not_appended_to() {
    let env = Env::new().await;
    let log = env.state().join("anchors").join("anchors.jsonl");
    std::fs::write(&log, b"{\"line\":1}\n").unwrap();
    env.bucket
        .overwrite(&storage::anchors_key("gw1/", 0), &[b'x'; 30]);
    let mut a = Writer::new(&env.spool(), A, "fail_closed");
    a.segment(100, true);
    let mut b = Writer::new(&env.spool(), B, "fail_closed");
    b.segment(100, true);
    env.bucket
        .overwrite(&storage::recording_key("gw1/", B, 0), b"not a segment");
    let (_up, _stop) = env.start(quick());
    let whole = a.bytes();
    until(Duration::from_secs(5), "A whole, and both refusals", || {
        let saved = env.saved();
        joined(&env.bucket, A) == whole
            && saved["done"] == 1
            && saved["anchors_error"]
                .as_str()
                .is_some_and(|e| e.contains("a [storage] prefix of its own"))
            && saved["recordings"][B]["error"]
                .as_str()
                .is_some_and(|e| e.contains("don't end at one of its segments"))
    })
    .await;
    // The log grows past what the bucket holds: still not this one's lines.
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    f.write_all(&[b'y'; 40]).unwrap();
    f.write_all(b"\n").unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    env.assert_one_version_each();
    assert_eq!(env.bucket.puts(), 1, "A's part alone");
    assert!(env.saved()["anchors_error"].is_string());
    assert!(
        env.saved()["error"].is_null(),
        "the upload itself isn't failing"
    );
    // `salsa recording uploads` says both.
    let shown = storage::describe(&env.saved());
    assert!(
        shown.contains("the anchor log stopped: the bucket holds 30 bytes"),
        "{shown}"
    );
    let line = format!(
        "{B}: 13 of {} bytes in the bucket, stopped: ",
        b.bytes().len()
    );
    assert!(shown.contains(&line), "{shown}");
    assert!(
        shown.contains("1 recordings whole in the bucket"),
        "{shown}"
    );
}

/// A start with no state and a spool full of recordings the bucket holds whole: each is found
/// there, and none is sent again.
#[tokio::test]
async fn a_spool_the_bucket_holds_whole_is_found_there_not_sent_again() {
    let env = Env::new().await;
    let ids: Vec<String> = (1..=24).map(|n| format!("s-{n:024x}")).collect();
    for (n, id) in ids.iter().enumerate() {
        let mode = if n % 2 == 0 {
            "fail_closed"
        } else {
            "best_effort"
        };
        Writer::new(&env.spool(), id, mode).segment(100, true);
    }
    let (up, stop) = env.start(quick());
    until(Duration::from_secs(10), "all whole", || {
        env.saved()["done"] == 24
    })
    .await;
    drop(stop);
    drop(up);
    let puts = env.bucket.puts();
    assert_eq!(puts, 24);
    for file in [storage::STATE_FILE, storage::DONE_FILE] {
        std::fs::remove_file(env.state().join("anchors").join(file)).unwrap();
    }
    let (_up, _stop) = env.start(quick());
    until(Duration::from_secs(10), "all found whole", || {
        env.saved()["done"] == 24
    })
    .await;
    assert_eq!(env.bucket.puts(), puts);
    assert!(env.saved()["recordings"].as_object().unwrap().is_empty());
}
