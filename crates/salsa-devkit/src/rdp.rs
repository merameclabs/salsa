//! `salsa-dev testenv rdp`: an X desktop served over RDP, for the RDP
//! tests and `just dev-ssh`. Xvfb on a free display, the same xterm as `testenv vnc`, and
//! FreeRDP's shadow server on 127.0.0.1, sharing the display. GPL and Apache test-time tools from
//! the dev shell, never linked or vendored.
//!
//! - The shadow server sends only Planar with `--codec planar`'s flags, only
//!   Progressive with `--codec progressive`'s, and cursor shapes with
//!   `+server-side-cursor`, whatever its help says.
//! - **`--codec avc420` and `avc444`**: to a client that leaves AVC enabled
//!   (the Video profile) the server sends AVC420, which only the patched server does to a GFX 10
//!   client, so it needs `--gfx-reset`; or AVC444v2, stock or patched. To a client whose
//!   confirm has `AVC_DISABLED`, either sends Planar.
//! - **The account:** NLA checks `DIR/sam`, the line `winpr-hash -u USER -p PASSWORD -f sam`
//!   prints. The NT hash is computed here, so the password never reaches a command line.
//! - **The certificate:** a fresh self-signed P-256 certificate in
//!   `$XDG_CONFIG_HOME/freerdp/shadow/`, written before the server starts, so that the testenv
//!   knows its pin.
//! - **`--gfx-reset`** runs the dev shell's patched shadow server
//!   (`$SALSA_SHADOW_GFX_RESET`) in place of `freerdp-shadow-cli`, with the same arguments: it
//!   resets its graphics pipeline in-channel when a client re-advertises, as MS-RDPEGFX allows
//!   from GFX 10.3. Windows doesn't (Server 2016 doesn't answer, and 2025 confirms with
//!   no reset). The stock server, the default, confirms and draws on.
//! - **`--audio`** makes `DIR/audio.fifo` (0600) and runs the patched
//!   server with `SALSA_SHADOW_AUDIO` naming it: the server plays the PCM written into it (signed
//!   16-bit stereo at 44,100 Hz, `salsa-dev tone`'s) to its clients' RDPSND, and logs each onset.
//!   It implies `--gfx-reset`. Its server offers PCM alone, as a host without AAC does.
//! - **`--aac`** (AAC passthrough) is `--audio` with `SALSA_SHADOW_AAC` set: the server offers
//!   AAC too, and sends one raw AAC-LC access unit a wave, as Windows Server 2025 does.
//! - **`--resize`** runs the desktop on TigerVNC's Xvnc in place of Xvfb
//!   (F2, F3: Xvfb's screen keeps its first size), and the patched server with `SALSA_SHADOW_DISP`
//!   set: each client gets a Display Control channel, and a monitor layout resizes the X screen,
//!   which the server then follows. It implies `--gfx-reset`; `--size` is the starting
//!   screen.
//! - **`--kerberos FILE`**, FILE being `testenv kdc`'s JSON: the patched
//!   server with `/keytab:` its keytab, `KRB5_CONFIG` its krb5.conf and `SALSA_SHADOW_KERBEROS`
//!   set, so that it accepts Kerberos for `TERMSRV/localhost`. The SAM file stays: the
//!   server takes NTLM for the account too. It implies `--gfx-reset`.
//! - **`--no-restricted-admin`** passes FreeRDP's `-restricted-admin`: the server refuses a
//!   request that requires Restricted Admin, and confirms others without the flag.
//! - **`--vnc-password-file FILE`** serves the same display over VNC too: x11vnc on
//!   127.0.0.1, as `testenv vnc` runs it, with VNC authentication and FILE's first line as the
//!   password. One desktop, two ways: `just demo-local`'s self-vnc and self-rdp.
//! - **`--home DIR`** is the xterm's HOME and working directory, in place of the
//!   testenv's own directory.
//! - Every program runs with `DISPLAY=:N` and without `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE` and
//!   `XAUTHORITY`. Its files live in a new directory (0700), removed when it stops.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use md4::Digest;
use serde_json::json;

use crate::testenv::{terminate_child, which};
use crate::vnc::{XServer, log_file, read_password_file, start_desktop, start_x11vnc, x_command};

