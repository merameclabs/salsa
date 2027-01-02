//! A terminal session over SWP, for probes, benches and tests: `Open`, `Join` or `Resume`, then
//! `Diff`s applied to a headless libghostty-vt model (and acked), `Key`s, `Paste`s, `Mouse`,
//! `Focus` and `Appearance`, then `Close` or the shell's exit. Server pings are answered, and
//! `Modes`, `Notice` and `Clipboard` are recorded in [`Term::received`]. `Diff.colors` and
//! `Diff.echo_ack` are kept; input carries no `seq` until [`Term::number_input`] asks for it.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use salsa_proto::control::{AuthAnswer, AuthPrompt, Closed, ControlMessage, Open, Role};
use salsa_proto::terminal::{
    Appearance, Diff, Key, KeyAction, Modes, Mouse, Notice, TerminalMessage,
};
use salsa_term::{KeyEvent, Screen, Terminal};

use crate::client::{Client, Event};
use crate::ticket::{Launch, Refused};

/// What a session produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// A diff, already applied to the model (and acked, unless acks are held).
    Diff(Diff),
    Closed(Closed),
}

/// A server message other than a diff, in [`Term::received`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    Modes(Modes),
    Notice(Notice),
    Clipboard(String),
}

/// Why `Open`, `Join` or `Resume` failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// The server answered `Error{code}`.
    #[error("the server refused with {0}")]
    Refused(String),
    #[error("{0}")]
    Other(String),
}

/// What an `Open` does with the target's keyboard-interactive prompts, and what it
/// records of them.
#[derive(Debug, Clone, Default)]
pub struct Prompts {
    /// The n-th `AuthPrompt` is answered with the n-th entry, as given, even when its count is
    /// wrong. With no entry left, it isn't answered.
    pub answers: Vec<Vec<String>>,
    /// Where to write one JSON line per control message from `Open` to its outcome (pings
    /// aside), with `t_ms` (whole milliseconds) from `Open`: `AuthPrompt`, the `AuthAnswer`s sent (their count, never
    /// their text), `Error` and `Opened`.
    pub trace: Option<std::path::PathBuf>,
    /// At the first `AuthPrompt`, drop the TCP connection without a `Close`.
    pub drop_at_prompt: bool,
}

/// How an `Open` with [`Prompts`] ended.
pub enum Opening {
    Opened(Box<Term>),
    /// The connection was dropped at this round's prompt.
    Dropped {
        round: u64,
    },
}

/// The `--prompts-out` lines, written as they happen.
pub struct Trace {
    file: Option<std::fs::File>,
    start: Instant,
}

impl Trace {
    pub fn new(path: Option<&std::path::Path>) -> Result<Self, OpenError> {
        let file = path
            .map(std::fs::File::create)
            .transpose()
            .map_err(|e| OpenError::Other(format!("--prompts-out: {e}")))?;
        Ok(Self {
            file,
            start: Instant::now(),
        })
    }

    pub fn line(&mut self, mut line: serde_json::Value) {
        if let Some(file) = &mut self.file {
            line["t_ms"] = serde_json::json!(self.start.elapsed().as_millis() as u64);
            let _ = crate::write_line(file, &line);
        }
    }
}

/// An attached session on a connection.
pub struct Term {
    client: Client,
    pub session_id: String,
    pub viewer_id: String,
    pub role: Role,
    /// The client's emulator: what a browser would show.
    model: Terminal,
    pub epoch: u64,
    /// The last diff applied (0 before the first).
    pub last_seq: u64,
    pub diffs: u64,
    /// `Diff.data` bytes received.
    pub bytes: u64,
    /// Every diff's data, concatenated, while recording.
    pub recording: Option<Vec<u8>>,
    /// `Error` codes the server sent while attached.
    pub errors: Vec<String>,
    /// `Modes`, `Notice` and `Clipboard` messages, in order.
    pub received: Vec<Received>,
    /// When the session was attached.
    pub attached_at: Instant,
    /// Every message but pings, as JSON with `t_ms` since [`Term::attached_at`], while recording:
    /// diffs as `{"type":"Diff","seq","epoch","full","gap","bytes"}` (plus `colors` and
    /// `echo_ack` when present), the others with their fields, and each numbered input sent as
    /// `{"type":"Sent","input_seq"}`.
    pub event_log: Option<Vec<serde_json::Value>>,
    /// The last `Diff.colors`: foreground, background and cursor.
    pub colors: Option<[u32; 3]>,
    /// The last `Diff.echo_ack`.
    pub echo_ack: Option<u64>,
    /// Every diff's `gap`, oldest first.
    pub gaps: Vec<[u64; 2]>,
    /// The `seq` the next key press, repeat or paste carries, once numbering is on.
    next_input_seq: Option<u64>,
}

