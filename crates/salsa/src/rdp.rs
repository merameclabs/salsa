//! `salsa rdp probe NAME`: an admin's look at an rdp target before users
//! meet it. It connects as a session would, watches the host's graphics for a few seconds, and
//! writes a readiness report (the GFX version, the codecs and commands the host sent, the frame
//! rate) and a PNG of the desktop; with `--record`, the graphics stream too.
//!
//! - **An admin's tool, beside `salsa target` and `salsa secret`.** It reads the state directory
//!   itself and connects from its own process: no server, dialer or session is asked, and whoever
//!   can run it can already read the vault. It audits its use of the target (`target.probed`)
//!   before it connects, and sends the host no input.
//! - **The order of things:** find the target and its secret; make the directory and open its
//!   files (0600); write the audit entry; resolve the host and connect; apply the adapter's
//!   sandbox, while the process is still one thread and before a byte from the target is read;
//!   then TLS with the pin, the login and the watch, through the adapter's own code
//!   ([`salsa_adapter::rdp::watch`]), into a `salsa frame` model in this process.
//! - **The password** goes from the vault into IronRDP's credentials, and into no report, summary
//!   or log.
//! - **What it learnt is stored**: the target's readiness data, from which the
//!   edge picks its sessions' profile and forced `Epoch`s ([`salsa_control::rdp_readiness`]). The
//!   sandboxed probe opens nothing once its sandbox is on, so `salsa rdp probe` runs it as a child
//!   of its own (`--sandboxed`), and stores what the child's report says once it has exited.

use std::fs::File;
use std::io::Write as _;
use std::net::{TcpStream, ToSocketAddrs as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use salsa_adapter::rdp::watch::{self, End, Watch, Watched};
use salsa_adapter::rdp::{gfx, sgfx};
use salsa_control::audit::Event;
use salsa_control::inventory::{Target, TargetKind};
use salsa_control::rdp_login;
use salsa_control::rdp_readiness::{Finding, Readiness};
use salsa_control::store::Store;
use salsa_control::validate;
use salsa_frame::model::Model;
use salsa_ipc::{FailCode, NamedSecret, RdpTarget};
use salsa_keys::vault::{FileSecretStore, SecretStore as _};
use salsa_proto::control::{MAX_DESKTOP_SIDE, MIN_DESKTOP_SIDE};
use salsa_sandbox::Process;
use serde_json::json;

use crate::admin::{StateArgs, audit_now};

/// From the first address tried to a connected socket.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The files in `--out`.
const REPORT: &str = "report.json";
const PNG: &str = "desktop.png";
const RECORD: &str = "gfx.sgfx";

#[derive(clap::Args, Debug)]
pub struct RdpArgs {
    #[command(subcommand)]
    command: RdpCommand,
}

#[derive(clap::Subcommand, Debug)]
enum RdpCommand {
    /// Connect to an rdp target as a session would, watch its graphics for a few seconds, and
    /// write a readiness report and a PNG of its desktop. It logs in to the host as the target's
    /// user, sends no input, and is audited (target.probed).
    Probe(ProbeArgs),
}

#[derive(clap::Args, Debug)]
struct ProbeArgs {
    /// An rdp target in the inventory.
    #[arg(value_name = "NAME")]
    name: String,
    /// How long to watch once the graphics pipeline is open: 1–600.
    #[arg(long, value_name = "N", default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=600))]
    seconds: u16,
    /// The desktop to ask for: the width 200–8192 and even, the height 200–8192.
    #[arg(long, value_name = "WxH", default_value = "1024x768", value_parser = parse_size)]
    size: (u16, u16),
    /// The directory for report.json, desktop.png and gfx.sgfx, made (0700) if missing
    /// [default: rdp-probe-NAME in the current directory].
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,
    /// Also write the graphics stream to gfx.sgfx, for `salsa-dev gfx replay`. It holds what
    /// was on the screen.
    #[arg(long)]
    record: bool,
    /// Re-advertise the graphics pipeline's capabilities once, half-way through --seconds, to see
    /// whether the host resets in-channel, as `[rdp] epochs = "in-channel"` needs.
    /// The report's `epoch` says what followed. A host that doesn't reset isn't a failure: Windows
    /// Server doesn't, and its session may end or draw wrongly after the re-advertise.
    /// A reset that follows a Windows host's re-advertise is its own: stored as no reset.
    #[arg(long)]
    epoch: bool,
    /// With --epoch: the profile whose capability sets the re-advertise names, text or video
    /// [default: --profile's], to see whether the host takes changed flags. The report's
    /// epoch.profile and epoch.avc say what the confirm allowed.
    #[arg(
        long,
        value_name = "PROFILE",
        requires = "epoch",
        conflicts_with = "window",
        value_parser = gfx::GfxProfile::parse_arg
    )]
    epoch_profile: Option<gfx::GfxProfile>,
    /// Stop acknowledging graphics frames once, a quarter of the way through --seconds, for 3 s
    /// or until the host stops sending, then acknowledge them all: the report's window.w is the
    /// frames the host sends unacknowledged (W).
    #[arg(long, conflicts_with = "epoch")]
    window: bool,
    /// The capability sets to advertise, as a session of that profile would: text
    /// (AVC_DISABLED) or video (AVC allowed). The report's gfx.avc says whether the host allows
    /// AVC; a host that declines it isn't a failure.
    #[arg(long, value_name = "PROFILE", default_value = "text", value_parser = gfx::GfxProfile::parse_arg)]
    profile: gfx::GfxProfile,
    /// Print the report on stdout, one line, instead of the summary.
    #[arg(long)]
    json: bool,
    /// The probe itself, as `salsa rdp probe` runs it: it stores nothing.
    #[arg(long, hide = true)]
    sandboxed: bool,
    #[command(flatten)]
    state: StateArgs,
}

