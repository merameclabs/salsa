//! `salsa-dev probe watch`: a watcher of an agent's session, as the page is one. It
//! launches `{"join": ID}`, joins, and runs a script of JSON lines, one step per line, while it
//! takes every message the server sends.
//!
//! | Step | Does |
//! |---|---|
//! | `{"wait_lease": {"state", "role"}, "timeout_ms"?}` | until the newest `Lease` is that |
//! | `{"lease": "pause" \| "take_over" \| "hand_back"}` | POSTs the API's `agent_session_lease` (`/api/v1/me/agent-sessions/HANDLE/lease`, HANDLE: ID up to its `/`) on the URL's origin, with the headers; `take_over` names this connection's viewer id. Fails unless 200 |
//! | `{"pointer": {"x", "y", "buttons"}}` | one desktop pointer event |
//! | `{"keysym": {"keysym", "down"}}` | one desktop key event |
//! | `{"type": "TEXT"}` | a terminal: US key presses; a desktop: each character's keysym, down then up |
//! | `{"wait": "TEXT", "timeout_ms"?}` | a terminal: until the screen contains TEXT |
//! | `{"echo_keys": N, "timeout_ms"?}` | a terminal: N keys `a`…`z` in turn, one at a time, each until the cursor's row shows it |
//! | `{"wait_video": N, "timeout_ms"?}` | until N `VideoFrame`s have arrived since `Join` |
//! | `{"wait_cursor": {"x", "y"}, "timeout_ms"?}` | until that `CursorPosition` has arrived |
//! | `{"wait_file": PATH, "timeout_ms"?}` | until PATH exists (default 60 s) |
//! | `{"sleep_ms": N}` | sleeps, still taking messages |
//! | `{"stall_ms": N}` | reads nothing for N ms (the server's queue to it grows) |
//! | `{"wait_still": N, "timeout_ms"?}` | until N `Still`s have arrived since `Join` |
//! | `{"wait_key": N, "timeout_ms"?}` | until N key `VideoFrame`s have arrived since `Join` |
//! | `{"wait_watchers": N, "timeout_ms"?}` | until the newest `Watchers` has `count` N |
//! | `{"resize": [COLS, ROWS]}` | one terminal `Resize` |
//! | `{"close": true}` · `{"wait_closed": true, "timeout_ms"?}` · `{"drop": true}` | sends `Close`; waits for `Closed`; or drops the connection. Each ends the script |
//!
//! Each `timeout_ms` defaults to 10 s. The probe writes `DIR/session.json` (`{"session_id",
//! "viewer_id", "role", "channel"}`) once joined, and `DIR/events.jsonl` as messages come, one
//! JSON object a line with `t_ms` since `Join` was sent: control messages but pings, cursor,
//! video and display messages (an agent's `Act` with each of its fields, null where absent), terminal diffs, `{"type": "Step", "step", "ms"}` as each step
//! ends, `{"type": "Echo", "ms"}` per key of `echo_keys`, and `{"type": "LeaseAnswer", "status",
//! "body", "ms"}` per `lease` step. At the end a terminal's screen goes to `DIR/screen.json`.
//!
//! Every event also has `at_ms`, milliseconds since the Unix epoch, so that checks can
//! compare probes. A `VideoConfig` logs its sizes; a `VideoFrame` its `frame`, `key`, `refine`,
//! `bytes` and `droppable` (every VCL NAL unit with `nal_ref_idc` 0, by the probe's own reading);
//! `ref_idc` (its VCL NAL units' highest `nal_ref_idc`: on OpenH264's L1T3 watch rung 3 for the
//! base layer, 1 for the middle one, 0 for the top one);
//! and `after` (the frame a frame stream's droppable one follows, README §3a; null on channel
//! 17's own stream: the client drops one that doesn't come right after it);
//! a `Still` its `source`, sizes, `surface`, `reason`, `bytes` and `jpeg` (its data starts `FF D8`
//! and ends `FF D9`); a `Watchers` its members. With `--decode` each `VideoFrame` is decoded with
//! salsa frame's decoder from each `VideoConfig`, and `DIR/video.json` (`{"configs", "frames",
//! "decoded", "decode_errors", "picture"}`) and the newest still, `DIR/still.jpg`, are written at
//! the end. With `--link-kbps N` it reads video and
//! stills no faster than a link of N kbit/s carries them, as `probe desktop`'s does: with a small
//! `--rcvbuf`, the server's queue to it is a slow link's. With `--video-received`
//! it answers each `VideoFrame` with its
//! `VideoReceived{frame, at_us}` as it arrives (after the link carried it), on the probe's own
//! clock, as a page does: the server measures its link by them.
//!
//! With `--live`, instead of a launch it calls the app-only MCP tool `live_view_ticket`
//! as the agent of `--agent-file` (DPoP, declaring MCP Apps) with a key of its own, writes the
//! result without its ticket to `DIR/ticket.json`, and connects to its `url` (or `--live-url`)
//! with `client_mode` `lite`. A `Lease` event has `request` and `reason` when the message does.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use salsa_proto::control::{ControlMessage, Egress};
use salsa_proto::cursor::CursorMessage;
use salsa_proto::input::{InputMessage, Pointer};
use salsa_proto::terminal::{Key, KeyAction, TerminalMessage};
use salsa_proto::video::VideoMessage;
use salsa_term::{KeyEvent, Terminal};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::client::{Client, Event, process_headers};
use crate::ticket::{Launch, Refused};

