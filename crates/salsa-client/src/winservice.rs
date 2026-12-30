//! The client as a Windows service: the thin wrapper
//! over Win32 that runs [`crate::service`]'s rules, through safe crates (the workspace forbids
//! unsafe code): `windows-service` talks to the service manager, `win-custody` starts the helper
//! as LocalSystem in the console's session and makes the named pipes, and `winsafe`
//! follows the input desktop ([`crate::windows`]). Four processes:
//!
//! - **`service`**, run by the service manager as LocalSystem in session 0: it starts the client
//!   beside it and the helper in the console's session, and each again when it exits, or the
//!   console moves ([`crate::service::Watch`]). It keeps the log (`client.log` beside the
//!   enrolment), and sends the secure attention sequence when the helper asks.
//! - **`link`**, the client as `run` is, in session 0, where no sign-in or sign-out ends it: its
//!   sessions go on while the console moves. It reads the screen and types through the helper
//!   ([`crate::remote`]), over a pipe it makes.
//! - **`session`**, the helper the service starts on `winsta0\winlogon` with its own token moved to
//!   the console's session. A child in another session inherits no handles, so it starts
//!   `console` itself, in a job that ends with it, and passes its output to the service over the
//!   pipe [`PIPE`], which only LocalSystem may open.
//! - **`console`**, which serves the console's screen and input to `link`, following the input
//!   desktop and asking the service for Ctrl+Alt+Del ([`crate::windows::following`]).
//!
//! The pipe between `link` and `console` has a name of its own for each `link`, which nobody can
//! guess and take first, and only LocalSystem may open it: the screen and what is typed cross it.
//! `console` ends with its connection rather than open that name again, which is free by then.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use win_custody::{
    Job, JobLimits, Launch, PipeAccess, PipeClient, PipeDirection, PipeError, PipeServer, PipeWait,
    PrimaryToken, Process, SecurityDescriptor,
};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::remote::{self, Pipe};
use crate::service::{self, Next, Watch};

/// The pipe the helper's output comes to the service on.
const PIPE: &str = r"\\.\pipe\SalsaClient";
/// LocalSystem alone may open it.
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)";
/// A console program started with no console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `%SystemRoot%\System32\NAME`: a bare name is looked for in this program's directory first.
fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

fn known_dir(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .map_or_else(|| PathBuf::from(default), PathBuf::from)
        .join("Salsa")
}

/// `%ProgramData%\Salsa\client.json`: the service's enrolment.
pub fn default_config() -> PathBuf {
    known_dir("ProgramData", r"C:\ProgramData").join("client.json")
}

/// The service's log, beside its enrolment.
fn log_path(config: &Path) -> PathBuf {
    config.with_file_name("client.log")
}

/// Before `enrol --service` sends anything: run as an administrator, the enrolment's folder left
/// to LocalSystem and administrators, so that its token is never readable by others, and the
/// service stopped if it is installed and running. Else the new enrolment shuts out its client's
/// link, and that client deletes the enrolment it takes to be its own: the new one, in the same
/// file. Whether it stopped the service, which [`resume`] starts again if the enrolment fails.
pub fn prepare(config: &Path) -> Result<bool> {
    if !win_custody::is_elevated().context("reading this process's elevation")? {
        bail!(
            "--service installs a Windows service: run the command as an administrator (in \
             PowerShell or a Command Prompt opened with Run as administrator)"
        );
    }
    let dir = config
        .parent()
        .context("the enrolment's file has no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    // A link (or a junction) someone put there would take the enrolment, and its ACL, elsewhere.
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!(
            "{} is a link to another folder: delete it, and run the command again",
            dir.display()
        );
    }
    for args in service::acl_args(&dir.to_string_lossy()) {
        let out = Command::new(system32("icacls.exe"))
            .args(&args)
            .output()
            .context("running icacls.exe")?;
        if !out.status.success() {
            bail!(
                "icacls.exe {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stdout).trim()
            );
        }
    }
    let running = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|m| {
            m.open_service(
                service::NAME,
                ServiceAccess::QUERY_STATUS | ServiceAccess::STOP,
            )
        })
        .ok()
        .filter(|svc| {
            svc.query_status()
                .is_ok_and(|status| status.current_state != ServiceState::Stopped)
        });
    Ok(running.map(|svc| stop(&svc)).is_some())
}