impl Term {
    fn new(
        client: Client,
        session_id: String,
        viewer_id: String,
        role: Role,
        size: (u16, u16),
    ) -> Result<Self> {
        Ok(Self {
            client,
            session_id,
            viewer_id,
            role,
            model: Terminal::new(size.0, size.1, salsa_term::DEFAULT_SCROLLBACK)?,
            epoch: 0,
            last_seq: 0,
            diffs: 0,
            bytes: 0,
            recording: None,
            errors: Vec::new(),
            received: Vec::new(),
            attached_at: Instant::now(),
            event_log: None,
            colors: None,
            echo_ack: None,
            gaps: Vec::new(),
            next_input_seq: None,
        })
    }

    /// Launches `target`, connects with the ticket, and opens a session on it. Returns the
    /// session and how long it took from the launch request to `Opened`, as a user waits.
    pub async fn open(
        url: &str,
        insecure: bool,
        target: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Duration), OpenError> {
        let start = Instant::now();
        let client = attach(url, insecure, &Launch::Open(target.into())).await?;
        let term = Self::open_on(client, target, cols, rows).await?;
        Ok((term, start.elapsed()))
    }

    /// Launches `target` and opens a session on it, answering its keyboard-interactive prompts as
    /// `prompts` says. Returns how it ended, and how long it took from the launch request to
    /// `Opened` (or to the drop). An `Error{no_prompt}` doesn't end it.
    pub async fn open_answering(
        url: &str,
        insecure: bool,
        target: &str,
        (cols, rows): (u16, u16),
        prompts: &Prompts,
    ) -> Result<(Opening, Duration), OpenError> {
        let start = Instant::now();
        let mut client = attach(url, insecure, &Launch::Open(target.into())).await?;
        let open = Open {
            target: target.into(),
            cols: Some(cols),
            rows: Some(rows),
            ..Open::default()
        };
        let mut trace = Trace::new(prompts.trace.as_deref())?;
        client
            .send(&ControlMessage::Open(open))
            .await
            .map_err(other)?;
        let mut answers = prompts.answers.iter();
        loop {
            let message = match answer(&mut client).await {
                Err(OpenError::Refused(code)) => {
                    trace.line(serde_json::json!({"type": "Error", "code": code}));
                    if code == "no_prompt" {
                        continue;
                    }
                    return Err(OpenError::Refused(code));
                }
                message => message?,
            };
            match message {
                ControlMessage::AuthPrompt(AuthPrompt {
                    round,
                    prompts: texts,
                    echo,
                    name,
                    instruction,
                }) => {
                    trace.line(serde_json::json!({
                        "type": "AuthPrompt",
                        "round": round,
                        "name": name,
                        "instruction": instruction,
                        "prompts": texts,
                        "echo": echo,
                    }));
                    if prompts.drop_at_prompt {
                        client.drop_connection();
                        return Ok((Opening::Dropped { round }, start.elapsed()));
                    }
                    if let Some(answers) = answers.next() {
                        let answer = AuthAnswer {
                            round,
                            answers: answers.clone().into(),
                        };
                        client
                            .send(&ControlMessage::AuthAnswer(answer))
                            .await
                            .map_err(other)?;
                        trace.line(serde_json::json!({
                            "type": "AuthAnswer", "round": round, "answers": answers.len(),
                        }));
                    }
                }
                ControlMessage::Opened {
                    session_id,
                    viewer_id,
                    ..
                } => {
                    let opened = start.elapsed();
                    trace.line(serde_json::json!({"type": "Opened"}));
                    let term = Self::new(
                        client,
                        session_id,
                        viewer_id,
                        Role::Controller,
                        (cols, rows),
                    )
                    .map_err(other)?;
                    return Ok((Opening::Opened(Box::new(term)), opened));
                }
                m => {
                    return Err(OpenError::Other(format!(
                        "unexpected {} before Opened",
                        m.name()
                    )));
                }
            }
        }
    }