/// A step's wait, by default.
const WAIT: Duration = Duration::from_secs(10);
/// `wait_file`'s, by default.
const FILE_WAIT: Duration = Duration::from_secs(60);
/// How long the end waits for `Closed` after `Close`.
const CLOSE_WAIT: Duration = Duration::from_secs(10);
/// How often a wait looks again when no message comes.
const TICK: Duration = Duration::from_millis(20);

/// What the probe runs.
#[derive(Debug, Clone)]
pub struct Options {
    pub url: String,
    pub insecure: bool,
    pub join: String,
    pub egress: Option<Egress>,
    pub expect_error: Option<String>,
    pub script: PathBuf,
    pub out: PathBuf,
    /// Decode the video, and write `video.json` and `still.jpg`.
    pub decode: bool,
    /// A live view instead of a launch.
    pub live: Option<Live>,
    /// `--link-kbps`: video and stills are read no faster than this.
    pub link_kbps: Option<u64>,
    /// `--video-received`: a `VideoReceived` for each `VideoFrame` as it arrives.
    pub video_received: bool,
}

/// `--live`: where the view ticket comes from, and where it goes.
#[derive(Debug, Clone)]
pub struct Live {
    pub agent_file: PathBuf,
    pub run_id: Option<String>,
    /// `--live-url`: connect here instead of the result's `url`.
    pub url: Option<String>,
}

/// The MCP request declaring MCP Apps that calls `live_view_ticket` for `handle`, `jwk`.
fn live_view_call(handle: &str, jwk: Value, run_id: Option<&str>) -> Value {
    let mut arguments = json!({"handle": handle, "jwk": jwk});
    if let Some(run_id) = run_id {
        arguments["run_id"] = json!(run_id);
    }
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
    "name": "live_view_ticket", "arguments": arguments,
    "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {"extensions": {
            "io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}},
        "io.modelcontextprotocol/clientInfo": {"name": "salsa-dev", "version": env!("CARGO_PKG_VERSION")},
    }}})
}

/// `live_view_ticket` as the agent, then a `lite` connection with the ticket at its `url`: the
/// client, welcomed; a refusal's `Error` code is a [`Refused`].
async fn live_view(opts: &Options, live: &Live) -> Result<Client> {
    let agent = crate::agent::AgentFile::read(&live.agent_file)?;
    let mcp = format!("{}/mcp", agent.url.trim_end_matches('/'));
    let key = crate::ticket::PopKey::generate();
    let body = live_view_call(&opts.join, key.jwk(), live.run_id.as_deref()).to_string();
    let auth = crate::agent::headers(
        &live.agent_file,
        &crate::agent::HeaderOptions {
            insecure: opts.insecure,
            ..crate::agent::HeaderOptions::new("POST", &mcp)
        },
    )
    .await?;
    let mut headers: Vec<(&str, &str)> =
        auth.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    headers.extend([
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
        ("MCP-Protocol-Version", "2026-07-28"),
        ("Mcp-Method", "tools/call"),
        ("Mcp-Name", "live_view_ticket"),
        // A handle is ASCII: the header carries it as it is.
        ("Mcp-Param-Handle", opts.join.as_str()),
    ]);
    let mut conn = crate::agent::Conn::open(&mcp, agent.ca_file.as_deref(), opts.insecure).await?;
    let path = crate::agent::path_of(&mcp, "/mcp");
    let response = conn
        .request("POST", path, &headers, Some(body.as_bytes()))
        .await?;
    let answer: Value = serde_json::from_slice(&response.body).with_context(|| {
        format!(
            "live_view_ticket answered {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )
    })?;
    let result = &answer["result"];
    if result["isError"] != json!(false) {
        bail!("live_view_ticket failed: {answer}");
    }
    let mut sc = result["structuredContent"].clone();
    let ticket = sc
        .as_object_mut()
        .and_then(|o| o.shift_remove("ticket"))
        .and_then(|t| t.as_str().map(str::to_owned))
        .context("live_view_ticket gave no ticket: an ssh session has no live view")?;
    write_json(&opts.out.join("ticket.json"), &sc)?;
    let url = match &live.url {
        Some(url) => url.clone(),
        None => sc["url"].as_str().context("no url")?.to_owned(),
    };
    let edge = sc["edge"].as_str().context("no edge")?;
    let mut client = Client::connect_with(&url, opts.insecure, &process_headers()).await?;
    client
        .handshake_as(
            salsa_proto::SUPPORTED_VERSIONS,
            &ticket,
            edge,
            &key,
            salsa_proto::control::ClientMode::Lite,
        )
        .await?;
    Ok(client)
}

/// One step.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    WaitLease(String, String, Duration),
    /// The op, through the API's `agent_session_lease`.
    Lease(String),
    Pointer(u16, u16, u8),
    Keysym(u32, bool),
    Type(String),
    Wait(String, Duration),
    EchoKeys(u32, Duration),
    WaitVideo(u64, Duration),
    WaitCursor(u16, u16, Duration),
    WaitFile(PathBuf, Duration),
    Sleep(Duration),
    Stall(Duration),
    WaitStill(u64, Duration),
    WaitKey(u64, Duration),
    WaitWatchers(u64, Duration),
    Resize(u64, u64),
    Close,
    WaitClosed(Duration),
    Drop,
}

