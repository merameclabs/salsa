//! Test connection: `admin_target_test` (`POST /api/v1/admin/targets/{name}/test`), a saved
//! target's connection tried as a session opens it, for an admin to see before a person does:
//! whether its host is reached, its key or certificate is the one trusted, and its credentials
//! are taken.
//!
//! - **How:** the target's adapter is started as a session's (`Session::spawn_as`), sandboxed,
//!   through the dialer and its destination policy, with the target's own credentials: an ssh
//!   target's certificate (an agent's kind, no `permit-pty`) and vaulted password, in an exec
//!   session that asks the host for no PTY and no shell, so nothing runs there (a Proxmox
//!   console's terminal, which has no SSH, is opened as a person's, and no key is sent); an rdp
//!   target's adapter alone, with no display processes, advertising the codecs a full session
//!   does; a vnc target's full session. Once it says `Opened`, or fails,
//!   it is stopped. Nothing is recorded: no person or agent sees or does anything in it.
//! - **An rdp target's report:** once its session opens, the test watches the host's graphics for
//!   [`WATCH`], as `salsa rdp probe` does and in a Video session, as a probe
//!   with `--profile video`: it acks every frame as it comes, then asks the adapter for its counts.
//!   The answer's `probe` says what a session will get: the GFX version the host confirmed (or
//!   that it draws without the graphics pipeline), whether its confirm allows AVC and it sent
//!   H.264, its codecs and the frame rate. What it learnt is stored as the probe stores it
//!   ([`salsa_control::rdp_readiness`]), so that the target's sessions get the profile it
//!   allows.
//! - **What it can't try:** a sign-in that asks a person (an rdp target whose account the person
//!   types, an ssh host that goes on to keyboard-interactive questions) or happens on the host's
//!   own screen (an rdp target with TLS sign-in) is `untried`, and the message says why.
//! - **Before it connects:** a target whose saved settings can't make a session (a password or
//!   header secret that isn't bound to it, an rdp target with no pin or no password) is
//!   `target_incomplete`, every step untried and the host never contacted, and the message names
//!   what is missing.
//! - **Audited:** `target.tested`, as the caller, with the target's name as its subject, before
//!   the adapter is asked for.
//! - **Errors:** none for a failed connection, which is the answer's: 404 for no such target.

use std::time::{Duration, Instant};

use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use salsa_control::audit::Event as AuditEvent;
use salsa_control::inventory::{Target, TargetKind};
use salsa_control::rdp_readiness::{Finding, Readiness};
use salsa_ipc::control::SessionClass;
use salsa_ipc::keys::CertKind;
use salsa_ipc::{
    DisplayOut, FailCode, FetchKind, FromAdapter, GfxProfile, HostIdentity, HostTrust, Query,
    ToAdapter,
};
use salsa_proto::display::FrameRate;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin_api::{admin_target_name, name_or_404};
use crate::api::{ApiError, Code};
use crate::app_api::no_query;
use crate::certs::CertPlan;
use crate::session::{Event, Session};

/// How long a test may take once its adapter runs: the adapter's own dial and handshake
/// deadlines are within it.
pub const TEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The desktop an rdp or vnc test asks for: what a session asks for with no size.
const TEST_SIZE: (u16, u16) = (1024, 768);
/// How long an rdp test watches its host's graphics once its session opened (`salsa rdp probe`
/// watches for 10 s unless told otherwise).
pub(crate) const WATCH: Duration = Duration::from_secs(5);
/// How long the adapter may take to answer for its counts once the watch ends.
const COUNTS_WAIT: Duration = Duration::from_secs(2);
/// The id of the test's one `Query`.
const COUNTS_ID: u64 = 1;

/// One step of a test: `passed`, `failed`, `untried` (an earlier step failed, or the test can't
/// try it), or `none` (the target has nothing to check: a vnc target without a VeNCrypt pin).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Passed,
    Failed,
    Untried,
    None,
}

impl Step {
    fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Untried => "untried",
            Self::None => "none",
        }
    }
}