    /// Opens a session on a connection whose ticket is for `target`.
    pub async fn open_on(
        client: Client,
        target: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Self, OpenError> {
        let open = Open {
            target: target.into(),
            cols: Some(cols),
            rows: Some(rows),
            ..Open::default()
        };
        Self::open_with(client, open).await
    }

    /// Sends `open` (which may carry an appearance) on a connection that has completed its
    /// handshake.
    pub async fn open_with(mut client: Client, open: Open) -> Result<Self, OpenError> {
        // A terminal's `Open` carries its size; the server refuses one without.
        let size = (open.cols.unwrap_or(0), open.rows.unwrap_or(0));
        client
            .send(&ControlMessage::Open(open))
            .await
            .map_err(other)?;
        Self::opened(client, size).await
    }

    /// Waits for `Opened` on a connection that sent `Open` for a terminal of `size`.
    pub async fn opened(mut client: Client, (cols, rows): (u16, u16)) -> Result<Self, OpenError> {
        match answer(&mut client).await? {
            ControlMessage::Opened {
                session_id,
                viewer_id,
                ..
            } => {
                let term = Self::new(
                    client,
                    session_id,
                    viewer_id,
                    Role::Controller,
                    (cols, rows),
                )
                .map_err(other)?;
                Ok(term)
            }
            m => Err(OpenError::Other(format!("unexpected {m:?} before Opened"))),
        }
    }

    /// Launches a join of `session_id`, connects with the ticket, and joins as a viewer.
    pub async fn join(url: &str, insecure: bool, session_id: &str) -> Result<Self, OpenError> {
        let client = attach(url, insecure, &Launch::Join(session_id.into())).await?;
        Self::join_on(client, session_id).await
    }

    /// Joins on a connection whose ticket is for joining `session_id`.
    pub async fn join_on(mut client: Client, session_id: &str) -> Result<Self, OpenError> {
        let join = ControlMessage::Join {
            session_id: session_id.into(),
            egress: None,
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        };
        client.send(&join).await.map_err(other)?;
        match answer(&mut client).await? {
            ControlMessage::Joined {
                session_id,
                viewer_id,
                role,
                ..
            } => Self::new(client, session_id, viewer_id, role, (80, 24)).map_err(other),
            m => Err(OpenError::Other(format!("unexpected {m:?} before Joined"))),
        }
    }

    /// Launches a resume of viewer slot `viewer_id` of `session_id`, connects with the ticket
    /// (by the process's key, which must be the slot's), and resumes, as [`Term::resume_on`].
    pub async fn resume(
        url: &str,
        insecure: bool,
        session_id: &str,
        viewer_id: &str,
        last_seq: u64,
        model: Option<Terminal>,
    ) -> Result<Self, OpenError> {
        let what = Launch::Resume {
            session: session_id.into(),
            viewer: viewer_id.into(),
        };
        let client = attach(url, insecure, &what).await?;
        Self::resume_on(client, session_id, viewer_id, last_seq, model).await
    }

    /// Resumes viewer slot `viewer_id` of `session_id` on a connection whose ticket is for it,
    /// from `last_seq`. The model starts empty unless `model` carries one over (as a browser's
    /// emulator would).
    pub async fn resume_on(
        mut client: Client,
        session_id: &str,
        viewer_id: &str,
        last_seq: u64,
        model: Option<Terminal>,
    ) -> Result<Self, OpenError> {
        let resume = ControlMessage::Resume {
            session_id: session_id.into(),
            viewer_id: viewer_id.into(),
            last_seq,
            egress: None,
            display_seq: None,
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        };
        client.send(&resume).await.map_err(other)?;
        match answer(&mut client).await? {
            ControlMessage::Resumed {
                session_id, role, ..
            } => {
                let mut term = Self::new(client, session_id, viewer_id.into(), role, (80, 24))
                    .map_err(other)?;
                if let Some(model) = model {
                    term.model = model;
                    term.epoch = u64::MAX;
                }
                term.last_seq = last_seq;
                Ok(term)
            }
            m => Err(OpenError::Other(format!("unexpected {m:?} before Resumed"))),
        }
    }

    /// Drops the connection, keeping the model, for [`Term::resume_on`].
    pub fn drop_connection(self) -> (Terminal, u64) {
        let Term {
            client,
            model,
            last_seq,
            ..
        } = self;
        client.drop_connection();
        (model, last_seq)
    }

    /// Appends an event to the log, if recording.
    pub fn log(&mut self, mut event: serde_json::Value) {
        if let Some(log) = &mut self.event_log {
            event["t_ms"] = serde_json::json!(crate::probe::ms(self.attached_at.elapsed()));
            log.push(event);
        }
    }

    /// The next diff (applied) or the end of the session.
    pub async fn next(&mut self) -> Result<TermEvent> {
        loop {
            if let Some(event) = self.next_event().await? {
                return Ok(event);
            }
        }
    }

    /// The next diff (applied), the end of the session, or `None` after any other message
    /// (recorded in [`Term::received`] or [`Term::errors`]).
    pub async fn next_event(&mut self) -> Result<Option<TermEvent>> {
        Ok(match self.client.recv().await? {
            Event::Terminal(TerminalMessage::Diff(diff)) => {
                self.apply(&diff).await?;
                let mut event = serde_json::json!({
                    "type": "Diff",
                    "seq": diff.seq,
                    "epoch": diff.epoch,
                    "full": diff.full,
                    "gap": diff.gap,
                    "bytes": diff.data.len(),
                });
                if let Some(colors) = diff.colors {
                    event["colors"] = serde_json::json!(colors);
                }
                if let Some(ack) = diff.echo_ack {
                    event["echo_ack"] = serde_json::json!(ack);
                }
                self.log(event);
                Some(TermEvent::Diff(diff))
            }
            Event::Terminal(TerminalMessage::Modes(m)) => {
                self.log(serde_json::json!({
                    "type": "Modes",
                    "mouse": m.mouse,
                    "focus": m.focus,
                    "alt_scroll": m.alt_scroll,
                    "releases": m.releases,
                }));
                self.received.push(Received::Modes(m));
                None
            }
            Event::Terminal(TerminalMessage::Notice(n)) => {
                self.log(serde_json::json!({
                    "type": "Notice",
                    "kind": n.kind,
                    "action": n.action.as_str(),
                    "count": n.count,
                    "detail": n.detail,
                }));
                self.received.push(Received::Notice(n));
                None
            }
            Event::Terminal(TerminalMessage::Clipboard { text }) => {
                self.log(serde_json::json!({"type": "Clipboard", "text": text}));
                self.received.push(Received::Clipboard(text));
                None
            }
            Event::Message(ControlMessage::Closed(closed)) => {
                self.log(serde_json::json!({"type": "Closed", "reason": closed.reason.as_str()}));
                Some(TermEvent::Closed(closed))
            }
            Event::Message(ControlMessage::Ping { nonce }) => {
                self.client.send(&ControlMessage::Pong { nonce }).await?;
                None
            }
            Event::Message(ControlMessage::Pong { .. }) => None,
            // A watcher's role follows an agent session's lease.
            Event::Message(ControlMessage::Lease { state, role, .. }) => {
                self.log(serde_json::json!({"type": "Lease", "state": state.as_str(), "role": role.as_str()}));
                self.role = role;
                None
            }
            // The participant list, logged and otherwise not followed.
            Event::Message(ControlMessage::Watchers(w)) => {
                self.log(serde_json::json!({"type": "Watchers", "count": w.count}));
                None
            }
            // What moves of the session's files, not followed.
            Event::Message(ControlMessage::Files(_)) => None,
            Event::Message(ControlMessage::Error { code, message }) => {
                self.log(serde_json::json!({"type": "Error", "code": code, "message": message}));
                self.errors.push(code);
                None
            }
            Event::Closed(code, reason) => {
                bail!("the server closed the connection ({code:?}, {reason:?})");
            }
            other => bail!("unexpected {other:?}"),
        })
    }

    async fn apply(&mut self, diff: &Diff) -> Result<()> {
        let (cols, rows) = (diff.cols as u16, diff.rows as u16);
        if diff.epoch != self.epoch || (cols, rows) != (self.model.cols(), self.model.rows()) {
            // A new geometry epoch: resize, then the full diff repaints.
            self.model.resize(cols, rows)?;
            self.epoch = diff.epoch;
        }
        self.model.feed(&diff.data)?;
        self.model.take_responses();
        self.colors = diff.colors.or(self.colors);
        self.echo_ack = diff.echo_ack.or(self.echo_ack);
        self.gaps.extend(diff.gap);
        self.last_seq = diff.seq;
        self.diffs += 1;
        self.bytes += diff.data.len() as u64;
        if let Some(r) = &mut self.recording {
            r.extend_from_slice(&diff.data);
        }
        self.ack(diff.seq).await
    }

    /// The client's history lines, oldest first, then its screen's rows: each right-trimmed.
    pub fn scrollback(&mut self) -> Vec<String> {
        let mut lines: Vec<String> = {
            let history_line = self.model.history_lines();
            (1..=self.model.history_len())
                .rev()
                .map(|n| {
                    history_line(n).map_or_else(String::new, |cells| salsa_term::row_text(&cells))
                })
                .collect()
        };
        lines.extend(self.screen().lines());
        lines
    }

    /// The client's screen.
    pub fn screen(&mut self) -> Screen {
        self.model
            .snapshot()
            .unwrap_or_else(|_| Screen::empty(1, 1))
    }

    /// Whether the cursor's row reads `text`, ignoring blanks around it (a program in raw mode
    /// may leave the cursor mid-row before the shell prints its prompt).
    pub fn cursor_row_is(&mut self, text: &str) -> bool {
        let screen = self.screen();
        salsa_term::row_text(screen.row(screen.cursor.y)).trim_start() == text.trim()
    }

    /// Whether the shell is at a fresh prompt: the cursor's row is just the test shell's prompt.
    pub fn at_prompt(&mut self) -> bool {
        self.cursor_row_is(crate::testenv::PROMPT)
    }

    /// The screen's text: right-trimmed lines, joined with `\n`.
    pub fn text(&mut self) -> String {
        self.screen().lines().join("\n")
    }

    /// Applies diffs until `done` holds (checked first), for at most `limit`.
    pub async fn wait_for(
        &mut self,
        limit: Duration,
        mut done: impl FnMut(&mut Self) -> bool,
    ) -> Result<()> {
        let result = tokio::time::timeout(limit, async {
            loop {
                if done(self) {
                    return anyhow::Ok(());
                }
                if let Some(TermEvent::Closed(closed)) = self.next_event().await? {
                    bail!("the session closed: {closed:?}");
                }
            }
        })
        .await;
        match result {
            Ok(r) => r,
            Err(_) => bail!(
                "timed out after {limit:?}; the screen shows:\n{}",
                self.text()
            ),
        }
    }

    /// Applies diffs until the screen's text contains `needle`.
    pub async fn wait_text(&mut self, needle: &str, limit: Duration) -> Result<()> {
        self.wait_for(limit, |t| t.text().contains(needle))
            .await
            .map_err(|e| anyhow::anyhow!("waiting for {needle:?}: {e:#}"))
    }

    /// Applies diffs until none arrives for `quiet` (at most `limit` in all).
    pub async fn settle(&mut self, quiet: Duration, limit: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            match tokio::time::timeout(quiet, self.next()).await {
                Err(_) => return Ok(()),
                Ok(Ok(TermEvent::Diff(_))) => {}
                Ok(Ok(TermEvent::Closed(closed))) => bail!("the session closed: {closed:?}"),
                Ok(Err(e)) => return Err(e),
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("diffs kept coming for {limit:?}");
            }
        }
    }

