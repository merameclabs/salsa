//! The supervisor ⇄ edge channel ([`Channel::Control`](crate::Channel::Control)): the edge's
//! fd 4. The supervisor starts every adapter, and a desktop session's
//! two display processes; the edge asks it to.

use serde::{Deserialize, Serialize};

use crate::Message;

/// Edge → supervisor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToSupervisor {
    /// `--dev`'s agent files are written, and the edge is about to accept connections.
    Ready,
    /// Start an adapter for session `session` (`^s-[0-9a-f]{24}$`) on the target `target`. With
    /// `recording`, the message carries one fd, the session's recording file opened for
    /// appending, which the adapter gets as its fd 5. `class` picks the
    /// session's cgroup limits; [`SessionClass::Full`] also starts the
    /// session's `salsa frame` and `salsa encode`. `owner` is the owner of
    /// the sandbox target the edge read, or empty for any other target: the dialer dials the
    /// target only while it has that owner. `gpu`:
    /// a person's desktop, which the GPU encode broker may encode instead of a `salsa encode` of
    /// its own.
    Spawn {
        session: String,
        target: String,
        owner: String,
        recording: bool,
        class: SessionClass,
        gpu: bool,
    },
    /// Kill that session's processes that are still running: its adapter, and its display
    /// processes. A run's id (Agents in the app) kills its runner.
    Kill { session: String },
    /// Start the runner of the agent run `run` (Agents in the app; [`valid_run_id`]): `salsa agent-run`,
    /// in a cgroup of the agent class's, answered with `RunnerSpawned` (its IPC end) or
    /// `SpawnFailed`, and its exit with `Exited` (`ProcessKind::Runner`).
    SpawnRunner { run: String },
    /// Start an adapter for session `session` whose dial socket is bound to
    /// `host` and `port` rather than a target, to fetch what the host presents for its trust
    /// (`ToAdapter::Fetch`). In a cgroup of [`SessionClass::Terminal`]'s, with no recording and
    /// no display processes; answered as `Spawn` is.
    SpawnFetch {
        session: String,
        host: String,
        port: u16,
    },
    /// Start `salsa replay` for the desktop recording `recording` (a session's id): a
    /// batch `salsa frame` that decodes its records again and encodes its video, in a cgroup of
    /// `salsa frame`'s limits, answered with `ReplaySpawned` (its socket's end) or
    /// `SpawnFailed`, and its exit with `Exited` (`ProcessKind::Replay`). `Kill` with the
    /// recording's id kills it.
    SpawnReplay { recording: String },
    /// Start the display processes of session `session`, whose adapter
    /// runs as [`SessionClass::Lean`], as a `full` session's are started (`gpu` as in `Spawn`):
    /// its promotion for a joiner. Answered with `DisplaySpawned` or `SpawnFailed`; their exits
    /// with `Exited`, as a `full` session's.
    SpawnDisplay { session: String, gpu: bool },
    /// Kill that session's display processes alone (its demotion), and detach it from the GPU
    /// broker; its adapter goes on.
    KillDisplay { session: String },
    /// What the GPU encode broker is doing, for the
    /// telemetry: answered with `Gpu`.
    Gpu,
    /// Edge-restart survival: keep the running session `session` for the next edge, should this
    /// one die, with its `process`: its adapter (`Adapter`), or a run's runner (`Runner`, the
    /// run's id as `session`). Its fds: the edge's ends, as `Spawned` handed them over (the
    /// adapter's IPC end, the stderr pipe's read end), or as `RunnerSpawned` did (the runner's IPC
    /// end), which the supervisor holds from now on. `record` is the edge's own, at most
    /// [`MAX_KEPT_RECORD`] bytes, which the supervisor reads nothing of and hands back with
    /// `Adopt`. A `Keep` again replaces the record and the fds; the session is let go of when that
    /// process is reaped, or on `Kill`.
    Keep {
        session: String,
        process: ProcessKind,
        record: Vec<u8>,
    },
    /// The self-signed HTTPS certificate the edge serves, whose SHA-256 is `sha256`, nears its
    /// end (an admin's operations page): renew `<state>/tls/`'s files, which the edge's sandbox
    /// can't write, unless they already hold another, and send them. Answered with `Certificate`.
    RenewCertificate { sha256: String },
    /// Answered with `Synced` once every request sent before it has been handled: a `Keep` before
    /// it is kept, and the next edge is offered it should this one die after the answer.
    Sync,
    /// An edge started with `--restarted` waits for the sessions it is to adopt from here on
    /// (`Adopt`, then `Adopted`): its start before this went well. A second edge started beside a
    /// serving one (planned maintenance) is only offered them once this comes, and the serving
    /// one has handed them over (`HandOver`).
    Adopting,
}