/// Parses one line of a script.
fn parse_step(line: &str) -> Result<Step> {
    let v: Value =
        serde_json::from_str(line).with_context(|| format!("a step isn't JSON: {line}"))?;
    let o = v
        .as_object()
        .with_context(|| format!("a step isn't an object: {line}"))?;
    let timeout = |default: Duration| -> Result<Duration> {
        match o.get("timeout_ms") {
            None => Ok(default),
            Some(t) => t
                .as_u64()
                .map(Duration::from_millis)
                .with_context(|| format!("timeout_ms isn't a number: {line}")),
        }
    };
    let num = |v: &Value, name: &str| -> Result<u64> {
        v.get(name)
            .and_then(Value::as_u64)
            .with_context(|| format!("{name} isn't a number: {line}"))
    };
    let text = |v: &Value| -> Result<String> {
        v.as_str()
            .map(str::to_owned)
            .with_context(|| format!("not a string: {line}"))
    };
    Ok(if let Some(w) = o.get("wait_lease") {
        Step::WaitLease(text(&w["state"])?, text(&w["role"])?, timeout(WAIT)?)
    } else if let Some(op) = o.get("lease") {
        let op = text(op)?;
        if !matches!(op.as_str(), "pause" | "take_over" | "hand_back") {
            bail!("lease is pause, take_over or hand_back: {line}");
        }
        Step::Lease(op)
    } else if let Some(p) = o.get("pointer") {
        Step::Pointer(
            num(p, "x")? as u16,
            num(p, "y")? as u16,
            num(p, "buttons")? as u8,
        )
    } else if let Some(k) = o.get("keysym") {
        let down = k["down"]
            .as_bool()
            .with_context(|| format!("down isn't a bool: {line}"))?;
        Step::Keysym(num(k, "keysym")? as u32, down)
    } else if let Some(t) = o.get("type") {
        Step::Type(text(t)?)
    } else if let Some(t) = o.get("wait") {
        Step::Wait(text(t)?, timeout(WAIT)?)
    } else if let Some(n) = o.get("echo_keys") {
        Step::EchoKeys(
            n.as_u64().with_context(|| format!("echo_keys: {line}"))? as u32,
            timeout(WAIT)?,
        )
    } else if let Some(n) = o.get("wait_video") {
        Step::WaitVideo(
            n.as_u64().with_context(|| format!("wait_video: {line}"))?,
            timeout(WAIT)?,
        )
    } else if let Some(c) = o.get("wait_cursor") {
        Step::WaitCursor(num(c, "x")? as u16, num(c, "y")? as u16, timeout(WAIT)?)
    } else if let Some(f) = o.get("wait_file") {
        Step::WaitFile(PathBuf::from(text(f)?), timeout(FILE_WAIT)?)
    } else if let Some(n) = o.get("sleep_ms") {
        Step::Sleep(Duration::from_millis(
            n.as_u64().with_context(|| format!("sleep_ms: {line}"))?,
        ))
    } else if let Some(n) = o.get("stall_ms") {
        Step::Stall(Duration::from_millis(
            n.as_u64().with_context(|| format!("stall_ms: {line}"))?,
        ))
    } else if let Some(n) = o.get("wait_still") {
        Step::WaitStill(
            n.as_u64().with_context(|| format!("wait_still: {line}"))?,
            timeout(WAIT)?,
        )
    } else if let Some(n) = o.get("wait_key") {
        Step::WaitKey(
            n.as_u64().with_context(|| format!("wait_key: {line}"))?,
            timeout(WAIT)?,
        )
    } else if let Some(n) = o.get("wait_watchers") {
        Step::WaitWatchers(
            n.as_u64()
                .with_context(|| format!("wait_watchers: {line}"))?,
            timeout(WAIT)?,
        )
    } else if let Some(r) = o.get("resize") {
        let r = r.as_array().filter(|r| r.len() == 2);
        let r = r.with_context(|| format!("resize is [COLS, ROWS]: {line}"))?;
        let n = |v: &Value| v.as_u64().with_context(|| format!("resize: {line}"));
        Step::Resize(n(&r[0])?, n(&r[1])?)
    } else if o.contains_key("close") {
        Step::Close
    } else if o.contains_key("wait_closed") {
        Step::WaitClosed(timeout(WAIT)?)
    } else if o.contains_key("drop") {
        Step::Drop
    } else {
        bail!("an unknown step: {line}");
    })
}

/// The watcher: its connection, and what it has seen.
struct Watcher {
    client: Client,
    started: Instant,
    events: std::fs::File,
    viewer_id: String,
    desktop: bool,
    /// The newest `Lease`: its state and role.
    lease: Option<(String, String)>,
    videos: u64,
    positions: Vec<(u16, u16)>,
    closed: Option<String>,
    /// A terminal's screen, as a browser shows it.
    model: Option<Terminal>,
    epoch: u64,
    /// `Still`s and key `VideoFrame`s since `Join`, and the newest `Watchers`' count.
    stills: u64,
    keys: u64,
    watchers: Option<u64>,
    /// With `--decode`: the decoder of the current stream, and what it did.
    video: Option<Decoded>,
    /// The newest still's JPEG.
    newest_still: Option<Vec<u8>>,
    /// `--link-kbps`: the link's rate, and when it is next free.
    link_kbps: Option<u64>,
    link_free: Option<Instant>,
    /// `--video-received`: whether to send them.
    video_received: bool,
    /// The current stream is AV1, and its temporal layers.
    av1: bool,
    layers: u8,
}