/// `--size WxH`, by `Open.size`'s rules.
fn parse_size(s: &str) -> Result<(u16, u16), String> {
    let bad = || {
        format!(
            "{s:?} isn't WxH with an even width and each side from {MIN_DESKTOP_SIDE} to \
             {MAX_DESKTOP_SIDE}"
        )
    };
    let side = |v: &str| {
        v.parse::<u16>()
            .ok()
            .filter(|n| (MIN_DESKTOP_SIDE..=MAX_DESKTOP_SIDE).contains(n))
    };
    let (w, h) = s.split_once('x').ok_or_else(bad)?;
    match (side(w), side(h)) {
        (Some(w), Some(h)) if w % 2 == 0 => Ok((w, h)),
        _ => Err(bad()),
    }
}

/// `salsa rdp`.
pub fn rdp(args: RdpArgs, default: impl FnOnce() -> Result<PathBuf>) -> ExitCode {
    let RdpCommand::Probe(args) = args.command;
    let result = if args.sandboxed {
        probe(&args, default)
    } else {
        probe_and_store(&args, default)
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("salsa rdp probe: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// The out directory: `--out`, or `rdp-probe-NAME` in the current directory.
fn out_dir(args: &ProbeArgs) -> PathBuf {
    args.out
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("rdp-probe-{}", args.name)))
}

/// Runs the probe as a child (`--sandboxed`, with this process's arguments, output and
/// directory), then stores what its report says it learnt, and exits as the child did. A report
/// that this child didn't write (one left from an earlier probe, the child having refused before
/// it opened its files) or of another target is ignored.
fn probe_and_store(
    args: &ProbeArgs,
    default: impl FnOnce() -> Result<PathBuf>,
) -> Result<ExitCode> {
    let state = args.state.resolve(default)?;
    let report = out_dir(args).join(REPORT);
    let started = std::time::SystemTime::now();
    let exe = std::env::current_exe().context("finding salsa's own binary")?;
    let status = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .arg("--sandboxed")
        .status()
        .context("starting the probe")?;
    let fresh = std::fs::metadata(&report)
        .and_then(|m| m.modified())
        .is_ok_and(|modified| modified >= started);
    if fresh {
        let text = std::fs::read_to_string(&report)
            .with_context(|| format!("reading {}", report.display()))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).with_context(|| format!("reading {}", report.display()))?;
        if value["target"].as_str() == Some(args.name.as_str()) {
            store_finding(&state, args, &value)?;
        }
    }
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}

