//! `salsa-dev probe term --script FILE --out DIR`: drive a session from a script of JSON lines,
//! one step per line, and record what the client received.
//!
//! | Step | Does |
//! |---|---|
//! | `{"type": "…"}` | types the text as US-keyboard key presses (`\r` is Enter) |
//! | `{"key": {"key","code","mods","text"?,"action"?}}` | one `Key`; `action` is `press` (default), `repeat` or `release` |
//! | `{"paste": "…"}` | one `Paste` |
//! | `{"mouse": {"action","button","mods","x","y"}}` | one `Mouse` |
//! | `{"focus": true}` | one `Focus` |
//! | `{"appearance": {"theme"?, "cell_px"}}` | one `Appearance`; a missing theme is the default |
//! | `{"wait": "TEXT", "timeout_ms"?}` | until the client's screen contains TEXT (default 10 s) |
//! | `{"wait_prompt": true, "timeout_ms"?}` | until the cursor row is the test prompt |
//! | `{"quiet_ms": N}` | until no diff has arrived for N ms (at most 60 s) |
//! | `{"sleep_ms": N}` | sleeps, still applying diffs |
//! | `{"snapshot": "NAME"}` | writes `DIR/NAME.json`: the gateway's dev snapshot and the client's screen |
//! | `{"dev": "snapshot"\|"stats"\|"policy"\|"recording", "save": "NAME"}` | writes the endpoint's JSON to `DIR/NAME.json` |
//! | `{"join": "NAME"}` | attaches a viewer that records its messages to `DIR/NAME.events.jsonl` |
//! | `{"numbered": true}` | from now on, every key press, repeat and paste carries `seq`, from 1 |
//! | `{"spool": "stall"\|"resume"}` | POSTs the dev stall of the session's recording, and logs `{"type": "Spool", "stall"}` |
//! | `{"resize": [COLS, ROWS]}` | one `Resize` |
//! | `{"wait_closed": true, "timeout_ms"?}` | until `Closed` (default 10 s); the script ends there, without `Close` |
//! | `{"scrollback": "NAME"}` | writes `DIR/NAME.json` now: `{"lines", "gaps"}`, the client's history lines (oldest first) then its screen's rows, right-trimmed, and every diff's gap so far, oldest first |
//!
//! The probe writes `DIR/session.json` (`{"session_id","viewer_id","role"}`) and
//! `DIR/events.jsonl`: every message other than a diff, plus each diff's metadata (with
//! `colors` and `echo_ack` when present), with `t_ms` since the session opened. Each numbered
//! input is logged as `{"type": "Sent", "input_seq": N, "t_ms"}` when it is sent. A step that fails prints the step and the client's screen, and
//! the probe exits non-zero. At the end it sends `Close`.
//!
//! The files are written in the order of the steps, by one writer of their own, and those that
//! wait for the end once the session is closed: a write that blocks never keeps the connection
//! from answering the edge's pings.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use salsa_proto::terminal::{
    Appearance, DEFAULT_THEME, Mouse, MouseAction, MouseButton, THEME_LEN, Theme,
};
use salsa_term::{KeyAction, KeyEvent};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::term::{Term, TermEvent};
use crate::ticket::https_base;

/// How long `wait` and `wait_prompt` wait by default.
const WAIT: Duration = Duration::from_secs(10);
/// The longest `quiet_ms` waits for quiet in all.
const QUIET_LIMIT: Duration = Duration::from_secs(60);
/// How long the probe waits for `Closed` at the end.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

/// What `probe term --script` runs.
#[derive(Debug, Clone)]
pub struct Script {
    pub url: String,
    pub insecure: bool,
    pub target: String,
    pub cols: u16,
    pub rows: u16,
    pub script: PathBuf,
    pub out: PathBuf,
    /// Where to write the concatenated data of every diff received.
    pub dump_diffs: Option<PathBuf>,
}

/// One step of a script.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Type(String),
    Key(KeyEvent),
    Paste(String),
    Mouse(Mouse),
    Focus(bool),
    Appearance(Appearance),
    Wait(String, Duration),
    WaitPrompt(Duration),
    Quiet(Duration),
    Sleep(Duration),
    Snapshot(String),
    Dev(String, String),
    Join(String),
    Numbered,
    Spool(bool),
    Resize(u16, u16),
    WaitClosed(Duration),
    Scrollback(String),
}