/// Starts the service again that [`prepare`] stopped, when the enrolment failed: the computer
/// keeps the enrolment it had.
pub fn resume() {
    let started = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|m| m.open_service(service::NAME, ServiceAccess::START))
        .and_then(|svc| svc.start(&[] as &[&OsStr]));
    match started {
        Ok(()) => eprintln!("salsa-client: the service SalsaClient runs again, as it was"),
        Err(e) => eprintln!("salsa-client: starting the service SalsaClient again: {e}"),
    }
}

/// After `enrol --service`: the program copied to `%ProgramFiles%\Salsa`, where only
/// administrators write (the service runs it as LocalSystem), the service made or changed and
/// started, and the policy that lets it send Ctrl+Alt+Del. The program and the log.
pub fn install(config: &Path) -> Result<(PathBuf, PathBuf)> {
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .context("opening the service manager")?;
    let access = ServiceAccess::QUERY_STATUS
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::CHANGE_CONFIG;
    let existing = manager.open_service(service::NAME, access).ok();
    if let Some(running) = &existing {
        // Its program is replaced next.
        stop(running);
    }
    let program = copy_program()?;
    let info = ServiceInfo {
        name: service::NAME.into(),
        display_name: service::DISPLAY.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: program.clone(),
        launch_arguments: vec!["service".into(), "--config".into(), config.into()],
        dependencies: vec![],
        account_name: None,
        account_password: None,
    };
    let svc = match existing {
        Some(svc) => {
            svc.change_config(&info)
                .context("changing the service SalsaClient")?;
            svc
        }
        None => manager
            .create_service(&info, access)
            .context("making the service SalsaClient")?,
    };
    if let Err(e) = svc.set_description(service::DESCRIPTION) {
        eprintln!("salsa-client: the service's description: {e}");
    }
    let restart = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(5),
    };
    if let Err(e) = svc.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 3600)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart.clone(), restart.clone(), restart]),
    }) {
        eprintln!("salsa-client: the service's restart on failure: {e}");
    }
    allow_sas()?;
    svc.start(&[] as &[&OsStr])
        .context("starting the service SalsaClient")?;
    // This account's own client, if it was enrolled before, no longer starts at its logon: the
    // service serves the screen.
    crate::windows::stop_at_logon();
    Ok((program, log_path(config)))
}

/// Stops the service and waits for it, up to 30 s.
fn stop(svc: &windows_service::service::Service) {
    let _ = svc.stop();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        match svc.query_status() {
            Ok(status) if status.current_state != ServiceState::Stopped => {
                std::thread::sleep(Duration::from_millis(250));
            }
            _ => return,
        }
    }
}

