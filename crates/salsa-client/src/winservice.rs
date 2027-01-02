//! The client as a Windows service: the thin wrapper
//! over Win32 that runs [`crate::service`]'s rules, through safe crates (the workspace forbids
//! unsafe code): `windows-service` talks to the service manager, `win-custody` starts the helper
//! as LocalSystem in the console's session and makes the named pipes, and `winsafe`
//! follows the input desktop ([`crate::windows`]). Its processes:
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
//! - **`files`**, one for each stream of files: a file server as the person signed in at the
//!   console, started with that person's own token, so Windows itself holds it to their rights
//!   ([`files`], [`crate::files`]). `link` makes its pipe and asks the service for it
//!   ([`answer_asks`]): a process in a job, as `link` is, can't start one in another session, and
//!   the one that reads the network is given no leave to start any outside its job. Each is in a
//!   job the service holds, and ends with its stream, with `link`, with the service, and when the
//!   console moves to another session. While the service has heard from Windows that the screen is
//!   locked it starts none, and those that run begin nothing new ([`Screens`]).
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
    Job, JobLimits, Launch, NamedMutex, PipeAccess, PipeClient, PipeDirection, PipeError,
    PipeServer, PipeWait, PrimaryToken, Process, ProcessAccess, SecurityDescriptor,
};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType, SessionChangeReason,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::files::person::each_second;
use crate::remote::{self, Pipe};
use crate::service::{self, Heard, LockedSessions, Next, Watch};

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

/// Before `enrol --service` sends anything, or `run --service` changes what is saved: run as an administrator, the enrolment's folder left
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

/// After `enrol --service` or `run --service`: the program copied to `%ProgramFiles%\Salsa`, where only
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
    // However its path was typed: the service's own copy can't be written while it runs here.
    let same = |a: &Path, b: &Path| Some(a.canonicalize().ok()? == b.canonicalize().ok()?);
    if same(&me, &kept) == Some(true) {
        return Ok(kept);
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
    let screens = Screens::default();
    let hears = screens.clone();
    let handler = move |control| match control {
        ServiceControl::SessionChange(change) => {
            let what = match change.reason {
                SessionChangeReason::SessionLock => Some(Heard::Locked),
                SessionChangeReason::SessionUnlock
                | SessionChangeReason::SessionLogon
                | SessionChangeReason::SessionLogoff
                | SessionChangeReason::SessionTerminate => Some(Heard::Open),
                _ => None,
            };
            if let Some(what) = what {
                hears.heard(change.notification.session_id, what);
            }
            ServiceControlHandlerResult::NoError
        }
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
        ServiceControlAccept::STOP
            | ServiceControlAccept::SHUTDOWN
            | ServiceControlAccept::SESSION_CHANGE,
    )?;
    log.line(&format!(
        "salsa-client: the service started, with {}",
        config.display()
    ));
    listen(log.clone());
    let end = supervise(config, log, &screens, &stop_rx);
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
    process: Arc<Process>,
    /// Ends the client with the service, however that ends. Before the file servers go: each one's
    /// pipe ends with the client, and it removes what it was writing.
    _job: Job,
    files: FileServers,
    /// The pipe it reads the console's screen over, which its helper is told.
    screen: String,
}

/// A pipe's name that nobody can guess and take first.
fn pipe_name() -> Result<String> {
    use ring::rand::SecureRandom as _;
    let mut random = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| anyhow::anyhow!("the system gave no random bytes"))?;
    Ok(format!(
        "{}{:032x}",
        service::PIPE_PREFIX,
        u128::from_be_bytes(random)
    ))
}

/// Starts `salsa-client link`, whose output goes to the log.
fn start_client(config: &Path, log: &Log, screens: &Screens) -> Result<Client> {
    let screen = pipe_name()?;
    // There before the client is, which alone is told its name.
    let asks = SecurityDescriptor::from_sddl(PIPE_SDDL)
        .and_then(|descriptor| {
            let name = service::asks_pipe(&screen);
            PipeServer::create(&name, PipeDirection::Duplex, &descriptor)
        })
        .context("making the pipe it asks for file servers on")?;
    let (process, job, reader) = start_part("link", config, &screen)?;
    let process = Arc::new(process);
    let files = FileServers::new(screens.clone());
    let (link, servers, said) = (process.clone(), files.clone(), log.clone());
    std::thread::Builder::new()
        .name("salsa-files-asks".into())
        .spawn(move || answer_asks(&asks, &link, &servers, &said))
        .context("answering the client's asks for file servers")?;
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
        files,
        screen,
    })
}

