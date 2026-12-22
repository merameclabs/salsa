//! cgroups: `memory.max` where the controller is delegated.
//!
//! The supervisor's own cgroup, OWN, must be delegated to it: `memory` and `pids` available, and
//! the supervisor its only process. That is the shape a systemd service with `Delegate=yes` gets.
//! The supervisor then moves itself into `OWN/salsa` (where the edge and the dialer start too),
//! enables the controllers for OWN's children, and gives each adapter a cgroup of its own,
//! `OWN/<session>`, with its session class's limits. Otherwise cgroups are
//! off and adapters share the supervisor's cgroup.

use std::io;
use std::path::{Path, PathBuf};

use salsa_ipc::control::ClassLimits;

/// Where cgroup v2 is mounted.
pub const ROOT: &str = "/sys/fs/cgroup";
/// The cgroup the supervisor, the edge and the dialer run in, under OWN.
pub const SUPERVISOR_DIR: &str = "salsa";

/// Delegated cgroups, set up.
#[derive(Debug, Clone)]
pub struct Cgroups {
    own: PathBuf,
    cpu: bool,
}

impl Cgroups {
    /// Sets cgroups up for the supervisor (pid `pid`), whose `/proc/self/cgroup` is
    /// `proc_self_cgroup`, under the cgroup v2 mount `root`. The error is why they're off.
    pub fn setup(root: &Path, proc_self_cgroup: &str, pid: u32) -> Result<Self, String> {
        let path = proc_self_cgroup
            .lines()
            .find_map(|l| l.strip_prefix("0::"))
            .ok_or("/proc/self/cgroup has no cgroup v2 entry")?;
        let own = root.join(path.trim_start_matches('/'));
        let controllers = read(&own.join("cgroup.controllers"))?;
        let controllers: Vec<&str> = controllers.split_whitespace().collect();
        for needed in ["memory", "pids"] {
            if !controllers.contains(&needed) {
                return Err(format!(
                    "the {needed} controller isn't delegated to {}",
                    own.display()
                ));
            }
        }
        let procs = read(&own.join("cgroup.procs"))?;
        let others = procs
            .split_whitespace()
            .filter(|p| *p != pid.to_string())
            .count();
        if others > 0 {
            return Err(format!(
                "{} holds {others} other processes, so it isn't delegated to salsa serve alone",
                own.display()
            ));
        }
        let ours = own.join(SUPERVISOR_DIR);
        match std::fs::create_dir(&ours) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("creating {}: {e}", ours.display())),
        }
        // Into OWN/salsa first: a cgroup with processes can't enable controllers for children.
        write(&ours.join("cgroup.procs"), &pid.to_string())?;
        sweep(&own);
        write(&own.join("cgroup.subtree_control"), "+memory +pids")?;
        let cpu = controllers.contains(&"cpu")
            && match write(&own.join("cgroup.subtree_control"), "+cpu") {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("cgroups: the cpu controller is available but not enabled: {e}");
                    false
                }
            };
        Ok(Self { own, cpu })
    }

    /// OWN.
    pub fn dir(&self) -> &Path {
        &self.own
    }

    /// Whether adapters get `cpu.max`.
    pub fn cpu(&self) -> bool {
        self.cpu
    }

    fn session_dir(&self, session: &str) -> PathBuf {
        self.own.join(session)
    }

    /// Creates `OWN/<session>` with `limits`, its class's.
    pub fn create(&self, session: &str, limits: &ClassLimits) -> Result<(), String> {
        let dir = self.session_dir(session);
        std::fs::create_dir(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        self.limit(&dir, limits)
    }

    /// Writes an adapter's limits into its cgroup's files: these alone.
    fn limit(&self, dir: &Path, limits: &ClassLimits) -> Result<(), String> {
        write(&dir.join("memory.max"), &limits.memory_max().to_string())?;
        let swap = dir.join("memory.swap.max");
        if swap.exists() {
            write(&swap, "0")?;
        }
        write(&dir.join("pids.max"), &limits.pids_max.to_string())?;
        write(&dir.join("memory.oom.group"), "1")?;
        if self.cpu {
            write(&dir.join("cpu.max"), &limits.cpu_max())?;
        }
        Ok(())
    }

    /// How many times the OOM killer has killed in `OWN/<session>`: `memory.events`' `oom_kill`
    /// count, read before the directory is removed. None if it can't be
    /// read.
    pub fn oom_kills(&self, session: &str) -> Option<u64> {
        let events =
            std::fs::read_to_string(self.session_dir(session).join("memory.events")).ok()?;
        events.lines().find_map(|line| {
            let (key, value) = line.split_once(' ')?;
            if key == "oom_kill" {
                value.trim().parse().ok()
            } else {
                None
            }
        })
    }

    /// Moves process `pid` into `OWN/<session>`.
    pub fn enter(&self, session: &str, pid: u32) -> Result<(), String> {
        write(
            &self.session_dir(session).join("cgroup.procs"),
            &pid.to_string(),
        )
    }

    /// Removes `OWN/<session>`, once its process has been reaped.
    pub fn remove(&self, session: &str) {
        let dir = self.session_dir(session);
        if let Err(e) = std::fs::remove_dir(&dir) {
            tracing::warn!(session, "removing {}: {e}", dir.display());
        }
    }
}