/// The largest record [`ToSupervisor::Keep`] carries.
pub const MAX_KEPT_RECORD: usize = 64 * 1024;

/// A session's class, whose `[cgroups.CLASS]` limits its adapter's cgroup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionClass {
    /// A person's terminal session (SWP).
    Terminal,
    /// An agent's session, and a kill session.
    Agent,
    /// A desktop session: its adapter, and its `salsa frame` and
    /// `salsa encode`, each in a cgroup of its own.
    Full,
    /// A person's rdp desktop over passthrough under `[rdp] class = "lean"`.
    /// Its adapter only, under `[cgroups.lean]`: no `salsa frame` and no `salsa encode`.
    Lean,
}

impl SessionClass {
    /// `terminal`, `agent`, `full` or `lean`: the config's and the log's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Agent => "agent",
            Self::Full => "full",
            Self::Lean => "lean",
        }
    }
}

/// The kinds of process a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessKind {
    /// `salsa adapter`: every session's.
    Adapter,
    /// `salsa frame`: a `full` session's decoded picture.
    Frame,
    /// `salsa encode`: a `full` session's H.264 encoder.
    Encode,
    /// `salsa broker`: the GPU encode broker, which encodes the session instead of a
    /// `salsa encode` of its own.
    Broker,
    /// `salsa agent-run` (Agents in the app): an agent run's runner, which a run's id names.
    Runner,
    /// `salsa replay`: a desktop recording's video, decoded again from its records in
    /// `salsa frame`'s sandbox, which the recording's id names.
    Replay,
}

impl ProcessKind {
    /// `adapter`, `frame`, `encode` or `broker`: its subcommand, and the log's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Adapter => "adapter",
            Self::Frame => "frame",
            Self::Encode => "encode",
            Self::Broker => "broker",
            Self::Runner => "agent-run",
            Self::Replay => "replay",
        }
    }
}

/// A `full` session's display processes, once started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayPids {
    pub frame: u32,
    /// Its encoder's pid: its own `salsa encode`'s, or the GPU broker's.
    pub encode: u32,
    /// Which encoder it has.
    pub encoder: Encoder,
}

/// A desktop session's encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoder {
    /// A `salsa encode` of its own.
    Process,
    /// The GPU encode broker of CUDA device `device`.
    Broker { device: u32 },
}

impl Encoder {
    /// `process` or `broker`: the frame budget's name for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Broker { .. } => "broker",
        }
    }
}

/// One class's cgroup limits: `[cgroups.CLASS]`. `salsa serve` reads them
/// from its config and hands them to the supervisor; they never come from the edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassLimits {
    /// `memory.max`, in MiB.
    pub memory_max_mib: u64,
    /// `pids.max`.
    pub pids_max: u64,
    /// `cpu.max`'s quota, in percent of one CPU over [`CPU_PERIOD_US`].
    pub cpu_percent: u64,
}

/// `cpu.max`'s period, in µs.
pub const CPU_PERIOD_US: u64 = 20_000;

impl ClassLimits {
    /// `memory.max`'s value, in bytes.
    pub fn memory_max(&self) -> u64 {
        self.memory_max_mib * 1024 * 1024
    }

    /// `cpu.max`'s value: `QUOTA 20000`, with QUOTA = 200 × `cpu_percent`.
    pub fn cpu_max(&self) -> String {
        format!("{} {CPU_PERIOD_US}", CPU_PERIOD_US / 100 * self.cpu_percent)
    }
}

/// Every class's limits. `full` limits a desktop session's adapter, and `frame` and `encode` its
/// display processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classes {
    pub terminal: ClassLimits,
    pub agent: ClassLimits,
    pub full: ClassLimits,
    /// A lean session's adapter.
    pub lean: ClassLimits,
    pub frame: ClassLimits,
    pub encode: ClassLimits,
    /// The GPU encode broker: one process for every desktop it encodes.
    pub broker: ClassLimits,
}

