//! The flight recorder (`design/reliability-and-scale.md` §6): in the edge's
//! memory, each open session's last [`RING`] events, at debug and above from Salsa's own code,
//! whatever the log's level, and written out when they explain something.
//!
//! - **What a session's events are:** the edge's log events with a `session` field, or inside a
//!   span that has one (the session's own), each as `{"at_ms", "level", "target", "message",
//!   "fields"}`, a field's text at most [`MAX_FIELD`] bytes. Its ring holds the newest [`RING`];
//!   at most [`MAX_SESSIONS`] rings are kept, the oldest ring going first.
//! - **On an anomaly:** a session that closes for a reason that is a failure ([`anomalous`]:
//!   `adapter_failed`, `recording_failed`, `display_failed`, `display_lost`, `error`) has its ring
//!   written to `<state>/flight/SESSION.jsonl`: a first line `{"session", "reason", "at_ms"}`, then
//!   its events, oldest first. Any other close drops it.
//! - **On demand:** an operator who makes the file `<state>/flight/dump` (`touch`) has every open
//!   session's ring written, as `requested`, within a second; the edge removes the file.
//! - **Kept:** the newest [`MAX_FILES`] records; `flight records written` is logged with the count.
//!   Files are 0600 in a 0700 directory, as the state directory's are: a debug event may name what
//!   a log at info doesn't.
//! - **Only the edge** records: [`FlightLayer`] is installed by `salsa edge` alone, so no adapter
//!   or CLI keeps rings that nothing closes.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

/// The flight records' directory, under the state directory.
pub const DIR: &str = "flight";
/// The file whose presence asks for every open session's record.
pub const DUMP: &str = "dump";
/// The newest events a session's ring keeps.
pub const RING: usize = 256;
/// The most rings kept at once.
pub const MAX_SESSIONS: usize = 1024;
/// The most bytes of a field's text, or a message's.
pub const MAX_FIELD: usize = 1024;
/// The most records kept on disk.
pub const MAX_FILES: usize = 100;
/// How often the edge looks for [`DUMP`].
const POLL: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Rings {
    by: HashMap<String, VecDeque<Value>>,
    /// Sessions by when their ring was made, oldest first.
    order: VecDeque<String>,
}

fn rings() -> &'static Mutex<Rings> {
    static RINGS: OnceLock<Mutex<Rings>> = OnceLock::new();
    RINGS.get_or_init(Mutex::default)
}

fn lock() -> std::sync::MutexGuard<'static, Rings> {
    rings().lock().unwrap_or_else(|e| e.into_inner())
}

/// `<state>/flight/`, once [`prepare`] made it.
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

/// Makes `<state>/flight/` (0700) before the edge's sandbox, and records there from then on.
pub(crate) fn prepare(state_dir: &Path) -> std::io::Result<()> {
    let dir = state_dir.join(DIR);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let _ = DIRECTORY.set(dir);
    Ok(())
}

/// Appends `event` to `session`'s ring, making the ring (and dropping the oldest) as needed.
fn push(session: &str, event: Value) {
    let mut rings = lock();
    if !rings.by.contains_key(session) {
        while rings.by.len() >= MAX_SESSIONS {
            let Some(oldest) = rings.order.pop_front() else {
                break;
            };
            rings.by.remove(&oldest);
        }
        rings.order.push_back(session.to_owned());
        rings.by.insert(session.to_owned(), VecDeque::new());
    }
    let ring = rings.by.get_mut(session).expect("made above");
    if ring.len() == RING {
        ring.pop_front();
    }
    ring.push_back(event);
}

/// Takes `session`'s ring out.
fn take(session: &str) -> Option<VecDeque<Value>> {
    let mut rings = lock();
    let ring = rings.by.remove(session)?;
    rings.order.retain(|s| s != session);
    Some(ring)
}

/// Whether a session's close `reason` is a failure worth its record.
pub(crate) fn anomalous(reason: &str) -> bool {
    matches!(
        reason,
        "adapter_failed" | "recording_failed" | "display_failed" | "display_lost" | "error"
    )
}