/// What a test found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) reach: Step,
    pub(crate) trust: Step,
    pub(crate) sign_in: Step,
    /// Why it stopped short: the session's code (`target_unreachable`, `host_key_mismatch`…), or
    /// `None` when every step it could try passed.
    pub(crate) code: Option<&'static str>,
    /// The word a failure's message names its cause by, when a person is told it
    /// ([`salsa_ipc::failure_why`]): an RDS broker's redirect that wasn't followed, a legacy host.
    pub(crate) why: Option<&'static str>,
    pub(crate) message: String,
}

impl Outcome {
    /// Nothing tried: the target can't be opened as it is saved (`code`, with why).
    fn before(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            reach: Step::Untried,
            trust: Step::Untried,
            sign_in: Step::Untried,
            code: Some(code),
            why: None,
            message: message.into(),
        }
    }
}

/// Whether the target has something to check of its host: a pin or a host CA for ssh and rdp, a
/// VeNCrypt pin or CA for vnc at a tcp address. A WebSocket's certificate is always checked, by
/// its pin or the web's authorities.
fn checked_trust(target: &Target) -> Step {
    match target.kind {
        TargetKind::Vnc
            if target.websocket.is_none()
                && target.cert_sha256().is_none()
                && target.cert_ca().is_none() =>
        {
            Step::None
        }
        _ => Step::Passed,
    }
}

/// What the trust step is called in a message: an ssh host's key, a desktop's certificate.
fn trusted_thing(target: &Target) -> &'static str {
    match (&target.kind, &target.ssh.host_trust) {
        // A Proxmox console's terminal has no SSH host: its address's certificate is checked.
        (TargetKind::Ssh, _) if target.proxmox_console().is_some() => {
            "its certificate is the trusted one"
        }
        (TargetKind::Ssh, HostTrust::Ca(_)) => "its host certificate is signed by the host CA",
        (TargetKind::Ssh, HostTrust::Pin(_)) => "its key is the pinned one",
        _ if target.websocket.is_some() => "its certificate is the trusted one",
        (TargetKind::Vnc, HostTrust::Ca(_)) => "its certificate is signed for it by its CA",
        _ => "its certificate is the pinned one",
    }
}

/// The outcome of a session that opened: what it may not have tried.
pub(crate) fn opened(target: &Target) -> Outcome {
    let trust = checked_trust(target);
    let tls =
        target.kind == TargetKind::Rdp && target.rdp.auth == salsa_control::rdp_login::Auth::Tls;
    let (sign_in, message) = if tls {
        (
            Step::Untried,
            "reached; this host signs in on its own screen, which only a session shows".to_owned(),
        )
    } else if trust == Step::None {
        (
            Step::Passed,
            "reached, and it let Salsa in (it has no VeNCrypt certificate to check)".to_owned(),
        )
    } else {
        (
            Step::Passed,
            format!(
                "reached, {}, and it took the credentials",
                trusted_thing(target)
            ),
        )
    };
    Outcome {
        reach: Step::Passed,
        trust,
        sign_in,
        code: None,
        why: None,
        message,
    }
}