impl Default for Classes {
    /// The defaults, from S7's measurements: each at least twice the peaks the
    /// density bench measures.
    fn default() -> Self {
        Self {
            terminal: ClassLimits {
                memory_max_mib: 128,
                pids_max: 32,
                cpu_percent: 100,
            },
            agent: ClassLimits {
                memory_max_mib: 256,
                pids_max: 32,
                cpu_percent: 100,
            },
            // A desktop's adapter: the terminal's.
            full: ClassLimits {
                memory_max_mib: 128,
                pids_max: 32,
                cpu_percent: 100,
            },
            // A lean session's adapter: the full one's.
            lean: ClassLimits {
                memory_max_mib: 128,
                pids_max: 32,
                cpu_percent: 100,
            },
            // The largest VNC surface (8192 × 4096, 128 MiB) twice: the surface, and the memfd
            // salsa frame writes and is charged for.
            frame: ClassLimits {
                memory_max_mib: 384,
                pids_max: 16,
                cpu_percent: 100,
            },
            // About twice what a 4K desktop's two rungs take with libaom (422 MB: its 3840 × 2160
            // encoder, its 1920 × 1080 one and their pictures; OpenH264's took 231). And two
            // CPUs: libaom codes a picture's rows on two threads (four over 2560 × 1600), which
            // is what makes a key frame, a session's first picture, in 20 ms and not 30.
            encode: ClassLimits {
                memory_max_mib: 1024,
                pids_max: 16,
                cpu_percent: 200,
            },
            // The broker: its sessions' host-side pictures and NVENC's host state, a thread per
            // busy session, and the software stand-in's encoders.
            broker: ClassLimits {
                memory_max_mib: 2048,
                pids_max: 256,
                cpu_percent: 400,
            },
        }
    }
}

impl Classes {
    /// `class`'s limits: those of its adapter.
    pub fn of(&self, class: SessionClass) -> ClassLimits {
        match class {
            SessionClass::Terminal => self.terminal,
            SessionClass::Agent => self.agent,
            SessionClass::Full => self.full,
            SessionClass::Lean => self.lean,
        }
    }

    /// The limits of a `class` session's process of kind `kind`.
    pub fn of_process(&self, class: SessionClass, kind: ProcessKind) -> ClassLimits {
        match kind {
            // A runner (Agents in the app) holds a conversation and calls the edge: an agent session's
            // adapter's limits.
            ProcessKind::Adapter | ProcessKind::Runner => self.of(class),
            // A replay is a batch salsa frame.
            ProcessKind::Frame | ProcessKind::Replay => self.frame,
            ProcessKind::Encode => self.encode,
            ProcessKind::Broker => self.broker,
        }
    }
}

/// Privileged mode: `[compartments]`, as `salsa serve` checked it against
/// the host. Like [`Classes`], it reaches the supervisor from `salsa serve`, never from the edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compartments {
    /// The account the keys process, the edge and the dialer run as.
    pub user: String,
    /// Its uid and primary gid.
    pub uid: u32,
    pub gid: u32,
    /// The uids adapters run as, FIRST to LAST, each with the gid of the same number.
    pub adapter_uids: (u32, u32),
}

/// `[gpu]`, as `salsa serve` checked it: the GPU encode broker the supervisor starts.
/// Like [`Classes`], it reaches the supervisor from `salsa serve`, never from the edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuConfig {
    pub backend: GpuBackend,
    /// The CUDA device: 0–15.
    pub device: u32,
    /// The NVIDIA driver's libraries: the broker's `LD_LIBRARY_PATH` (nvenc only).
    pub driver_dir: Option<std::path::PathBuf>,
    /// NVENC's preset, `p1` to `p7` (nvenc only; None on the software stand-in).
    pub preset: Option<String>,
    /// People's desktops the broker encodes at once: 1–1024.
    pub sessions: u32,
}

/// `[gpu] preset`'s default for nvenc, and `salsa gpu`'s: S9's record's default preset.
pub const GPU_PRESET: &str = "p1";

/// `[gpu] backend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuBackend {
    Nvenc,
    /// `salsa encode`'s own encoder at BT.601 limited range: a stand-in for tests, `--dev` only.
    Software,
}