/// `session` closed for `reason`: its ring is written when the reason is [`anomalous`], else
/// dropped. The write is off the caller's thread.
pub(crate) fn closed(session: &str, reason: &str) {
    let Some(ring) = take(session) else {
        return;
    };
    if !anomalous(reason) {
        return;
    }
    let Some(dir) = DIRECTORY.get() else {
        return;
    };
    let (dir, session, reason) = (dir.clone(), session.to_owned(), reason.to_owned());
    let write = move || write_all(&dir, vec![(session, ring)], &reason);
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn_blocking(write);
        }
        Err(_) => write(),
    }
}

/// Writes each `(session, ring)` to `dir/SESSION.jsonl` for `reason`, then keeps the newest
/// [`MAX_FILES`]; logs what it wrote. Blocking.
fn write_all(dir: &Path, records: Vec<(String, VecDeque<Value>)>, reason: &str) {
    let mut written = 0usize;
    for (session, ring) in records {
        // A session id is the edge's own (`s-…`, `sh-…`): nothing of a path's in it.
        if session.is_empty()
            || !session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            continue;
        }
        let mut text = format!(
            "{}\n",
            json!({"session": session, "reason": reason, "at_ms": salsa_control::store::now_ms()})
        );
        for event in ring {
            let _ = writeln!(text, "{event}");
        }
        let path = dir.join(format!("{session}.jsonl"));
        let wrote = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        match wrote {
            Ok(()) => written += 1,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "a flight record couldn't be written")
            }
        }
    }
    prune(dir);
    if written > 0 {
        tracing::info!(count = written, reason, dir = %dir.display(), "flight records written");
    }
}

/// Removes all but the newest [`MAX_FILES`] records of `dir`.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut records: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if records.len() <= MAX_FILES {
        return;
    }
    records.sort();
    for (_, path) in &records[..records.len() - MAX_FILES] {
        let _ = std::fs::remove_file(path);
    }
}

/// Writes every open session's ring when `<state>/flight/dump` appears, until `stop`.
pub(crate) async fn watch(stop: CancellationToken) {
    let Some(dir) = DIRECTORY.get().cloned() else {
        return;
    };
    let ask = dir.join(DUMP);
    // A file made in the directory ends the wait (inotify); where the directory can't be
    // watched, it is looked at every [`POLL`], as it was.
    let mut made = salsa_ipc::writes::Writes::made_in(&dir).ok();
    let mut first = true;
    loop {
        // The first look is at once: the file may be there already.
        if !std::mem::take(&mut first) {
            let wait = async {
                match made.as_mut() {
                    Some(watch) => watch.written().await.is_ok(),
                    None => {
                        tokio::time::sleep(POLL).await;
                        true
                    }
                }
            };
            tokio::select! {
                _ = stop.cancelled() => return,
                watched = wait => {
                    if !watched {
                        made = None;
                    }
                }
            }
        }
        if std::fs::remove_file(&ask).is_err() {
            continue;
        }
        let records: Vec<(String, VecDeque<Value>)> = {
            let rings = lock();
            rings
                .by
                .iter()
                .map(|(s, r)| (s.clone(), r.clone()))
                .collect()
        };
        let dir = dir.clone();
        let _ = tokio::task::spawn_blocking(move || write_all(&dir, records, "requested")).await;
    }
}

/// A span's session, kept in its extensions.
struct SessionOf(String);

/// The `tracing` layer that fills the rings: `salsa edge` installs it beside the log's.
pub struct FlightLayer;