/// A file server the service started.
struct FileServer {
    process: Process,
    /// Ends it when this goes, however the service does.
    _job: Job,
    /// The console's session, whose person it serves.
    session: u32,
    /// The service's word on that session's screen, for it to look at.
    _word: Word,
    started: Instant,
}

/// What the service has heard of the sessions' screens, and its word to each file server: an
/// object that is there while no lock is known of ([`service::open_sign`]). A process in another
/// session inherits no handle to be told over.
#[derive(Clone, Default)]
struct Screens(Arc<Mutex<Said>>);

#[derive(Default)]
struct Said {
    locked: LockedSessions,
    /// Each file server's session, its object's name, and the object while the word is "open".
    words: Vec<(u32, String, Option<NamedMutex>)>,
}

/// One file server's word, which goes with it.
struct Word(Screens, String);

impl Drop for Word {
    fn drop(&mut self) {
        self.0.lock().words.retain(|(_, name, _)| *name != self.1);
    }
}

/// The object of the word "open", which only LocalSystem may open: a file server sees that it is
/// there by being refused it ([`said_locked`]).
fn say_open(name: &str) -> std::io::Result<NamedMutex> {
    NamedMutex::create(name, &SecurityDescriptor::from_sddl(PIPE_SDDL)?)
}

impl Screens {
    fn lock(&self) -> std::sync::MutexGuard<'_, Said> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn heard(&self, session: u32, what: Heard) {
        let said = &mut *self.lock();
        said.locked.heard(session, what);
        for (_, name, open) in said.words.iter_mut().filter(|(of, ..)| *of == session) {
            // One that can't be made leaves the word at "locked".
            *open = match what {
                Heard::Locked => None,
                Heard::Open => open.take().or_else(|| say_open(name).ok()),
            };
        }
    }

    /// The word for a new file server on `pipe`; an `Err` while the screen is known to be locked.
    fn word(&self, session: u32, pipe: &str) -> Result<Word, String> {
        let said = &mut *self.lock();
        if said.locked.locked(session) {
            return Err(crate::files::person::LOCKED.to_owned());
        }
        let failed =
            |e: &dyn std::fmt::Display| format!("starting this computer's file server: {e}");
        let name = service::open_sign(pipe).ok_or_else(|| failed(&"not a pipe of ours"))?;
        let open = say_open(&name).map_err(|e| failed(&e))?;
        said.words.push((session, name.clone(), Some(open)));
        Ok(Word(self.clone(), name))
    }
}

/// In `files`: whether the service's word on the screen is "locked". Opened as another kind of
/// object than it is, so that looking can never make one.
fn said_locked(name: &str) -> bool {
    use winsafe::{co::ERROR, prelude::Handle as _};
    let looked =
        winsafe::HEVENT::NULL.OpenEvent(winsafe::co::EVENT_RIGHTS::SYNCHRONIZE, false, name);
    !matches!(
        looked.map(drop),
        Err(ERROR::INVALID_HANDLE | ERROR::ACCESS_DENIED)
    )
}

/// The file servers of one client; `None` once that has ended, and no more are started.
#[derive(Clone)]
struct FileServers(Arc<Mutex<Option<Vec<FileServer>>>>, Screens);

/// The most file servers at once: several times what a server asks for.
const MAX_FILE_SERVERS: usize = 64;

