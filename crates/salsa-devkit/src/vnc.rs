//! `salsa-dev testenv vnc`: an X desktop served over VNC, for the desktop
//! tests and `just dev-ssh`. Xvfb on a free display, an xterm running a bare bash, and x11vnc on
//! 127.0.0.1, with VNC authentication or none. GPL test-time tools from the dev shell, never
//! linked or vendored.
//!
//! `--server tigervnc` serves the desktop with TigerVNC's Xvnc instead, which is the X
//! server and the VNC server in one, on a port of 127.0.0.1; `--rfb 3.3` makes it speak RFB 3.3
//! (its `-Protocol3.3`), and `--security` VeNCrypt: X509None, X509Vnc or X509Plain with a fresh
//! certificate for `localhost` alone, which a fresh test CA signed, whose SHA-256 and whose CA's
//! PEM file its JSON line gives (a target at 127.0.0.1 is one its CA didn't sign the certificate
//! for), or TLSVnc (anonymous TLS, which Salsa refuses). TigerVNC checks X509Plain's users through PAM (its service `vnc`), which a
//! machine without that service refuses every user.
//!
//! - Every program runs with `DISPLAY=:N` and without `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE` and
//!   `XAUTHORITY`: x11vnc exits at once when it sees a Wayland session, and the session's own
//!   display is never touched.
//! - Its files live in a new directory (0700), removed when it stops.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::testenv::{terminate_child, which};

/// How long each program may take to start.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// The X screen's sides.
pub const SIDE: std::ops::RangeInclusive<u16> = 64..=4096;

/// `--size WxH`, each side 64–4096.
pub fn parse_size(s: &str) -> Result<(u16, u16), String> {
    let bad = || format!("{s:?} isn't WxH with each side from 64 to 4096");
    let (w, h) = s.split_once('x').ok_or_else(bad)?;
    let side = |v: &str| v.parse::<u16>().ok().filter(|n| SIDE.contains(n));
    Ok((side(w).ok_or_else(bad)?, side(h).ok_or_else(bad)?))
}

/// The VNC server a testenv runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum VncServer {
    /// x11vnc 0.9 on Xvfb.
    X11vnc,
    /// TigerVNC's Xvnc, the X server itself.
    Tigervnc,
}

impl VncServer {
    pub fn name(self) -> &'static str {
        match self {
            Self::X11vnc => "x11vnc",
            Self::Tigervnc => "tigervnc",
        }
    }
}

/// The RFB version a TigerVNC testenv speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RfbVersion {
    #[value(name = "3.8")]
    V38,
    #[value(name = "3.3")]
    V33,
}

impl RfbVersion {
    pub fn name(self) -> &'static str {
        match self {
            Self::V38 => "3.8",
            Self::V33 => "3.3",
        }
    }
}

/// The security type a TigerVNC testenv offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum VncSecurity {
    /// VNC authentication with `--password-file`, None without.
    #[default]
    #[value(name = "default")]
    Default,
    /// VeNCrypt X509None: TLS with the testenv's certificate, and nothing inside it.
    #[value(name = "x509none")]
    X509None,
    /// VeNCrypt X509Vnc: TLS, then VNC authentication with `--password-file`.
    #[value(name = "x509vnc")]
    X509Vnc,
    /// VeNCrypt X509Plain: TLS, then a user and a password, which TigerVNC checks through PAM.
    #[value(name = "x509plain")]
    X509Plain,
    /// VeNCrypt TLSVnc: anonymous TLS, then VNC authentication with `--password-file`.
    #[value(name = "tlsvnc")]
    TlsVnc,
}

impl VncSecurity {
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::X509None => "x509none",
            Self::X509Vnc => "x509vnc",
            Self::X509Plain => "x509plain",
            Self::TlsVnc => "tlsvnc",
        }
    }

    /// Xvnc's `-SecurityTypes`, with a password or without.
    fn types(self, password: bool) -> &'static str {
        match self {
            Self::Default if password => "VncAuth",
            Self::Default => "None",
            Self::X509None => "X509None",
            Self::X509Vnc => "X509Vnc",
            Self::X509Plain => "X509Plain",
            Self::TlsVnc => "TLSVnc",
        }
    }

    /// Whether it serves the testenv's certificate.
    fn x509(self) -> bool {
        matches!(self, Self::X509None | Self::X509Vnc | Self::X509Plain)
    }

    /// Whether it needs `--password-file`: VNC authentication inside TLS.
    fn needs_password(self) -> bool {
        matches!(self, Self::X509Vnc | Self::TlsVnc)
    }
}