/// The decoder of a stream: libaom's for AV1, and OpenH264 for H.264 in a build with it (the
/// cargo feature `h264`; without it an H.264 stream's frames all count as decode errors).
enum Decoder {
    Av1(salsa_aom::Decoder),
    H264(salsa_frame::h264::Stream),
}

impl Decoder {
    fn new(codec: &str, picture: (u32, u32)) -> Option<Self> {
        if codec.starts_with("av01") {
            salsa_aom::Decoder::new().ok().map(Self::Av1)
        } else {
            salsa_frame::h264::Stream::new(picture).ok().map(Self::H264)
        }
    }

    /// The size of the picture an access unit decodes to.
    fn decode(&mut self, data: &[u8]) -> Result<(u32, u32), String> {
        match self {
            Self::Av1(d) => d.decode(data).map(|p| (p.width as u32, p.height as u32)),
            Self::H264(s) => s.decode(data).map(|_| ()).map(|()| s.picture),
        }
    }
}

/// `--decode`'s video, decoded on a thread of its own, as a page's decoder runs off the thread
/// that receives: a decoder slower than the stream then delays no arrival, which `--link-kbps`
/// times and `--video-received` reports.
struct Decoded {
    jobs: Option<std::sync::mpsc::Sender<Job>>,
    thread: Option<std::thread::JoinHandle<Tally>>,
}

/// What the decoding thread is given, in the stream's order.
enum Job {
    /// A `VideoConfig`: a new stream of its codec and picture.
    Config(String, (u32, u32)),
    /// A `VideoFrame`'s access unit.
    Frame(Vec<u8>),
}

/// What `--decode` did.
#[derive(Default)]
struct Tally {
    configs: u64,
    decoded: u64,
    errors: u64,
    picture: Option<(u32, u32)>,
}

impl Decoded {
    fn start() -> Self {
        let (jobs, todo) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut tally = Tally::default();
            // The decoder is made here: neither library's is sent between threads.
            let mut stream = None;
            for job in todo {
                match job {
                    Job::Config(codec, picture) => {
                        tally.configs += 1;
                        stream = Decoder::new(&codec, picture);
                    }
                    Job::Frame(data) => match stream.as_mut().map(|s| s.decode(&data)) {
                        Some(Ok(picture)) => {
                            tally.decoded += 1;
                            tally.picture = Some(picture);
                        }
                        _ => tally.errors += 1,
                    },
                }
            }
            tally
        });
        Self {
            jobs: Some(jobs),
            thread: Some(thread),
        }
    }

    fn give(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    /// Everything given is decoded: the tally.
    fn finish(&mut self) -> Tally {
        self.jobs = None;
        (self.thread.take())
            .and_then(|t| t.join().ok())
            .unwrap_or_default()
    }
}

impl Watcher {
    fn ms(&self) -> f64 {
        crate::desktop::ms(self.started.elapsed())
    }

    fn log(&mut self, mut event: Value) {
        event["t_ms"] = json!(self.ms());
        event["at_ms"] = json!(crate::authsshd::now_ms());
        let _ = crate::write_line(&mut self.events, event);
        let _ = self.events.flush();
    }

    /// `--link-kbps`: waits until the link would have carried `len` more bytes, from when they
    /// were there to read or when it was next free, whichever is later.
    async fn carry(&mut self, len: usize) {
        let Some(kbps) = self.link_kbps else {
            return;
        };
        let start = self
            .link_free
            .map_or(Instant::now(), |f| f.max(Instant::now()));
        let free = start + Duration::from_micros(len as u64 * 8 * 1000 / kbps);
        self.link_free = Some(free);
        tokio::time::sleep_until(free).await;
    }

