//! The client on Windows: the computer's own screen, keyboard and mouse,
//! and its start at each logon. The workspace forbids unsafe code, so Win32 is reached through
//! safe crates: `win-screenshot` reads the screen, `display-info` lists the monitors, `enigo`
//! sends input, and `reg.exe` keeps the Run key. (Not `xcap`: it brings the `image` crate, which
//! `30.desk.deps` keeps out of the lock file.)
//!
//! - **The screen** ([`OwnScreen`]): the primary monitor, cut from GDI's picture of the whole
//!   desktop (`win-screenshot`'s `StretchBlt` of the virtual screen), in the monitor's own pixels:
//!   the process is per-monitor DPI aware (`enigo::set_dpi_awareness`).
//!   While it can't be read (the secure desktop of a lock or a UAC prompt) the last picture
//!   stands, for a session opened meanwhile too (or black, when no session was open: [`Steady`]).
//!   The pointer isn't drawn in: the viewer draws its own.
//! - **Input:** `SendInput` through `enigo`, translated by [`crate::input`]: a key of its own as
//!   its virtual key, a character as itself (`KEYEVENTF_UNICODE`), the pointer at the primary
//!   monitor's pixel.
//! - **The idle lock** stays away while a session is open ([`crate::awake`]): a session quiet for
//!   30 s gets a pointer move of no distance ([`keep_awake`]), which resets the idle timer.
//! - **As a service** ([`crate::service`], [`crate::winservice`]): the service's helper follows
//!   the input desktop ([`follow`]) before each picture and each input, Winlogon's and the screen
//!   saver's too, and passes Ctrl+Alt+Del to the service, which sends it as `SendSAS`.
//! - **At logon:** `enrol` copies the program to `%LOCALAPPDATA%\Salsa\salsa-client.exe` and names
//!   it under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` ([`RUN_VALUE`]): at each logon
//!   of the account it runs in a minimized console window titled "Salsa client", which shows what
//!   it says. A removed computer's client deletes the value.

use std::cell::RefCell;
use std::io;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use enigo::{Axis, Coordinate, Direction, Enigo, Keyboard as _, Mouse as _, Settings};

use crate::awake::{self, Awake};
use crate::desktop::{Frame, Held, Screen, Steady};
use crate::files::lock;
use crate::input::{Button, Keyboard, Mouse, Sent, mouse_changes};

/// The Run key's value that starts the client at logon.
pub const RUN_VALUE: &str = "Salsa client";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// `reg.exe`, by its path in the system directory: a bare name is looked for in this program's
/// own directory first, which at `enrol` is wherever the download was saved.
fn reg() -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Command::new(PathBuf::from(root).join("System32").join("reg.exe"))
}

/// Makes the process per-monitor DPI aware, once, before the screen is read: its pixels are then
/// the monitor's, and the pointer's coordinates the same.
pub fn dpi_aware() {
    static ONCE: Once = Once::new();
    // An error means the awareness was already set, which is as good.
    ONCE.call_once(|| {
        let _ = enigo::set_dpi_awareness();
    });
}

/// `%APPDATA%\Salsa\client.json`.
pub fn default_config() -> Result<PathBuf> {
    let base = std::env::var_os("APPDATA").context("APPDATA isn't set")?;
    Ok(PathBuf::from(base).join("Salsa").join("client.json"))
}

/// The command the Run key holds: the program, minimized in a console of its own.
fn logon_command(program: &Path, config: &Path) -> String {
    format!(
        "cmd.exe /c start \"{RUN_VALUE}\" /min \"{}\" run --config \"{}\"",
        program.display(),
        config.display()
    )
}