/// The outcome of a session that failed with `code`: the steps before it passed.
pub(crate) fn failed(target: &Target, code: FailCode, message: String) -> Outcome {
    // An ssh host that refused nothing Salsa holds (it took the certificate or the password, or
    // takes neither kind) and would go on to ask a person (keyboard-interactive): its sign-in
    // can't be tried, as a person's session would answer it. The adapter ends its message so only
    // then: what a host refused stays refused, whatever else it allows.
    if code == FailCode::AuthFailed
        && target.kind == TargetKind::Ssh
        && message.ends_with(salsa_ipc::NEEDS_A_PERSON)
    {
        let host = message
            .strip_suffix(salsa_ipc::NEEDS_A_PERSON)
            .unwrap_or(&message)
            .trim_end_matches("; ");
        return Outcome {
            reach: Step::Passed,
            trust: checked_trust(target),
            sign_in: Step::Untried,
            code: None,
            why: None,
            message: format!(
                "reached, and {}; its sign-in then asks questions only a person answers \
                 (keyboard-interactive), which a test can't ({host})",
                trusted_thing(target)
            ),
        };
    }
    let why = salsa_ipc::failure_why(code, &message);
    // An RDS broker's redirect that wasn't followed: the target, the broker,
    // was reached, its certificate checked and its sign-in taken before it redirected; what failed
    // is after it, which `why` names.
    if salsa_ipc::redirect_why(code, &message).is_some() {
        return Outcome {
            code: Some(code.as_str()),
            why,
            message,
            ..opened(target)
        };
    }
    let (reach, trust, sign_in) = match (code, why) {
        // A Proxmox console whose guest isn't running: the API was reached, its certificate
        // checked and the token taken (it read the guest's status). One it refused otherwise (no
        // such guest, as a rule, or a console that only ended) was reached and checked.
        (_, Some(salsa_ipc::PROXMOX_NOT_RUNNING)) => (Step::Passed, Step::Passed, Step::Passed),
        (_, Some(salsa_ipc::PROXMOX_REFUSED)) => (Step::Passed, Step::Passed, Step::Untried),
        (FailCode::TargetUnreachable | FailCode::TargetDenied, _) => {
            (Step::Failed, Step::Untried, Step::Untried)
        }
        (FailCode::HostKeyMismatch | FailCode::CertificateMismatch, _) => {
            (Step::Passed, Step::Failed, Step::Untried)
        }
        (FailCode::AuthFailed | FailCode::AuthTimeout, _) => {
            (Step::Passed, checked_trust(target), Step::Failed)
        }
        // It answered, but not as Salsa speaks, or it went away.
        (
            FailCode::TargetUnsupported
            | FailCode::TargetProtocol
            | FailCode::TargetClosed
            | FailCode::SignedInElsewhere,
            _,
        ) => (Step::Passed, Step::Untried, Step::Untried),
        (FailCode::Internal | FailCode::RecordingFailed, _) => {
            (Step::Untried, Step::Untried, Step::Untried)
        }
    };
    Outcome {
        reach,
        trust,
        sign_in,
        code: Some(code.as_str()),
        why,
        message,
    }
}

/// What an rdp test saw of its host's graphics once its session opened: `salsa rdp probe`'s
/// report, as far as a session's adapter tells it.
#[derive(Debug, Default)]
struct Watched {
    /// The host draws without the graphics pipeline (`FromAdapter::Legacy`).
    legacy: bool,
    /// The display frames that ended, and the most within any one second.
    frames: u64,
    rate: FrameRate,
    seconds: f64,
    /// Why the session ended before the watch did: `None` when it watched for its time.
    ended: Option<&'static str>,
    /// The adapter's counts (`Query::Stats`), when it answered.
    stats: Option<Value>,
}

impl Watched {
    /// One batch of the display stream: its frames are counted, and acked at once, as the probe's
    /// model does, so that the host keeps drawing.
    async fn display(&mut self, session: &Session, batch: &[DisplayOut]) {
        let ends: Vec<u64> = batch
            .iter()
            .filter(|m| m.channel == salsa_proto::channel::DISPLAY)
            .filter_map(|m| crate::hub::frame_end_of(&m.message))
            .collect();
        let Some(&newest) = ends.iter().max() else {
            return;
        };
        let count = ends.len() as u64;
        self.frames += count;
        self.rate.ended(std::time::Instant::now(), count);
        session
            .send(ToAdapter::FramesDone {
                frame: newest,
                queue_bytes: 0,
                render_ms: 0,
            })
            .await;
    }