/// What a testenv serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VncOptions {
    pub server: VncServer,
    pub rfb: RfbVersion,
    /// TigerVNC's security type.
    pub security: VncSecurity,
    /// TigerVNC's `-RawKeyboard`: a key sent as QEMU's Extended Key Event is typed by its
    /// scancode in the server's layout, as QEMU types it, not by its keysym.
    pub raw_keyboard: bool,
}

impl Default for VncOptions {
    fn default() -> Self {
        Self {
            server: VncServer::X11vnc,
            rfb: RfbVersion::V38,
            security: VncSecurity::Default,
            raw_keyboard: false,
        }
    }
}

/// A running desktop.
pub struct VncEnv {
    pub display: u32,
    pub port: u16,
    pub size: (u16, u16),
    pub password: bool,
    pub options: VncOptions,
    /// The SHA-256 of the X.509 certificate VeNCrypt serves, as hex.
    pub cert_sha256: Option<String>,
    /// The PEM file of the CA that signed it.
    pub cert_ca: Option<PathBuf>,
    pub dir: tempfile::TempDir,
    /// Xvfb, or Xvnc, which is also the VNC server.
    xvfb: Child,
    xterm: Child,
    /// x11vnc, on Xvfb.
    x11vnc: Option<Child>,
}

/// A command for the desktop's display, without the session's display variables.
pub(crate) fn x_command(program: &Path, display: u32) -> Command {
    let mut c = Command::new(program);
    c.env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_SESSION_TYPE")
        .env_remove("XAUTHORITY")
        .env("DISPLAY", format!(":{display}"))
        .stdin(Stdio::null());
    c
}

/// The first line a child writes to `out`, within [`START_TIMEOUT`].
fn first_line(out: impl Read + Send + 'static) -> Option<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let mut reader = BufReader::new(out);
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
        // Keep draining, so the child never blocks on a full pipe.
        let _ = std::io::copy(&mut reader, &mut std::io::sink());
    });
    rx.recv_timeout(START_TIMEOUT).ok()
}

impl VncEnv {
    /// Starts Xvfb, the xterm and x11vnc. The password, if any, is the first line of
    /// `password_file`; it reaches x11vnc only through a file in the directory, which x11vnc
    /// removes once it has read it (`rm:`).
    pub fn start(size: (u16, u16), password_file: Option<&Path>) -> Result<Self> {
        Self::start_with(size, password_file, VncOptions::default())
    }

    /// As [`Self::start`], with the server of `options`.
    pub fn start_with(
        size: (u16, u16),
        password_file: Option<&Path>,
        options: VncOptions,
    ) -> Result<Self> {
        let password = password_file.map(read_password_file).transpose()?;
        let dir = tempfile::Builder::new().prefix("salsa-vnc.").tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        if options.server == VncServer::Tigervnc {
            return start_tigervnc(dir, size, password.as_deref().map(String::as_str), options);
        }
        if options.rfb != RfbVersion::V38 {
            bail!("--rfb {} needs --server tigervnc", options.rfb.name());
        }
        if options.raw_keyboard {
            bail!("--raw-keyboard needs --server tigervnc");
        }
        if options.security != VncSecurity::Default {
            bail!(
                "--security {} needs --server tigervnc",
                options.security.name()
            );
        }
        let (display, mut xvfb, mut xterm) = start_desktop(XServer::Xvfb, dir.path(), size, None)?;
        match start_x11vnc(dir.path(), display, password.as_deref().map(String::as_str)) {
            Ok((x11vnc, port)) => Ok(Self {
                display,
                port,
                size,
                password: password.is_some(),
                options,
                cert_sha256: None,
                cert_ca: None,
                dir,
                xvfb,
                xterm,
                x11vnc: Some(x11vnc),
            }),
            Err(e) => {
                terminate_child(&mut xterm);
                terminate_child(&mut xvfb);
                Err(e)
            }
        }
    }