impl FileServers {
    fn new(screens: Screens) -> Self {
        Self(Arc::new(Mutex::new(Some(Vec::new()))), screens)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Vec<FileServer>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts one on `pipe`, as the person signed in at the console: its process's id.
    fn start(&self, pipe: &str) -> Result<u32, String> {
        let failed = |e: anyhow::Error| format!("starting this computer's file server: {e:#}");
        let (session, token) = signed_in()?;
        // Held through the start, so that none is started once the client has ended.
        let mut servers = self.lock();
        let servers = servers
            .as_mut()
            .ok_or_else(|| failed(anyhow::anyhow!("the client has ended")))?;
        if servers.len() >= MAX_FILE_SERVERS {
            return Err(failed(anyhow::anyhow!("too many are running")));
        }
        // Before it starts: it looks for the word at once.
        let word = self.1.word(session, pipe)?;
        let started = start_files(&token, pipe).and_then(|(process, job)| {
            let pid = process.pid().context("its process's id")?;
            Ok((pid, process, job))
        });
        let (pid, process, job) = started.map_err(failed)?;
        servers.push(FileServer {
            process,
            _job: job,
            session,
            _word: word,
            started: Instant::now(),
        });
        Ok(pid)
    }

    /// Lets go of those that have ended, and ends those of a person who isn't at the console any
    /// more. One that has just ended is kept a while: its id names no other process until then,
    /// and the client may be about to open it.
    fn look(&self, console: Option<u32>) {
        if let Some(servers) = self.lock().as_mut() {
            servers.retain(|s| {
                let here = console.is_none_or(|console| console == s.session);
                let ended = s.process.exit_code().ok().flatten().is_some();
                here && (!ended || s.started.elapsed() < 2 * FILES_START)
            });
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Ended already, or ended here, and the pipes of its file servers with it.
        let _ = self.process.terminate(0);
        let servers = self.files.lock().take().unwrap_or_default();
        let deadline = Instant::now() + FILES_END;
        for server in &servers {
            let left = deadline.saturating_duration_since(Instant::now());
            let _ = server.process.wait(Some(left));
        }
        // Their jobs close here, which ends any that is left.
    }
}

/// The person signed in at the console: its session, and their own token.
fn signed_in() -> Result<(u32, PrimaryToken), String> {
    win_custody::active_console_session_id()
        .and_then(|session| Some((session, PrimaryToken::for_session_user(session).ok()?)))
        .ok_or_else(|| crate::files::person::NOBODY.to_owned())
}

/// In `service`: answers `link`'s asks for file servers ([`service::files_ask`]), one after
/// another, until it ends.
fn answer_asks(pipe: &PipeServer, link: &Process, servers: &FileServers, log: &Log) {
    let long = || files_wait(FILES_WAIT).with_peer(link);
    loop {
        match pipe.connect(&long()) {
            // LocalSystem alone may open it, and of its programs this one asks.
            Ok(()) if pipe.client_process_id().ok() == link.pid().ok() => {
                while let Ok(line) = read_line(|buf| pipe.read(buf, &long())) {
                    let started = match service::asked_files(&line) {
                        Some(name) => servers.start(name),
                        None => Err("the service was asked for something else".to_owned()),
                    };
                    if let Err(why) = &started {
                        log.line(&format!("salsa-client: {why}"));
                    }
                    let answer = service::files_answer(&started);
                    let wait = PipeWait::within(PIPE_WAIT).with_peer(link);
                    if pipe.write_all(answer.as_bytes(), &wait).is_err() {
                        break;
                    }
                }
            }
            Ok(()) => log.line("salsa-client: another program opened the client's pipe"),
            Err(PipeError::TimedOut) => continue,
            Err(PipeError::PeerExited) => return,
            Err(e) => {
                log.line(&format!("salsa-client: the client's asks: {e}"));
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        if link.exit_code().ok().flatten().is_some() {
            return;
        }
        let _ = pipe.disconnect();
    }
}

/// A line of at most 1 KiB, without its end. Each side says one and waits for the other's.
fn read_line(
    mut read: impl FnMut(&mut [u8]) -> Result<usize, PipeError>,
) -> std::io::Result<String> {
    let mut line = Vec::new();
    let mut buffer = [0u8; 256];
    while line.last() != Some(&b'\n') {
        match read(&mut buffer).map_err(failed)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => line.extend_from_slice(&buffer[..n]),
        }
        if line.len() > 1024 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    line.pop();
    String::from_utf8(line).map_err(|_| std::io::ErrorKind::InvalidData.into())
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
fn supervise(config: &Path, log: &Log, screens: &Screens, stop: &mpsc::Receiver<()>) -> Next {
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
            match start_client(config, log, screens) {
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
        client.files.look(win_custody::active_console_session_id());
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

/// The pipe the service's client asks for file servers on, and its connection once it has one.
static ASKS: OnceLock<(String, Mutex<Option<PipeClient>>)> = OnceLock::new();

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
    let _ = ASKS.set((service::asks_pipe(screen), Mutex::new(None)));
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

/// What `files` says first on its pipe: it serves, or the screen is locked.
const SERVING: u8 = b'+';
const LOCKED: u8 = b'-';
/// How long the file servers have to remove what they were writing, once their client ended.
const FILES_END: Duration = Duration::from_secs(2);
/// How long a file server may take to start.
const FILES_START: Duration = Duration::from_secs(10);
/// A file's bytes wait as long as the person's browser takes.
const FILES_WAIT: Duration = Duration::from_secs(24 * 3600);

/// A wait on a file server's pipe: for a slow reader, and woken by the bytes themselves.
fn files_wait(within: Duration) -> PipeWait<'static> {
    PipeWait {
        poll: Duration::from_millis(250),
        ..PipeWait::within(within)
    }
}

/// In `link`: asks the service for a file server on the pipe `name`: its process's id.
fn ask_files(name: &str) -> Result<u32, String> {
    let (asks, connection) = ASKS.get().ok_or("this client has no service to ask")?;
    let mut connection = connection.lock().unwrap_or_else(|e| e.into_inner());
    let mut ask = || -> std::io::Result<Result<u32, String>> {
        let deadline = Instant::now() + FILES_START;
        let pipe = match connection.take() {
            Some(pipe) => pipe,
            None => PipeClient::open(
                asks,
                PipeAccess::ReadWrite,
                deadline,
                Duration::from_millis(50),
            )
            .map_err(failed)?,
        };
        let wait = PipeWait::until(deadline);
        pipe.write_all(service::files_ask(name).as_bytes(), &wait)
            .map_err(failed)?;
        let line = read_line(|buf| pipe.read(buf, &wait))?;
        let answer = service::files_answered(&line).ok_or(std::io::ErrorKind::InvalidData)?;
        // Kept for the next only after a whole answer, so that no late one is taken for its.
        *connection = Some(pipe);
        Ok(answer)
    };
    ask().unwrap_or_else(|e| Err(format!("asking the service for a file server: {e}")))
}

/// A file server and its pipe, in `link`. As this goes the server hears of its stream's end and
/// removes what it was writing; one that doesn't end by itself is ended.
struct Theirs {
    server: PipeServer,
    process: Process,
}

impl Drop for Theirs {
    fn drop(&mut self) {
        let _ = self.server.disconnect();
        let _ = self.process.wait(Some(FILES_START));
        if let Ok(None) = self.process.exit_code() {
            let _ = self.process.terminate(1);
        }
    }
}

/// In `link`: a file server run as the person signed in at the console, over a pipe that the
/// system and that person alone may open. It ends with its stream.
pub fn files() -> Result<tokio::io::DuplexStream, String> {
    use crate::files::person;
    let failed = |e: anyhow::Error| format!("starting this computer's file server: {e:#}");
    let (_, token) = signed_in()?;
    let (name, server) = files_pipe(&token).map_err(failed)?;
    let pid = ask_files(&name)?;
    // The service holds the process, so the id is still its.
    let process = Process::open(pid, ProcessAccess::Terminate)
        .context("opening its process")
        .map_err(failed)?;
    let theirs = Theirs { server, process };
    reached(&theirs, pid).map_err(failed)?;
    let mut first = [0];
    let wait = files_wait(FILES_START).with_peer(&theirs.process);
    match theirs.server.read(&mut first, &wait) {
        Ok(1) if first[0] == SERVING => {}
        Ok(1) if first[0] == LOCKED => return Err(person::LOCKED.to_owned()),
        Ok(_) => return Err(failed(anyhow::anyhow!("it said something else"))),
        Err(e) => return Err(failed(anyhow::anyhow!("{e}"))),
    }
    let (near, far) = tokio::io::duplex(person::WAITING);
    let (mut from_link, mut to_link) = tokio::io::split(far);
    let runtime = tokio::runtime::Handle::current();
    // Its process ends with the last of the two threads.
    let theirs = Arc::new(theirs);
    let (reads, rt) = (theirs.clone(), runtime.clone());
    let spawn = |name: &str, run: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(run)
            .map(drop)
            .map_err(|e| format!("starting this computer's file server: {e}"))
    };
    spawn(
        "salsa-files-out",
        Box::new(move || {
            use tokio::io::AsyncWriteExt as _;
            let mut buffer = vec![0; 64 * 1024];
            loop {
                let wait = files_wait(FILES_WAIT).with_peer(&reads.process);
                match reads.server.read(&mut buffer, &wait) {
                    Err(PipeError::TimedOut) => {}
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if rt.block_on(to_link.write_all(&buffer[..n])).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = rt.block_on(to_link.shutdown());
        }),
    )?;
    spawn(
        "salsa-files-in",
        Box::new(move || {
            use tokio::io::AsyncReadExt as _;
            let mut buffer = vec![0; 64 * 1024];
            while let Ok(n @ 1..) = runtime.block_on(from_link.read(&mut buffer)) {
                let wait = files_wait(FILES_WAIT).with_peer(&theirs.process);
                if theirs.server.write_all(&buffer[..n], &wait).is_err() {
                    break;
                }
            }
            // The server there reads the end, and the other thread with it.
            let _ = theirs.server.disconnect();
        }),
    )?;
    Ok(near)
}

/// The pipe of a file server for the person of `token`, which the system and that person alone may
/// open, and its name.
fn files_pipe(token: &PrimaryToken) -> Result<(String, PipeServer)> {
    let person = token.user_sid_string().context("who is signed in")?;
    let name = pipe_name()?;
    let descriptor =
        SecurityDescriptor::from_sddl(&format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{person})"))?;
    let size = crate::files::person::WAITING as u32;
    let server =
        PipeServer::create_with_buffers(&name, PipeDirection::Duplex, &descriptor, size, size)
            .with_context(|| format!("making {name}"))?;
    Ok((name, server))
}

/// Waits until the file server `pid` is on its pipe.
fn reached(theirs: &Theirs, pid: u32) -> Result<()> {
    let wait = files_wait(FILES_START).with_peer(&theirs.process);
    let connected = theirs.server.connect(&wait);
    connected.map_err(failed).context("waiting for it")?;
    // Another program of that person's has their rights, and nothing of Salsa's to say.
    anyhow::ensure!(
        theirs.server.client_process_id()? == pid,
        "another program took its pipe"
    );
    Ok(())
}

/// In `service`: `salsa-client files` on the pipe `name`, started with the person's `token`, in a
/// job of its own from its first moment.
fn start_files(token: &PrimaryToken, name: &str) -> Result<(Process, Job)> {
    let job = Job::create(&JobLimits::new().kill_on_close(true)).context("making a job")?;
    let program = std::env::current_exe().context("finding this program")?;
    let process = Launch::new(program)
        .args(["files", "--screen", name])
        .as_user(token)
        // The system's own: with none, Windows says where the person's folder is.
        .env_remove("USERPROFILE")
        .desktop(r"winsta0\default")
        .create_no_window(true)
        .spawn_in_job(&job)
        .context("starting it as the person signed in")?;
    Ok((process, job))
}

/// A file server's end of its pipe.
struct ToLink(PipeClient);

impl Pipe for ToLink {
    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        fill(buf, |buf| {
            loop {
                match self.0.read(buf, &files_wait(FILES_WAIT)) {
                    Err(PipeError::TimedOut) => {}
                    read => return read,
                }
            }
        })
    }
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.0
            .write_all(buf, &files_wait(FILES_WAIT))
            .map_err(failed)
    }
}

/// `salsa-client files`: this account's files, over the pipe `name`, until that ends.
pub fn serve_files(name: &str) -> ExitCode {
    let opened = PipeClient::open(
        name,
        PipeAccess::ReadWrite,
        Instant::now() + FILES_START,
        Duration::from_millis(50),
    );
    let Ok(pipe) = opened else {
        return ExitCode::FAILURE;
    };
    let mut pipe = ToLink(pipe);
    let word = service::open_sign(name);
    let locked = || crate::windows::locked(Some(word.as_deref().is_none_or(said_locked)));
    if locked() {
        let _ = pipe.write_all(&[LOCKED]);
        // It ends once that is read, and the pipe with it.
        let _ = pipe.read_exact(&mut [0]);
        return ExitCode::FAILURE;
    }
    let Ok(folders) = crate::files::person::own_folders() else {
        return ExitCode::FAILURE;
    };
    if pipe.write_all(&[SERVING]).is_ok() {
        crate::files::serve(&mut pipe, &folders, &mut each_second(locked));
    }
    ExitCode::SUCCESS
}