/// How long the shadow server may take to listen.
const LISTEN_TIMEOUT: Duration = Duration::from_secs(10);
/// The X screen's sides.
pub const SIDE: std::ops::RangeInclusive<u16> = 200..=4096;
/// The account's user without `--user`.
pub const DEFAULT_USER: &str = "salsa";
/// The dev shell's patched shadow server.
pub const GFX_RESET_VAR: &str = "SALSA_SHADOW_GFX_RESET";
/// What `--codec avc420` without `--gfx-reset` says.
pub const AVC420_NEEDS_RESET: &str = "--codec avc420 needs --gfx-reset: only the dev shell's \
     patched shadow server sends AVC420 to a GFX 10 client";
/// The patched shadow server's sound source: the FIFO it reads PCM from.
pub const AUDIO_VAR: &str = "SALSA_SHADOW_AUDIO";
/// The patched shadow server's AAC (AAC passthrough): set, it offers AAC, one access unit a wave.
pub const AAC_VAR: &str = "SALSA_SHADOW_AAC";
/// The patched shadow server's Display Control: set, each client gets the channel.
pub const DISP_VAR: &str = "SALSA_SHADOW_DISP";
/// What `--gfx-reset` says without [`GFX_RESET_VAR`].
pub const GFX_RESET_MISSING: &str = "--gfx-reset needs SALSA_SHADOW_GFX_RESET, the dev shell's \
     patched shadow server: run inside nix develop";

/// The shadow server to run: the patched one for `--gfx-reset`, else `freerdp-shadow-cli` on
/// PATH.
pub fn shadow_server(gfx_reset: bool) -> Result<PathBuf> {
    if !gfx_reset {
        return which("freerdp-shadow-cli");
    }
    match std::env::var_os(GFX_RESET_VAR) {
        Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
        _ => bail!("{GFX_RESET_MISSING}"),
    }
}

/// What the shadow server sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GfxCodec {
    /// The default server, flag for flag: Planar and nothing else.
    #[default]
    Planar,
    /// Progressive left on: one `WireToSurface2` for the whole screen a frame, and nothing else.
    Progressive,
    /// AVC420 to a client that allows AVC (the patched server only), Planar otherwise.
    Avc420,
    /// AVC444v2 to a client that allows AVC, Planar otherwise.
    Avc444,
    /// Legacy RDP hosts: no graphics pipeline, no RemoteFX and no NSCodec surface bits, so the
    /// server sends Bitmap Updates (RDP 6.0 planar at a 32 bpp client's depth), as xrdp 0.9 does.
    Legacy,
    /// RemoteFX and NSCodec: no graphics pipeline, and RemoteFX surface bits (Stream Surface Bits
    /// in frame markers), as a Windows host with GFX off by policy sends them.
    LegacyRfx,
    /// No graphics pipeline, and NSCodec surface bits.
    LegacyNsc,
    /// RemoteFX inside GFX: `RDPGFX_CODECID_CAVIDEO` to a client that advertises the RemoteFX
    /// bitmap codec (as Salsa does), a whole screen a frame.
    Cavideo,
}

impl GfxCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planar => "planar",
            Self::Progressive => "progressive",
            Self::Avc420 => "avc420",
            Self::Avc444 => "avc444",
            Self::Legacy => "legacy",
            Self::LegacyRfx => "legacy-rfx",
            Self::LegacyNsc => "legacy-nsc",
            Self::Cavideo => "cavideo",
        }
    }

    /// `--codec planar|progressive|avc420|avc444|legacy|legacy-rfx|legacy-nsc|cavideo`.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "planar" => Ok(Self::Planar),
            "progressive" => Ok(Self::Progressive),
            "avc420" => Ok(Self::Avc420),
            "avc444" => Ok(Self::Avc444),
            "legacy" => Ok(Self::Legacy),
            "legacy-rfx" => Ok(Self::LegacyRfx),
            "legacy-nsc" => Ok(Self::LegacyNsc),
            "cavideo" => Ok(Self::Cavideo),
            _ => Err(format!(
                "{s:?} isn't planar, progressive, avc420, avc444, legacy, legacy-rfx, legacy-nsc \
                 or cavideo"
            )),
        }
    }

    /// Whether it needs the patched server (`--gfx-reset`): AVC420 does.
    pub fn needs_gfx_reset(self) -> bool {
        self == Self::Avc420
    }

    /// The shadow server's flags for it.
    fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Planar => &[
                "-gfx-avc420",
                "-gfx-avc444",
                "-gfx-progressive",
                "-gfx-rfx",
                "+server-side-cursor",
            ],
            // RemoteFX off: to a client that advertises its bitmap codec (as Salsa does), the
            // server would send CAVIDEO in Progressive's place.
            Self::Progressive => &[
                "-gfx-avc420",
                "-gfx-avc444",
                "-gfx-rfx",
                "+server-side-cursor",
            ],
            Self::Avc420 => &[
                "+gfx-avc420",
                "-gfx-avc444",
                "-gfx-progressive",
                "-gfx-rfx",
                "+server-side-cursor",
            ],
            Self::Avc444 => &[
                "+gfx-avc444",
                "-gfx-avc420",
                "-gfx-progressive",
                "-gfx-rfx",
                "+server-side-cursor",
            ],
            Self::Legacy => &["-gfx", "-rfx", "-nsc", "+server-side-cursor"],
            Self::LegacyRfx => &["-gfx", "+rfx", "-nsc", "+server-side-cursor"],
            Self::LegacyNsc => &["-gfx", "-rfx", "+nsc", "+server-side-cursor"],
            Self::Cavideo => &[
                "-gfx-avc420",
                "-gfx-avc444",
                "-gfx-progressive",
                "+gfx-rfx",
                "+server-side-cursor",
            ],
        }
    }
}