    /// Keeps applying diffs (and answering pings) for `duration`. The session closing meanwhile
    /// is an error.
    pub async fn pump(&mut self, duration: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + duration;
        loop {
            match tokio::time::timeout_at(deadline, self.next()).await {
                Err(_) => return Ok(()),
                Ok(Ok(TermEvent::Diff(_))) => {}
                Ok(Ok(TermEvent::Closed(closed))) => bail!("the session closed: {closed:?}"),
                Ok(Err(e)) => return Err(e),
            }
        }
    }

    /// Reads until the session closes, and returns the `Closed`.
    pub async fn wait_closed(&mut self, limit: Duration) -> Result<Closed> {
        tokio::time::timeout(limit, async {
            loop {
                if let TermEvent::Closed(closed) = self.next().await? {
                    return anyhow::Ok(closed);
                }
            }
        })
        .await
        .map_err(|_| anyhow::anyhow!("no Closed within {limit:?}"))?
    }

    /// From now on, every key press, repeat and paste carries `seq`, counting from 1 (or on from
    /// where numbering already got to).
    pub fn number_input(&mut self) {
        self.next_input_seq.get_or_insert(1);
    }

    /// The next input's `seq`, if numbering is on; logs the send.
    fn input_seq(&mut self) -> Option<u64> {
        let seq = self.next_input_seq?;
        self.next_input_seq = Some(seq + 1);
        self.log(serde_json::json!({"type": "Sent", "input_seq": seq}));
        Some(seq)
    }