/// This program, copied where the service runs it: its bytes alone, as the Run key's copy is.
fn copy_program() -> Result<PathBuf> {
    let me = std::env::current_exe().context("finding this program")?;
    let dir = known_dir("ProgramFiles", r"C:\Program Files");
    let kept = dir.join("salsa-client.exe");
    if me == kept {
        return Ok(me);
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    // Not run from where it was saved: any account may write there.
    std::fs::read(&me)
        .and_then(|bytes| std::fs::write(&kept, bytes))
        .with_context(|| format!("copying this program to {}", kept.display()))?;
    Ok(kept)
}

/// Lets services send the secure attention sequence (`SoftwareSASGeneration`), keeping what it
/// allows already.
fn allow_sas() -> Result<()> {
    let reg = || Command::new(system32("reg.exe"));
    let query = reg()
        .args([
            "query",
            service::SAS_POLICY_KEY,
            "/v",
            service::SAS_POLICY_VALUE,
        ])
        .output()
        .context("running reg.exe")?;
    let text = String::from_utf8_lossy(&query.stdout);
    let Some(value) = service::sas_policy(query.status.success().then_some(&*text)) else {
        return Ok(());
    };
    let out = reg()
        .args([
            "add",
            service::SAS_POLICY_KEY,
            "/v",
            service::SAS_POLICY_VALUE,
            "/t",
            "REG_DWORD",
            "/d",
            &value.to_string(),
            "/f",
        ])
        .output()
        .context("running reg.exe")?;
    if !out.status.success() {
        bail!(
            "reg.exe add {} /v {}: {}",
            service::SAS_POLICY_KEY,
            service::SAS_POLICY_VALUE,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// The service's log: lines with the time, moved to `client.log.old` past [`service::LOG_MAX`].
#[derive(Clone)]
struct Log(Arc<Mutex<PathBuf>>);

impl Log {
    fn line(&self, text: &str) {
        let Ok(path) = self.0.lock() else { return };
        if std::fs::metadata(&*path).is_ok_and(|m| m.len() > service::LOG_MAX) {
            let _ = std::fs::rename(&*path, path.with_extension("log.old"));
        }
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&*path)
        {
            let _ = writeln!(file, "{} {text}\r", service::utc(secs));
        }
    }
}

/// The enrolment the service was started with, for its main function.
static CONFIG: OnceLock<PathBuf> = OnceLock::new();

define_windows_service!(ffi_service_main, service_main);

/// `salsa-client service`: what the service manager runs.
pub fn dispatch(config: PathBuf) -> ExitCode {
    let _ = CONFIG.set(config);
    match service_dispatcher::start(service::NAME, ffi_service_main) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!(
                "salsa-client: `service` is for Windows' service manager to run ({e}); \
                 `enrol --service` installs it"
            );
            ExitCode::FAILURE
        }
    }
}

fn service_main(_arguments: Vec<OsString>) {
    let Some(config) = CONFIG.get() else { return };
    let log = Log(Arc::new(Mutex::new(log_path(config))));
    if let Err(e) = serve(config, &log) {
        log.line(&format!("salsa-client: the service: {e:#}"));
    }
}

fn serve(config: &Path, log: &Log) -> Result<()> {
    let (stop_tx, stop_rx) = mpsc::channel();
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop_tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let status = service_control_handler::register(service::NAME, handler)
        .context("registering with the service manager")?;
    let set = |state, accepted| {
        status.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: accepted,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::from_secs(10),
            process_id: None,
        })
    };
    set(
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
    )?;
    log.line(&format!(
        "salsa-client: the service started, with {}",
        config.display()
    ));
    listen(log.clone());
    let end = supervise(config, log, &stop_rx);
    set(ServiceState::StopPending, ServiceControlAccept::empty())?;
    if end == Next::Remove {
        let deleted = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .and_then(|m| m.open_service(service::NAME, ServiceAccess::DELETE))
            .and_then(|svc| svc.delete());
        match deleted {
            Ok(()) => log.line("salsa-client: the service SalsaClient is deleted"),
            Err(e) => log.line(&format!(
                "salsa-client: deleting the service SalsaClient: {e}"
            )),
        }
    }
    log.line("salsa-client: the service stopped");
    set(ServiceState::Stopped, ServiceControlAccept::empty())?;
    Ok(())
}

/// The helper the service started.
struct Helper(Process);

impl Helper {
    /// Ends it, and with it the `console` it started (their job ends with it).
    fn end(self) {
        let _ = self.0.terminate(0);
        let _ = self.0.wait(Some(Duration::from_secs(5)));
    }
}

/// The client the service runs in its own session.
struct Client {
    process: Process,
    /// Ends the client with the service, however that ends.
    _job: Job,
    /// The pipe it reads the console's screen over, which its helper is told.
    screen: String,
}