/// `--size WxH`, each side 200–4096.
pub fn parse_size(s: &str) -> Result<(u16, u16), String> {
    let bad = || format!("{s:?} isn't WxH with each side from 200 to 4096");
    let (w, h) = s.split_once('x').ok_or_else(bad)?;
    let side = |v: &str| v.parse::<u16>().ok().filter(|n| SIDE.contains(n));
    Ok((side(w).ok_or_else(bad)?, side(h).ok_or_else(bad)?))
}

/// The SAM file's line for `user` (no domain) and `password`, as `winpr-hash -u USER -p
/// PASSWORD -f sam` prints it: `USER:::NTHASH:::`, the NT hash being the MD4 of the password's
/// UTF-16LE bytes, in lowercase hex.
pub fn sam_line(user: &str, password: &str) -> String {
    let utf16: zeroize::Zeroizing<Vec<u8>> =
        zeroize::Zeroizing::new(password.encode_utf16().flat_map(u16::to_le_bytes).collect());
    let hash = md4::Md4::digest(utf16.as_slice());
    format!("{user}:::{}:::", salsa_rec::anchor::hex(&hash))
}

/// What to start.
#[derive(Debug, Clone)]
pub struct RdpOptions {
    pub size: (u16, u16),
    pub codec: GfxCodec,
    /// The patched shadow server; `audio` needs it.
    pub gfx_reset: bool,
    /// A sound source: `DIR/audio.fifo`.
    pub audio: bool,
    /// AAC passthrough: the sound source, and the server offers AAC as Windows sends it.
    pub aac: bool,
    /// A desktop that resizes: Xvnc, and the patched server's Display Control.
    pub resize: bool,
    /// Kerberos: `testenv kdc`'s realm.
    pub kerberos: Option<Kerberos>,
    /// Whether the server allows Restricted Admin: FreeRDP's default.
    pub restricted_admin: bool,
    /// TLS alone, no NLA, as xrdp offers (xrdp hosts): `/sec:tls -auth`, no password checked.
    pub tls: bool,
    /// The display over VNC too: x11vnc with this file's first line as the password.
    pub vnc_password_file: Option<PathBuf>,
    /// The xterm's HOME and working directory, in place of the testenv's directory.
    pub home: Option<PathBuf>,
}

/// The patched shadow server's Kerberos.
pub const KERBEROS_VAR: &str = "SALSA_SHADOW_KERBEROS";

/// A realm's files, from `testenv kdc`'s JSON.
#[derive(Debug, Clone)]
pub struct Kerberos {
    pub keytab: PathBuf,
    pub krb5_conf: PathBuf,
    pub spn: String,
}

impl Kerberos {
    /// The realm `file` (`testenv kdc --json`'s line) describes.
    pub fn from_json_file(file: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        let line = text
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(line)
            .with_context(|| format!("{} isn't testenv kdc's JSON", file.display()))?;
        let field = |key: &str| {
            v[key]
                .as_str()
                .map(str::to_owned)
                .with_context(|| format!("{} has no {key}", file.display()))
        };
        Ok(Self {
            keytab: field("keytab")?.into(),
            krb5_conf: field("krb5_conf")?.into(),
            spn: field("spn")?,
        })
    }
}

