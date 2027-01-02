//! The client as a Windows service: the rules alone,
//! with no Win32 of their own, so that tests on any platform run them. [`crate::winservice`] is the
//! thin wrapper that runs them on Windows.
//!
//! The client in a logged-on account's session can't unlock a locked computer: the sign-in prompt
//! is on Winlogon's secure desktop, which that account's programs can't read or send input to,
//! and Ctrl+Alt+Del can't be sent as keys at all. So `enrol --service`, run as an administrator,
//! installs the client as the service `SalsaClient` ("Salsa client"), which runs as LocalSystem in
//! session 0 from the computer's start, before anyone logs on:
//!
//! - **The client** (`link`) runs in session 0 too, as the service's child: it holds the link and
//!   the sessions, whatever becomes of the console.
//! - **The helper:** session 0 has no screen, so the service starts the program again (`console`)
//!   as LocalSystem in the session at the physical console, on `winsta0\winlogon`. The helper
//!   follows the input desktop (the user's, Winlogon's sign-in and lock screens, the secure
//!   screen saver's, a UAC prompt's) before each picture and each input, so it reads and drives
//!   whichever one the console shows, for the client ([`crate::remote`]). When the console moves to
//!   another session (a log off, a switch of user), the service ends the helper and starts one
//!   there ([`Watch`]), and the sessions go on with it. Nothing here moves the console or signs
//!   anyone in: Windows moves it when somebody signs in, at the console or over RDP.
//! - **Ctrl+Alt+Del:** the helper says so on its output ([`SAS_LINE`]) when a session sends it
//!   (the session menu's "Send Ctrl+Alt+Del"), and the service sends the secure attention sequence
//!   with `SendSAS`, which Windows takes from a service alone, under the `SoftwareSASGeneration`
//!   policy that the install sets ([`sas_policy`]). No safe crate wraps `SendSAS` (the workspace
//!   forbids unsafe code), so the service calls it through PowerShell's P/Invoke ([`SAS_SCRIPT`]).
//! - **Ends:** a client or a helper that exits is started again ([`Watch::exited`]): after 1 s, then up to
//!   30 s apart while it keeps failing. One that says the computer was removed from Salsa
//!   ([`crate::EXIT_REMOVED`]) deletes the service; one that another client replaced
//!   ([`crate::EXIT_REPLACED`]) stops it.
//! - **Files:** the program is copied to `%ProgramFiles%\Salsa`, which only administrators may
//!   write (the service runs it as LocalSystem), and the enrolment is kept in
//!   `%ProgramData%\Salsa`, which only LocalSystem and administrators may read ([`acl_args`]), with
//!   the service's log (`client.log`, [`LOG_MAX`]).

use std::time::{Duration, Instant};

/// The service's name.
#[cfg_attr(not(windows), allow(dead_code))]
pub const NAME: &str = "SalsaClient";
/// The service's display name.
#[cfg_attr(not(windows), allow(dead_code))]
pub const DISPLAY: &str = "Salsa client";
/// What the services list says of it.
#[cfg_attr(not(windows), allow(dead_code))]
pub const DESCRIPTION: &str = "Lets a Salsa server reach this computer's screen, its sign-in and \
     lock screens too, with no inbound port open.";

/// The line the helper prints when a session sent Ctrl+Alt+Del: the service then sends the secure
/// attention sequence. Its output is read by the service alone.
#[cfg_attr(not(windows), allow(dead_code))]
pub const SAS_LINE: &str =
    "salsa-client: Ctrl+Alt+Del: the service sends the secure attention sequence";

/// How each pipe of the service's parts begins; 32 lowercase hex digits of chance follow.
#[cfg_attr(not(windows), allow(dead_code))]
pub const PIPE_PREFIX: &str = r"\\.\pipe\SalsaClient-";

/// The pipe `link` asks the service for file servers on, from the name of the one it reads the
/// console's screen over.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn asks_pipe(screen: &str) -> String {
    format!("{screen}-files")
}

/// The object the service holds for the file server on the pipe `pipe` while it knows of no lock of
/// that one's screen: as long as it is there the service's word is "open".
#[cfg_attr(not(windows), allow(dead_code))]
pub fn open_sign(pipe: &str) -> Option<String> {
    let chance = pipe.strip_prefix(PIPE_PREFIX)?;
    Some(format!(r"Global\SalsaClient-{chance}-open"))
}

/// What Windows tells the service of a session's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Heard {
    Locked,
    /// Unlocked, or a session that has just begun or ended: no lock is known of.
    Open,
}