/// A field's text, cut to [`MAX_FIELD`] bytes.
fn cut(mut text: String) -> String {
    if text.len() > MAX_FIELD {
        let mut end = MAX_FIELD;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

#[derive(Default)]
struct Fields {
    session: Option<String>,
    message: Option<String>,
    rest: Map<String, Value>,
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let text = cut(format!("{value:?}"));
        self.put(field, text);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, cut(value.to_owned()));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.rest.insert(field.name().to_owned(), json!(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.rest.insert(field.name().to_owned(), json!(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.rest.insert(field.name().to_owned(), json!(value));
    }
}

impl Fields {
    fn put(&mut self, field: &Field, text: String) {
        match field.name() {
            "session" => self.session = Some(text),
            "message" => self.message = Some(text),
            name => {
                self.rest.insert(name.to_owned(), Value::String(text));
            }
        }
    }
}

impl<S> Layer<S> for FlightLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let mut fields = Fields::default();
        attrs.record(&mut fields);
        if let (Some(session), Some(span)) = (fields.session, ctx.span(id)) {
            span.extensions_mut().insert(SessionOf(session));
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let session = fields.session.take().or_else(|| {
            ctx.event_scope(event)?
                .find_map(|span| span.extensions().get::<SessionOf>().map(|s| s.0.clone()))
        });
        let Some(session) = session else {
            return;
        };
        let meta = event.metadata();
        push(
            &session,
            json!({
                "at_ms": salsa_control::store::now_ms(),
                "level": meta.level().as_str(),
                "target": meta.target(),
                "message": fields.message.unwrap_or_default(),
                "fields": fields.rest,
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    #[test]
    fn a_sessions_events_are_kept_and_written_when_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        prepare(dir.path()).unwrap();
        let flight = dir.path().join(DIR);
        let subscriber = tracing_subscriber::registry().with(FlightLayer);
        tracing::subscriber::with_default(subscriber, || {
            // By its own field, and inside its span; an event of no session is no one's.
            tracing::debug!(session = "s-fail", n = 1u64, "dialed");
            let span = tracing::info_span!("session", session = "s-fail");
            span.in_scope(|| tracing::warn!(error = "boom", "adapter failed"));
            tracing::info!("no session");
            for i in 0..(RING + 5) {
                tracing::debug!(session = "s-busy", i, "tick");
            }
            tracing::info!(session = "s-ok", "fine");
        });
        assert_eq!(lock().by["s-busy"].len(), RING, "the newest only");
        assert_eq!(lock().by["s-busy"][0]["fields"]["i"], 5);
        // A normal close drops the ring; a failure writes it.
        closed("s-ok", "client_closed");
        assert!(!lock().by.contains_key("s-ok"));
        closed("s-fail", "adapter_failed");
        let text = std::fs::read_to_string(flight.join("s-fail.jsonl")).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["session"], "s-fail");
        assert_eq!(lines[0]["reason"], "adapter_failed");
        assert_eq!(
            (
                &lines[1]["level"],
                &lines[1]["message"],
                &lines[1]["fields"]
            ),
            (&json!("DEBUG"), &json!("dialed"), &json!({"n": 1}))
        );
        assert_eq!(
            (
                &lines[2]["level"],
                &lines[2]["message"],
                &lines[2]["fields"]
            ),
            (
                &json!("WARN"),
                &json!("adapter failed"),
                &json!({"error": "boom"})
            )
        );
        assert_eq!(lines.len(), 3);
        assert!(!flight.join("s-ok.jsonl").exists());
        assert!(anomalous("error") && !anomalous("exit") && !anomalous("shutdown"));
        assert_eq!(cut("é".repeat(MAX_FIELD)).len(), MAX_FIELD + '…'.len_utf8());
    }

    #[tokio::test]
    async fn a_dump_file_writes_every_open_sessions_ring() {
        let dir = tempfile::tempdir().unwrap();
        // The directory is the process's first prepare's: this test's when it runs alone.
        prepare(dir.path()).unwrap();
        let flight = DIRECTORY.get().unwrap().clone();
        push("s-open", json!({"message": "here"}));
        let stop = CancellationToken::new();
        let watching = tokio::spawn(watch(stop.clone()));
        std::fs::write(flight.join(DUMP), "").unwrap();
        for _ in 0..500 {
            if flight.join("s-open.jsonl").exists() && !flight.join(DUMP).exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let text = std::fs::read_to_string(flight.join("s-open.jsonl")).unwrap();
        assert!(text.contains("\"reason\":\"requested\""), "{text}");
        assert!(text.contains("\"message\":\"here\""), "{text}");
        assert!(lock().by.contains_key("s-open"), "a dump keeps the ring");
        stop.cancel();
        watching.await.unwrap();
    }
}