    /// Takes the next message, within `deadline`: false if none came.
    async fn take(&mut self, deadline: Instant) -> Result<bool> {
        let event = match tokio::time::timeout_at(deadline, self.client.recv()).await {
            Err(_) => return Ok(false),
            Ok(event) => event?,
        };
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                self.client.send(&ControlMessage::Pong { nonce }).await?;
            }
            Event::Message(ControlMessage::Pong { .. }) => {}
            Event::Message(ControlMessage::Lease {
                state,
                role,
                request,
                reason,
            }) => {
                self.lease = Some((state.as_str().into(), role.as_str().into()));
                let mut event =
                    json!({"type": "Lease", "state": state.as_str(), "role": role.as_str()});
                // The agent's open request, when the message has one.
                if let Some(request) = request {
                    event["request"] = json!(request.as_str());
                }
                if let Some(reason) = reason {
                    event["reason"] = json!(reason);
                }
                self.log(event);
            }
            Event::Message(ControlMessage::Closed(c)) => {
                self.closed = Some(c.reason.as_str().into());
                self.log(json!({"type": "Closed", "reason": c.reason.as_str()}));
            }
            Event::Message(ControlMessage::Error { code, message }) => {
                self.log(json!({"type": "Error", "code": code, "message": message}));
            }
            Event::Message(ControlMessage::Watchers(w)) => {
                self.watchers = Some(w.count);
                let roles: Vec<&str> = w.roles.iter().map(|r| r.as_str()).collect();
                self.log(
                    json!({"type": "Watchers", "count": w.count, "numbers": w.numbers,
                    "names": w.names, "roles": roles, "you": w.you}),
                );
            }
            Event::Message(m) => self.log(json!({"type": m.name()})),
            Event::Cursor(CursorMessage::CursorShape(s)) => {
                self.log(json!({"type": "CursorShape", "width": s.width, "height": s.height}));
            }
            Event::Cursor(CursorMessage::CursorPosition { x, y }) => {
                self.positions.push((x, y));
                self.log(json!({"type": "CursorPosition", "x": x, "y": y}));
            }
            Event::Cursor(CursorMessage::Act(a)) => {
                self.log(json!({"type": "Act", "kind": a.kind.as_str(), "at": a.at,
                    "button": a.button, "count": a.count, "path": a.path, "dx": a.dx, "dy": a.dy,
                    "keys": a.keys}));
            }
            Event::Video(VideoMessage::VideoConfig(c), _) => {
                if let Some(v) = &self.video {
                    let picture = (u32::from(c.picture_width), u32::from(c.picture_height));
                    v.give(Job::Config(c.codec.clone(), picture));
                }
                self.av1 = c.codec.starts_with("av01");
                self.layers = 1;
                self.log(
                    json!({"type": "VideoConfig", "codec": c.codec, "width": c.width, "height": c.height,
                    "picture_width": c.picture_width, "picture_height": c.picture_height,
                    "color": c.color.as_str()}),
                );
            }
            Event::Video(VideoMessage::VideoFrame(f), len) => {
                self.carry(len).await;
                if self.video_received {
                    let at_us = self.started.elapsed().as_micros() as u64;
                    self.client
                        .send_feedback(&salsa_proto::feedback::FeedbackMessage::VideoReceived {
                            frame: f.frame,
                            at_us,
                        })
                        .await?;
                }
                self.videos += 1;
                if f.key {
                    self.keys += 1;
                }
                // The frame's temporal layer (0, the base), and whether no later frame needs it:
                // an AV1 temporal unit's is in its OBU headers, and the top one of the layers its
                // stream's sequence header names is droppable; an H.264 access unit says it by
                // its `nal_ref_idc` (OpenH264's: 3 for the base layer, 1 for a middle one, 0 for
                // the top one).
                let (droppable, layer, ref_idc) = if self.av1 {
                    if f.key {
                        self.layers = salsa_encode::av1::layers_of(&f.data).unwrap_or(1);
                    }
                    let layer = salsa_encode::av1::layer_of(&f.data);
                    (
                        self.layers > 1 && layer == self.layers - 1,
                        Some(layer),
                        None,
                    )
                } else {
                    let ref_idc = salsa_h264::nal::split(&f.data).ok().and_then(|nals| {
                        nals.iter()
                            .filter(|n| matches!(n.kind(), 1 | 5))
                            .map(|n| n.bytes[0] >> 5 & 3)
                            .max()
                    });
                    let layer = ref_idc.map(|r| match r {
                        0 => 2,
                        1 => 1,
                        _ => 0,
                    });
                    (
                        !f.key && salsa_h264::nal::droppable(&f.data),
                        layer,
                        ref_idc,
                    )
                };
                if let Some(v) = &self.video {
                    v.give(Job::Frame(f.data));
                }
                self.log(json!({"type": "VideoFrame", "frame": f.frame, "key": f.key,
                    "refine": f.refine, "droppable": droppable, "layer": layer,
                    "ref_idc": ref_idc, "bytes": len, "after": f.after}));
            }
            Event::Video(VideoMessage::Exact(e), len) => {
                self.carry(len).await;
                self.log(
                    json!({"type": "Exact", "x": e.x, "y": e.y, "width": e.width,
                    "height": e.height, "bytes": len}),
                );
            }
            // Never asked for (`Hello.screen`): noted as it came.
            Event::Video(VideoMessage::Screen(s), len) => {
                self.carry(len).await;
                self.log(
                    json!({"type": "Screen", "width": s.width, "height": s.height,
                    "tiles": s.tiles.len(), "bytes": len}),
                );
            }
            Event::Video(VideoMessage::Still(s), len) => {
                self.carry(len).await;
                self.stills += 1;
                let jpeg = s.data.starts_with(&[0xFF, 0xD8]) && s.data.ends_with(&[0xFF, 0xD9]);
                self.log(
                    json!({"type": "Still", "source": s.source, "width": s.width,
                    "height": s.height, "surface": [s.surface_width, s.surface_height],
                    "reason": s.reason.as_str(), "bytes": len, "jpeg": jpeg}),
                );
                self.newest_still = Some(s.data);
            }
            Event::Display(m, _) => self.log(json!({"type": "Display", "message": m.name()})),
            Event::Terminal(TerminalMessage::Diff(d)) => {
                if let Some(model) = self.model.as_mut() {
                    let (cols, rows) = (d.cols as u16, d.rows as u16);
                    if d.epoch != self.epoch || (cols, rows) != (model.cols(), model.rows()) {
                        model.resize(cols, rows)?;
                        self.epoch = d.epoch;
                    }
                    model.feed(&d.data)?;
                    model.take_responses();
                }
                self.client
                    .send_terminal(&TerminalMessage::Ack { seq: d.seq })
                    .await?;
                self.log(
                    json!({"type": "Diff", "seq": d.seq, "epoch": d.epoch, "cols": d.cols,
                    "rows": d.rows, "full": d.full}),
                );
            }
            Event::Terminal(m) => self.log(json!({"type": m.name()})),
            Event::Input(m) => self.log(json!({"type": m.name()})),
            Event::Clipboard(_) => self.log(json!({"type": "Clipboard"})),
            Event::Audio { .. } => self.log(json!({"type": "OpusFrame"})),
            Event::Closed(code, reason) => {
                bail!("the server closed the connection ({code:?}, {reason:?})");
            }
        }
        Ok(true)
    }

    /// Takes messages until `done` holds (checked first, and after each), at most `limit`.
    async fn until(
        &mut self,
        limit: Duration,
        what: &str,
        done: impl Fn(&mut Self) -> bool,
    ) -> Result<()> {
        let deadline = Instant::now() + limit;
        loop {
            if done(self) {
                return Ok(());
            }
            if self.closed.is_some() {
                bail!("the session closed while waiting for {what}");
            }
            if Instant::now() >= deadline {
                bail!("{what} didn't come within {limit:?}");
            }
            // A short tick, so that what isn't a message (a file) is seen too.
            let tick = (Instant::now() + TICK).min(deadline);
            self.take(tick).await?;
        }
    }

    /// Takes messages for `limit`.
    async fn pump(&mut self, limit: Duration) -> Result<()> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline && self.closed.is_none() {
            self.take(deadline).await?;
        }
        Ok(())
    }

    fn screen(&mut self) -> Option<salsa_term::Screen> {
        self.model.as_mut().and_then(|m| m.snapshot().ok())
    }

    fn text(&mut self) -> String {
        self.screen()
            .map(|s| s.lines().join("\n"))
            .unwrap_or_default()
    }

    fn cursor_row(&mut self) -> String {
        self.screen()
            .map(|s| {
                salsa_term::row_text(s.row(s.cursor.y))
                    .trim_end()
                    .to_owned()
            })
            .unwrap_or_default()
    }

    async fn key(&mut self, c: char) -> Result<()> {
        let e = KeyEvent::for_char(c);
        for action in [KeyAction::Press, KeyAction::Release] {
            self.client
                .send_terminal(&TerminalMessage::Key(Key {
                    key: e.key.clone(),
                    code: e.code.clone(),
                    mods: e.mods.into(),
                    text: (action == KeyAction::Press)
                        .then(|| e.text.clone())
                        .flatten(),
                    action,
                    seq: None,
                }))
                .await?;
        }
        Ok(())
    }

    async fn keysym(&mut self, keysym: u32, down: bool) -> Result<()> {
        self.client
            .send_input(&InputMessage::KeySym {
                keysym,
                down,
                code: None,
            })
            .await
    }

    async fn run_step(&mut self, step: &Step, opts: &Options) -> Result<Option<&'static str>> {
        match step {
            Step::WaitLease(state, role, limit) => {
                let want = (state.clone(), role.clone());
                self.until(*limit, &format!("Lease {state} {role}"), |w| {
                    w.lease.as_ref() == Some(&want)
                })
                .await?;
            }
            Step::Lease(op) => {
                let handle = opts.join.split('/').next().unwrap_or_default();
                let body = match op.as_str() {
                    "take_over" => json!({"op": op, "viewer": self.viewer_id}),
                    _ => json!({"op": op}),
                };
                let base = crate::ticket::https_base(&opts.url)?;
                let started = Instant::now();
                let answer = crate::ticket::post(
                    &base,
                    &format!("/api/v1/me/agent-sessions/{handle}/lease"),
                    &body,
                    &process_headers(),
                    opts.insecure,
                )
                .await?;
                let ms = crate::desktop::ms(started.elapsed());
                self.log(json!({"type": "LeaseAnswer", "status": answer.status, "body": answer.body, "ms": ms}));
                if answer.status != 200 {
                    bail!(
                        "the lease's {op} answered {}: {}",
                        answer.status,
                        answer.body
                    );
                }
            }
            Step::Pointer(x, y, buttons) => {
                self.client
                    .send_input(&InputMessage::Pointer(Pointer {
                        x: *x,
                        y: *y,
                        buttons: *buttons,
                        wheel: None,
                        seq: None,
                        relative: None,
                    }))
                    .await?;
            }
            Step::Keysym(keysym, down) => self.keysym(*keysym, *down).await?,
            Step::Type(text) => {
                for c in text.chars() {
                    if self.desktop {
                        let keysym = match c {
                            '\r' | '\n' => crate::desktop::RETURN,
                            '\t' => 0xff09,
                            c => salsa_ipc::layout::keysym(c),
                        };
                        self.keysym(keysym, true).await?;
                        self.keysym(keysym, false).await?;
                    } else {
                        self.key(c).await?;
                    }
                }
            }
            Step::Wait(needle, limit) => {
                let needle = needle.clone();
                self.until(*limit, &format!("{needle:?} on the screen"), |w| {
                    w.text().contains(&needle)
                })
                .await?;
            }
            Step::EchoKeys(n, limit) => {
                for i in 0..*n {
                    let c = char::from(b'a' + (i % 26) as u8);
                    let before = self.cursor_row();
                    let sent = Instant::now();
                    self.key(c).await?;
                    self.until(*limit, &format!("the echo of {c:?}"), |w| {
                        let row = w.cursor_row();
                        row.len() > before.len() && row.ends_with(c)
                    })
                    .await?;
                    let ms = (sent.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
                    self.log(json!({"type": "Echo", "ms": ms}));
                }
            }
            Step::WaitVideo(n, limit) => {
                let n = *n;
                self.until(*limit, &format!("{n} video frames"), |w| w.videos >= n)
                    .await?;
            }
            Step::WaitCursor(x, y, limit) => {
                let at = (*x, *y);
                self.until(*limit, &format!("CursorPosition {x},{y}"), |w| {
                    w.positions.contains(&at)
                })
                .await?;
            }
            Step::WaitFile(path, limit) => {
                let path = path.clone();
                self.until(*limit, &format!("{}", path.display()), |_| path.exists())
                    .await?;
            }
            Step::Sleep(d) => self.pump(*d).await?,
            Step::Stall(d) => tokio::time::sleep(*d).await,
            Step::WaitStill(n, limit) => {
                let n = *n;
                self.until(*limit, &format!("{n} stills"), |w| w.stills >= n)
                    .await?;
            }
            Step::WaitKey(n, limit) => {
                let n = *n;
                self.until(*limit, &format!("{n} key frames"), |w| w.keys >= n)
                    .await?;
            }
            Step::WaitWatchers(n, limit) => {
                let n = *n;
                self.until(*limit, &format!("Watchers of count {n}"), |w| {
                    w.watchers == Some(n)
                })
                .await?;
            }
            Step::Resize(cols, rows) => {
                self.client
                    .send_terminal(&TerminalMessage::Resize {
                        cols: *cols,
                        rows: *rows,
                    })
                    .await?;
            }
            Step::Close => return Ok(Some("close")),
            Step::WaitClosed(limit) => {
                let deadline = Instant::now() + *limit;
                while self.closed.is_none() {
                    if !self.take(deadline).await? {
                        bail!("Closed didn't come within {limit:?}");
                    }
                }
                return Ok(Some("closed"));
            }
            Step::Drop => return Ok(Some("drop")),
        }
        Ok(None)
    }
}