impl GpuBackend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Nvenc => "nvenc",
            Self::Software => "software",
        }
    }

    /// The backend [`GpuBackend::name`] names.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "nvenc" => Some(Self::Nvenc),
            "software" => Some(Self::Software),
            _ => None,
        }
    }
}

/// Supervisor → edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromSupervisor {
    /// The adapter is running, and for a `full` session its display processes too. Its fds: the
    /// adapter's IPC end, the stderr pipe's read end, then, with `display`, `salsa frame`'s IPC
    /// end and its encoder's (2 or 4): its own `salsa encode`'s, or its channel in the GPU broker.
    Spawned {
        session: String,
        pid: u32,
        display: Option<DisplayPids>,
    },
    /// Nothing started: an invalid request, or a failure on the way, after which whatever had
    /// started was killed and reaped.
    SpawnFailed { session: String, message: String },
    /// The runner of the run `run` is running (Agents in the app). Its fd: its IPC end.
    RunnerSpawned { run: String, pid: u32 },
    /// One of the session's processes has exited, and has been reaped.
    Exited {
        session: String,
        code: Option<i32>,
        signal: Option<i32>,
        process: ProcessKind,
    },
    /// `salsa replay` of the recording `recording` is running. Its fd: its socket's end.
    ReplaySpawned { recording: String, pid: u32 },
    /// The display processes `SpawnDisplay` asked for are running. Its
    /// fds: `salsa frame`'s IPC end and its encoder's, as `Spawned.display`'s.
    DisplaySpawned {
        session: String,
        display: DisplayPids,
    },
    /// Edge-restart survival: a session a dead edge kept, for the edge the supervisor started in
    /// its place (`salsa edge --restarted`), before that edge's `Ready`. Its fds: as `Keep` gave
    /// them, the adapter's two or the runner's one (`process`). `record` is `Keep`'s, and `pid`
    /// that process's. The edge sends `Kill` for one it doesn't take on, and the process's exit
    /// comes as `Exited`.
    Adopt {
        session: String,
        process: ProcessKind,
        pid: u32,
        record: Vec<u8>,
    },
    /// Edge-restart survival: every kept session has been offered (`Adopt`), and no more will be.
    Adopted,
    /// The answer to `Gpu`: the broker, while one is ready; None without one.
    Gpu(Option<GpuState>),
    /// The answer to `RenewCertificate`: the files as they are now, or why they couldn't be made.
    Certificate(Result<CertificateFiles, String>),
    /// The answer to `Sync`.
    Synced,
    /// Planned maintenance (make-before-break): another edge is waiting to adopt what this one
    /// holds. This one stops taking connections, tells each viewer to move (close code
    /// `MOVED`), makes sure every `Keep` it sent is had (`Sync`), and exits as a dead edge would,
    /// ending nothing it kept: the other edge adopts it.
    HandOver,
}

/// The self-signed certificate's files (`FromSupervisor::Certificate`): the chain's PEM and the
/// key's.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificateFiles {
    pub cert: Vec<u8>,
    pub key: crate::Secret,
}

impl std::fmt::Debug for CertificateFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CertificateFiles")
            .field("cert", &self.cert.len())
            .finish_non_exhaustive()
    }
}

/// A ready GPU encode broker, as the supervisor knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuState {
    /// Its `Ready`'s backend (`nvenc` or `software`), CUDA device and device name.
    pub backend: String,
    pub device: u32,
    pub name: String,
    /// The desktops it encodes now, and `[gpu] sessions`, the most it may.
    pub attached: u32,
    pub capacity: u32,
    /// Its latest `Usage`, within the last [`GPU_USAGE_FRESH_S`] seconds; None on the software
    /// stand-in, or without NVML.
    pub usage: Option<crate::broker::GpuUsage>,
}

/// How often a broker on NVENC reads its GPU's use, in seconds.
pub const GPU_USAGE_EVERY_S: u64 = 5;
/// How long a broker's last `Usage` stands for its GPU, in seconds: three readings' time.
pub const GPU_USAGE_FRESH_S: u64 = 3 * GPU_USAGE_EVERY_S;

impl Message for ToSupervisor {
    fn fds(&self) -> usize {
        match self {
            Self::Spawn {
                recording: true, ..
            } => 1,
            Self::Keep { process, .. } => kept_fds(*process),
            _ => 0,
        }
    }
}