/// Stores `report`'s finding for the target, for the address it probed, and says what is
/// stored now (not with `--json`, whose stdout is the report alone).
fn store_finding(state: &Path, args: &ProbeArgs, report: &serde_json::Value) -> Result<()> {
    let finding = Finding::of_report(report, args.epoch_profile.unwrap_or(args.profile));
    let (Some(host), Some(port)) = (
        report["host"].as_str(),
        report["port"].as_u64().and_then(|p| u16::try_from(p).ok()),
    ) else {
        return Ok(());
    };
    let legacy = finding.legacy == Some(true);
    let stored = Store::open(state)?
        .record_rdp_finding(&args.name, host, port, finding, salsa_control::store::now())
        .context("storing what the probe found")?;
    if args.json {
        return Ok(());
    }
    // xrdp hosts: whether it draws without the graphics pipeline, kept apart.
    if legacy {
        println!("stored for {}: {}", args.name, Readiness::LEGACY);
    }
    if let Some(stored) = stored {
        println!("stored for {}: {}", args.name, stored.summary());
    }
    Ok(())
}

/// The probe's files, opened before the sandbox: after it, nothing opens.
struct Files {
    report: File,
    png: File,
    record: Option<File>,
}

impl Files {
    /// Makes `dir` (0700) if it is missing, and its files (0600), replacing what they held.
    fn open(dir: &Path, record: bool) -> Result<Self> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("making {}", dir.display()))?;
        let open = |name: &str| -> Result<File> {
            let path = dir.join(name);
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .with_context(|| format!("opening {}", path.display()))?;
            // A file that was there keeps its mode otherwise.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("making {} private", path.display()))?;
            Ok(file)
        };
        Ok(Self {
            report: open(REPORT)?,
            png: open(PNG)?,
            record: record.then(|| open(RECORD)).transpose()?,
        })
    }
}

/// The target as a session's adapter gets it, and the vault secret its `password_ref` names,
/// bound to it as a session's must be.
fn target_and_secret(state: &Path, name: &str) -> Result<(Target, RdpTarget, NamedSecret)> {
    let Some(target) = Store::open(state)?.target(name)? else {
        bail!("no target named {name}");
    };
    if target.kind != TargetKind::Rdp {
        let kind = target.kind.as_str();
        let article = if kind.starts_with('v') { "a" } else { "an" };
        bail!("{name} is {article} {kind} target: the probe opens rdp targets");
    }
    // The probe logs in with vaulted NTLM credentials alone (and tls ones:
    // xrdp hosts), refusing the others before any audit entry or connection.
    if target.rdp.credentials == rdp_login::Credentials::Prompt {
        bail!(
            "{name} asks the person who opens it for an account; the probe logs in with vaulted \
             credentials only"
        );
    }
    if target.rdp.auth == rdp_login::Auth::Kerberos {
        bail!(
            "{name} logs in with Kerberos, which the probe doesn't yet: its sandbox can't reach \
             the KDC"
        );
    }
    let pin = target
        .cert_sha256()
        .and_then(validate::cert_sha256_bytes)
        .ok_or_else(|| anyhow!("{name} has no certificate pin"))?;
    let password_ref = target
        .password_ref
        .clone()
        .ok_or_else(|| anyhow!("{name} names no password_ref"))?;
    let secret = FileSecretStore::open(state)
        .and_then(|vault| vault.bound_to(name))
        .map_err(|e| anyhow!(e))?
        .into_iter()
        .find(|s| s.name == password_ref)
        .ok_or_else(|| anyhow!("no vault secret named {password_ref} is bound to {name}"))?;
    let (user, domain) = validate::rdp_user_domain(&target.ssh.user);
    let rdp = RdpTarget {
        host: target.ssh.host.clone(),
        port: target.ssh.port,
        user,
        domain,
        cert_sha256: pin,
    };
    Ok((target, rdp, secret))
}