    /// The report in the probe's shape, as [`Finding::of_report`] reads it: a Video probe's.
    fn report(&self) -> Value {
        let stats = self.stats.as_ref();
        // The pipeline's counts once the host confirmed a version, as the probe's `gfx`.
        let gfx = stats
            .map(|s| &s["gfx"])
            .filter(|g| g["caps"].is_string() && !self.legacy);
        let legacy = self.legacy.then(|| {
            stats
                .map(|s| s["legacy"].clone())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}))
        });
        json!({"profile": GfxProfile::Video.name(), "gfx": gfx, "legacy": legacy})
    }

    /// The answer's `probe` (`RdpProbe`), with what is stored now for the target (`stored`).
    fn probe(&self, finding: &Finding, stored: Option<String>) -> Value {
        let report = self.report();
        let count = |v: &Value| v.as_u64().filter(|&n| n > 0);
        // By codec: the pipeline's codec messages, or a legacy host's bitmaps and surface bits.
        let codecs: serde_json::Map<String, Value> = if self.legacy {
            let legacy = &report["legacy"];
            [
                ("interleaved", &legacy["bitmaps"]["interleaved"]),
                ("planar", &legacy["bitmaps"]["planar"]),
                ("uncompressed", &legacy["bitmaps"]["uncompressed"]),
                ("remotefx", &legacy["surface_bits"]["remotefx"]),
                ("nscodec", &legacy["surface_bits"]["nscodec"]),
            ]
            .into_iter()
            .filter_map(|(name, n)| count(n).map(|n| (name.to_owned(), n.into())))
            .collect()
        } else {
            report["gfx"]["codecs"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(name, n)| count(n).map(|n| (name.clone(), n.into())))
                .collect()
        };
        json!({
            "gfx": report["gfx"]["caps"],
            "legacy": self.legacy,
            "avc": finding.avc,
            "h264": finding.h264,
            "codecs": codecs,
            "frames": self.frames,
            "fps_max": self.rate.max,
            "seconds": (self.seconds * 10.0).round() / 10.0,
            "ended": self.ended.unwrap_or("time"),
            "stored": stored,
        })
    }
}

/// Watches an opened rdp session's graphics for [`WATCH`], acking each frame, then asks its
/// adapter for its counts. `legacy` is whether it said its host draws without the graphics
/// pipeline, before it opened.
async fn watch(session: &mut Session, legacy: bool) -> Watched {
    let mut seen = Watched {
        legacy,
        ..Watched::default()
    };
    let started = tokio::time::Instant::now();
    let deadline = started + WATCH;
    while let Ok(event) = tokio::time::timeout_at(deadline, session.event()).await {
        match event {
            Event::Message(FromAdapter::Display(batch)) => seen.display(session, &batch).await,
            Event::Message(FromAdapter::Failed { code, .. }) => {
                seen.ended = Some(code.as_str());
                break;
            }
            // The host closed the connection (the adapter's `Exited` once it opened).
            Event::Message(FromAdapter::Exited { .. }) => {
                seen.ended = Some(FailCode::TargetClosed.as_str());
                break;
            }
            Event::Broken(_) | Event::Exited(_) => {
                seen.ended = Some(FailCode::Internal.as_str());
                break;
            }
            _ => {}
        }
    }
    seen.seconds = started.elapsed().as_secs_f64();
    if seen.ended.is_some() {
        return seen;
    }
    session
        .send(ToAdapter::Query {
            id: COUNTS_ID,
            query: Query::Stats,
        })
        .await;
    let deadline = tokio::time::Instant::now() + COUNTS_WAIT;
    while let Ok(event) = tokio::time::timeout_at(deadline, session.event()).await {
        match event {
            Event::Message(FromAdapter::Reply {
                id: COUNTS_ID,
                json,
            }) => {
                seen.stats = serde_json::from_str(&json).ok();
                break;
            }
            Event::Message(FromAdapter::Failed { .. } | FromAdapter::Exited { .. })
            | Event::Broken(_)
            | Event::Exited(_) => {
                break;
            }
            _ => {}
        }
    }
    seen
}

/// Stores what an rdp test's watch learnt for `target`, as `salsa rdp probe` does, and gives the
/// answer's `probe`.
async fn store_and_report(state: &AppState, target: &Target, seen: &Watched) -> Value {
    let finding = Finding::of_report(&seen.report(), GfxProfile::Video);
    let legacy = finding.legacy == Some(true);
    let (name, host, port) = (
        target.name.clone(),
        target.ssh.host.clone(),
        target.ssh.port,
    );
    let kept = finding.clone();
    let stored = state
        .db
        .run(move |s| s.record_rdp_finding(&name, &host, port, kept, salsa_control::store::now()))
        .await;
    let stored = match stored {
        Ok(_) if legacy => Some(Readiness::LEGACY.to_owned()),
        Ok(readiness) => readiness.map(|r| r.summary()),
        Err(e) => {
            tracing::warn!(target = %target.name, error = %format!("{e:#}"), "storing what a test learnt failed");
            None
        }
    };
    seen.probe(&finding, stored)
}