impl Message for FromSupervisor {
    fn fds(&self) -> usize {
        match self {
            Self::Spawned { display: None, .. } => 2,
            Self::Spawned {
                display: Some(_), ..
            } => 4,
            Self::RunnerSpawned { .. } | Self::ReplaySpawned { .. } => 1,
            Self::DisplaySpawned { .. } => 2,
            Self::Adopt { process, .. } => kept_fds(*process),
            _ => 0,
        }
    }
}

/// The fds a kept process's `Keep` and `Adopt` carry: a runner's one (its IPC end), else an
/// adapter's two (its IPC end, its stderr pipe's read end). The supervisor keeps no other kind.
pub fn kept_fds(process: ProcessKind) -> usize {
    match process {
        ProcessKind::Runner => 1,
        _ => 2,
    }
}

/// `^ru-[0-9a-f]{24}$`: an agent run's id (Agents in the app), which names its runner.
pub fn valid_run_id(id: &str) -> bool {
    id.len() == 27
        && id.starts_with("ru-")
        && id[3..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `^s-[0-9a-f]{24}$`: a session id, which names an adapter.
pub fn valid_session_id(id: &str) -> bool {
    id.len() == 26
        && id.starts_with("s-")
        && id[2..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `^[a-z0-9][a-z0-9-]{0,62}$`: a target's name.
pub fn valid_target_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=63).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// `^[a-z0-9][a-z0-9._-]{0,62}$`: a vault secret's name, as a `sudo_secret_ref` and a target's
/// `password_ref` name it.
pub fn valid_secret_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=63).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
}

/// How long a secret's value may be, in bytes, as the vault keeps it. A desktop's account
/// password can be short (macOS takes one of a few bytes, and Apple Remote Desktop authentication
/// sends it as it is), so only [`MASKED_SECRET_MIN`] keeps other secrets at 8 or more.
pub const SECRET_LEN: std::ops::RangeInclusive<usize> = 1..=1024;

/// The fewest bytes of a secret that an agent's exec session masks in its jobs' output:
/// a shorter value would mask common text, and an agent could guess it by printing
/// candidates and seeing which come back masked. `salsa secret set` and the admin API take a
/// shorter value only for a secret bound to vnc and rdp targets alone, whose sessions mask
/// nothing; the edge refuses an agent's exec session (and a sudo job) on a target with a shorter
/// secret bound to it, however it got there.
pub const MASKED_SECRET_MIN: usize = 8;

/// The value's rule, as refusals say it: "the value of NAME must be " this.
pub const SECRET_VALUE_RULE: &str = "8 to 1024 bytes of UTF-8, with no NUL, CR or LF (1 to 1024 \
     when each target it is bound to is a vnc or rdp target)";

/// The most targets a secret is bound to.
pub const MAX_SECRET_TARGETS: usize = 64;

/// A secret's value: [`SECRET_LEN`] bytes of UTF-8, with no NUL, CR or LF.
pub fn valid_secret_value(value: &[u8]) -> bool {
    SECRET_LEN.contains(&value.len())
        && std::str::from_utf8(value).is_ok()
        && !value.iter().any(|b| b"\0\r\n".contains(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn spawn_asks_for_the_gpu() {
        // Spawn says whether the session is a person's desktop the
        // broker may encode; DisplayPids which encoder it got; a broker session's end is the
        // broker's: version 6's. (`ipc_channels_check_versions` pins the version itself.)
        const { assert!(crate::CONTROL_IPC_VERSION >= 6) };
        let (a, b) = crate::IpcSocket::pair().unwrap();
        let b = crate::IpcSocket::from_owned(b).unwrap();
        for gpu in [true, false] {
            let spawn = ToSupervisor::Spawn {
                session: "s-0123456789abcdef01234567".into(),
                target: "dev-vnc".into(),
                owner: String::new(),
                recording: false,
                class: SessionClass::Full,
                gpu,
            };
            a.send(&spawn).await.unwrap();
            assert_eq!(b.recv::<ToSupervisor>().await.unwrap(), Some(spawn));
        }
        for encoder in [Encoder::Process, Encoder::Broker { device: 3 }] {
            let pids = DisplayPids {
                frame: 10,
                encode: 11,
                encoder,
            };
            let exited = FromSupervisor::Exited {
                session: "s-0123456789abcdef01234567".into(),
                code: Some(1),
                signal: None,
                process: ProcessKind::Broker,
            };
            for m in [
                FromSupervisor::Spawned {
                    session: "s-0123456789abcdef01234567".into(),
                    pid: 9,
                    display: Some(pids),
                },
                exited,
            ] {
                // Spawned carries its four fds.
                let fds: Vec<_> = (0..m.fds())
                    .map(|_| std::fs::File::open("/dev/null").unwrap())
                    .collect();
                let borrowed: Vec<_> = fds.iter().map(std::os::fd::AsFd::as_fd).collect();
                a.send_fds(&m, &borrowed).await.unwrap();
                let (got, got_fds) = b.recv_fds::<FromSupervisor>().await.unwrap().unwrap();
                assert_eq!((got, got_fds.len()), (m, fds.len()));
            }
        }
        assert_eq!(Encoder::Process.name(), "process");
        assert_eq!(Encoder::Broker { device: 0 }.name(), "broker");
        assert_eq!(ProcessKind::Broker.name(), "broker");
        // The broker's cgroup class and its defaults.
        let classes = Classes::default();
        assert_eq!(
            classes.broker,
            ClassLimits {
                memory_max_mib: 2048,
                pids_max: 256,
                cpu_percent: 400
            }
        );
        assert_eq!(
            classes.of_process(SessionClass::Full, ProcessKind::Broker),
            classes.broker
        );
        assert_eq!(GpuBackend::Software.name(), "software");
    }

    #[test]
    fn session_ids_and_target_names() {
        assert!(valid_session_id("s-0123456789abcdef01234567"));
        for bad in [
            "s-0123456789abcdef0123456",
            "s-0123456789abcdef012345678",
            "s-0123456789ABCDEF01234567",
            "j-0123456789abcdef01234567",
            "s-../../../../../../../../",
            "",
        ] {
            assert!(!valid_session_id(bad), "{bad}");
        }
        assert!(valid_target_name("dev-ssh"));
        assert!(valid_target_name("0"));
        assert!(valid_target_name(&"a".repeat(63)));
        for bad in ["", "-a", "A", "a_b", "a b", "a/b", &"a".repeat(64)] {
            assert!(!valid_target_name(bad), "{bad}");
        }
        for good in ["dev-sudo", "a.b_c-1", "0", &"a".repeat(63)] {
            assert!(valid_secret_name(good), "{good}");
        }
        for bad in ["", ".a", "_a", "-a", "A", "a b", "a/b", &"a".repeat(64)] {
            assert!(!valid_secret_name(bad), "{bad}");
        }
        assert!(valid_secret_value(b"eight888"));
        assert!(valid_secret_value(b"seven77"));
        assert!(valid_secret_value(b"k"));
        assert!(valid_secret_value("pässwörd".as_bytes()));
        assert!(valid_secret_value(&[b'k'; 1024]));
        for bad in [
            &b""[..],
            &[b'k'; 1025],
            b"carriage\rreturn",
            b"two\nlines",
            b"nul-\0-inside",
            b"\xff\xfe-not-utf-8",
        ] {
            assert!(!valid_secret_value(bad), "{bad:?}");
        }
    }

    /// Edge-restart survival: `Keep` and `Adopt` carry the adapter's two ends, or a runner's one;
    /// `Adopted` none.
    #[test]
    fn kept_sessions_carry_the_adapter_s_ends() {
        let session = "s-0123456789abcdef01234567".to_owned();
        let keep = ToSupervisor::Keep {
            session: session.clone(),
            process: ProcessKind::Adapter,
            record: vec![1; MAX_KEPT_RECORD],
        };
        assert_eq!(keep.fds(), 2);
        let adopt = FromSupervisor::Adopt {
            session,
            process: ProcessKind::Adapter,
            pid: 7,
            record: Vec::new(),
        };
        assert_eq!(adopt.fds(), 2);
        assert_eq!(FromSupervisor::Adopted.fds(), 0);
        let run = "ru-0123456789abcdef01234567".to_owned();
        let keep = ToSupervisor::Keep {
            session: run.clone(),
            process: ProcessKind::Runner,
            record: Vec::new(),
        };
        assert_eq!(keep.fds(), 1);
        let adopt = FromSupervisor::Adopt {
            session: run,
            process: ProcessKind::Runner,
            pid: 7,
            record: Vec::new(),
        };
        assert_eq!(adopt.fds(), 1);
    }
}