/// Starts `salsa-client link`, whose output goes to the log.
fn start_client(config: &Path, log: &Log) -> Result<Client> {
    use ring::rand::SecureRandom as _;
    let mut random = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| anyhow::anyhow!("the system gave no random bytes"))?;
    let screen = format!(r"\\.\pipe\SalsaClient-{:032x}", u128::from_be_bytes(random));
    let (process, job, reader) = start_part("link", config, &screen)?;
    let log = log.clone();
    std::thread::Builder::new()
        .name("salsa-client-log".into())
        .spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                log.line(&line);
            }
        })
        .context("reading the client's output")?;
    Ok(Client {
        process,
        _job: job,
        screen,
    })
}

/// Starts this program again as `part`, in a job that ends with this process, with its output on
/// the pipe returned.
fn start_part(
    part: &str,
    config: &Path,
    screen: &str,
) -> Result<(Process, Job, std::io::PipeReader)> {
    let program = std::env::current_exe().context("finding this program")?;
    let job = Job::create(&JobLimits::new().kill_on_close(true)).context("making a job")?;
    let (reader, writer) = std::io::pipe().context("making a pipe")?;
    let mut launch = Launch::new(program);
    launch
        .args([
            OsStr::new(part),
            OsStr::new("--config"),
            config.as_os_str(),
            OsStr::new("--screen"),
            OsStr::new(screen),
        ])
        .stdout(&writer)
        .stderr(&writer);
    // The writers here go as this returns: the child's own copy alone holds the pipe open.
    let child = launch
        .spawn_in_job(&job)
        .with_context(|| format!("starting {part}"))?;
    Ok((child, job, reader))
}

/// Keeps the client running, and a helper in the console's session, until the service is stopped,
/// or the client says the computer was removed ([`Next::Remove`]) or replaced ([`Next::Stop`]).
fn supervise(config: &Path, log: &Log, stop: &mpsc::Receiver<()>) -> Next {
    let (mut client_watch, mut watch) = (Watch::default(), Watch::default());
    let mut client: Option<Client> = None;
    let mut helper: Option<Helper> = None;
    let end = |helper: &mut Option<Helper>| {
        if let Some(helper) = helper.take() {
            helper.end();
        }
    };
    loop {
        match stop.recv_timeout(service::LOOK) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                end(&mut helper);
                return Next::Stop;
            }
        }
        let now = Instant::now();
        if let Some(code) = client
            .as_ref()
            .and_then(|c| c.process.exit_code().ok().flatten())
        {
            client = None;
            // It serves that client alone.
            end(&mut helper);
            watch.ended();
            log.line(&format!("salsa-client: the client exited ({code})"));
            match client_watch.exited(code, now) {
                Next::Remove => {
                    log.line(
                        "salsa-client: this computer was removed from Salsa: the service \
                         deletes itself",
                    );
                    return Next::Remove;
                }
                Next::Stop => {
                    log.line(
                        "salsa-client: another client took this enrolment's link: the service \
                         stops",
                    );
                    return Next::Stop;
                }
                _ => {}
            }
        }
        if let Next::Start(_) = client_watch.next(now, Some(0)) {
            match start_client(config, log) {
                Ok(started) => {
                    client = Some(started);
                    client_watch.started(0, now);
                }
                Err(e) => {
                    log.line(&format!("salsa-client: starting the client: {e:#}"));
                    client_watch.start_failed(now);
                }
            }
        }
        let Some(client) = &client else { continue };
        if let Some(code) = helper.as_ref().and_then(|h| h.0.exit_code().ok().flatten()) {
            helper = None;
            log.line(&format!(
                "salsa-client: the console's helper exited ({code})"
            ));
            // Whatever its code: the client alone knows of a removal.
            watch.exited(1, now);
        }
        match watch.next(now, win_custody::active_console_session_id()) {
            Next::Start(session) => match start_helper(config, session, &client.screen) {
                Ok(started) => {
                    log.line(&format!(
                        "salsa-client: serving the console's session {session}"
                    ));
                    helper = Some(started);
                    watch.started(session, now);
                }
                Err(e) => {
                    log.line(&format!(
                        "salsa-client: starting the helper in session {session}: {e}"
                    ));
                    watch.start_failed(now);
                }
            },
            Next::End => {
                end(&mut helper);
                log.line("salsa-client: the console moved to another session");
                watch.ended();
            }
            _ => {}
        }
    }
}