/// Resolves the host and connects, within [`CONNECT_TIMEOUT`] in all.
fn connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let addrs = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("resolving {host}: {e}"))?;
    let mut last = format!("{host} resolves to no address");
    for addr in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!("connecting to {host}:{port}: timed out"));
        }
        match TcpStream::connect_timeout(&addr, left) {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last = format!("connecting to {addr}: {e}"),
        }
    }
    Err(last)
}

fn probe(args: &ProbeArgs, default: impl FnOnce() -> Result<PathBuf>) -> Result<ExitCode> {
    // 1. The target and its secret; then the directory and its files. A refusal comes before
    // anything is written or connected.
    let state = args.state.resolve_node(default)?;
    let (target, rdp, password) = target_and_secret(&state, &args.name)?;
    let dir = out_dir(args);
    let mut files = Files::open(&dir, args.record)?;

    // 2. The audit entry, then the connection.
    let event = Event::TargetProbed {
        host: rdp.host.clone(),
        port: rdp.port,
        record: args.record,
    };
    audit_now(&state, &target.name, &event)?;
    let started = Instant::now();
    let tcp = connect(&rdp.host, rdp.port);

    // 3. The sandbox, while this is the only thread: nothing from the target has been read yet.
    // If it can't be applied the probe stops, as an adapter does.
    let applied = salsa_sandbox::contained(Process::Probe)
        .and_then(|profile| profile.apply())
        .map_err(|e| anyhow!("the sandbox: {e}"))?;
    let sandbox = json!({
        "landlock": if applied.landlock_full { "full" } else { "partial" },
        "seccomp": true,
        "namespaces": applied.namespaces(),
    });

    // 4 and 5. Connect as a session does, and watch: every display message into the model.
    let mut model = Model::default();
    // A build without the H.264 decoder counts a host's views and draws none: what the probe
    // finds of AVC is for a lean session, whose H.264 only the browser decodes.
    model.count_h264 = !salsa_frame::h264::DECODES;
    let tap_error: Arc<Mutex<Option<String>>> = Arc::default();
    let watched = match tcp {
        Ok(tcp) => {
            let tap = files
                .record
                .take()
                .map(|file| recording_tap(file, tap_error.clone()))
                .transpose()?;
            let watch = Watch {
                target: rdp.clone(),
                password,
                auth: match target.rdp.auth {
                    rdp_login::Auth::Tls => salsa_ipc::RdpAuth::Tls,
                    _ => salsa_ipc::RdpAuth::Ntlm,
                },
                logon: target.rdp.logon,
                size: args.size,
                time: Duration::from_secs(args.seconds.into()),
                tap,
                epoch: args.epoch,
                profile: args.profile,
                epoch_profile: args.epoch_profile.unwrap_or(args.profile),
                window: args.window,
            };
            run_watch(tcp, started, watch, &mut model)?
        }
        Err(detail) => Watched::unopened(End::Failed((FailCode::TargetUnreachable, detail))),
    };
    if let Some(e) = tap_error.lock().ok().and_then(|mut slot| slot.take()) {
        bail!("writing {}: {e}", dir.join(RECORD).display());
    }

    // 6. The report and the PNG. A tls target's refused sign-in: all the host drew is xrdp's
    // Connection Log, which says nothing on the wire.
    let (ended, detail) = probe_end(&watched, model.picture());
    let picture = salsa_frame::picture_json(&model);
    let ms = |d: Option<Duration>| d.map(|d| d.as_millis() as u64);
    let report = json!({
        "target": target.name,
        "profile": args.profile.name(),
        "host": rdp.host,
        "port": rdp.port,
        "windows": watched.windows,
        "ended": ended,
        "detail": detail,
        "seconds": (watched.watched.as_secs_f64() * 1000.0).round() / 1000.0,
        "connect_ms": ms(watched.connect),
        "first_frame_ms": ms(watched.first_frame),
        "requested": [args.size.0, args.size.1],
        "desktop": watched.desktop.map(|(width, height)| json!({"width": width, "height": height})),
        "fps_max": watched.fps_max,
        "gfx": watched.gfx.as_ref().map(gfx::GfxCounts::json),
        "epoch": watched.epoch.as_ref().map(watch::EpochSeen::json),
        "window": watched.window.as_ref().map(watch::WindowSeen::json),
        "legacy": watched.legacy.as_ref().map(salsa_adapter::rdp::legacy::LegacyCounts::json),
        "decode_ms": model.decode_json(),
        "picture": picture,
        "sandbox": sandbox,
        "files": {"report": REPORT, "png": PNG, "record": args.record.then_some(RECORD)},
    });
    if !picture.is_null() {
        write_png(&mut files.png, &model)
            .with_context(|| format!("writing {}", dir.join(PNG).display()))?;
    }
    files
        .report
        .write_all(format!("{report}\n").as_bytes())
        .with_context(|| format!("writing {}", dir.join(REPORT).display()))?;

    let mut stdout = std::io::stdout().lock();
    if args.json {
        writeln!(stdout, "{report}")?;
    } else {
        let what = format!("{} ({}:{})", target.name, rdp.host, rdp.port);
        write!(stdout, "{}", watch::summary(&what, &report))?;
        let names = [Some(REPORT), Some(PNG), args.record.then_some(RECORD)];
        let paths: Vec<String> = names
            .into_iter()
            .flatten()
            .map(|name| dir.join(name).display().to_string())
            .collect();
        writeln!(stdout, "files: {}", paths.join(", "))?;
    }
    stdout.flush()?;
    if ended == "time" {
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("salsa rdp probe: {ended}: {}", detail.unwrap_or_default());
    Ok(ExitCode::FAILURE)
}

/// What a probe whose picture is xrdp's Connection Log says: the host refused its sign-in.
const REFUSED: &str =
    "the RDP host refused the sign-in: its picture is xrdp's Connection Log (login failed)";

/// The report's `ended` and `detail`: the watch's own, but `auth_failed` when it watched for its
/// time and its last picture is xrdp's Connection Log.
fn probe_end(
    watched: &Watched,
    picture: Option<&salsa_frame::model::Surface>,
) -> (&'static str, Option<String>) {
    if watched.end == End::Time && picture.is_some_and(salsa_frame::xrdp::log_window) {
        ("auth_failed", Some(REFUSED.to_owned()))
    } else {
        (watched.ended(), watched.detail())
    }
}

/// The relay's tap for `--record`: each message of the graphics channel into `file`, as a
/// `.sgfx` recording. The first failed write is kept, and nothing more is written.
fn recording_tap(file: File, error: Arc<Mutex<Option<String>>>) -> Result<gfx::Tap> {
    let mut writer = Some(sgfx::Writer::new(file).context("starting the recording")?);
    Ok(Box::new(move |message: &[u8]| {
        if let Some(w) = &mut writer
            && let Err(e) = w.record(message)
        {
            writer = None;
            if let Ok(mut slot) = error.lock() {
                *slot = Some(e.to_string());
            }
        }
    }))
}

/// The watch, on a current-thread runtime made after the sandbox: it starts no thread.
fn run_watch(tcp: TcpStream, started: Instant, watch: Watch, model: &mut Model) -> Result<Watched> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("a runtime for the probe")?;
    let watched = runtime.block_on(async {
        tcp.set_nonblocking(true).context("the connected socket")?;
        let tcp = tokio::net::TcpStream::from_std(tcp).context("the connected socket")?;
        let mut display = |m: &salsa_proto::display::DisplayMessage| {
            model.apply(m).map(|_| ()).map_err(|e| e.to_string())
        };
        anyhow::Ok(watch::watch(tcp, started, watch, &mut display).await)
    });
    runtime.shutdown_timeout(Duration::from_millis(100));
    watched
}