/// Parses one line of a script.
fn parse_step(line: &str) -> Result<Step> {
    let v: Value = serde_json::from_str(line).context("not JSON")?;
    let obj = v.as_object().context("not a JSON object")?;
    let timeout = || -> Result<Duration> {
        Ok(match obj.get("timeout_ms") {
            None => WAIT,
            Some(ms) => Duration::from_millis(ms.as_u64().context("timeout_ms")?),
        })
    };
    let ms = |key: &str| -> Result<Duration> {
        Ok(Duration::from_millis(
            obj[key]
                .as_u64()
                .with_context(|| format!("{key} must be a number"))?,
        ))
    };
    let string = |key: &str| -> Result<String> {
        Ok(obj[key]
            .as_str()
            .with_context(|| format!("{key} must be a string"))?
            .to_owned())
    };
    let name = |key: &str| -> Result<String> {
        let name = string(key)?;
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            bail!("{key} {name:?} must be a plain file name");
        }
        Ok(name)
    };
    Ok(if obj.contains_key("type") {
        Step::Type(string("type")?)
    } else if let Some(k) = obj.get("key") {
        let field = |f: &str| k.get(f).and_then(Value::as_str).map(str::to_owned);
        Step::Key(KeyEvent {
            key: field("key").context("key.key")?,
            code: field("code").context("key.code")?,
            mods: k.get("mods").and_then(Value::as_u64).unwrap_or(0) as u8,
            text: field("text"),
            action: match field("action").as_deref() {
                None | Some("press") => KeyAction::Press,
                Some("repeat") => KeyAction::Repeat,
                Some("release") => KeyAction::Release,
                Some(other) => bail!("unknown key action {other:?}"),
            },
        })
    } else if obj.contains_key("paste") {
        Step::Paste(string("paste")?)
    } else if let Some(m) = obj.get("mouse") {
        let num = |f: &str| {
            m.get(f)
                .and_then(Value::as_u64)
                .with_context(|| format!("mouse.{f}"))
        };
        let action = match m.get("action").and_then(Value::as_str) {
            Some("press") => MouseAction::Press,
            Some("release") => MouseAction::Release,
            Some("motion") => MouseAction::Motion,
            other => bail!("unknown mouse action {other:?}"),
        };
        let button = m.get("button").and_then(Value::as_str).unwrap_or("none");
        Step::Mouse(Mouse {
            action,
            button: mouse_button(button)?,
            mods: m.get("mods").and_then(Value::as_u64).unwrap_or(0),
            x: num("x")?,
            y: num("y")?,
        })
    } else if let Some(f) = obj.get("focus") {
        Step::Focus(f.as_bool().context("focus must be true or false")?)
    } else if let Some(a) = obj.get("appearance") {
        let theme: Theme = match a.get("theme") {
            None => DEFAULT_THEME,
            Some(t) => {
                let values: Vec<u32> = serde_json::from_value(t.clone()).context("theme")?;
                values
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("theme needs {THEME_LEN} colours"))?
            }
        };
        let cell_px: [u16; 2] =
            serde_json::from_value(a.get("cell_px").cloned().unwrap_or(Value::Null))
                .context("appearance.cell_px must be [width, height]")?;
        Step::Appearance(Appearance { theme, cell_px })
    } else if obj.contains_key("wait") {
        Step::Wait(string("wait")?, timeout()?)
    } else if obj.contains_key("wait_prompt") {
        Step::WaitPrompt(timeout()?)
    } else if obj.contains_key("quiet_ms") {
        Step::Quiet(ms("quiet_ms")?)
    } else if obj.contains_key("sleep_ms") {
        Step::Sleep(ms("sleep_ms")?)
    } else if obj.contains_key("snapshot") {
        Step::Snapshot(name("snapshot")?)
    } else if obj.contains_key("dev") {
        let endpoint = string("dev")?;
        if !["snapshot", "stats", "policy", "recording"].contains(&endpoint.as_str()) {
            bail!("unknown dev endpoint {endpoint:?}");
        }
        Step::Dev(endpoint, name("save")?)
    } else if obj.contains_key("join") {
        Step::Join(name("join")?)
    } else if let Some(n) = obj.get("numbered") {
        if n != &Value::Bool(true) {
            bail!("numbered must be true");
        }
        Step::Numbered
    } else if let Some(spool) = obj.get("spool") {
        match spool.as_str() {
            Some("stall") => Step::Spool(true),
            Some("resume") => Step::Spool(false),
            _ => bail!("spool must be \"stall\" or \"resume\""),
        }
    } else if let Some(size) = obj.get("resize") {
        let [cols, rows]: [u16; 2] =
            serde_json::from_value(size.clone()).context("resize must be [cols, rows]")?;
        Step::Resize(cols, rows)
    } else if obj.contains_key("scrollback") {
        Step::Scrollback(name("scrollback")?)
    } else if let Some(w) = obj.get("wait_closed") {
        if w != &Value::Bool(true) {
            bail!("wait_closed must be true");
        }
        Step::WaitClosed(timeout()?)
    } else {
        bail!("an unknown step");
    })
}