/// Runs the probe: its report, and whether it succeeded.
pub async fn run(opts: &Options) -> Result<(Value, bool)> {
    let script = std::fs::read_to_string(&opts.script)
        .with_context(|| format!("reading {}", opts.script.display()))?;
    let steps: Vec<(Value, Step)> = script
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| Ok((serde_json::from_str(l)?, parse_step(l)?)))
        .collect::<Result<_>>()?;
    std::fs::create_dir_all(&opts.out)?;
    // The refusal's message, when it has one (a lean session's says why).
    let refused = |code: &str, message: Option<String>| -> Result<(Value, bool)> {
        match &opts.expect_error {
            Some(want) if want == code => Ok((json!({"error": code, "message": message}), true)),
            Some(want) => bail!("expected the join to fail with {want}, but it failed with {code}"),
            None => bail!("the join failed: {code}"),
        }
    };
    let attached = match &opts.live {
        Some(live) => live_view(opts, live).await,
        None => Client::attach(&opts.url, opts.insecure, &Launch::Join(opts.join.clone())).await,
    };
    let mut client = match attached {
        Ok(client) => client,
        Err(e) => match e.downcast_ref::<Refused>() {
            Some(Refused(code)) => return refused(code, None),
            None => return Err(e),
        },
    };
    let started = Instant::now();
    client
        .send(&ControlMessage::Join {
            session_id: opts.join.clone(),
            egress: opts.egress,
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        })
        .await?;
    let events = std::fs::File::create(opts.out.join("events.jsonl"))?;
    let joined = loop {
        match tokio::time::timeout(Duration::from_secs(15), client.recv()).await?? {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await?;
            }
            Event::Message(ControlMessage::Pong { .. }) => {}
            Event::Message(ControlMessage::Error { code, message }) => {
                return refused(&code, message);
            }
            // The participant list comes after Joined; not before it.
            Event::Message(m @ ControlMessage::Joined { .. }) => break m,
            other => bail!("unexpected {other:?} before Joined"),
        }
    };
    if let Some(want) = &opts.expect_error {
        bail!("expected the join to fail with {want}, but it joined");
    }
    let ControlMessage::Joined {
        session_id,
        channel,
        viewer_id,
        role,
        recording,
    } = joined
    else {
        unreachable!("matched as Joined");
    };
    let desktop = channel == salsa_proto::channel::DISPLAY;
    let mut w = Watcher {
        client,
        started,
        events,
        viewer_id: viewer_id.clone(),
        desktop,
        lease: None,
        videos: 0,
        positions: Vec::new(),
        closed: None,
        stills: 0,
        keys: 0,
        watchers: None,
        video: opts.decode.then(Decoded::start),
        newest_still: None,
        link_kbps: opts.link_kbps,
        link_free: None,
        video_received: opts.video_received,
        av1: false,
        layers: 1,
        model: if desktop {
            None
        } else {
            Some(Terminal::new(80, 24, salsa_term::DEFAULT_SCROLLBACK)?)
        },
        epoch: 0,
    };
    let role_text = role.as_str();
    w.log(
        json!({"type": "Joined", "session_id": session_id, "channel": channel,
        "viewer_id": viewer_id, "role": role_text, "recording": recording}),
    );
    write_json(
        &opts.out.join("session.json"),
        &json!({"session_id": session_id, "viewer_id": viewer_id, "role": role_text,
            "channel": channel, "recording": recording}),
    )?;
    let mut ended = None;
    for (given, step) in &steps {
        let step_started = Instant::now();
        match w.run_step(step, opts).await {
            Ok(end) => {
                let ms = crate::desktop::ms(step_started.elapsed());
                w.log(json!({"type": "Step", "step": given, "ms": ms}));
                if end.is_some() {
                    ended = end;
                    break;
                }
            }
            Err(e) => {
                let screen = if desktop { String::new() } else { w.text() };
                eprintln!("salsa-dev probe watch: the step {given} failed: {e:#}");
                if !desktop {
                    eprintln!("the screen:\n{screen}");
                }
                finish(&mut w, &opts.out)?;
                return Ok((
                    json!({"ok": false, "step": given, "error": format!("{e:#}")}),
                    false,
                ));
            }
        }
    }
    finish(&mut w, &opts.out)?;
    match ended {
        Some("drop") => w.client.drop_connection(),
        Some("closed") => {}
        _ => {
            w.client.send(&ControlMessage::Close).await?;
            let deadline = Instant::now() + CLOSE_WAIT;
            while w.closed.is_none() && w.take(deadline).await.unwrap_or(false) {}
            let _ = w.client.close().await;
        }
    }
    Ok((
        json!({"ok": true, "session_id": session_id, "viewer_id": viewer_id}),
        true,
    ))
}