/// Removes every directory directly under OWN but [`SUPERVISOR_DIR`] that holds no process: the
/// sessions' and the broker's cgroups a previous run left when it was killed.
/// One that holds a process, or that `rmdir` can't remove, is left, with a warning. Logs
/// `cgroups: removed N directories a previous run left` when it removed any; returns how many.
pub fn sweep(own: &Path) -> usize {
    let entries = match std::fs::read_dir(own) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!("cgroups: reading {}: {e}", own.display());
            return 0;
        }
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if entry.file_name() == SUPERVISOR_DIR || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let dir = entry.path();
        let procs = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
        if !procs.trim().is_empty() {
            tracing::warn!("cgroups: {} holds processes, so it stays", dir.display());
            continue;
        }
        match std::fs::remove_dir(&dir) {
            Ok(()) => removed += 1,
            Err(e) => tracing::warn!("cgroups: removing {}: {e}", dir.display()),
        }
    }
    if removed > 0 {
        tracing::info!(
            count = removed,
            "cgroups: removed {removed} directories a previous run left"
        );
    }
    removed
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))
}

fn write(path: &Path, value: &str) -> Result<(), String> {
    std::fs::write(path, value).map_err(|e| format!("writing {value:?} to {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PID: u32 = 4242;
    const SESSION: &str = "s-0123456789abcdef01234567";

    /// A fake cgroup tree: `root/svc` is OWN, with these controllers and processes.
    fn tree(controllers: &str, procs: &str) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let own = root.path().join("svc");
        std::fs::create_dir(&own).unwrap();
        std::fs::write(own.join("cgroup.controllers"), controllers).unwrap();
        std::fs::write(own.join("cgroup.procs"), procs).unwrap();
        std::fs::write(own.join("cgroup.subtree_control"), "").unwrap();
        (root, own)
    }

    fn cat(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    /// Empties a fake session cgroup before `remove`. A real one holds only the kernel's files,
    /// and rmdir removes it whole; a fake one holds plain files.
    fn kernel_files_go(dir: &Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
    }

    /// The terminal class's defaults.
    fn terminal() -> ClassLimits {
        salsa_ipc::control::Classes::default().terminal
    }

    #[test]
    fn supervisor_cgroup_setup() {
        // Each reason to be unavailable.
        let (root, _) = tree("cpuset cpu io memory pids", &format!("{PID}\n"));
        let err = Cgroups::setup(root.path(), "1:name=systemd:/svc\n", PID).unwrap_err();
        assert!(err.contains("no cgroup v2 entry"), "{err}");
        let err = Cgroups::setup(root.path(), "0::/nowhere\n", PID).unwrap_err();
        assert!(err.contains("reading"), "{err}");
        for (controllers, missing) in [("cpu io pids", "memory"), ("memory io", "pids")] {
            let (root, _) = tree(controllers, &format!("{PID}\n"));
            let err = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap_err();
            assert!(err.contains(&format!("the {missing} controller")), "{err}");
        }
        let (root, own) = tree("memory pids", &format!("{PID}\n17\n18\n"));
        let err = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap_err();
        assert!(err.contains("holds 2 other processes"), "{err}");
        assert!(!own.join(SUPERVISOR_DIR).exists(), "nothing moved");
        // A cgroup the supervisor can't create its directory in.
        let (root, own) = tree("memory pids", &format!("{PID}\n"));
        std::fs::write(own.join(SUPERVISOR_DIR), "a file").unwrap();
        let err = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap_err();
        assert!(err.contains("writing"), "{err}");

        // Enabled, without cpu: the supervisor moved into OWN/salsa, and the controllers enabled.
        let (root, own) = tree("io memory pids", &format!("{PID}\n"));
        let cgroups = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap();
        assert_eq!(cgroups.dir(), own);
        assert!(!cgroups.cpu());
        assert_eq!(cat(&own.join("salsa/cgroup.procs")), PID.to_string());
        assert_eq!(cat(&own.join("cgroup.subtree_control")), "+memory +pids");
        // The per-adapter files, with a terminal session's class.
        cgroups.create(SESSION, &terminal()).unwrap();
        let dir = own.join(SESSION);
        assert_eq!(cat(&dir.join("memory.max")), "134217728");
        assert_eq!(cat(&dir.join("pids.max")), "32");
        assert_eq!(cat(&dir.join("memory.oom.group")), "1");
        assert!(
            !dir.join("memory.swap.max").exists(),
            "only if the kernel has it"
        );
        assert!(
            !dir.join("cpu.max").exists(),
            "no cpu.max without the cpu controller"
        );
        cgroups.enter(SESSION, 77).unwrap();
        assert_eq!(cat(&dir.join("cgroup.procs")), "77");
        assert!(
            cgroups.create(SESSION, &terminal()).is_err(),
            "a session's cgroup is new"
        );
        kernel_files_go(&dir);
        cgroups.remove(SESSION);
        assert!(!dir.exists());

        // Enabled, with cpu. An OWN/salsa left from an earlier run is reused.
        let (root, own) = tree("cpuset cpu io memory pids", &format!("{PID}\n"));
        std::fs::create_dir(own.join(SUPERVISOR_DIR)).unwrap();
        let cgroups = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap();
        assert!(cgroups.cpu());
        // The fake file holds the last write: "+cpu", after "+memory +pids".
        assert_eq!(cat(&own.join("cgroup.subtree_control")), "+cpu");
        cgroups.create(SESSION, &terminal()).unwrap();
        let dir = own.join(SESSION);
        assert_eq!(cat(&dir.join("cpu.max")), "20000 20000");
        assert_eq!(cat(&dir.join("memory.max")), "134217728");
        assert_eq!(cat(&dir.join("pids.max")), "32");
        assert_eq!(cat(&dir.join("memory.oom.group")), "1");
        kernel_files_go(&dir);
        cgroups.remove(SESSION);
        assert!(!dir.exists());
        // Where the kernel has memory.swap.max, it is 0.
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("memory.swap.max"), "max").unwrap();
        cgroups.limit(&dir, &terminal()).unwrap();
        assert_eq!(cat(&dir.join("memory.swap.max")), "0");
    }

    #[test]
    fn session_classes_set_cgroup_limits() {
        use salsa_ipc::control::{Classes, SessionClass};
        let classes = Classes {
            terminal: ClassLimits {
                memory_max_mib: 64,
                pids_max: 12,
                cpu_percent: 10,
            },
            agent: ClassLimits {
                memory_max_mib: 16,
                pids_max: 4096,
                cpu_percent: 6400,
            },
            ..Classes::default()
        };
        // Each class's files and values: cpu.max as QUOTA 20000 with QUOTA = 200 × cpu_percent.
        for (cpu, controllers) in [(true, "cpu memory pids"), (false, "memory pids")] {
            let (root, own) = tree(controllers, &format!("{PID}\n"));
            let cgroups = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap();
            assert_eq!(cgroups.cpu(), cpu);
            for (session, class, memory, pids, cpu_max) in [
                (
                    SESSION,
                    SessionClass::Terminal,
                    "67108864",
                    "12",
                    "2000 20000",
                ),
                (
                    "s-ffffffffffffffffffffffff",
                    SessionClass::Agent,
                    "16777216",
                    "4096",
                    "1280000 20000",
                ),
            ] {
                cgroups.create(session, &classes.of(class)).unwrap();
                let dir = own.join(session);
                assert_eq!(cat(&dir.join("memory.max")), memory, "{class:?}");
                assert_eq!(cat(&dir.join("pids.max")), pids, "{class:?}");
                assert_eq!(cat(&dir.join("memory.oom.group")), "1");
                if cpu {
                    assert_eq!(cat(&dir.join("cpu.max")), cpu_max, "{class:?}");
                } else {
                    assert!(!dir.join("cpu.max").exists(), "cpu.max only with cpu");
                }
                // The class sets these files alone.
                let mut names: Vec<String> = std::fs::read_dir(&dir)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                let mut want = vec!["memory.max", "memory.oom.group", "pids.max"];
                if cpu {
                    want.insert(0, "cpu.max");
                }
                assert_eq!(names, want);
            }
            // The defaults: the terminal's 128 MiB and the agent's 256 MiB, 32 tasks, one CPU.
            let defaults = Classes::default();
            assert_eq!(defaults.terminal.memory_max(), 134_217_728);
            assert_eq!(defaults.agent.memory_max(), 268_435_456);
            assert_eq!(defaults.of(SessionClass::Agent).pids_max, 32);
            assert_eq!(defaults.terminal.cpu_max(), "20000 20000");
        }

        // The OOM count, from memory.events, while the directory is there.
        let (root, own) = tree("memory pids", &format!("{PID}\n"));
        let cgroups = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap();
        cgroups.create(SESSION, &classes.agent).unwrap();
        let dir = own.join(SESSION);
        assert_eq!(cgroups.oom_kills(SESSION), None, "no memory.events yet");
        std::fs::write(
            dir.join("memory.events"),
            "low 0\nhigh 0\nmax 7\noom 1\noom_kill 1\noom_group_kill 1\n",
        )
        .unwrap();
        assert_eq!(cgroups.oom_kills(SESSION), Some(1));
        std::fs::write(
            dir.join("memory.events"),
            "low 0\nhigh 0\nmax 0\noom 0\noom_kill 0\n",
        )
        .unwrap();
        assert_eq!(cgroups.oom_kills(SESSION), Some(0));
        kernel_files_go(&dir);
        cgroups.remove(SESSION);
        assert_eq!(cgroups.oom_kills(SESSION), None, "gone with its directory");
    }

    /// After a crash, the directories a previous run left under OWN are
    /// removed once the supervisor is in OWN/salsa: empty ones go (a session's, the broker's),
    /// and OWN/salsa, a busy one and files stay.
    #[test]
    fn leftover_cgroup_directories_are_removed_at_start() {
        let (root, own) = tree("cpu memory pids", &format!("{PID}\n"));
        // OWN/salsa as a killed run left it, with its own process list emptied.
        std::fs::create_dir(own.join(SUPERVISOR_DIR)).unwrap();
        for dir in [SESSION, "s-1.frame", "s-1.encode", "broker"] {
            std::fs::create_dir(own.join(dir)).unwrap();
        }
        let busy = own.join("s-busy");
        std::fs::create_dir(&busy).unwrap();
        std::fs::write(busy.join("cgroup.procs"), "99\n").unwrap();
        let cgroups = Cgroups::setup(root.path(), "0::/svc\n", PID).unwrap();
        assert_eq!(cgroups.dir(), own);
        let mut left: Vec<String> = std::fs::read_dir(&own)
            .unwrap()
            .flatten()
            .filter(|e| e.file_type().unwrap().is_dir())
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["s-busy", SUPERVISOR_DIR]);
        assert_eq!(cat(&own.join("salsa/cgroup.procs")), PID.to_string());
        assert!(own.join("cgroup.procs").exists(), "OWN's files stay");
        // The broker's cgroup can be made again.
        std::fs::create_dir(own.join("broker")).unwrap();
        // A second sweep finds the broker's, now empty, and nothing else.
        assert_eq!(sweep(&own), 1);
    }
}