/// `TargetTest`, as answered: `probe` is an rdp test's report, when its session opened.
fn answer(target: &Target, outcome: &Outcome, probe: Option<Value>, elapsed: Duration) -> Value {
    json!({
        "target": target.name,
        "kind": target.kind.as_str(),
        "host": target.ssh.host,
        "port": target.ssh.port,
        "ok": outcome.code.is_none(),
        "reach": outcome.reach.as_str(),
        "trust": outcome.trust.as_str(),
        "sign_in": outcome.sign_in.as_str(),
        "code": outcome.code,
        "why": outcome.why,
        "message": outcome.message,
        "probe": probe,
        "elapsed_ms": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
    })
}

/// `POST /admin/targets/{name}/test`: 200 with `TargetTest`, whatever the connection did.
pub(crate) async fn test(
    state: &AppState,
    raw: &str,
    uri: &Uri,
    actor: String,
) -> Result<Response, ApiError> {
    let name = name_or_404(raw, admin_target_name, "target")?;
    no_query(uri, "admin_target_test")?;
    let lookup = name.clone();
    let target = state
        .db
        .run(move |s| s.target(&lookup))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| ApiError::new(Code::NotFound, format!("no target {name}")))?;
    let event = AuditEvent::TargetTested {
        kind: target.kind.as_str().to_owned(),
    };
    let now = salsa_control::store::now();
    let (who, subject) = (actor.clone(), name.clone());
    state
        .db
        .run(move |s| s.audit_append(&who, &subject, &event, now).map(|_| ()))
        .await
        .map_err(ApiError::store_failed)?;
    let started = Instant::now();
    let (outcome, watched) = run(state, &target, &actor).await;
    let probe = match &watched {
        Some(seen) => Some(store_and_report(state, &target, seen).await),
        None => None,
    };
    tracing::info!(
        target = %name,
        code = outcome.code.unwrap_or("none"),
        "admin: target tested"
    );
    Ok(axum::Json(answer(&target, &outcome, probe, started.elapsed())).into_response())
}

/// The adapter's first message for `target`, as a session's would be, or why it can't be made.
async fn open_message(state: &AppState, target: &Target) -> Result<ToAdapter, Outcome> {
    let websocket = state
        .keys
        .websocket(target)
        .await
        .map_err(|refused| Outcome::before(incomplete(refused.code), refused.message))?;
    let mut password = crate::keys::terminal_password(&state.keys, target)
        .await
        .map_err(|code| match code {
            "auth_failed" => Outcome::before(
                INCOMPLETE,
                format!(
                    "its password names the vault secret {}, which isn't bound to it",
                    target.password_ref.as_deref().unwrap_or_default()
                ),
            ),
            _ => Outcome::before(code, "the vault can't be read"),
        })?;
    // A Proxmox console's terminal has no exec session: its test opens the terminal as a person's
    // session does (the guest's status, the ticket, the WebSocket and the console's answer), and
    // is stopped before a key is sent.
    if target.kind == TargetKind::Ssh && target.proxmox_console().is_some() {
        return Ok(crate::hub::open_message(
            crate::hub::Opening::Terminal {
                target: target.ssh.clone(),
                cols: 80,
                rows: 24,
                appearance: crate::swp::appearance(None, None),
                policy: target.terminal.clone(),
                prompt_timeout_s: state.config.targets.prompt_timeout_s,
                websocket,
            },
            None,
            &crate::hub::viewer_id(),
            false,
            None,
        ));
    }
    if target.kind == TargetKind::Ssh {
        return Ok(ToAdapter::OpenExec {
            target: target.ssh.clone(),
            job_ttl_s: 0,
            max_sessions: target.max_sessions,
            sudo_path: target.sudo_path.clone(),
            // Masking is for jobs' output: a test runs none.
            secrets: Vec::new(),
            password,
            recording: None,
            websocket,
        });
    }
    let had_password = password.is_some();
    // An rdp test's session is a Video one, as a probe with `--profile video` is: whether the
    // host's confirm allows AVC, and whether it sends H.264, are what is stored for its target.
    let opening = crate::hub::desktop_opening(
        target,
        &mut password,
        TEST_SIZE,
        target.clipboard,
        GfxProfile::Video,
        None,
        None,
        state.config.targets.prompt_timeout_s,
    )
    .map_err(|code| Outcome::before(incomplete(code), unopenable(target, had_password)))?
    .with_websocket(websocket);
    Ok(crate::hub::open_message(
        opening,
        password,
        &crate::hub::viewer_id(),
        false,
        None,
    ))
}