/// Milliseconds since the Unix epoch (`at_ms`).
/// Writes a terminal's screen: `DIR/screen.json`; with `--decode`, `DIR/video.json` and the
/// newest still, `DIR/still.jpg`.
fn finish(w: &mut Watcher, out: &Path) -> Result<()> {
    if let Some(v) = w.video.as_mut().map(Decoded::finish) {
        write_json(
            &out.join("video.json"),
            &json!({"configs": v.configs, "frames": v.decoded + v.errors, "decoded": v.decoded,
                "decode_errors": v.errors, "picture": v.picture.map(|(w, h)| [w, h])}),
        )?;
        if let Some(jpeg) = &w.newest_still {
            std::fs::write(out.join("still.jpg"), jpeg)
                .with_context(|| format!("writing {}", out.join("still.jpg").display()))?;
        }
    }
    if let Some(screen) = w.screen() {
        let lines: Vec<String> = screen
            .lines()
            .iter()
            .map(|l| l.trim_end().to_owned())
            .collect();
        write_json(
            &out.join("screen.json"),
            &json!({"cols": screen.cols, "rows": screen.rows, "lines": lines}),
        )?;
    }
    Ok(())
}

fn write_json(path: &Path, v: &Value) -> Result<()> {
    std::fs::write(path, format!("{v}\n")).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_parse() {
        assert_eq!(
            parse_step(r#"{"wait_lease": {"state": "agent", "role": "viewer"}}"#).unwrap(),
            Step::WaitLease("agent".into(), "viewer".into(), WAIT)
        );
        assert_eq!(
            parse_step(r#"{"lease": "take_over"}"#).unwrap(),
            Step::Lease("take_over".into())
        );
        assert_eq!(
            parse_step(r#"{"lease": "hand_back"}"#).unwrap(),
            Step::Lease("hand_back".into())
        );
        assert!(parse_step(r#"{"lease": "steal"}"#).is_err());
        assert_eq!(
            parse_step(r#"{"pointer": {"x": 1, "y": 2, "buttons": 1}}"#).unwrap(),
            Step::Pointer(1, 2, 1)
        );
        assert_eq!(
            parse_step(r#"{"echo_keys": 50, "timeout_ms": 500}"#).unwrap(),
            Step::EchoKeys(50, Duration::from_millis(500))
        );
        assert_eq!(
            parse_step(r#"{"wait_file": "/x"}"#).unwrap(),
            Step::WaitFile("/x".into(), FILE_WAIT)
        );
        assert_eq!(
            parse_step(r#"{"resize": [80, 24]}"#).unwrap(),
            Step::Resize(80, 24)
        );
        assert_eq!(parse_step(r#"{"close": true}"#).unwrap(), Step::Close);
        assert_eq!(
            parse_step(r#"{"stall_ms": 6000}"#).unwrap(),
            Step::Stall(Duration::from_secs(6))
        );
        assert_eq!(
            parse_step(r#"{"wait_still": 2}"#).unwrap(),
            Step::WaitStill(2, WAIT)
        );
        assert_eq!(
            parse_step(r#"{"wait_key": 2, "timeout_ms": 10000}"#).unwrap(),
            Step::WaitKey(2, Duration::from_secs(10))
        );
        assert_eq!(
            parse_step(r#"{"wait_watchers": 3}"#).unwrap(),
            Step::WaitWatchers(3, WAIT)
        );
        assert!(parse_step(r#"{"bogus": 1}"#).is_err());
    }
}