    /// The VNC server's log: x11vnc's, or Xvnc's.
    pub fn log_file(&self) -> PathBuf {
        match self.options.server {
            VncServer::X11vnc => self.dir.path().join("x11vnc.log"),
            VncServer::Tigervnc => self.dir.path().join("xvnc.log"),
        }
    }

    /// The X server's name.
    pub fn x_server(&self) -> &'static str {
        match self.options.server {
            VncServer::X11vnc => "Xvfb",
            VncServer::Tigervnc => "Xvnc",
        }
    }

    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.port,
            "display": format!(":{}", self.display),
            "width": self.size.0,
            "height": self.size.1,
            "password": self.password,
            "server": self.options.server.name(),
            "rfb": self.options.rfb.name(),
            "security": self.options.security.name(),
            "cert_sha256": self.cert_sha256,
            "cert_ca": self.cert_ca,
            "raw_keyboard": self.options.raw_keyboard,
            "pid": std::process::id(),
            "dir": self.dir.path(),
            "log_file": self.log_file(),
        })
    }

    /// The program that has exited, if one has.
    pub fn exited(&mut self) -> Option<&'static str> {
        let x_server = self.x_server();
        for (name, child) in [
            ("x11vnc", self.x11vnc.as_mut()),
            ("xterm", Some(&mut self.xterm)),
            (x_server, Some(&mut self.xvfb)),
        ] {
            if child.is_some_and(|c| matches!(c.try_wait(), Ok(Some(_)))) {
                return Some(name);
            }
        }
        None
    }

    /// Stops x11vnc, the xterm and the X server, in that order, and removes the directory.
    pub fn stop(mut self) {
        if let Some(x11vnc) = &mut self.x11vnc {
            terminate_child(x11vnc);
        }
        terminate_child(&mut self.xterm);
        terminate_child(&mut self.xvfb);
    }
}

/// The first line of `--password-file`, which must hold one.
pub(crate) fn read_password_file(file: &Path) -> Result<zeroize::Zeroizing<String>> {
    let text = zeroize::Zeroizing::new(
        std::fs::read_to_string(file)
            .with_context(|| format!("reading --password-file {}", file.display()))?,
    );
    let line = text.lines().next().unwrap_or_default().to_owned();
    if line.is_empty() {
        bail!(
            "--password-file {} has no password on its first line",
            file.display()
        );
    }
    Ok(zeroize::Zeroizing::new(line))
}

/// The X server a desktop runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XServer {
    /// Xvfb: its screen keeps the size it starts at.
    Xvfb,
    /// TigerVNC's Xvnc: RandR takes any size. Its VNC side listens on no TCP port,
    /// only on `DIR/xvnc.sock` (0600), which nothing uses: `-rfbport -1` alone is fatal.
    Xvnc,
}

impl XServer {
    /// An rdp testenv's: Xvnc with `--resize`, Xvfb without.
    pub fn for_resize(resize: bool) -> Self {
        if resize { Self::Xvnc } else { Self::Xvfb }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Xvfb => "Xvfb",
            Self::Xvnc => "Xvnc",
        }
    }
}

/// `server` on a free display at `size`, and the xterm (`100x30+0+0`, bash with the testenv's
/// prompt, in `home`, its HOME, or else in `dir`): the display, the X server's child and the
/// xterm's. Their logs go to `dir`.
pub(crate) fn start_desktop(
    server: XServer,
    dir: &Path,
    size: (u16, u16),
    home: Option<&Path>,
) -> Result<(u32, Child, Child)> {
    start_desktop_with(server, dir, size, None, home)
}