/// The model's picture as an 8-bit RGB PNG.
fn write_png(file: &mut File, model: &Model) -> Result<()> {
    let picture = model.picture().ok_or_else(|| anyhow!("no picture"))?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        picture.width.into(),
        picture.height.into(),
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&picture.rgb())?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// A picture `salsa rdp probe` saved on xrdp hosts, from `testdata/rdp/xrdp`.
    fn xrdp_picture(name: &str) -> salsa_frame::model::Surface {
        let path = format!(
            "{}/../../testdata/rdp/xrdp/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let file = File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut reader = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .unwrap();
        let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgb).unwrap();
        let pixels = rgb[..info.buffer_size()]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|px| [px[0], px[1], px[2], 255])
            .collect();
        salsa_frame::model::Surface {
            id: 0,
            width: u16::try_from(info.width).unwrap(),
            height: u16::try_from(info.height).unwrap(),
            pixels,
        }
    }

    /// A tls target's refused sign-in: a probe that
    /// watched for its time and ends on xrdp's Connection Log ends `auth_failed`; on a desktop,
    /// or after an end of its own, it says what the watch said.
    #[test]
    fn a_probe_that_ends_on_xrdps_log_window_ends_auth_failed() {
        let time = Watched::unopened(End::Time);
        for name in ["refused-0.9.png", "refused-0.10.png"] {
            let (ended, detail) = probe_end(&time, Some(&xrdp_picture(name)));
            assert_eq!((ended, detail.as_deref()), ("auth_failed", Some(REFUSED)));
        }
        let desktop = xrdp_picture("desktop-0.9.png");
        assert_eq!(probe_end(&time, Some(&desktop)), ("time", None));
        assert_eq!(probe_end(&time, None), ("time", None));
        let closed = Watched::unopened(End::Closed);
        let refused = xrdp_picture("refused-0.9.png");
        assert_eq!(probe_end(&closed, Some(&refused)).0, "target_closed");
    }

    fn probe(args: &[&str]) -> Result<ProbeArgs, clap::Error> {
        #[derive(Parser)]
        struct Wrap {
            #[command(flatten)]
            probe: ProbeArgs,
        }
        Wrap::try_parse_from(std::iter::once("probe").chain(args.iter().copied())).map(|w| w.probe)
    }

    #[test]
    fn epoch_profile_needs_epoch_and_not_window() {
        assert!(probe(&["h", "--epoch", "--epoch-profile", "video"]).is_ok());
        // clap skips `requires = "epoch"` once --window, which conflicts with --epoch, is given:
        // without its own conflict the profile was accepted and ignored.
        for bad in [
            &["h", "--epoch-profile", "video"][..],
            &["h", "--window", "--epoch-profile", "video"],
            &["h", "--window", "--epoch"],
        ] {
            assert!(probe(bad).is_err(), "{bad:?}");
        }
        assert!(probe(&["h", "--window"]).is_ok());
    }

    /// The lab's Server 2025, probed as Text after its
    /// Video probe, answered the re-advertise with a confirm and then a `ResetGraphics` of its own.
    /// The person reads what is stored, not that it reset; another host's reset is one.
    #[test]
    fn a_windows_host_s_own_reset_is_no_in_channel_reset() {
        let epoch = json!({"readvertised_ms": 5000.0, "confirm_ms": 180.0, "caps": "10.7",
            "reset": true, "repaint_ms": 618.0, "profile": "text", "avc": false});
        let mut report = json!({"profile": "text", "windows": true,
            "gfx": {"avc": false, "h264": {"views": 0}}, "epoch": epoch, "ended": "time"});
        assert_eq!(
            Finding::of_report(&report, gfx::GfxProfile::Text).reset_text,
            Some(false)
        );
        let line = |report: &serde_json::Value| {
            watch::summary("win", report)
                .lines()
                .find(|l| l.starts_with("epoch: "))
                .map(str::to_owned)
        };
        assert_eq!(
            line(&report).as_deref(),
            Some(
                "epoch: no in-channel reset (10.7 confirmed; the reset that followed, repainted \
                 in 618 ms, was Windows' own)"
            )
        );
        report["windows"] = json!(false);
        assert_eq!(
            Finding::of_report(&report, gfx::GfxProfile::Text).reset_text,
            Some(true)
        );
        assert_eq!(
            line(&report).as_deref(),
            Some("epoch: reset in-channel (10.7), repainted in 618 ms")
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1024x768"), Ok((1024, 768)));
        assert_eq!(parse_size("200x201"), Ok((200, 201)));
        assert_eq!(parse_size("8192x8192"), Ok((8192, 8192)));
        for bad in [
            "1023x768",
            "198x768",
            "1024x199",
            "8194x768",
            "1024",
            "axb",
            "1024x768x1",
        ] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }
}
