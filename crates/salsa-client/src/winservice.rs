//! The client as a Windows service: the thin wrapper
//! over Win32 that runs [`crate::service`]'s rules, through safe crates (the workspace forbids
//! unsafe code): `windows-service` talks to the service manager, `win-custody` starts the helper
//! as LocalSystem in the console's session and carries its output over a named pipe, and `winsafe`
//! follows the input desktop ([`crate::windows`]). Three processes:
//!
//! - **`service`**, run by the service manager as LocalSystem in session 0: it starts the helper
//!   in the console's session, and starts it again when the console moves or the helper exits
//!   ([`crate::service::Watch`]). It keeps the log (`client.log` beside the enrolment), and sends
//!   the secure attention sequence when the helper asks.
//! - **`session`**, the helper the service starts on `winsta0\winlogon` with its own token moved to
//!   the console's session. A child in another session inherits no handles, so it starts the
//!   client itself, in a job that ends with it, and passes its output to the service over the
//!   pipe [`PIPE`], which only LocalSystem may open.
//! - **`console`**, the client as `run` is, but for following the input desktop and asking the
//!   service for Ctrl+Alt+Del ([`crate::windows::following`]).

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
    /// Ends it, and with it the client it started (their job ends with it).
    fn end(self) {
        let _ = self.0.terminate(0);
        let _ = self.0.wait(Some(Duration::from_secs(5)));
    }
}

/// Keeps a helper in the console's session until the service is stopped, or the helper says the
/// computer was removed ([`Next::Remove`]) or replaced ([`Next::Stop`]).
fn supervise(config: &Path, log: &Log, stop: &mpsc::Receiver<()>) -> Next {
    let mut watch = Watch::default();
    let mut helper: Option<Helper> = None;
    loop {
        match stop.recv_timeout(service::LOOK) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(helper) = helper.take() {
                    helper.end();
                }
                return Next::Stop;
            }
        }
        let now = Instant::now();
        if let Some(code) = helper.as_ref().and_then(|h| h.0.exit_code().ok().flatten()) {
            helper = None;
            log.line(&format!("salsa-client: the client exited ({code})"));
            match watch.exited(code, now) {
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
        match watch.next(now, win_custody::active_console_session_id()) {
            Next::Start(session) => match start_helper(config, session) {
                Ok(started) => {
                    log.line(&format!(
                        "salsa-client: the client started in the console's session {session}"
                    ));
                    helper = Some(started);
                    watch.started(session, now);
                }
                Err(e) => {
                    log.line(&format!(
                        "salsa-client: starting the client in session {session}: {e}"
                    ));
                    watch.start_failed(now);
                }
            },
            Next::End => {
                if let Some(helper) = helper.take() {
                    helper.end();
                }
                log.line("salsa-client: the console moved to another session");
                watch.ended();
            }
            _ => {}
        }
    }
}

/// `salsa-client session` as LocalSystem in `session`, on Winlogon's desktop.
fn start_helper(config: &Path, session: u32) -> std::io::Result<Helper> {
    let program = std::env::current_exe()?;
    let mut token = PrimaryToken::duplicate_current_process()?;
    token.set_session_id(session)?;
    let mut launch = Launch::new(program);
    launch
        .args([
            OsStr::new("session"),
            OsStr::new("--config"),
            config.as_os_str(),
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

/// `salsa-client session`: the helper in the console's session. It starts the client
/// (`console`) in a job that ends with it, and passes each line it prints to the service.
pub fn session(config: &Path) -> ExitCode {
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
    match run_console(config, &say) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            say(&format!("salsa-client: the helper: {e:#}"));
            ExitCode::FAILURE
        }
    }
}

fn run_console(config: &Path, say: &dyn Fn(&str)) -> Result<u32> {
    let program = std::env::current_exe().context("finding this program")?;
    let job = Job::create(&JobLimits::new().kill_on_close(true)).context("making a job")?;
    let (reader, writer) = std::io::pipe().context("making a pipe")?;
    let child = {
        let mut launch = Launch::new(program);
        launch
            .args([
                OsStr::new("console"),
                OsStr::new("--config"),
                config.as_os_str(),
            ])
            .stdout(&writer)
            .stderr(&writer);
        launch.spawn_in_job(&job).context("starting the client")?
    };
    // Its own copy alone holds the pipe open now.
    drop(writer);
    for line in BufReader::new(reader).lines() {
        match line {
            Ok(line) => say(&line),
            Err(_) => break,
        }
    }
    child.wait(None).context("waiting for the client")?;
    let code = child
        .exit_code()
        .context("the client's exit code")?
        .unwrap_or(1);
    Ok(code)
}