/// As [`start_desktop`]; with `vnc`, Xvnc's VNC side takes these arguments in place of the
/// unix socket nothing uses.
fn start_desktop_with(
    server: XServer,
    dir: &Path,
    size: (u16, u16),
    vnc: Option<&[String]>,
    home: Option<&Path>,
) -> Result<(u32, Child, Child)> {
    let name = server.name();
    let mut command = Command::new(which(name)?);
    command
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_SESSION_TYPE")
        .env_remove("XAUTHORITY")
        .args(["-displayfd", "1", "-nolisten", "tcp"]);
    match server {
        XServer::Xvfb => {
            command
                .args(["-screen", "0"])
                .arg(format!("{}x{}x24", size.0, size.1));
        }
        XServer::Xvnc => {
            // The socket's path is relative to `dir`, Xvnc's working directory: a socket's
            // path holds at most 107 bytes, which `DIR/xvnc.sock` passes under a long TMPDIR
            // (a check run's), and Xvnc then exits without naming its display.
            command
                .current_dir(dir)
                .arg("-geometry")
                .arg(format!("{}x{}", size.0, size.1))
                .args(["-depth", "24"]);
            match vnc {
                Some(args) => {
                    command.args(args);
                }
                None => {
                    command
                        .args(["-SecurityTypes", "None", "-rfbport", "-1"])
                        .args(["-rfbunixpath", "xvnc.sock", "-rfbunixmode", "0600"]);
                }
            }
        }
    }
    let log = format!("{}.log", name.to_lowercase());
    let mut xvfb = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log_file(dir, &log)?)
        .spawn()
        .with_context(|| format!("starting {name}"))?;
    let display =
        first_line(xvfb.stdout.take().expect("piped")).and_then(|l| l.trim().parse::<u32>().ok());
    let Some(display) = display else {
        terminate_child(&mut xvfb);
        bail!("{name} didn't name its display within {START_TIMEOUT:?}");
    };

    // PS1 goes as `env`'s argument: nixpkgs' xterm is a bash script, and a bash that isn't
    // interactive drops PS1 from its environment. BackSpace sends DEL, the pty's erase
    // character: the shell's bash has no readline, so the pty does the line editing.
    let xterm = match x_command(&which("xterm")?, display)
        .args([
            "-geometry",
            "100x30+0+0",
            "-xrm",
            "*backarrowKey: false",
            "-e",
            "env",
        ])
        .arg(format!("PS1={} ", crate::testenv::PROMPT))
        .args(["bash", "--noprofile", "--norc"])
        .env("HOME", home.unwrap_or(dir))
        .current_dir(home.unwrap_or(dir))
        .stdout(Stdio::null())
        .stderr(log_file(dir, "xterm.log")?)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            terminate_child(&mut xvfb);
            return Err(e).context("starting xterm");
        }
    };
    Ok((display, xvfb, xterm))
}

pub(crate) fn log_file(dir: &Path, name: &str) -> Result<std::fs::File> {
    Ok(std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join(name))?)
}