/// The code of a target whose saved settings can't make a session, so the test never contacts
/// its host: a session says `auth_failed` for these, which here would read as the host's refusal.
pub(crate) const INCOMPLETE: &str = "target_incomplete";

/// A session's refusal before it connects, as the test's code: `auth_failed` is
/// [`INCOMPLETE`]; any other (`internal`) stays.
fn incomplete(code: &'static str) -> &'static str {
    if code == "auth_failed" {
        INCOMPLETE
    } else {
        code
    }
}

/// What a desktop target lacks, when its opening is refused: `password` is whether its vault
/// password was found.
pub(crate) fn unopenable(target: &Target, password: bool) -> String {
    use salsa_control::rdp_login::{Auth, Credentials};
    match target.kind {
        TargetKind::Rdp if target.cert_sha256().is_none() => {
            "it has no certificate pin: fetch the host's certificate, check it and pin it"
                .to_owned()
        }
        TargetKind::Rdp if target.rdp.credentials == Credentials::Vault && !password => {
            "it signs in with a vault password, but names no password secret".to_owned()
        }
        TargetKind::Rdp if target.rdp.auth == Auth::Kerberos => {
            "its Kerberos user, realm or KDC certificate pin isn't one a session can use".to_owned()
        }
        _ => "its saved certificate pin isn't one a session can use".to_owned(),
    }
}

/// An rdp target whose person types their account: its adapter asks for the account before it
/// dials, so the test fetches the host's certificate instead, as the form's Fetch does, and checks
/// it against the pin. Its sign-in is untried.
async fn prompt_rdp(state: &AppState, target: &Target) -> Outcome {
    let (host, port) = (&target.ssh.host, target.ssh.port);
    let fetched = crate::host_fetch::run(&state.supervisor, FetchKind::Rdp, host, port).await;
    let reach_failed = |code, message| Outcome {
        reach: Step::Failed,
        trust: Step::Untried,
        sign_in: Step::Untried,
        code: Some(code),
        why: None,
        message,
    };
    match fetched {
        Ok(HostIdentity::RdpCertificate { sha256, .. })
            if target
                .cert_sha256()
                .is_some_and(|pin| pin.eq_ignore_ascii_case(&sha256)) =>
        {
            Outcome {
                reach: Step::Passed,
                trust: Step::Passed,
                sign_in: Step::Untried,
                code: None,
                why: None,
                message: "reached, and its certificate is the pinned one; its sign-in asks the \
                          person who opens it for their account, which a test can't answer"
                    .to_owned(),
            }
        }
        Ok(HostIdentity::RdpCertificate { sha256, .. }) => Outcome {
            reach: Step::Passed,
            trust: Step::Failed,
            sign_in: Step::Untried,
            code: Some(FailCode::CertificateMismatch.as_str()),
            why: None,
            message: format!("{host}:{port} presented the certificate {sha256}, not the pin"),
        },
        Ok(HostIdentity::SshKey { .. }) => {
            Outcome::before("internal", "the fetch answered with an SSH key")
        }
        Err((code @ (FailCode::TargetDenied | FailCode::TargetUnreachable), message)) => {
            reach_failed(code.as_str(), message)
        }
        // It answered, but not as an RDP server with NLA does: reached, and nothing checked.
        Err((code @ (FailCode::TargetUnsupported | FailCode::TargetProtocol), message)) => {
            Outcome {
                reach: Step::Passed,
                trust: Step::Untried,
                sign_in: Step::Untried,
                code: Some(code.as_str()),
                why: None,
                message,
            }
        }
        Err((_, message)) => Outcome::before("internal", message),
    }
}

/// Opens the target's session, waits within [`TEST_TIMEOUT`] for it to open or fail, watches an
/// rdp target's graphics once it opened, and stops it.
async fn run(state: &AppState, target: &Target, actor: &str) -> (Outcome, Option<Watched>) {
    if target.kind == TargetKind::Rdp
        && target.rdp.credentials == salsa_control::rdp_login::Credentials::Prompt
    {
        return (prompt_rdp(state, target).await, None);
    }
    let open = match open_message(state, target).await {
        Ok(open) => open,
        Err(outcome) => return (outcome, None),
    };
    let plan = CertPlan {
        keys: state.keys.clone(),
        target: target.name.clone(),
        target_owner: target.owner().to_owned(),
        user: match target.kind {
            TargetKind::Ssh => target.ssh.user.clone(),
            TargetKind::Vnc | TargetKind::Rdp => String::new(),
        },
        kind: CertKind::Agent,
        principal: actor.to_owned(),
        ttl_s: state.config.targets.cert_ttl_s,
    };
    // An rdp target's test runs its adapter alone, with no display processes, but advertises the
    // codecs a full session does: a host that prefers RemoteFX or NSCodec sends them, as it does
    // to a person's session and to `salsa rdp probe`.
    let spawned = if target.kind == TargetKind::Rdp {
        Session::spawn_in(
            &state.supervisor,
            plan,
            open,
            None,
            SessionClass::Lean,
            false,
        )
        .await
    } else {
        Session::spawn_as(&state.supervisor, plan, open, None, false, false).await
    };
    let mut session = match spawned {
        Ok(session) => session,
        Err(e) => {
            tracing::error!(target = %target.name, error = %e, "couldn't start a test's adapter");
            let outcome = Outcome::before("internal", format!("starting the adapter: {e}"));
            return (outcome, None);
        }
    };
    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    let (mut legacy, mut watched) = (false, None);
    let outcome = loop {
        let event = match tokio::time::timeout_at(deadline, session.event()).await {
            Ok(event) => event,
            Err(_) => {
                session.kill();
                break Outcome::before(
                    "timeout",
                    format!(
                        "{}:{} didn't open within {} s",
                        target.ssh.host,
                        target.ssh.port,
                        TEST_TIMEOUT.as_secs()
                    ),
                );
            }
        };
        match event {
            // Legacy RDP hosts: just before `Opened`.
            Event::Message(FromAdapter::Legacy) => legacy = true,
            Event::Message(FromAdapter::Opened) => {
                if target.kind == TargetKind::Rdp {
                    watched = Some(watch(&mut session, legacy).await);
                }
                break opened(target);
            }
            Event::Message(FromAdapter::Failed { code, message }) => {
                break failed(target, code, message);
            }
            // No test's session relays a sign-in's prompts (an exec session has none, and an rdp
            // target whose person types their account is fetched instead: [`prompt_rdp`]), and
            // where in the connection one asked isn't known: nothing counts as tried.
            Event::Message(FromAdapter::AuthPrompt(_)) => {
                break Outcome::before(
                    "internal",
                    "its sign-in asked for a person's answers, which a test can't give",
                );
            }
            Event::Broken(reason) => {
                session.kill();
                break Outcome::before("internal", format!("the adapter's IPC broke: {reason}"));
            }
            Event::Exited(_) => {
                break Outcome::before("internal", "the adapter exited before it opened");
            }
            Event::DisplayFailed { detail, .. } => {
                break Outcome::before("internal", format!("a display process failed: {detail}"));
            }
            _ => {}
        }
    };
    session.stop();
    (outcome, watched)
}