/// A running desktop.
pub struct RdpEnv {
    pub display: u32,
    pub port: u16,
    pub size: (u16, u16),
    pub codec: GfxCodec,
    /// The patched shadow server, which resets in-channel.
    pub gfx_reset: bool,
    pub user: String,
    /// The SHA-256 of the shadow server's certificate (its DER), in lowercase hex.
    pub cert_sha256: String,
    /// The FIFO the shadow server plays sound from, with `--audio`.
    pub audio_fifo: Option<PathBuf>,
    /// The server offers AAC (`--aac`).
    pub aac: bool,
    /// Xvnc and Display Control, with `--resize`.
    pub resize: bool,
    /// The service principal it accepts Kerberos for, with `--kerberos`.
    pub spn: Option<String>,
    /// Whether it allows Restricted Admin.
    pub restricted_admin: bool,
    /// TLS alone, no NLA (xrdp hosts).
    pub tls: bool,
    /// x11vnc's port on 127.0.0.1, with `--vnc-password-file`.
    pub vnc_port: Option<u16>,
    pub dir: tempfile::TempDir,
    xvfb: Child,
    xterm: Child,
    server: Child,
    x11vnc: Option<Child>,
}

impl RdpEnv {
    /// Starts Xvfb (Xvnc with `resize`), the xterm and the shadow server sending `codec` (the
    /// patched one with `gfx_reset`, `audio` or `resize`), with `user` and the first line of
    /// `password_file` as the account NLA checks.
    pub fn start(options: RdpOptions, password_file: &Path, user: &str) -> Result<Self> {
        let RdpOptions {
            size,
            codec,
            audio,
            aac,
            resize,
            ref kerberos,
            restricted_admin,
            tls,
            ref vnc_password_file,
            ref home,
            ..
        } = options;
        let audio = audio || aac;
        let gfx_reset = options.gfx_reset || audio || resize || kerberos.is_some();
        if codec.needs_gfx_reset() && !gfx_reset {
            bail!("{AVC420_NEEDS_RESET}");
        }
        let program = shadow_server(gfx_reset)?;
        let password = read_password_file(password_file)?;
        let vnc_password = vnc_password_file
            .as_deref()
            .map(read_password_file)
            .transpose()?;
        let dir = tempfile::Builder::new().prefix("salsa-rdp.").tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let sam = format!("{}\n", sam_line(user, &password));
        crate::cert::write_private(&dir.path().join("sam"), sam.as_bytes())?;
        let cert_sha256 = write_certificate(dir.path())?;
        let audio_fifo = if audio {
            let fifo = dir.path().join("audio.fifo");
            nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600))
                .with_context(|| format!("making {}", fifo.display()))?;
            Some(fifo)
        } else {
            None
        };
        let x = XServer::for_resize(resize);
        let (display, mut xvfb, mut xterm) = start_desktop(x, dir.path(), size, home.as_deref())?;
        // x11vnc first, when asked, as `testenv vnc` runs it.
        let x11vnc = match vnc_password
            .as_deref()
            .map(|password| start_x11vnc(dir.path(), display, Some(password)))
            .transpose()
        {
            Ok(x11vnc) => x11vnc,
            Err(e) => {
                terminate_child(&mut xterm);
                terminate_child(&mut xvfb);
                return Err(e);
            }
        };
        let vnc_port = x11vnc.as_ref().map(|(_, port)| *port);
        let mut x11vnc = x11vnc.map(|(child, _)| child);
        // The server is told its port by number: on one another process took after the pick, it
        // is started again on another.
        let started = crate::testenv::on_picked_port(crate::testenv::free_port, |port| {
            start_server(
                &program,
                dir.path(),
                display,
                port,
                codec,
                audio_fifo.as_deref(),
                aac,
                resize,
                kerberos.as_ref(),
                restricted_admin,
                tls,
            )
        });
        match started {
            Ok(((server, port), _)) => Ok(Self {
                display,
                port,
                size,
                codec,
                gfx_reset,
                user: user.to_owned(),
                cert_sha256,
                audio_fifo,
                aac,
                resize,
                spn: kerberos.as_ref().map(|k| k.spn.clone()),
                restricted_admin,
                tls,
                vnc_port,
                dir,
                xvfb,
                xterm,
                server,
                x11vnc,
            }),
            Err(e) => {
                if let Some(x11vnc) = &mut x11vnc {
                    terminate_child(x11vnc);
                }
                terminate_child(&mut xterm);
                terminate_child(&mut xvfb);
                Err(e)
            }
        }
    }

    /// The shadow server's output.
    pub fn log_file(&self) -> PathBuf {
        self.dir.path().join("shadow.log")
    }

    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.port,
            "display": format!(":{}", self.display),
            "width": self.size.0,
            "height": self.size.1,
            "codec": self.codec.as_str(),
            "gfx_reset": self.gfx_reset,
            "user": self.user,
            "cert_sha256": self.cert_sha256,
            "pid": std::process::id(),
            "server_pid": self.server.id(),
            "dir": self.dir.path(),
            "log_file": self.log_file(),
            "audio_fifo": self.audio_fifo,
            "aac": self.aac,
            "resize": self.resize,
            "kerberos": self.spn.is_some(),
            "spn": self.spn,
            "restricted_admin": self.restricted_admin,
            "tls": self.tls,
            "vnc_port": self.vnc_port,
        })
    }

    /// The program that has exited, if one has.
    pub fn exited(&mut self) -> Option<&'static str> {
        let x = self.x_server().name();
        for (name, child) in [
            ("the shadow server", Some(&mut self.server)),
            ("x11vnc", self.x11vnc.as_mut()),
            ("xterm", Some(&mut self.xterm)),
            (x, Some(&mut self.xvfb)),
        ] {
            if child.is_some_and(|c| matches!(c.try_wait(), Ok(Some(_)))) {
                return Some(name);
            }
        }
        None
    }

    /// The X server the desktop runs on.
    pub fn x_server(&self) -> XServer {
        XServer::for_resize(self.resize)
    }

    /// Stops the shadow server, x11vnc, the xterm and the X server, in that order, and removes
    /// the directory.
    pub fn stop(mut self) {
        terminate_child(&mut self.server);
        if let Some(x11vnc) = &mut self.x11vnc {
            terminate_child(x11vnc);
        }
        terminate_child(&mut self.xterm);
        terminate_child(&mut self.xvfb);
    }
}

