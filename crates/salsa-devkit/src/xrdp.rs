//! `salsa-dev testenv xrdp`: an X desktop served by xrdp, for the checks that move files over
//! RDP. xrdp's clipboard takes and gives files, and its drive redirection mounts the client's
//! drives, neither of which FreeRDP's shadow server does. A test-time tool from the dev shell
//! (`$SALSA_XRDP`), never linked or vendored.
//!
//! - **The desktop** is TigerVNC's Xvnc with the same xterm as `testenv vnc`, and xrdp shows it
//!   through its VNC module, over a unix socket in the testenv's directory.
//! - **One session, no login:** xrdp goes straight to that desktop (`autorun`), over TLS with no
//!   NLA, and checks no password: a target on it has `--auth tls`.
//! - **No root:** xrdp and its channel server, `xrdp-chansrv`, run in a user and mount namespace
//!   of their own (`$SALSA_UNSHARE`), with `/etc` and `/run` of their own. There the channel
//!   server mounts its FUSE file system at `thinclient_drives` in the desktop's home: what the
//!   client has copied is in its `.clipboard`, and each of the client's drives is a folder.
//! - **The mount is in that namespace alone.** [`XrdpEnv::mount`] is its path from outside,
//!   through `/proc/PID/root`.
//! - The channel server dies with xrdp (`setpriv --pdeathsig`), and the mount with both.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::rdp::{wait_listening, write_certificate};
use crate::testenv::terminate_child;
use crate::vnc::{XServer, log_file, start_desktop, x_command};

/// The dev shell's xrdp: its store path.
const XRDP_VAR: &str = "SALSA_XRDP";
/// util-linux's unshare, whose directory has mount and setpriv too.
const UNSHARE_VAR: &str = "SALSA_UNSHARE";
/// Where the channel server mounts what the client has, in the desktop's home.
const MOUNT: &str = "thinclient_drives";

/// Run by `sh` as the namespace's root, with `DIR`, `TOOLS`, `XRDP` and the desktop's `DISPLAY`
/// and `HOME`: it becomes xrdp, whose pid is then the one that was started.
const START: &str = r#"
"$TOOLS/mount" --bind "$DIR/etc" /etc
"$TOOLS/mount" -t tmpfs none /run
mkdir -m 700 -p /run/xrdp/0
ln -s "$DIR" /run/desktop
"$TOOLS/setpriv" --pdeathsig TERM "$XRDP/bin/xrdp-chansrv" &
exec "$XRDP/bin/xrdp" --nodaemon --config /etc/xrdp/xrdp.ini
"#;

/// A running desktop.
pub struct XrdpEnv {
    pub display: u32,
    pub port: u16,
    pub size: (u16, u16),
    /// The certificate's SHA-256, as hex: the target's pin.
    pub cert_sha256: String,
    pub dir: tempfile::TempDir,
    xvnc: Child,
    xterm: Child,
    xrdp: Child,
}

fn from_shell(var: &str) -> Result<PathBuf> {
    match std::env::var_os(var) {
        Some(path) if Path::new(&path).exists() => Ok(path.into()),
        _ => bail!("${var} names nothing that exists: run it in the dev shell, which sets it"),
    }
}

impl XrdpEnv {
    pub fn start(size: (u16, u16)) -> Result<Self> {
        let xrdp = from_shell(XRDP_VAR)?;
        let unshare = from_shell(UNSHARE_VAR)?;
        let dir = tempfile::Builder::new().prefix("salsa-xrdp.").tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let home = dir.path().join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home)?;
        let cert_sha256 = write_certificate(dir.path())?;
        write_etc(&xrdp, dir.path())?;
        let (display, mut xvnc, mut xterm) =
            start_desktop(XServer::Xvnc, dir.path(), size, Some(&home))?;
        let started = crate::testenv::on_picked_port(crate::testenv::free_port, |port| {
            std::fs::write(
                dir.path().join("etc/xrdp/xrdp.ini"),
                xrdp_ini(dir.path(), port, display),
            )?;
            Ok((
                start_xrdp(&unshare, &xrdp, dir.path(), display, port)?,
                port,
            ))
        });
        match started {
            Ok(((xrdp, port), _)) => Ok(Self {
                display,
                port,
                size,
                cert_sha256,
                dir,
                xvnc,
                xterm,
                xrdp,
            }),
            Err(e) => {
                terminate_child(&mut xterm);
                terminate_child(&mut xvnc);
                Err(e)
            }
        }
    }

    /// xrdp's log; the channel server's is `xrdp-chansrv.N.log` beside it.
    pub fn log_file(&self) -> PathBuf {
        self.dir.path().join("xrdp.log")
    }

    /// The desktop's home.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// The channel server's file system, which is there once a client has connected.
    pub fn mount(&self) -> PathBuf {
        let inside = self.home().join(MOUNT);
        let inside = inside.strip_prefix("/").unwrap_or(&inside);
        Path::new("/proc")
            .join(self.xrdp.id().to_string())
            .join("root")
            .join(inside)
    }

    /// A program on the desktop, in its home.
    pub fn command(&self, program: &str) -> Result<Command> {
        let mut c = x_command(&crate::testenv::which(program)?, self.display);
        c.env("HOME", self.home()).current_dir(self.home());
        Ok(c)
    }

    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.port,
            "display": format!(":{}", self.display),
            "width": self.size.0,
            "height": self.size.1,
            "cert_sha256": self.cert_sha256,
            "pid": std::process::id(),
            "server_pid": self.xrdp.id(),
            "dir": self.dir.path(),
            "home": self.home(),
            "mount": self.mount(),
            "log_file": self.log_file(),
        })
    }

    /// The program that has exited, if one has.
    pub fn exited(&mut self) -> Option<&'static str> {
        for (name, child) in [
            ("xrdp", &mut self.xrdp),
            ("xterm", &mut self.xterm),
            ("Xvnc", &mut self.xvnc),
        ] {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Some(name);
            }
        }
        None
    }
}