/// `salsa-client session` as LocalSystem in `session`, on Winlogon's desktop.
fn start_helper(config: &Path, session: u32, screen: &str) -> std::io::Result<Helper> {
    let program = std::env::current_exe()?;
    let mut token = PrimaryToken::duplicate_current_process()?;
    token.set_session_id(session)?;
    let mut launch = Launch::new(program);
    launch
        .args([
            OsStr::new("session"),
            OsStr::new("--config"),
            config.as_os_str(),
            OsStr::new("--screen"),
            OsStr::new(screen),
        ])
        .as_user(&token)
        .desktop(r"winsta0\winlogon");
    Ok(Helper(launch.spawn()?))
}

/// Reads the helpers' output from [`PIPE`], one helper after another, into the log, and sends
/// Ctrl+Alt+Del when one asks ([`service::SAS_LINE`]).
fn listen(log: Log) {
    let server = SecurityDescriptor::from_sddl(PIPE_SDDL)
        .and_then(|descriptor| PipeServer::create(PIPE, PipeDirection::Inbound, &descriptor));
    let server = match server {
        Ok(server) => server,
        Err(e) => {
            log.line(&format!(
                "salsa-client: making {PIPE}: {e}; the client's output and Ctrl+Alt+Del are lost"
            ));
            return;
        }
    };
    let long = Duration::from_secs(24 * 3600);
    let spawned = std::thread::Builder::new()
        .name("salsa-pipe".into())
        .spawn(move || {
            loop {
                match server.connect(&PipeWait::within(long)) {
                    Ok(()) => {}
                    Err(PipeError::TimedOut) => continue,
                    Err(e) => {
                        log.line(&format!("salsa-client: {PIPE}: {e}"));
                        std::thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                }
                let mut pending = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    match server.read(&mut buffer, &PipeWait::within(long)) {
                        Ok(0) => break,
                        Ok(n) => pending.extend_from_slice(&buffer[..n]),
                        Err(PipeError::TimedOut) => continue,
                        Err(_) => break,
                    }
                    while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=end).collect();
                        let line = String::from_utf8_lossy(&line);
                        let line = line.trim_end();
                        log.line(line);
                        if line == service::SAS_LINE {
                            send_sas(&log);
                        }
                    }
                }
                let _ = server.disconnect();
            }
        });
    if let Err(e) = spawned {
        eprintln!("salsa-client: {e}");
    }
}

/// `SendSAS(FALSE)`, through PowerShell, one at a time.
fn send_sas(log: &Log) {
    static SENDING: AtomicBool = AtomicBool::new(false);
    if SENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let log = log.clone();
    let spawned = std::thread::Builder::new()
        .name("salsa-sas".into())
        .spawn(move || {
            let out = Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"))
                .args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-EncodedCommand",
                    &service::encoded_command(service::SAS_SCRIPT),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            match out {
                Ok(out) if out.status.success() => {
                    log.line("salsa-client: the secure attention sequence was sent");
                }
                Ok(out) => log.line(&format!(
                    "salsa-client: sending the secure attention sequence: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
                Err(e) => log.line(&format!(
                    "salsa-client: sending the secure attention sequence (powershell.exe): {e}"
                )),
            }
            SENDING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        SENDING.store(false, Ordering::Release);
    }
}

/// `salsa-client session`: the helper in the console's session. It starts `console` in a job that
/// ends with it, and passes each line it prints to the service.
pub fn session(config: &Path, screen: &str) -> ExitCode {
    let pipe = PipeClient::open(
        PIPE,
        PipeAccess::Write,
        Instant::now() + Duration::from_secs(10),
        Duration::from_millis(100),
    )
    .ok();
    let say = |line: &str| {
        if let Some(pipe) = &pipe {
            let _ = pipe.write_all(
                format!("{line}\n").as_bytes(),
                &PipeWait::within(Duration::from_secs(5)),
            );
        }
    };
    match run_console(config, screen, &say) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            say(&format!("salsa-client: the helper: {e:#}"));
            ExitCode::FAILURE
        }
    }
}

fn run_console(config: &Path, screen: &str, say: &dyn Fn(&str)) -> Result<u32> {
    let (child, _job, reader) = start_part("console", config, screen)?;
    for line in BufReader::new(reader).lines() {
        match line {
            Ok(line) => say(&line),
            Err(_) => break,
        }
    }
    child.wait(None).context("waiting for the console's part")?;
    let code = child
        .exit_code()
        .context("the console part's exit code")?
        .unwrap_or(1);
    Ok(code)
}

/// How long either end waits for the other in the middle of a message.
const PIPE_WAIT: Duration = Duration::from_secs(5);

/// The client's end of the pipe to the console, disconnected as it is dropped.
struct ToConsole(Arc<PipeServer>);

impl Drop for ToConsole {
    fn drop(&mut self) {
        let _ = self.0.disconnect();
    }
}

impl Pipe for ToConsole {
    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        fill(buf, |buf| self.0.read(buf, &PipeWait::within(PIPE_WAIT)))
    }
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.0
            .write_all(buf, &PipeWait::within(PIPE_WAIT))
            .map_err(failed)
    }
}