/// Starts the client at each logon of this account, with `config`: the program copied where it
/// stays (or, when that copy can't be written, this one), named in the Run key. The program it
/// starts.
pub fn start_at_logon(config: &Path) -> Result<PathBuf> {
    let me = std::env::current_exe().context("finding this program")?;
    let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA isn't set")?;
    let dir = PathBuf::from(base).join("Salsa");
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let kept = dir.join("salsa-client.exe");
    let program = if me == kept {
        me
    } else {
        // Its bytes alone: CopyFile would carry the download's Zone.Identifier stream, the mark of
        // the web, and a logon's start of a marked program can stop at a security prompt.
        match std::fs::read(&me).and_then(|bytes| std::fs::write(&kept, bytes)) {
            Ok(()) => kept,
            Err(e) => {
                eprintln!(
                    "salsa-client: copying this program to {}: {e}; the logon starts it where it is",
                    kept.display()
                );
                me
            }
        }
    };
    let command = logon_command(&program, config);
    let out = reg()
        .args([
            "add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &command, "/f",
        ])
        .output()
        .context("running reg.exe")?;
    if !out.status.success() {
        bail!(
            "reg.exe add {RUN_KEY} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(program)
}

/// The client no longer starts at logon.
pub fn stop_at_logon() {
    match reg()
        .args(["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])
        .output()
    {
        // Nothing to delete is as good.
        Ok(_) => {}
        Err(e) => eprintln!("salsa-client: removing its start at logon (reg.exe): {e}"),
    }
}

/// Whether this client is the service's helper ([`following`]), which follows the input desktop.
static FOLLOW: AtomicBool = AtomicBool::new(false);

/// This process is the service's helper, on `winsta0\winlogon` as LocalSystem: from now on each
/// thread that reads the screen or sends input follows the input desktop first ([`follow`]).
pub fn following() {
    FOLLOW.store(true, Ordering::Relaxed);
}

thread_local! {
    /// The desktop this thread was last moved to, kept open while it is the thread's.
    static DESK: RefCell<Option<winsafe::guard::CloseDesktopGuard>> = const { RefCell::new(None) };
}

/// Moves this thread to the desktop that has the input now (the user's, Winlogon's, the screen
/// saver's), when this process is the service's helper: GDI then reads that desktop, and
/// `SendInput` reaches it. A thread with a window or a hook of its own can't move: the threads
/// that read and type have none.
fn follow() {
    static FAILED: AtomicBool = AtomicBool::new(false);
    if !FOLLOW.load(Ordering::Relaxed) {
        return;
    }
    let moved =
        winsafe::HDESK::OpenInputDesktop(None, false, winsafe::co::DESKTOP_RIGHTS::GENERIC_ALL)
            .and_then(|desk| {
                desk.SetThreadDesktop()?;
                // The one it leaves is closed: no thread is on it now.
                DESK.with(|d| *d.borrow_mut() = Some(desk));
                Ok(())
            });
    match moved {
        Ok(()) => {
            if FAILED.swap(false, Ordering::Relaxed) {
                println!("salsa-client: following the input desktop again");
            }
        }
        // Said once, until it works again.
        Err(e) if !FAILED.swap(true, Ordering::Relaxed) => {
            eprintln!("salsa-client: following the input desktop: {e}");
        }
        Err(_) => {}
    }
}

/// Whether this process's session shows the lock screen, the sign-in's or a UAC prompt, by the rule
/// and the signs of [`crate::files::lock`]; `service` is the service's word, where there is one.
pub fn locked(service: Option<bool>) -> bool {
    let desktop =
        winsafe::HDESK::OpenInputDesktop(None, false, winsafe::co::DESKTOP_RIGHTS::SWITCHDESKTOP);
    let sign_in = win_custody::current_session_id().and_then(|session| {
        let processes = win_custody::session_processes()?;
        let named = processes.iter().map(|p| (p.session_id, p.name.as_deref()));
        Ok(lock::sign_in_shown(session, named))
    });
    lock::locked(service, sign_in.ok().flatten(), desktop.is_ok())
}

/// Where an account's folders are, by the numbers Windows gives them.
const USER_FOLDERS: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders";
const DOWNLOADS: &str = "{374DE290-123F-4565-9164-39C4925E467B}";

/// The account's Downloads, wherever they were moved to; `home` is the account's own folder.
pub fn downloads(home: &Path) -> PathBuf {
    /// `reg.exe` with no console window of its own.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let asked = reg()
        .args(["query", USER_FOLDERS, "/v", DOWNLOADS])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let said = asked.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    // `    {NUMBER}    REG_EXPAND_SZ    %USERPROFILE%\Downloads`
    said.ok()
        .as_deref()
        .and_then(|said| said.lines().find_map(|line| line.split_once("_SZ    ")))
        .map_or_else(
            || home.join("Downloads"),
            |(_, folder)| under(home, folder.trim_end()),
        )
}

/// `said` with `%USERPROFILE%` as `home`: not what this process's environment says, which is the
/// service's in a program the service started as a person.
fn under(home: &Path, said: &str) -> PathBuf {
    const PROFILE: &str = "%USERPROFILE%";
    match said.get(..PROFILE.len()) {
        Some(start) if start.eq_ignore_ascii_case(PROFILE) => {
            home.join(said[PROFILE.len()..].trim_start_matches('\\'))
        }
        _ => PathBuf::from(said),
    }
}

/// The open sessions of the computer's own screen, for the idle lock's nudges.
static AWAKE: Mutex<Awake> = Mutex::new(Awake::new());

fn awake(change: impl FnOnce(&mut Awake)) {
    if let Ok(mut awake) = AWAKE.lock() {
        change(&mut awake);
    }
}

/// Starts, once, the thread that nudges the idle timer while a session is quiet ([`awake`]): a
/// relative pointer move of no distance (`MOUSEEVENTF_MOVE`, 0, 0), which Windows counts as input
/// and which moves the pointer nowhere, wherever it is (on another monitor too). An absolute move
/// to where it is (enigo's relative move, by default) would be mapped to the primary monitor.
fn keep_awake() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let started = std::thread::Builder::new()
            .name("salsa-awake".into())
            .spawn(|| {
                let settings = Settings {
                    windows_subject_to_mouse_speed_and_acceleration_level: true,
                    ..Settings::default()
                };
                let mut enigo = match Enigo::new(&settings) {
                    Ok(enigo) => enigo,
                    Err(e) => {
                        eprintln!("salsa-client: keeping the idle lock away: {e}");
                        return;
                    }
                };
                let mut failed = false;
                loop {
                    std::thread::sleep(awake::LOOK);
                    let mut due = false;
                    awake(|a| due = a.due(Instant::now()));
                    if !due {
                        continue;
                    }
                    // It fails while the secure desktop has the input (a lock), except in the
                    // service's helper, which follows it: said once.
                    follow();
                    match enigo.move_mouse(0, 0, Coordinate::Rel) {
                        Ok(()) => failed = false,
                        Err(e) if !failed => {
                            failed = true;
                            eprintln!("salsa-client: keeping the idle lock away: {e}");
                        }
                        Err(_) => {}
                    }
                }
            });
        if let Err(e) = started {
            eprintln!("salsa-client: keeping the idle lock away: {e}");
        }
    });
}

/// The primary monitor, its keyboard and its mouse.
pub struct OwnScreen {
    enigo: Enigo,
    keyboard: Keyboard,
    buttons: u8,
    steady: Steady,
}

impl OwnScreen {
    pub fn new() -> io::Result<Self> {
        dpi_aware();
        let enigo = Enigo::new(&Settings::default()).map_err(io::Error::other)?;
        keep_awake();
        // Counted open until it is dropped, a failed first capture's too.
        awake(Awake::opened);
        let mut me = Self {
            enigo,
            keyboard: Keyboard::default(),
            buttons: 0,
            steady: Steady::default(),
        };
        // It fails now rather than at the first update when the screen can't be read at all, nor
        // a picture stand in for it. (Each session's own first capture is from an empty frame
        // again, so it gets the stand-in too: `Steady`.)
        me.capture(&mut Frame::default())?;
        Ok(me)
    }
}

impl Drop for OwnScreen {
    fn drop(&mut self) {
        awake(Awake::closed);
    }
}

/// The primary monitor's picture: width, height and RGBA bytes. GDI reads the virtual screen,
/// whose top left is the leftmost and topmost monitor's; the primary monitor's top left is (0, 0).
fn primary() -> io::Result<(u32, u32, Vec<u8>)> {
    let shot = win_screenshot::prelude::capture_display()
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let displays = display_info::DisplayInfo::all().map_err(io::Error::other)?;
    let origin = (
        displays.iter().map(|d| d.x).min().unwrap_or(0),
        displays.iter().map(|d| d.y).min().unwrap_or(0),
    );
    let size = displays
        .iter()
        .find(|d| d.is_primary)
        .map(|d| (d.width, d.height));
    Ok(crop(shot.width, shot.height, shot.pixels, origin, size))
}

/// What the sessions opened while the screen can't be read start from.
static HELD: Held = Held::new();

/// The primary monitor's size, when the system says.
fn primary_size() -> Option<(u16, u16)> {
    let displays = display_info::DisplayInfo::all().ok()?;
    let primary = displays.iter().find(|d| d.is_primary)?;
    Some((
        u16::try_from(primary.width).ok()?,
        u16::try_from(primary.height).ok()?,
    ))
}

/// The primary monitor's part of a `width × height` picture of the virtual screen whose top left
/// is `origin`, when it lies inside; else the whole picture.
fn crop(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    origin: (i32, i32),
    primary: Option<(u32, u32)>,
) -> (u32, u32, Vec<u8>) {
    let (Some((w, h)), Ok(x), Ok(y)) = (
        primary,
        u32::try_from(-i64::from(origin.0)),
        u32::try_from(-i64::from(origin.1)),
    ) else {
        return (width, height, rgba);
    };
    if (x, y, w, h) == (0, 0, width, height) || x + w > width || y + h > height || w == 0 {
        return (width, height, rgba);
    }
    let mut out = Vec::with_capacity(4 * (w * h) as usize);
    for row in y..y + h {
        let at = 4 * (row * width + x) as usize;
        out.extend_from_slice(&rgba[at..at + 4 * w as usize]);
    }
    (w, h, out)
}

/// The primary monitor's picture into `frame`, which is left as it was when it can't be read.
fn read_primary(frame: &mut Frame) -> io::Result<()> {
    let (w, h, rgba) = primary()?;
    let (Ok(width), Ok(height)) = (u16::try_from(w), u16::try_from(h)) else {
        return Err(io::Error::other(format!("a screen of {w} × {h}")));
    };
    if width == 0 || height == 0 || rgba.len() != 4 * usize::from(width) * usize::from(height) {
        return Err(io::Error::other(format!("a screen of {w} × {h}")));
    }
    frame.resize(width, height);
    for (out, [r, g, b, _]) in frame.pixels.iter_mut().zip(rgba.as_chunks::<4>().0) {
        *out = u32::from(*r) << 16 | u32::from(*g) << 8 | u32::from(*b);
    }
    Ok(())
}

impl Screen for OwnScreen {
    fn capture(&mut self, frame: &mut Frame) -> io::Result<()> {
        follow();
        // While it can't be read (a lock, a UAC prompt): the last picture, or black (`Steady`).
        self.steady
            .capture(&HELD, frame, read_primary, primary_size)
    }

    fn key(&mut self, keysym: u32, down: bool) {
        awake(|a| a.input(Instant::now()));
        if FOLLOW.load(Ordering::Relaxed) && self.keyboard.secure_attention(keysym, down) {
            // No SendInput makes it: the service sends it (`crate::service`), on this line.
            println!("{}", crate::service::SAS_LINE);
            return;
        }
        follow();
        let Some(sent) = self.keyboard.event(keysym, down) else {
            return;
        };
        let result = match sent {
            Sent::Vk(vk) => self.enigo.key(
                enigo::Key::Other(u32::from(vk)),
                if down {
                    Direction::Press
                } else {
                    Direction::Release
                },
            ),
            // A character is typed whole on its press.
            Sent::Unicode(units) if down => self.enigo.text(&String::from_utf16_lossy(&units)),
            Sent::Unicode(_) => Ok(()),
        };
        if let Err(e) = result {
            eprintln!("salsa-client: a key: {e}");
        }
    }

    fn pointer(&mut self, mask: u8, x: u16, y: u16) {
        awake(|a| a.input(Instant::now()));
        follow();
        let (w, h) = self.steady.size();
        let (x, y) = (
            i32::from(x.min(w.saturating_sub(1))),
            i32::from(y.min(h.saturating_sub(1))),
        );
        let mut results = vec![self.enigo.move_mouse(x, y, Coordinate::Abs)];
        for change in mouse_changes(self.buttons, mask) {
            results.push(match change {
                Mouse::Button { button, down } => self.enigo.button(
                    match button {
                        Button::Left => enigo::Button::Left,
                        Button::Middle => enigo::Button::Middle,
                        Button::Right => enigo::Button::Right,
                    },
                    if down {
                        Direction::Press
                    } else {
                        Direction::Release
                    },
                ),
                // enigo's vertical notch is positive down the page; RFB's delta positive up.
                Mouse::Wheel {
                    horizontal: false,
                    delta,
                } => self.enigo.scroll(-delta.signum(), Axis::Vertical),
                Mouse::Wheel {
                    horizontal: true,
                    delta,
                } => self.enigo.scroll(delta.signum(), Axis::Horizontal),
            });
        }
        self.buttons = mask;
        for e in results.into_iter().filter_map(Result::err) {
            eprintln!("salsa-client: the pointer: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_primary_monitor_is_cut_from_the_virtual_screen() {
        // A 2 × 1 monitor at the right of a 1 × 1 one: the virtual screen is 3 × 1 from x = -1.
        let rgba: Vec<u8> = (0..12).collect();
        assert_eq!(
            crop(3, 1, rgba.clone(), (-1, 0), Some((2, 1))),
            (2, 1, (4..12).collect())
        );
        // One monitor, or none known: the whole picture.
        assert_eq!(
            crop(3, 1, rgba.clone(), (0, 0), Some((3, 1))),
            (3, 1, rgba.clone())
        );
        assert_eq!(crop(3, 1, rgba.clone(), (0, 0), None), (3, 1, rgba.clone()));
        // A primary that doesn't fit: the whole picture.
        assert_eq!(
            crop(3, 1, rgba.clone(), (-2, 0), Some((2, 1))),
            (3, 1, rgba)
        );
    }

    #[test]
    fn the_downloads_folder_is_the_account_s_own() {
        let home = Path::new(r"C:\Users\a b");
        for (said, want) in [
            (r"%USERPROFILE%\Downloads", r"C:\Users\a b\Downloads"),
            (r"%UserProfile%\In", r"C:\Users\a b\In"),
            (r"D:\Downloads", r"D:\Downloads"),
        ] {
            assert_eq!(under(home, said), Path::new(want));
        }
    }

    #[test]
    fn the_logon_command_starts_it_minimized() {
        let command = logon_command(
            Path::new(r"C:\Users\a b\AppData\Local\Salsa\salsa-client.exe"),
            Path::new(r"C:\Users\a b\AppData\Roaming\Salsa\client.json"),
        );
        assert_eq!(
            command,
            r#"cmd.exe /c start "Salsa client" /min "C:\Users\a b\AppData\Local\Salsa\salsa-client.exe" run --config "C:\Users\a b\AppData\Roaming\Salsa\client.json""#
        );
    }
}