/// TigerVNC's Xvnc on a free port of 127.0.0.1, and the xterm on it. The port is one
/// the system had free a moment before, so a lost race is tried again, with another. The
/// password reaches Xvnc only as `vncpasswd -f`'s file in the directory.
fn start_tigervnc(
    dir: tempfile::TempDir,
    size: (u16, u16),
    password: Option<&str>,
    options: VncOptions,
) -> Result<VncEnv> {
    let mut args: Vec<String> = ["-interface", "127.0.0.1", "-localhost", "-AlwaysShared"]
        .map(String::from)
        .to_vec();
    args.extend(["-desktop".into(), "salsa-test".into()]);
    let security = options.security;
    match (security, password) {
        (VncSecurity::X509None | VncSecurity::X509Plain, Some(_)) => {
            bail!("--security {} takes no --password-file", security.name())
        }
        (s, None) if s.needs_password() => {
            bail!("--security {} needs --password-file", s.name())
        }
        _ => {}
    }
    if security != VncSecurity::Default && options.rfb == RfbVersion::V33 {
        bail!(
            "--security {} needs RFB 3.8: 3.3 has no VeNCrypt",
            security.name()
        );
    }
    args.extend([
        "-SecurityTypes".into(),
        security.types(password.is_some()).into(),
    ]);
    if let Some(password) = password {
        let file = dir.path().join("passwd");
        write_vncpasswd(&file, password)?;
        args.extend(["-PasswordFile".into(), file.display().to_string()]);
    }
    let (cert_sha256, cert_ca) = if security.x509() {
        let written = write_certificate(dir.path())?;
        args.extend(["-X509Cert".into(), written.cert.display().to_string()]);
        args.extend(["-X509Key".into(), written.key.display().to_string()]);
        (Some(written.pin), Some(written.ca))
    } else {
        (None, None)
    };
    if security == VncSecurity::X509Plain {
        // The account this runs as: PAM decides its password.
        let user = std::env::var("USER").unwrap_or_else(|_| "salsa".into());
        args.extend(["-PlainUsers".into(), user]);
    }
    if options.rfb == RfbVersion::V33 {
        args.push("-Protocol3.3".into());
    }
    if options.raw_keyboard {
        args.push("-RawKeyboard".into());
    }
    // Xvnc is told its port by number: another process may take it after the pick. Xvnc then
    // exits (or doesn't serve it), and is started again on another.
    let mut last = None;
    for _ in 0..3 {
        let port = crate::testenv::free_port()?;
        let mut with_port = args.clone();
        with_port.extend(["-rfbport".into(), port.to_string()]);
        let (display, mut xvnc, mut xterm) =
            match start_desktop_with(XServer::Xvnc, dir.path(), size, Some(&with_port), None) {
                Ok(started) => started,
                Err(e) => {
                    let log = std::fs::read_to_string(dir.path().join("xvnc.log"));
                    let log = log.unwrap_or_default();
                    if let Some(taken) = crate::testenv::in_use_after_exit("Xvnc", port, &log) {
                        eprintln!("{}", taken.again());
                    }
                    last = Some(e);
                    continue;
                }
            };
        // The display is up once Xvnc has bound its port: a listener there that isn't Xvnc's
        // is another process's, which took the port after the pick.
        let ours = crate::testenv::listening_by(xvnc.id(), port);
        if !ours && crate::testenv::listening_tcp(port).is_some() {
            let taken = crate::testenv::PortInUse {
                what: "Xvnc".into(),
                port,
            };
            eprintln!("{}", taken.again());
            terminate_child(&mut xterm);
            terminate_child(&mut xvnc);
            last = Some(taken.into());
            continue;
        }
        if ours && greets(port) {
            return Ok(VncEnv {
                display,
                port,
                size,
                password: password.is_some(),
                options,
                cert_sha256,
                cert_ca,
                dir,
                xvfb: xvnc,
                xterm,
                x11vnc: None,
            });
        }
        terminate_child(&mut xterm);
        terminate_child(&mut xvnc);
        last = Some(anyhow::anyhow!(
            "Xvnc doesn't greet on 127.0.0.1:{port}; its log is {}",
            dir.path().join("xvnc.log").display()
        ));
    }
    Err(last.expect("tried"))
}

/// The files of [`write_certificate`].
struct Written {
    cert: PathBuf,
    key: PathBuf,
    /// The certificate's SHA-256 (of the DER), as hex.
    pin: String,
    ca: PathBuf,
}

/// A fresh certificate for the name localhost alone (ECDSA P-256), for VeNCrypt's X.509
/// sub-types, which a fresh test CA signed: its PEM file, its key's (0600), its SHA-256, and the
/// CA's PEM file. The CA's key is dropped.
fn write_certificate(dir: &Path) -> Result<Written> {
    use sha2::Digest;
    let ca = crate::cert::TestCa::new("salsa-dev testenv vnc CA", None)?;
    let (cert, key) = ca.server_cert(&["localhost".to_owned()], &[], None)?;
    let written = Written {
        cert: dir.join("x509-cert.pem"),
        key: dir.join("x509-key.pem"),
        pin: salsa_ipc::hex(&sha2::Sha256::digest(cert.der())),
        ca: dir.join("x509-ca.pem"),
    };
    std::fs::write(&written.cert, cert.pem())?;
    crate::cert::write_private(&written.key, key.serialize_pem().as_bytes())?;
    std::fs::write(&written.ca, ca.cert.pem())?;
    Ok(written)
}