    /// Sends one key event.
    pub async fn key(&mut self, event: &KeyEvent) -> Result<()> {
        let action = match event.action {
            salsa_term::KeyAction::Press => KeyAction::Press,
            salsa_term::KeyAction::Repeat => KeyAction::Repeat,
            salsa_term::KeyAction::Release => KeyAction::Release,
        };
        let seq = match action {
            KeyAction::Release => None,
            KeyAction::Press | KeyAction::Repeat => self.input_seq(),
        };
        self.client
            .send_terminal(&TerminalMessage::Key(Key {
                key: event.key.clone(),
                code: event.code.clone(),
                mods: event.mods.into(),
                text: event.text.clone(),
                action,
                seq,
            }))
            .await
    }

    /// Types `text` as key presses on a US keyboard (`\r` or `\n` is Enter).
    pub async fn type_text(&mut self, text: &str) -> Result<()> {
        for c in text.chars() {
            self.key(&KeyEvent::for_char(c)).await?;
        }
        Ok(())
    }

    /// Types `data` (UTF-8) as key presses.
    pub async fn input(&mut self, data: &[u8]) -> Result<()> {
        self.type_text(&String::from_utf8_lossy(data)).await
    }

    /// Ctrl + `letter`.
    pub async fn ctrl(&mut self, letter: char) -> Result<()> {
        let code = format!("Key{}", letter.to_ascii_uppercase());
        self.key(&KeyEvent::press(&letter.to_string(), &code, KeyEvent::CTRL))
            .await
    }

