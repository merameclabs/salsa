//! The client as a systemd service on Linux: `enrol --service`, or `run --service` on a computer
//! that is enrolled already.
//!
//! - **As a person,** it is a service of their own systemd (`systemctl --user`): it runs while they
//!   are logged in, and from the computer's start once they *linger*, which only an administrator
//!   turns on: the client says so and changes nothing. The unit is kept beside the enrolment and
//!   enabled by its path.
//! - **As root,** it is a system service, which runs from the computer's start.
//! - **The program is copied** where it stays ([`Service::program`]), since the download it was run
//!   from may be deleted; the client's updates replace that copy.
//! - **Ends:** it is started again however often it fails, but not once the computer was removed from
//!   Salsa ([`crate::EXIT_REMOVED`], when the client takes its unit away too, [`gone`]) or another
//!   client took its enrolment ([`crate::EXIT_REPLACED`]).

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// The service's name.
pub const UNIT: &str = "salsa-client.service";

/// Where the service is, for the user who runs this.
struct Service {
    /// The system's, which root runs; else the user's own.
    system: bool,
    program: PathBuf,
    unit: PathBuf,
}

impl Service {
    fn of(config: &Path) -> Result<Self> {
        let system = std::fs::metadata("/proc/self")
            .context("reading /proc/self")?
            .uid()
            == 0;
        if system {
            return Ok(Self {
                system,
                program: "/usr/local/bin/salsa-client".into(),
                unit: Path::new("/etc/systemd/system").join(UNIT),
            });
        }
        let data = match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME").context("HOME isn't set")?)
                .join(".local/share"),
        };
        Ok(Self {
            system,
            program: data.join("salsa-client/salsa-client"),
            unit: config.with_file_name(UNIT),
        })
    }

    /// `systemctl ARGS`, of the service's systemd: what it printed, or why it failed.
    fn systemctl(&self, args: &[&str]) -> Result<String> {
        let mut command = Command::new("systemctl");
        if !self.system {
            // A shell's XDG_CONFIG_HOME says where `enable` puts its links, and the user's systemd,
            // started before any shell, doesn't have it: it would not find them.
            command.arg("--user").env_remove("XDG_CONFIG_HOME");
        }
        let out = command.args(args).output().context("running systemctl")?;
        if !out.status.success() {
            bail!(
                "systemctl {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
}

/// A word of a unit's command: quoted, with nothing in it for systemd to expand.
fn word(path: &Path) -> String {
    let mut quoted = String::from('"');
    for c in path.to_string_lossy().chars() {
        match c {
            '\\' | '"' => quoted.extend(['\\', c]),
            '%' | '$' => quoted.extend([c, c]),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

fn command_line(program: &Path, config: &Path) -> String {
    format!("ExecStart={} run --config {}", word(program), word(config))
}

fn unit(service: &Service, config: &Path) -> String {
    let (network, wanted_by) = if service.system {
        (
            "Wants=network-online.target\nAfter=network-online.target\n",
            "multi-user.target",
        )
    } else {
        ("", "default.target")
    };
    format!(
        "# The Salsa client, as `salsa-client --service` wrote it: put changes in a drop-in.\n\
         [Unit]\n\
         Description=Salsa client\n\
         {network}\
         # It starts again however often it fails: nobody may be there to start it.\n\
         StartLimitIntervalSec=0\n\
         \n\
         [Service]\n\
         Type=exec\n\
         {}\n\
         Restart=on-failure\n\
         RestartSec=5s\n\
         # Removed from Salsa, or another client has this enrolment.\n\
         RestartPreventExitStatus={} {}\n\
         \n\
         [Install]\n\
         WantedBy={wanted_by}\n",
        command_line(&service.program, config),
        crate::EXIT_REMOVED,
        crate::EXIT_REPLACED,
    )
}

/// Before anything is sent: whether a systemd answers that can run it.
pub fn prepare(config: &Path) -> Result<()> {
    let service = Service::of(config)?;
    service.systemctl(&["show-environment"]).with_context(|| {
        if service.system {
            "--service needs systemd, and none answers here"
        } else {
            "--service needs a systemd of yours, and none answers here: log in to this computer as \
             yourself or over ssh (not through su or sudo -u), or run this as root, for a service \
             of the computer's"
        }
    })?;
    Ok(())
}

/// Installs the service that runs the client with `config`, and starts it: what to tell the
/// person.
pub fn install(config: &Path) -> Result<String> {
    let service = Service::of(config)?;
    let me = std::env::current_exe().context("finding this program")?;
    if me != service.program {
        // Beside it, then renamed over it: a client that runs from it goes on.
        let next = service.program.with_file_name(".salsa-client.new");
        let dir = service.program.parent().unwrap_or(Path::new("/"));
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        std::fs::read(&me)
            .and_then(|bytes| std::fs::write(&next, bytes))
            .and_then(|()| std::fs::set_permissions(&next, PermissionsExt::from_mode(0o755)))
            .and_then(|()| std::fs::rename(&next, &service.program))
            .with_context(|| format!("copying this program to {}", service.program.display()))?;
    }
    std::fs::write(&service.unit, unit(&service, config))
        .with_context(|| format!("writing {}", service.unit.display()))?;
    service.systemctl(&["daemon-reload"])?;
    if service.system {
        service.systemctl(&["enable", "--quiet", UNIT])?;
    } else {
        service.systemctl(&["enable", "--quiet", &service.unit.to_string_lossy()])?;
    }
    service.systemctl(&["restart", UNIT])?;
    if service.system {
        return Ok(format!(
            "it runs as the service salsa-client, from each start of the computer ({}); its log: \
             journalctl -u salsa-client",
            service.program.display()
        ));
    }
    let lingers = Command::new("loginctl")
        .args(["show-user", "--property=Linger", "--value"])
        .arg(std::fs::metadata("/proc/self")?.uid().to_string())
        .output()
        .is_ok_and(|out| out.stdout.starts_with(b"yes"));
    let when = if lingers {
        "It starts with this computer, and stays when you log out (lingering is on for you)."
    } else {
        "It stops when you log out, and starts when you log in, until you turn on lingering, \
         which lets your services run without you, from the computer's start:\n  \
         sudo loginctl enable-linger \"$USER\""
    };
    Ok(format!(
        "it runs as your service salsa-client ({}), without this window; its log: journalctl \
         --user -u salsa-client\n{when}",
        service.program.display()
    ))
}

/// The computer was removed from Salsa: the service that ran this client with `config`, if one did,
/// starts no more. It isn't stopped here, as this process may be it: it ends by itself.
pub fn gone(config: &Path) {
    let Ok(service) = Service::of(config) else {
        return;
    };
    let line = command_line(&service.program, config);
    if !std::fs::read_to_string(&service.unit).is_ok_and(|u| u.lines().any(|l| l == line)) {
        return;
    }
    let taken = service
        .systemctl(&["disable", "--quiet", UNIT])
        .and_then(|_| std::fs::remove_file(&service.unit).context("removing its unit"));
    match taken {
        Ok(()) => println!("salsa-client: the service salsa-client is taken away"),
        Err(e) => eprintln!("salsa-client: taking the service salsa-client away: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_runs_the_client_whatever_its_paths_hold() {
        let mut service = Service {
            system: false,
            program: "/home/a b/100% $x/salsa-client".into(),
            unit: "/home/a b/salsa-client.service".into(),
        };
        let own = unit(&service, Path::new("/home/a b/\"c\".json"));
        assert!(own.contains(
            "\nExecStart=\"/home/a b/100%% $$x/salsa-client\" run --config \"/home/a b/\\\"c\\\".json\"\n"
        ));
        assert!(own.contains("\nRestartPreventExitStatus=3 4\n"));
        assert!(own.ends_with("WantedBy=default.target\n") && !own.contains("network-online"));
        service.system = true;
        let system = unit(&service, Path::new("/root/c.json"));
        assert!(system.contains("\nAfter=network-online.target\n"));
        assert!(system.ends_with("WantedBy=multi-user.target\n"));
    }
}