/// Whether an RFB server greets on 127.0.0.1:`port` within [`START_TIMEOUT`].
fn greets(port: u16) -> bool {
    let Ok(mut s) = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        START_TIMEOUT,
    ) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(START_TIMEOUT));
    let mut greeting = [0u8; 4];
    s.read_exact(&mut greeting).is_ok() && &greeting == b"RFB "
}

/// `password` as TigerVNC's password file (0600), by `vncpasswd -f`: the password goes on its
/// stdin, never as an argument.
fn write_vncpasswd(file: &Path, password: &str) -> Result<()> {
    let out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?;
    let mut child = Command::new(which("vncpasswd")?)
        .arg("-f")
        .stdin(Stdio::piped())
        .stdout(out)
        .stderr(Stdio::null())
        .spawn()
        .context("starting vncpasswd")?;
    {
        let mut stdin = child.stdin.take().expect("piped");
        writeln!(stdin, "{password}")?;
    }
    let status = child.wait()?;
    if !status.success() || std::fs::metadata(file)?.len() == 0 {
        bail!("vncpasswd -f failed ({status})");
    }
    Ok(())
}

/// x11vnc on the display: its child and the port it printed. `-autoport` can lose a race to
/// another testenv (x11vnc exits before it prints PORT=), so it is started once more.
pub(crate) fn start_x11vnc(
    dir: &Path,
    display: u32,
    password: Option<&str>,
) -> Result<(Child, u16)> {
    let mut last = None;
    for _ in 0..2 {
        match start_x11vnc_once(dir, display, password) {
            Ok(started) => return Ok(started),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("tried"))
}

fn start_x11vnc_once(dir: &Path, display: u32, password: Option<&str>) -> Result<(Child, u16)> {
    let mut c = x_command(&which("x11vnc")?, display);
    c.args(["-display", &format!(":{display}")])
        .args([
            "-localhost",
            "-autoport",
            "5900",
            "-forever",
            "-shared",
            "-norc",
        ])
        .args(["-add_keysyms", "-xrandr"]);
    // The clipboard: without this x11vnc makes its selection window 8 to 45 s
    // after a viewer connects, and until then a viewer's cut text sets no selection.
    c.env("X11VNC_AVOID_WINDOWS", "never");
    // The same variable also starts x11vnc's XFIXES cursor at once, where it used to wait those
    // 8 to 45 s, longer than a test lasts. With it, the picture's update after a new viewer's
    // first click and second key comes 3 s late, or later (measured with x11vnc 0.9.17: 21 ms,
    // then 3,155 ms, in every session; the key-to-present test waits 5 s for it, and
    // failed two times in five). `-noxfixes` keeps the cursor as it was before: x11vnc's own
    // approximation of the shape, not the X server's image.
    c.arg("-noxfixes");
    match password {
        None => {
            c.arg("-nopw");
        }
        Some(password) => {
            let file = dir.join("passwd");
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&file)?;
            writeln!(f, "{password}")?;
            c.arg("-passwdfile").arg(format!("rm:{}", file.display()));
        }
    }
    let mut child = c
        .stdout(Stdio::piped())
        .stderr(log_file(dir, "x11vnc.log")?)
        .spawn()
        .context("starting x11vnc")?;
    let line = first_line(child.stdout.take().expect("piped"));
    let port = line
        .as_deref()
        .and_then(|l| l.trim().strip_prefix("PORT="))
        .and_then(|p| p.parse::<u16>().ok());
    match port {
        Some(port) => Ok((child, port)),
        None => {
            terminate_child(&mut child);
            bail!(
                "x11vnc printed no PORT= ({:?}); its log is {}",
                line.unwrap_or_default(),
                dir.join("x11vnc.log").display()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1024x768"), Ok((1024, 768)));
        assert_eq!(parse_size("64x4096"), Ok((64, 4096)));
        for bad in ["63x100", "100x4097", "1024", "x", "axb", "1024x768x24"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }
}