/// A fresh self-signed P-256 certificate where the shadow server reads its own
/// (`DIR/freerdp/shadow/shadow.{crt,key}`); the SHA-256 of its DER, in lowercase hex.
pub(crate) fn write_certificate(dir: &Path) -> Result<String> {
    let shadow = dir.join("freerdp/shadow");
    std::fs::create_dir_all(&shadow)?;
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_owned()])?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "salsa-dev testenv rdp");
    let cert = params.self_signed(&key)?;
    crate::cert::write_private(&shadow.join("shadow.key"), key.serialize_pem().as_bytes())?;
    std::fs::write(shadow.join("shadow.crt"), cert.pem())?;
    let digest = <sha2::Sha256 as sha2::Digest>::digest(cert.der());
    Ok(salsa_rec::anchor::hex(&digest))
}

/// The shadow server on the display at `port`: its child and the port, once it listens.
/// With `audio`, it plays sound from that FIFO, offering AAC with `aac`; with
/// `resize`, it answers Display Control.
#[allow(clippy::too_many_arguments)]
fn start_server(
    program: &Path,
    dir: &Path,
    display: u32,
    port: u16,
    codec: GfxCodec,
    audio: Option<&Path>,
    aac: bool,
    resize: bool,
    kerberos: Option<&Kerberos>,
    restricted_admin: bool,
    tls: bool,
) -> Result<(Child, u16)> {
    let mut command = x_command(program, display);
    if let Some(k) = kerberos {
        command
            .env("KRB5_CONFIG", &k.krb5_conf)
            .env(KERBEROS_VAR, "1")
            .arg(format!("/keytab:{}", k.keytab.display()));
    }
    if !restricted_admin {
        command.arg("-restricted-admin");
    }
    // xrdp hosts: TLS alone, and the Client Info PDU's account taken as is.
    if tls {
        command.arg("/sec:tls").arg("-auth");
    }
    if let Some(fifo) = audio {
        command.env(AUDIO_VAR, fifo);
    }
    if aac {
        command.env(AAC_VAR, "1");
    }
    if resize {
        command.env(DISP_VAR, "1");
    }
    let mut child = command
        .env("XDG_CONFIG_HOME", dir)
        .arg("/bind-address:127.0.0.1")
        // Relative mouse input, as Windows 11 takes it: a locked pointer's motion (design §9).
        .arg("+mouse-relative")
        .arg(format!("/port:{port}"))
        .arg(format!("/sam-file:{}", dir.join("sam").display()))
        .args(codec.flags())
        .current_dir(dir)
        .stdout(log_file(dir, "shadow.log")?)
        .stderr(log_file(dir, "shadow.log")?)
        .spawn()
        .with_context(|| format!("starting {}", program.display()))?;
    wait_listening(
        &mut child,
        port,
        "the shadow server",
        &dir.join("shadow.log"),
    )?;
    Ok((child, port))
}