/// The sessions whose screens are locked, as far as the service has heard.
#[derive(Debug, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct LockedSessions(std::collections::HashSet<u32>);

#[cfg_attr(not(windows), allow(dead_code))]
impl LockedSessions {
    pub fn heard(&mut self, session: u32, what: Heard) {
        match what {
            Heard::Locked => self.0.insert(session),
            Heard::Open => self.0.remove(&session),
        };
    }
    pub fn locked(&self, session: u32) -> bool {
        self.0.contains(&session)
    }
}

/// `link`'s one request of the service, in a line: a file server, run as the person signed in, on
/// the pipe `pipe`. It reads what the network sends and is given no more leave than this: it
/// names a pipe, never a program, a person or a path.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn files_ask(pipe: &str) -> String {
    format!("files {pipe}\n")
}

/// The pipe a line of [`files_ask`] names, if it is that and the name one of ours.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn asked_files(line: &str) -> Option<&str> {
    let pipe = line.strip_prefix("files ")?;
    let chance = pipe.strip_prefix(PIPE_PREFIX)?;
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    (chance.len() == 32 && chance.bytes().all(hex)).then_some(pipe)
}

/// The service's answer, in a line: the process it started, or why there is none, in words for the
/// person who asked.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn files_answer(started: &Result<u32, String>) -> String {
    match started {
        Ok(pid) => format!("started {pid}\n"),
        Err(why) => format!("no {}\n", why.replace(['\r', '\n'], " ")),
    }
}

/// What a line of [`files_answer`] says; `None` for any other.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn files_answered(line: &str) -> Option<Result<u32, String>> {
    match line.strip_prefix("started ") {
        Some(pid) => pid.parse().ok().map(Ok),
        None => line.strip_prefix("no ").map(|why| Err(why.to_owned())),
    }
}

/// `SendSAS(FALSE)` (sas.dll), as a service calls it, through PowerShell's P/Invoke.
#[cfg_attr(not(windows), allow(dead_code))]
pub const SAS_SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
     Add-Type -Namespace Salsa -Name Sas -MemberDefinition \
     '[DllImport(\"sas.dll\")] public static extern void SendSAS(bool asUser);'; \
     [Salsa.Sas]::SendSAS($false)";

/// The policy key that lets services send the secure attention sequence.
#[cfg_attr(not(windows), allow(dead_code))]
pub const SAS_POLICY_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
#[cfg_attr(not(windows), allow(dead_code))]
pub const SAS_POLICY_VALUE: &str = "SoftwareSASGeneration";
/// The policy's bit for services (2 is Ease of Access's applications).
const SAS_SERVICES: u32 = 1;

/// The longest the service's log grows before it is moved to `client.log.old`.
#[cfg_attr(not(windows), allow(dead_code))]
pub const LOG_MAX: u64 = 1024 * 1024;

/// How often the service looks at the console, its client and its helper.
#[cfg_attr(not(windows), allow(dead_code))]
pub const LOOK: Duration = Duration::from_millis(250);

/// The first wait before a helper that exited is started again, and the longest.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// A helper that ran this long before it exited is started again after [`FIRST_WAIT`].
const RAN_WELL: Duration = Duration::from_secs(60);

/// What the service does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Nothing now.
    Wait,
    /// Start the helper in this console session.
    Start(u32),
    /// End the helper: the console is another session's now, where it is started next.
    End,
    /// The computer was removed from Salsa: delete the service, and stop.
    Remove,
    /// Another client took the enrolment's link: stop.
    Stop,
}