fn mouse_button(name: &str) -> Result<MouseButton> {
    const NAMES: [&str; 10] = [
        "none",
        "left",
        "middle",
        "right",
        "wheel_up",
        "wheel_down",
        "wheel_left",
        "wheel_right",
        "back",
        "forward",
    ];
    let i = NAMES
        .iter()
        .position(|n| *n == name)
        .with_context(|| format!("unknown mouse button {name:?}"))?;
    Ok(MouseButton::ALL[i])
}

/// A viewer attached by a `join` step, recording on its own task.
struct Joined {
    name: String,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<Vec<Value>>>,
}

/// Runs a script. Returns `{"opened_ms","steps","diffs","bytes"}`.
pub async fn run(s: &Script) -> Result<Value> {
    // A joined viewer runs on its own local task: the model isn't `Send`.
    tokio::task::LocalSet::new().run_until(run_local(s)).await
}

async fn run_local(s: &Script) -> Result<Value> {
    let text = std::fs::read_to_string(&s.script)
        .with_context(|| format!("reading {}", s.script.display()))?;
    let mut steps = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let step = parse_step(line)
            .with_context(|| format!("{}:{}: {line}", s.script.display(), n + 1))?;
        steps.push((line.to_owned(), step));
    }
    std::fs::create_dir_all(&s.out)?;
    let base = https_base(&s.url)?;
    let (mut term, opened) = Term::open(&s.url, s.insecure, &s.target, s.cols, s.rows)
        .await
        .map_err(|e| anyhow::anyhow!("opening {}: {e}", s.target))?;
    term.event_log = Some(Vec::new());
    if s.dump_diffs.is_some() {
        term.recording = Some(Vec::new());
    }
    // Nothing is written to a file on this thread while the connection is open: the runtime has
    // one thread, and it answers the edge's pings only while it reads. A write that blocked for
    // 3 s on a stalled disk was closed as a heartbeat timeout.
    // So what a check may wait for meanwhile
    // (`session.json`, a step's file) is written on the blocking pool, and the rest once the
    // session is closed.
    let mut writes = Writes::start();
    writes.json(
        s.out.join("session.json"),
        json!({
            "session_id": term.session_id,
            "viewer_id": term.viewer_id,
            "role": term.role.as_str(),
        }),
    );
    let mut joined = Vec::new();
    let mut result = Ok(());
    let mut closed = false;
    for (n, (line, step)) in steps.iter().enumerate() {
        if let Err(e) = run_step(&mut term, step, s, &base, &mut joined, &mut writes).await {
            let screen = term.text();
            result = Err(anyhow::anyhow!(
                "step {} ({line}) failed: {e:#}\nThe client's screen:\n{screen}",
                n + 1
            ));
            break;
        }
        if matches!(step, Step::WaitClosed(_)) {
            closed = true;
            break;
        }
    }
    // Write what was recorded, whether or not every step passed.
    let mut viewers = Vec::new();
    for j in joined {
        let _ = j.stop.send(());
        viewers.push((j.name, j.task.await?.unwrap_or_default()));
    }
    if result.is_ok() && !closed {
        term.close().await?;
        // The `Closed` (or the end of the connection) also goes in the log.
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, async {
            while let Ok(TermEvent::Diff(_)) = term.next().await {}
        })
        .await;
    }
    writes.finish().await?;
    for (name, events) in viewers {
        write_lines(&s.out.join(format!("{name}.events.jsonl")), &events)?;
    }
    write_lines(
        &s.out.join("events.jsonl"),
        term.event_log.as_deref().unwrap_or_default(),
    )?;
    if let Some(dump) = &s.dump_diffs {
        std::fs::write(dump, term.recording.as_deref().unwrap_or_default())?;
    }
    result?;
    Ok(json!({
        "opened_ms": crate::probe::ms(opened),
        "steps": steps.len(),
        "diffs": term.diffs,
        "bytes": term.bytes,
    }))
}