/// Waits up to 10 s for `child` (`what`, logging to `log`) itself to listen on
/// 127.0.0.1:`port`; terminates it if it exits first or doesn't. A [`PortInUse`] when another
/// process holds the port (it took it after it was picked).
///
/// [`PortInUse`]: crate::testenv::PortInUse
pub(crate) fn wait_listening(child: &mut Child, port: u16, what: &str, log: &Path) -> Result<()> {
    use crate::testenv::{PortInUse, in_use_after_exit, listening_by, listening_tcp};
    let deadline = Instant::now() + LISTEN_TIMEOUT;
    loop {
        if listening_by(child.id(), port) {
            return Ok(());
        }
        // Re-read after the check of ours: the child may have bound the port in between.
        if listening_tcp(port).is_some() && !listening_by(child.id(), port) {
            terminate_child(child);
            return Err(PortInUse {
                what: what.to_owned(),
                port,
            }
            .into());
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            if let Some(taken) = in_use_after_exit(what, port, &text) {
                return Err(taken.into());
            }
            // Its directory goes with the failed start: the log's end goes in the error.
            let tail: Vec<&str> = text.lines().rev().take(10).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            bail!(
                "{what} exited before it listened on 127.0.0.1:{port}. The end of its log:\n{}",
                tail.join("\n")
            );
        }
        if Instant::now() >= deadline {
            terminate_child(child);
            bail!(
                "{what} didn't listen on 127.0.0.1:{port} within {LISTEN_TIMEOUT:?}; its log is {}",
                log.display()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `wait_listening` (the KDCs' and the shadow server's start) on a port another process took
    /// after the pick: a [`PortInUse`](crate::testenv::PortInUse) whether that process listens
    /// there or the child says so as it exits, and the child's own listener is ready.
    #[test]
    fn wait_listening_tells_a_port_in_use_from_the_childs_own() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("child.log");
        let in_use = |e: anyhow::Error, port| {
            assert!(
                e.downcast_ref::<crate::testenv::PortInUse>()
                    .is_some_and(|t| t.port == port && t.what == "child"),
                "{e:#}"
            );
        };

        // Another process listens there: the child is stopped, not waited out.
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let started = Instant::now();
        in_use(
            wait_listening(&mut child, port, "child", &log).unwrap_err(),
            port,
        );
        assert!(started.elapsed() < LISTEN_TIMEOUT / 2);
        assert!(child.try_wait().unwrap().is_some(), "the child was stopped");
        drop(held);

        // The child's bind failed and it exited saying so (a port bound but not listening).
        let mut child = Command::new("sh")
            .args(["-c", "echo 'bind: Address already in use' >\"$0\"; exit 1"])
            .arg(&log)
            .spawn()
            .unwrap();
        in_use(
            wait_listening(&mut child, port, "child", &log).unwrap_err(),
            port,
        );

        // The child's own listener, which it starts a moment after it says its port. It binds the
        // port itself first: a port picked for it here could be taken by another process (the
        // other tests', the other checkouts') before its bind, which is the case above.
        let mut child = Command::new("python3")
            .args([
                "-c",
                "import socket,time\n\
                 s=socket.socket(); s.bind(('127.0.0.1',0)); print(s.getsockname()[1],flush=True)\n\
                 time.sleep(0.2); s.listen(); time.sleep(30)",
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut said,
        )
        .unwrap();
        let port = said.trim().parse().unwrap();
        wait_listening(&mut child, port, "child", &dir.path().join("own.log")).unwrap();
        assert!(crate::testenv::listening_by(child.id(), port));
        terminate_child(&mut child);
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1024x768"), Ok((1024, 768)));
        assert_eq!(parse_size("200x4096"), Ok((200, 4096)));
        for bad in ["199x300", "300x4097", "1024", "x", "axb", "1024x768x24"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }

    /// `planar` is the default server, flag for flag; `progressive` leaves Progressive on, and the
    /// server then sends Progressive alone, with RemoteFX off now that Salsa
    /// advertises its bitmap codec (RemoteFX and NSCodec).
    #[test]
    fn codecs() {
        assert_eq!(GfxCodec::parse("planar"), Ok(GfxCodec::Planar));
        assert_eq!(GfxCodec::parse("progressive"), Ok(GfxCodec::Progressive));
        assert_eq!(GfxCodec::default(), GfxCodec::Planar);
        // Legacy RDP hosts: no graphics pipeline, and no surface bits.
        assert_eq!(GfxCodec::parse("legacy"), Ok(GfxCodec::Legacy));
        assert_eq!(
            GfxCodec::Legacy.flags(),
            ["-gfx", "-rfx", "-nsc", "+server-side-cursor"]
        );
        assert!(!GfxCodec::Legacy.needs_gfx_reset());
        for bad in ["", "h264", "Planar", "clearcodec", "avc444v2", "AVC420"] {
            assert!(GfxCodec::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            GfxCodec::Planar.flags(),
            [
                "-gfx-avc420",
                "-gfx-avc444",
                "-gfx-progressive",
                "-gfx-rfx",
                "+server-side-cursor"
            ]
        );
        assert_eq!(
            GfxCodec::Progressive.flags(),
            [
                "-gfx-avc420",
                "-gfx-avc444",
                "-gfx-rfx",
                "+server-side-cursor"
            ]
        );
        // RemoteFX and NSCodec: surface bits of one codec each with no graphics pipeline, and
        // RemoteFX inside GFX with no other codec but Planar.
        assert_eq!(
            GfxCodec::LegacyRfx.flags(),
            ["-gfx", "+rfx", "-nsc", "+server-side-cursor"]
        );
        assert_eq!(
            GfxCodec::LegacyNsc.flags(),
            ["-gfx", "-rfx", "+nsc", "+server-side-cursor"]
        );
        assert_eq!(
            GfxCodec::Cavideo.flags(),
            [
                "-gfx-avc420",
                "-gfx-avc444",
                "-gfx-progressive",
                "+gfx-rfx",
                "+server-side-cursor"
            ]
        );
        // avc420 and avc444, and only avc420 needs the patched server.
        assert_eq!(
            GfxCodec::Avc420.flags(),
            [
                "+gfx-avc420",
                "-gfx-avc444",
                "-gfx-progressive",
                "-gfx-rfx",
                "+server-side-cursor"
            ]
        );
        assert_eq!(
            GfxCodec::Avc444.flags(),
            [
                "+gfx-avc444",
                "-gfx-avc420",
                "-gfx-progressive",
                "-gfx-rfx",
                "+server-side-cursor"
            ]
        );
        assert!(GfxCodec::Avc420.needs_gfx_reset());
        assert!(!GfxCodec::Avc444.needs_gfx_reset());
        for codec in [
            GfxCodec::Planar,
            GfxCodec::Progressive,
            GfxCodec::Avc420,
            GfxCodec::Avc444,
            GfxCodec::Legacy,
            GfxCodec::LegacyRfx,
            GfxCodec::LegacyNsc,
            GfxCodec::Cavideo,
        ] {
            assert_eq!(GfxCodec::parse(codec.as_str()), Ok(codec));
        }
    }

    /// The SAM line equals what FreeRDP's own `winpr-hash` prints (the dev shell has it), for a
    /// password with characters beyond ASCII.
    #[test]
    fn testenv_rdp_sam_line_matches_winpr_hash() {
        let (user, password) = ("salsa", "pässwörd-€-24");
        let ours = sam_line(user, password);
        let out =
            std::process::Command::new(which("winpr-hash").expect("the dev shell's winpr-hash"))
                .args(["-u", user, "-p", password, "-f", "sam"])
                .output()
                .expect("running winpr-hash");
        assert!(out.status.success(), "winpr-hash failed: {out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap().trim_end(), ours);
        // A known vector: MD4 of UTF-16LE "password".
        assert_eq!(
            sam_line("u", "password"),
            "u:::8846f7eaee8fb117ad06bdd830b7586c:::"
        );
    }
}