/// The service's helper, or its client (whose session is always 0), as the service sees it.
#[derive(Debug, Default)]
pub struct Watch {
    /// The running helper's session, and when it started.
    helper: Option<(u32, Instant)>,
    /// No start before this.
    not_before: Option<Instant>,
    /// The wait after the next failure.
    wait: Option<Duration>,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl Watch {
    /// What to do, with the console at `console` (`None` between sessions).
    pub fn next(&self, now: Instant, console: Option<u32>) -> Next {
        match (self.helper, console) {
            // Between sessions: the helper stays until the console has one again.
            (_, None) => Next::Wait,
            (Some((session, _)), Some(console)) if session != console => Next::End,
            (Some(_), Some(_)) => Next::Wait,
            (None, Some(console)) => match self.not_before {
                Some(at) if now < at => Next::Wait,
                _ => Next::Start(console),
            },
        }
    }

    /// The helper started in `session`.
    pub fn started(&mut self, session: u32, now: Instant) {
        self.helper = Some((session, now));
    }

    /// The helper couldn't be started: try again after a wait.
    pub fn start_failed(&mut self, now: Instant) {
        self.helper = None;
        self.wait_from(now);
    }

    /// The service ended the helper ([`Next::End`]): the next one starts at once.
    pub fn ended(&mut self) {
        self.helper = None;
        self.not_before = None;
    }

    /// The helper exited with `code` by itself.
    pub fn exited(&mut self, code: u32, now: Instant) -> Next {
        let ran = self
            .helper
            .take()
            .map(|(_, at)| now.saturating_duration_since(at));
        if code == u32::from(crate::EXIT_REMOVED) {
            return Next::Remove;
        }
        if code == u32::from(crate::EXIT_REPLACED) {
            return Next::Stop;
        }
        if ran.is_some_and(|ran| ran >= RAN_WELL) {
            self.wait = None;
        }
        self.wait_from(now);
        Next::Wait
    }

    fn wait_from(&mut self, now: Instant) {
        let wait = self.wait.unwrap_or(FIRST_WAIT);
        self.not_before = Some(now + wait);
        self.wait = Some((wait * 2).min(LONGEST_WAIT));
    }
}

/// The `SoftwareSASGeneration` value to set, given what `reg query` printed for it (`None` when
/// it had none): the services' bit added to what it allows. `None` when it allows services
/// already.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn sas_policy(query: Option<&str>) -> Option<u32> {
    let old = query
        .and_then(|out| {
            out.lines()
                .filter_map(|line| {
                    let mut words = line.split_whitespace();
                    (words.next()? == SAS_POLICY_VALUE).then_some(())?;
                    (words.next()? == "REG_DWORD").then_some(())?;
                    u32::from_str_radix(words.next()?.strip_prefix("0x")?, 16).ok()
                })
                .next()
        })
        .unwrap_or(0);
    (old & SAS_SERVICES == 0).then_some(old | SAS_SERVICES)
}

/// `icacls`' runs that leave `dir` (and what it holds) to LocalSystem and the Administrators
/// group alone, by their SIDs, whatever the system's language: the DACL first, then the owner.
/// Any account may make a folder in `%ProgramData%`, and a folder's owner may always rewrite its
/// DACL, so one made before the install by another account would otherwise stay that account's
/// to read and write, the token in it and the enrolment the service runs. The Administrators
/// group is the owner from then on, of what the folder holds too (`/T`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn acl_args(dir: &str) -> [Vec<String>; 2] {
    let run = |args: &[&str]| args.iter().map(|a| (*a).to_owned()).collect();
    [
        run(&[
            dir,
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
            "/Q",
        ]),
        run(&[dir, "/setowner", "*S-1-5-32-544", "/T", "/Q"]),
    ]
}