async fn run_step(
    term: &mut Term,
    step: &Step,
    s: &Script,
    base: &str,
    joined: &mut Vec<Joined>,
    writes: &mut Writes,
) -> Result<()> {
    match step {
        Step::Type(text) => term.type_text(text).await,
        Step::Key(event) => term.key(event).await,
        Step::Paste(text) => term.paste(text).await,
        Step::Mouse(m) => term.mouse(*m).await,
        Step::Focus(focused) => term.focus(*focused).await,
        Step::Appearance(a) => term.appearance(*a).await,
        Step::Numbered => {
            term.number_input();
            Ok(())
        }
        Step::Spool(stall) => {
            let path = format!("/api/dev/sessions/{}/spool", term.session_id);
            let body = json!({ "stall": stall }).to_string();
            let (status, answer) = crate::client::http_request(
                base,
                "POST",
                &path,
                &[("Content-Type", "application/json")],
                Some(body.as_bytes()),
                s.insecure,
            )
            .await?;
            if status != 200 {
                bail!(
                    "{path}: HTTP {status}: {}",
                    String::from_utf8_lossy(&answer)
                );
            }
            term.log(json!({"type": "Spool", "stall": stall}));
            Ok(())
        }
        Step::Resize(cols, rows) => term.resize((*cols).into(), (*rows).into()).await,
        Step::Scrollback(name) => {
            let saved = json!({"lines": term.scrollback(), "gaps": term.gaps});
            writes.json(s.out.join(format!("{name}.json")), saved);
            Ok(())
        }
        Step::WaitClosed(limit) => term.wait_closed(*limit).await.map(|_| ()),
        Step::Wait(text, limit) => term.wait_text(text, *limit).await,
        Step::WaitPrompt(limit) => term.wait_for(*limit, Term::at_prompt).await,
        Step::Quiet(quiet) => term.settle(*quiet, QUIET_LIMIT).await,
        Step::Sleep(d) => term.pump(*d).await,
        Step::Snapshot(name) => {
            let gateway = dev(base, &term.session_id, "snapshot", s.insecure).await?;
            let screen = term.screen();
            let client = json!({
                "lines": screen.lines(),
                "cursor": {"x": screen.cursor.x, "y": screen.cursor.y, "visible": screen.cursor.visible},
                "alt_screen": screen.alt_screen,
            });
            writes.json(
                s.out.join(format!("{name}.json")),
                json!({"gateway": gateway, "client": client}),
            );
            Ok(())
        }
        Step::Dev(endpoint, name) => {
            let v = dev(base, &term.session_id, endpoint, s.insecure).await?;
            writes.json(s.out.join(format!("{name}.json")), v);
            Ok(())
        }
        Step::Join(name) => {
            let mut viewer = Term::join(&s.url, s.insecure, &term.session_id)
                .await
                .map_err(|e| anyhow::anyhow!("joining: {e}"))?;
            viewer.event_log = Some(Vec::new());
            let (stop, mut stopped) = oneshot::channel();
            let task = tokio::task::spawn_local(async move {
                loop {
                    tokio::select! {
                        _ = &mut stopped => break,
                        event = viewer.next() => match event {
                            Ok(TermEvent::Diff(_)) => {}
                            Ok(TermEvent::Closed(_)) | Err(_) => break,
                        },
                    }
                }
                let _ = viewer.close().await;
                Ok(viewer.event_log.take().unwrap_or_default())
            });
            joined.push(Joined {
                name: name.clone(),
                stop,
                task,
            });
            Ok(())
        }
    }
}

/// `GET /api/dev/sessions/{id}/{endpoint}`.
async fn dev(base: &str, session: &str, endpoint: &str, insecure: bool) -> Result<Value> {
    crate::client::get_json(
        base,
        &format!("/api/dev/sessions/{session}/{endpoint}"),
        insecure,
    )
    .await
}

/// The files a script writes while its connection is open, in order, by one writer on the
/// blocking pool, so that a stalled disk never keeps the connection's one thread from reading.
struct Writes {
    queue: std::sync::mpsc::Sender<(PathBuf, Value)>,
    writer: tokio::task::JoinHandle<Result<()>>,
}