    /// Sends one mouse event.
    pub async fn mouse(&mut self, mouse: Mouse) -> Result<()> {
        self.client
            .send_terminal(&TerminalMessage::Mouse(mouse))
            .await
    }

    /// Sends `Focus`.
    pub async fn focus(&mut self, focused: bool) -> Result<()> {
        self.client
            .send_terminal(&TerminalMessage::Focus { focused })
            .await
    }

    /// Sends `Appearance`.
    pub async fn appearance(&mut self, appearance: Appearance) -> Result<()> {
        self.client
            .send_terminal(&TerminalMessage::Appearance(appearance))
            .await
    }

    /// The `Modes` last received, or the defaults.
    pub fn modes(&self) -> Modes {
        self.received
            .iter()
            .rev()
            .find_map(|r| match r {
                Received::Modes(m) => Some(*m),
                _ => None,
            })
            .unwrap_or_default()
    }

    pub async fn paste(&mut self, text: &str) -> Result<()> {
        let seq = self.input_seq();
        self.client
            .send_terminal(&TerminalMessage::Paste {
                text: text.into(),
                seq,
            })
            .await
    }

    pub async fn ack(&mut self, seq: u64) -> Result<()> {
        self.client
            .send_terminal(&TerminalMessage::Ack { seq })
            .await
    }

    pub async fn resize(&mut self, cols: u64, rows: u64) -> Result<()> {
        self.client
            .send_terminal(&TerminalMessage::Resize { cols, rows })
            .await
    }

    /// Sends `Close`.
    pub async fn close(&mut self) -> Result<()> {
        self.client.send(&ControlMessage::Close).await
    }

    /// The connection, for messages this type doesn't cover.
    pub fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    pub fn into_client(self) -> Client {
        self.client
    }
}

async fn attach(url: &str, insecure: bool, what: &Launch) -> Result<Client, OpenError> {
    Client::attach(url, insecure, what).await.map_err(other)
}

/// A refusal at the launch or the handshake keeps its code; anything else is `Other`.
pub fn other(e: anyhow::Error) -> OpenError {
    match e.downcast_ref::<Refused>() {
        Some(Refused(code)) => OpenError::Refused(code.clone()),
        None => OpenError::Other(format!("{e:#}")),
    }
}

/// The server's answer to `Open`, `Join` or `Resume`: the next control message other than a
/// ping, or the `Error` it refused with.
async fn answer(client: &mut Client) -> Result<ControlMessage, OpenError> {
    loop {
        match client.recv().await.map_err(other)? {
            Event::Message(ControlMessage::Error { code, .. }) => {
                return Err(OpenError::Refused(code));
            }
            Event::Message(ControlMessage::Ping { nonce }) => {
                client
                    .send(&ControlMessage::Pong { nonce })
                    .await
                    .map_err(other)?;
            }
            Event::Message(ControlMessage::Pong { .. } | ControlMessage::Watchers(_)) => {}
            Event::Message(m) => return Ok(m),
            Event::Closed(code, reason) => {
                return Err(OpenError::Other(format!(
                    "the server closed the connection ({code:?}, {reason:?})"
                )));
            }
            other_event => {
                return Err(OpenError::Other(format!("unexpected {other_event:?}")));
            }
        }
    }
}