/// PowerShell's `-EncodedCommand` for `script`: its UTF-16LE bytes in base64, which no command
/// line's quoting touches.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn encoded_command(script: &str) -> String {
    use base64::Engine as _;
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `secs` since 1970 as UTC: `YYYY-MM-DDTHH:MM:SSZ`, for the service's log.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn utc(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's civil_from_days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The part that reads the network can name a pipe of ours to the service, and nothing else.
    #[test]
    fn link_may_ask_for_a_file_server_on_a_pipe_of_ours_alone() {
        let pipe = format!("{PIPE_PREFIX}{}", "0123456789abcdef".repeat(2));
        let ask = files_ask(&pipe);
        assert_eq!(asked_files(ask.trim_end()), Some(pipe.as_str()));
        for other in [
            "",
            "files ",
            "files C:\\Windows\\notepad.exe",
            "session x",
            &format!("files {pipe}0"),
            &format!("files {pipe} --config x"),
            &format!("files {}", asks_pipe(&pipe)),
            &format!("files {}", pipe.to_uppercase()),
            &format!("files {}", &pipe[..pipe.len() - 1]),
        ] {
            assert_eq!(asked_files(other), None, "{other}");
        }
        for answer in [Ok(4711), Err("nobody is signed in".to_owned())] {
            let line = files_answer(&answer);
            assert_eq!(files_answered(line.trim_end()), Some(answer));
        }
        // Words of two lines stay one answer.
        assert_eq!(files_answer(&Err("a\r\nb".into())), "no a  b\n");
        assert_eq!(files_answered("started x"), None);
        assert_eq!(files_answered("maybe"), None);
    }

    #[test]
    fn a_session_is_known_as_locked_from_its_lock_to_its_unlock() {
        let mut sessions = LockedSessions::default();
        assert!(!sessions.locked(1));
        sessions.heard(1, Heard::Locked);
        sessions.heard(2, Heard::Open);
        assert!(sessions.locked(1) && !sessions.locked(2));
        sessions.heard(2, Heard::Locked);
        sessions.heard(1, Heard::Open);
        assert!(!sessions.locked(1) && sessions.locked(2));
        // Each file server's word has a name of its own.
        let pipe = format!("{PIPE_PREFIX}{}", "ab".repeat(16));
        let sign = format!(r"Global\SalsaClient-{}-open", "ab".repeat(16));
        assert_eq!(open_sign(&pipe), Some(sign));
        assert_eq!(open_sign("else"), None);
    }

    #[test]
    fn the_helper_follows_the_console_s_session() {
        let t0 = Instant::now();
        let mut watch = Watch::default();
        // No console session yet (the computer starting, a switch of user): nothing to start.
        assert_eq!(watch.next(t0, None), Next::Wait);
        assert_eq!(watch.next(t0, Some(1)), Next::Start(1));
        watch.started(1, t0);
        assert_eq!(watch.next(t0, Some(1)), Next::Wait);
        // Between sessions it stays; in another, it is ended and started there at once.
        assert_eq!(watch.next(t0, None), Next::Wait);
        assert_eq!(watch.next(t0, Some(2)), Next::End);
        watch.ended();
        assert_eq!(watch.next(t0, Some(2)), Next::Start(2));
    }

    #[test]
    fn a_helper_that_exits_is_started_again_later_and_later() {
        let t0 = Instant::now();
        let mut watch = Watch::default();
        let mut at = t0;
        let mut waits = Vec::new();
        for _ in 0..7 {
            watch.started(1, at);
            assert_eq!(watch.exited(1, at), Next::Wait);
            let mut s = 0;
            while watch.next(at + Duration::from_secs(s), Some(1)) == Next::Wait {
                s += 1;
            }
            waits.push(s);
            at += Duration::from_secs(s);
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
        // One that ran a while before it exited is started again after a second.
        watch.started(1, at);
        at += RAN_WELL;
        watch.exited(1, at);
        assert_eq!(watch.next(at, Some(1)), Next::Wait);
        assert_eq!(watch.next(at + FIRST_WAIT, Some(1)), Next::Start(1));
        // A start that failed waits too.
        watch.start_failed(at);
        assert_eq!(watch.next(at, Some(1)), Next::Wait);
    }

    #[test]
    fn a_removed_computer_s_helper_deletes_the_service() {
        let t0 = Instant::now();
        let mut watch = Watch::default();
        watch.started(1, t0);
        assert_eq!(
            watch.exited(u32::from(crate::EXIT_REMOVED), t0),
            Next::Remove
        );
        watch.started(1, t0);
        assert_eq!(
            watch.exited(u32::from(crate::EXIT_REPLACED), t0),
            Next::Stop
        );
    }

    #[test]
    fn the_sas_policy_lets_services_send_it_and_keeps_the_rest() {
        let query = |value: &str| {
            format!(
                "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System\r\n    SoftwareSASGeneration    REG_DWORD    {value}\r\n\r\n"
            )
        };
        assert_eq!(sas_policy(None), Some(1));
        assert_eq!(sas_policy(Some(&query("0x0"))), Some(1));
        // Ease of Access's applications keep theirs.
        assert_eq!(sas_policy(Some(&query("0x2"))), Some(3));
        assert_eq!(sas_policy(Some(&query("0x1"))), None);
        assert_eq!(sas_policy(Some(&query("0x3"))), None);
        // Something it can't read is none.
        assert_eq!(sas_policy(Some("ERROR: nothing")), Some(1));
    }

    #[test]
    fn the_enrolment_s_folder_is_left_to_the_system_and_administrators() {
        let [dacl, owner] = acl_args(r"C:\ProgramData\Salsa").map(|run| run.join(" "));
        assert_eq!(
            dacl,
            r"C:\ProgramData\Salsa /inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F /Q"
        );
        // A folder another account made first is no longer its own: its owner could grant
        // itself the token again.
        assert_eq!(owner, r"C:\ProgramData\Salsa /setowner *S-1-5-32-544 /T /Q");
    }

    #[test]
    fn the_log_s_time_is_utc() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc(1_796_947_199), "2026-12-10T23:59:59Z");
    }

    #[test]
    fn powershell_is_given_the_script_as_utf16_in_base64() {
        // PowerShell's own example: `dir "c:\program files"`.
        assert_eq!(
            encoded_command("dir \"c:\\program files\" "),
            "ZABpAHIAIAAiAGMAOgBcAHAAcgBvAGcAcgBhAG0AIABmAGkAbABlAHMAIgAgAA=="
        );
    }
}