/// The console's end, which waits for a request as long as it takes.
struct ToClient(PipeClient);

impl Pipe for ToClient {
    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        let long = Duration::from_secs(24 * 3600);
        fill(buf, |buf| {
            loop {
                match self.0.read(buf, &PipeWait::within(long)) {
                    Err(PipeError::TimedOut) => {}
                    read => return read,
                }
            }
        })
    }
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.0
            .write_all(buf, &PipeWait::within(PIPE_WAIT))
            .map_err(failed)
    }
}

fn failed(e: PipeError) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

fn fill(
    buf: &mut [u8],
    mut read: impl FnMut(&mut [u8]) -> Result<usize, PipeError>,
) -> std::io::Result<()> {
    let mut at = 0;
    while at < buf.len() {
        match read(&mut buf[at..]).map_err(failed)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => at += n,
        }
    }
    Ok(())
}

/// The console, as the service's client reaches it.
static HELPER: OnceLock<remote::Helper> = OnceLock::new();

/// The console's helper, in the service's client alone.
pub fn helper() -> Option<&'static remote::Helper> {
    HELPER.get()
}

/// `salsa-client link`: from now on this computer's screen is the one its helper serves over the
/// pipe `screen`, which this makes.
pub fn reach_console(screen: &str) -> Result<()> {
    /// Room for a few rows of a large screen.
    const BUFFER: u32 = 1024 * 1024;
    let server = SecurityDescriptor::from_sddl(PIPE_SDDL)
        .and_then(|descriptor| {
            PipeServer::create_with_buffers(
                screen,
                PipeDirection::Duplex,
                &descriptor,
                4096,
                BUFFER,
            )
        })
        .with_context(|| format!("making {screen}"))?;
    let server = Arc::new(server);
    let _ = HELPER.set(remote::Helper::new(move |wait| {
        server.connect(&PipeWait::within(wait)).map_err(failed)?;
        Ok(Box::new(ToConsole(server.clone())))
    }));
    Ok(())
}

/// `salsa-client console`: serves the console's screen and input to the client over the pipe
/// `screen`, until that ends.
pub fn console(screen: &str) -> ExitCode {
    crate::windows::dpi_aware();
    crate::windows::following();
    let opened = PipeClient::open(
        screen,
        PipeAccess::ReadWrite,
        Instant::now() + Duration::from_secs(10),
        Duration::from_millis(50),
    );
    match opened {
        Ok(pipe) => {
            let e = remote::serve(&mut ToClient(pipe), || {
                crate::windows::OwnScreen::new().map(|s| Box::new(s) as _)
            });
            eprintln!("salsa-client: the client's pipe ended: {e}");
        }
        Err(e) => eprintln!("salsa-client: reaching the client: {e}"),
    }
    ExitCode::FAILURE
}