impl Writes {
    /// Starts the writer.
    fn start() -> Self {
        let (queue, files) = std::sync::mpsc::channel::<(PathBuf, Value)>();
        let writer = tokio::task::spawn_blocking(move || {
            // Every file is written, and the first failure is the error.
            let mut result = Ok(());
            for (path, v) in files {
                let written = write_json(&path, &v);
                if result.is_ok() {
                    result = written;
                }
            }
            result
        });
        Self { queue, writer }
    }

    /// Writes `v` to `path`, pretty-printed, after the files queued before it.
    fn json(&mut self, path: PathBuf, v: Value) {
        // The writer ends only once the queue is dropped, in `finish`.
        let _ = self.queue.send((path, v));
    }

    /// Waits for every file queued.
    async fn finish(self) -> Result<()> {
        drop(self.queue);
        self.writer.await?
    }
}

fn write_json(path: &Path, v: &Value) -> Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(v)?)
        .with_context(|| format!("writing {}", path.display()))
}

fn write_lines(path: &Path, events: &[Value]) -> Result<()> {
    let mut text = String::new();
    for e in events {
        text.push_str(&e.to_string());
        text.push('\n');
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_parse() {
        assert_eq!(
            parse_step(r#"{"type": "echo ok\r"}"#).unwrap(),
            Step::Type("echo ok\r".into())
        );
        assert_eq!(
            parse_step(r#"{"key": {"key": "a", "code": "KeyA", "mods": 4, "action": "release", "text": "a"}}"#)
                .unwrap(),
            Step::Key(KeyEvent {
                key: "a".into(),
                code: "KeyA".into(),
                mods: 4,
                text: Some("a".into()),
                action: KeyAction::Release,
            })
        );
        assert_eq!(
            parse_step(r#"{"mouse": {"action": "motion", "button": "wheel_down", "mods": 1, "x": 94, "y": 99}}"#)
                .unwrap(),
            Step::Mouse(Mouse {
                action: MouseAction::Motion,
                button: MouseButton::WheelDown,
                mods: 1,
                x: 94,
                y: 99,
            })
        );
        assert_eq!(
            parse_step(r#"{"appearance": {"cell_px": [9, 18]}}"#).unwrap(),
            Step::Appearance(Appearance::default())
        );
        assert_eq!(
            parse_step(r#"{"wait": "ok", "timeout_ms": 500}"#).unwrap(),
            Step::Wait("ok".into(), Duration::from_millis(500))
        );
        assert_eq!(
            parse_step(r#"{"wait_prompt": true}"#).unwrap(),
            Step::WaitPrompt(WAIT)
        );
        assert_eq!(
            parse_step(r#"{"dev": "policy", "save": "p"}"#).unwrap(),
            Step::Dev("policy".into(), "p".into())
        );
        assert_eq!(parse_step(r#"{"numbered": true}"#).unwrap(), Step::Numbered);
        assert_eq!(
            parse_step(r#"{"dev": "recording", "save": "r"}"#).unwrap(),
            Step::Dev("recording".into(), "r".into())
        );
        assert_eq!(
            parse_step(r#"{"spool": "stall"}"#).unwrap(),
            Step::Spool(true)
        );
        assert_eq!(
            parse_step(r#"{"spool": "resume"}"#).unwrap(),
            Step::Spool(false)
        );
        assert_eq!(
            parse_step(r#"{"resize": [100, 30]}"#).unwrap(),
            Step::Resize(100, 30)
        );
        assert_eq!(
            parse_step(r#"{"wait_closed": true, "timeout_ms": 500}"#).unwrap(),
            Step::WaitClosed(Duration::from_millis(500))
        );
        assert_eq!(
            parse_step(r#"{"scrollback": "sb"}"#).unwrap(),
            Step::Scrollback("sb".into())
        );
        for bad in [
            "[]",
            r#"{"nothing": 1}"#,
            r#"{"dev": "secrets", "save": "x"}"#,
            r#"{"snapshot": "../escape"}"#,
            r#"{"mouse": {"action": "click", "x": 1, "y": 1}}"#,
            r#"{"appearance": {"theme": [1, 2], "cell_px": [9, 18]}}"#,
            r#"{"numbered": false}"#,
            r#"{"spool": "pause"}"#,
            r#"{"resize": [100]}"#,
            r#"{"wait_closed": false}"#,
            r#"{"scrollback": "../sb"}"#,
        ] {
            assert!(parse_step(bad).is_err(), "{bad}");
        }
        assert_eq!(
            https_base("wss://127.0.0.1:8443/swp").unwrap(),
            "https://127.0.0.1:8443"
        );
    }
}