/// Stops xrdp, the xterm and Xvnc, in that order; the directory goes after them.
impl Drop for XrdpEnv {
    fn drop(&mut self) {
        terminate_child(&mut self.xrdp);
        terminate_child(&mut self.xterm);
        terminate_child(&mut self.xvnc);
    }
}

/// The namespace's `/etc`: root's account, and xrdp's files with the channel server's settings.
fn write_etc(xrdp: &Path, dir: &Path) -> Result<()> {
    let etc = dir.join("etc");
    std::fs::create_dir_all(etc.join("xrdp"))?;
    let home = dir.join("home");
    std::fs::write(
        etc.join("passwd"),
        format!("root:x:0:0:root:{}:/bin/sh\n", home.display()),
    )?;
    std::fs::write(etc.join("group"), "root:x:0:\n")?;
    std::fs::write(etc.join("hosts"), "127.0.0.1 localhost\n")?;
    let theirs = xrdp.join("etc/xrdp");
    for entry in std::fs::read_dir(&theirs).with_context(|| theirs.display().to_string())? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|e| e != "ini")
            || entry.file_name().to_string_lossy().starts_with("km-")
            || entry.file_name() == "xrdp_keyboard.ini"
        {
            std::fs::write(
                etc.join("xrdp").join(entry.file_name()),
                std::fs::read(entry.path())?,
            )?;
        }
    }
    std::fs::write(
        etc.join("xrdp/sesman.ini"),
        format!(
            "[Globals]\n[Chansrv]\nFuseMountName={MOUNT}\nFileUmask=077\n\
             [ChansrvLogging]\nLogLevel=INFO\nEnableSyslog=false\n"
        ),
    )?;
    Ok(())
}

fn xrdp_ini(dir: &Path, port: u16, display: u32) -> String {
    let dir = dir.display();
    format!(
        "[Globals]\n\
         ini_version=1\n\
         fork=false\n\
         port=tcp://127.0.0.1:{port}\n\
         runtime_user=\n\
         runtime_group=\n\
         security_layer=tls\n\
         certificate={dir}/freerdp/shadow/shadow.crt\n\
         key_file={dir}/freerdp/shadow/shadow.key\n\
         ssl_protocols=TLSv1.2, TLSv1.3\n\
         autorun=desktop\n\
         allow_channels=true\n\
         max_bpp=32\n\
         new_cursors=true\n\
         use_fastpath=both\n\
         [Logging]\n\
         LogFile={dir}/xrdp.log\n\
         LogLevel=INFO\n\
         EnableSyslog=false\n\
         [Channels]\n\
         rdpdr=true\n\
         rdpsnd=false\n\
         drdynvc=true\n\
         cliprdr=true\n\
         rail=false\n\
         [desktop]\n\
         name=desktop\n\
         lib=libvnc.so\n\
         port=/run/desktop/xvnc.sock\n\
         username=na\n\
         password=na\n\
         chansrvport=DISPLAY({display},0)\n"
    )
}

/// xrdp on `port`, once it listens.
fn start_xrdp(unshare: &Path, xrdp: &Path, dir: &Path, display: u32, port: u16) -> Result<Child> {
    let mut child = x_command(unshare, display)
        .args([
            "--user",
            "--map-root-user",
            "--mount",
            "--propagation",
            "private",
        ])
        .args(["sh", "-eu", "-c", START])
        .env("DIR", dir)
        .env(
            "TOOLS",
            unshare.parent().context("unshare has no directory")?,
        )
        .env("XRDP", xrdp)
        .env("HOME", dir.join("home"))
        .env("USER", "root")
        .env("CHANSRV_LOG_PATH", dir)
        .env_remove("XDG_RUNTIME_DIR")
        .current_dir(dir)
        .stdout(log_file(dir, "xrdp.out")?)
        .stderr(log_file(dir, "xrdp.out")?)
        .spawn()
        .context("starting xrdp")?;
    wait_listening(&mut child, port, "xrdp", &dir.join("xrdp.out"))?;
    Ok(child)
}
