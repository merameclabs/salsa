//! What every Salsa process's sandbox shares.
//!
//! A [`Profile`] says what one process may do: whether it stays dumpable, whether it makes user
//! and network namespaces, the capabilities it keeps, its Landlock ruleset and its seccomp table.
//! Each process builds its own with one function, which `salsa-dev sandbox` calls too, so a probe
//! applies exactly what runs:
//!
//! | Process | Builder |
//! |---|---|
//! | supervisor | `salsa_supervisor::sandbox::profile` |
//! | keys | `salsa_keys::sandbox::profile` |
//! | edge | `salsa_edge::sandbox::edge_profile` |
//! | dialer | `salsa_edge::dialer::sandbox::profile` |
//! | adapter | `salsa_adapter::sandbox::profile` |
//! | frame | `salsa_frame::sandbox::profile` |
//! | encode | `salsa_encode::sandbox::profile` |
//! | broker | `salsa_broker::sandbox::profile` |
//!
//! The adapter and a desktop session's display processes share one shape, [`contained`]:
//! only `process` differs.
//!
//! [`Profile::apply`] applies one to the calling process while it is one thread, in order:
//! 1. no core dumps (`RLIMIT_CORE` 0/0) and `PR_SET_NO_NEW_PRIVS`, which children inherit;
//! 2. new user and network namespaces with identity maps, if the profile has them, written while
//!    the process is still dumpable. If unshare fails, it goes on without them, at warn;
//! 3. `PR_SET_DUMPABLE` 0, if the profile isn't dumpable;
//! 4. capabilities: none, or the ones the profile keeps;
//! 5. Landlock: the handled rights, the scopes and the rules, asking for ABI 6 at most, best
//!    effort;
//! 6. seccomp.
//!
//! [`Profile::description`] is a text with one line per element, sorted, so the same inputs
//! always give the same text, and [`Profile::digest`] the first 16 hex digits of its SHA-256.
//! [`Applied::log`] writes the `sandbox applied` line with that digest.

use std::path::{Path, PathBuf};

pub use landlock::{ABI, AccessFs, AccessNet, BitFlags, Scope};
use landlock::{
    Access, LandlockStatus, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus,
};
use nix::errno::Errno;
use sha2::{Digest, Sha256};

pub mod elf;
pub mod pss;
pub mod seccomp;

/// The Landlock ABI every ruleset asks for at most.
pub const ABI_ASKED: ABI = ABI::V6;

/// The files the system resolver reads: the dialer and the edge may read those that
/// exist.
pub const RESOLVER_FILES: [&str; 5] = [
    "/etc/hosts",
    "/etc/resolv.conf",
    "/etc/nsswitch.conf",
    "/etc/host.conf",
    "/etc/gai.conf",
];

/// The resolver's files that a resolver writes anew while Salsa runs: a new file renamed over the
/// old (systemd-resolved's `stub-resolv.conf` when it starts, NetworkManager's and resolvconf's
/// `resolv.conf`). A Landlock rule holds the file it was made on, so a rule on such a file grants
/// nothing once it is replaced, and every name lookup fails until the process restarts. Where its
/// canonical file is in a resolver's own directory beneath [`RUNTIME_DIR`], the rule is on that
/// directory instead ([`resolver_rule`]).
pub const REWRITTEN_RESOLVER_FILES: [&str; 1] = ["/etc/resolv.conf"];

/// Where the resolvers keep the files they write (`/run/systemd/resolve`, `/run/resolvconf`,
/// `/run/NetworkManager`).
pub const RUNTIME_DIR: &str = "/run";

/// The path a rule names to let the resolver read `file`, one of [`RESOLVER_FILES`], or `None` if
/// it doesn't exist: its canonical file, or for one of [`REWRITTEN_RESOLVER_FILES`] whose canonical
/// file is in a directory beneath [`RUNTIME_DIR`] (not that directory itself), that directory, so
/// that the rule still holds the file a resolver renames over it. A file in `/etc` itself (or
/// anywhere else) keeps its own rule: a rule beneath `/etc` would grant all of it.
pub fn resolver_rule(file: &Path) -> Option<PathBuf> {
    let rewritten = REWRITTEN_RESOLVER_FILES
        .iter()
        .any(|f| Path::new(f) == file);
    resolver_rule_in(file, rewritten, Path::new(RUNTIME_DIR))
}

fn resolver_rule_in(file: &Path, rewritten: bool, runtime: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(file).ok()?;
    let runtime = std::fs::canonicalize(runtime).unwrap_or_else(|_| runtime.to_path_buf());
    match canonical.parent() {
        Some(dir) if rewritten && dir.starts_with(&runtime) && dir != runtime => {
            Some(dir.to_path_buf())
        }
        _ => Some(canonical),
    }
}

/// What the resolver's rules ([`Landlock::allow_resolver`]) hold: each rule's path, and the
/// device and inode of the file or directory it names now. A rule holds what it was made on, so
/// once a resolver's file is replaced by a rename where no directory rule covers it (a plain
/// `/etc/resolv.conf` that NetworkManager or an older dhclient-script writes anew), a process
/// sandboxed before can't read it, and every name lookup it makes fails: then these differ from
/// what they were when it started, and only a process started after reads the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolverGrants(Vec<(PathBuf, u64, u64)>);

impl ResolverGrants {
    /// What a process sandboxed now would be granted.
    pub fn now() -> Self {
        Self::of(
            RESOLVER_FILES
                .iter()
                .filter_map(|f| resolver_rule(Path::new(f))),
        )
    }

    fn of(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self(
            paths
                .into_iter()
                .filter_map(|path| {
                    let held = std::fs::metadata(&path).ok()?;
                    Some((path, held.dev(), held.ino()))
                })
                .collect(),
        )
    }
}

/// Every filesystem right of [`ABI_ASKED`].
pub fn all_fs() -> BitFlags<AccessFs> {
    AccessFs::from_all(ABI_ASKED)
}

/// The Salsa processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Process {
    Supervisor,
    Keys,
    Edge,
    Dialer,
    Adapter,
    /// `salsa frame`: a desktop session's decoded picture.
    Frame,
    /// `salsa encode`: a desktop session's H.264 encoder.
    Encode,
    /// `salsa rdp probe`: an admin's look at an rdp target's graphics.
    Probe,
    /// `salsa broker`: the GPU encode broker.
    Broker,
    /// `salsa agent-run`: an agent run's runner (Agents in the app), which reaches nothing but the edge.
    Runner,
}

/// The profile of a process that handles a target's bytes, or pixels made from them, and needs
/// nothing else: not dumpable; user and network
/// namespaces; no capabilities; Landlock with every filesystem right handled and no rule, no TCP,
/// and no signals or abstract UNIX sockets outside its own domain; and the adapter's seccomp
/// tripwires ([`seccomp::adapter_table`]). The adapter, `salsa frame`, `salsa encode` and `salsa
/// rdp probe` apply it; the GPU broker adds the driver's rules to it for NVENC.
pub fn contained(process: Process) -> Result<Profile, String> {
    let arch = seccomp::Arch::required()?;
    Ok(Profile {
        process,
        dumpable: false,
        namespaces: true,
        capabilities: Capabilities::None,
        landlock: Landlock::new(
            all_fs(),
            AccessNet::BindTcp | AccessNet::ConnectTcp,
            Scope::AbstractUnixSocket | Scope::Signal,
        ),
        seccomp: seccomp::adapter_table(arch),
    })
}

/// The `oom_score_adj` the supervisor and the edge ask for: the OOM killer picks them last.
/// Lowering it takes `CAP_SYS_RESOURCE` (root, before the supervisor drops its capabilities);
/// without it they keep what they inherited, and every other process of the tree is raised above.
pub const OOM_PROTECTED: i16 = -900;
/// The largest `oom_score_adj`.
const OOM_MAX: i16 = 1000;

impl Process {
    /// The `oom_score_adj` it sets as it applies its profile (`design/reliability-and-scale.md`
    /// §1, process memory): the OOM killer picks the processes of a session first (each also held
    /// to its cgroup's `memory.max`), then the GPU broker, which many sessions share, then the
    /// keys process and the dialer (small, and started again with the edge), and the edge and the
    /// supervisor last. A positive one is counted above what the process inherited, when that is
    /// above 0: a `salsa serve` started at 100 (a desktop's user services are), which it may not
    /// lower, has its adapters at 600 ([`oom_score_adj`]).
    pub fn oom_score_adj(self) -> i16 {
        match self {
            Process::Supervisor | Process::Edge => OOM_PROTECTED,
            Process::Keys | Process::Dialer => 100,
            Process::Broker => 300,
            Process::Adapter
            | Process::Frame
            | Process::Encode
            | Process::Probe
            | Process::Runner => 500,
        }
    }

    /// Its name in the log and the description.
    pub fn name(self) -> &'static str {
        match self {
            Process::Supervisor => "supervisor",
            Process::Keys => "keys",
            Process::Edge => "edge",
            Process::Dialer => "dialer",
            Process::Adapter => "adapter",
            Process::Frame => "frame",
            Process::Encode => "encode",
            Process::Probe => "probe",
            Process::Broker => "broker",
            Process::Runner => "agent-run",
        }
    }
}

/// The capabilities a process keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capabilities {
    None,
    /// The privileged supervisor's: `CAP_SETUID` and `CAP_SETGID` to start
    /// its children as other uids, and `CAP_KILL` to signal them.
    SetuidSetgidKill,
}

impl Capabilities {
    fn set(self) -> rustix::thread::CapabilitySet {
        use rustix::thread::CapabilitySet;
        match self {
            Capabilities::None => CapabilitySet::empty(),
            Capabilities::SetuidSetgidKill => {
                CapabilitySet::SETUID | CapabilitySet::SETGID | CapabilitySet::KILL
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Capabilities::None => "none",
            Capabilities::SetuidSetgidKill => "setuid,setgid,kill",
        }
    }
}

/// One Landlock rule: rights beneath a path, which is a file or a directory that exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Canonical: symlinks resolved, as the rule follows them to the file.
    pub path: PathBuf,
    pub access: BitFlags<AccessFs>,
}

/// A Landlock ruleset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landlock {
    /// The filesystem rights it handles: those not granted by a rule are refused.
    pub fs: BitFlags<AccessFs>,
    /// The network rights it handles, with no rule: refused.
    pub net: BitFlags<AccessNet>,
    pub scopes: BitFlags<Scope>,
    pub rules: Vec<Rule>,
}

impl Landlock {
    /// Handles `fs`, `net` and `scopes`, with no rule yet.
    pub fn new(fs: BitFlags<AccessFs>, net: BitFlags<AccessNet>, scopes: BitFlags<Scope>) -> Self {
        Self {
            fs,
            net,
            scopes,
            rules: Vec::new(),
        }
    }

    /// Grants `access` beneath `path`, if it exists: a path that doesn't gets no rule.
    pub fn allow(&mut self, path: &Path, access: BitFlags<AccessFs>) -> &mut Self {
        if let Ok(path) = std::fs::canonicalize(path) {
            self.rules.push(Rule { path, access });
        }
        self
    }

    /// Grants `access` to `/proc/self/FILE`, kept as that path (not resolved to a pid), so that it
    /// names the file of whichever process applies the profile, and the description is the same
    /// in every process (the GPU broker's driver reads its own `maps` and `status`).
    pub fn allow_own_proc(&mut self, file: &str, access: BitFlags<AccessFs>) -> &mut Self {
        let path = Path::new("/proc/self").join(file);
        if path.exists() {
            self.rules.push(Rule { path, access });
        }
        self
    }

    /// Lets the system resolver read its files ([`RESOLVER_FILES`]), each by [`resolver_rule`]'s
    /// path, so that it still reads `resolv.conf` after a resolver writes it anew.
    pub fn allow_resolver(&mut self) -> &mut Self {
        for file in RESOLVER_FILES {
            if let Some(path) = resolver_rule(Path::new(file)) {
                self.rules.push(Rule {
                    path,
                    access: AccessFs::ReadFile.into(),
                });
            }
        }
        self
    }
}

/// What one process may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub process: Process,
    /// Whether it stays dumpable: its `/proc` files stay its user's, and processes of its uid may
    /// ptrace it (but the tree's seccomp kills ptrace in every Salsa process).
    pub dumpable: bool,
    /// Whether it makes new user and network namespaces.
    pub namespaces: bool,
    pub capabilities: Capabilities,
    pub landlock: Landlock,
    pub seccomp: seccomp::Table,
}

/// A set of flags as the description names them: each flag's name in kebab case, sorted, joined
/// by commas; `none` when empty.
fn flag_names<T: std::fmt::Debug>(flags: impl Iterator<Item = T>) -> String {
    let mut names: Vec<String> = flags.map(|f| kebab(&format!("{f:?}"))).collect();
    names.sort();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(",")
    }
}

/// `ReadFile` to `read-file`.
fn kebab(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

impl Profile {
    /// One line per element, sorted: the process, whether it is dumpable, its namespaces, the
    /// capabilities kept, Landlock's handled rights and scopes, each rule as its rights and
    /// canonical path, and each seccomp entry.
    pub fn description(&self) -> String {
        let l = &self.landlock;
        let mut lines = vec![
            format!("process {}", self.process.name()),
            format!("dumpable {}", self.dumpable),
            format!("oom_score_adj {}", self.process.oom_score_adj()),
            format!(
                "namespaces {}",
                if self.namespaces { "user,net" } else { "none" }
            ),
            format!("capabilities {}", self.capabilities.name()),
            format!("landlock fs {}", flag_names(l.fs.iter())),
            format!("landlock net {}", flag_names(l.net.iter())),
            format!("landlock scopes {}", flag_names(l.scopes.iter())),
        ];
        for rule in &l.rules {
            lines.push(format!(
                "landlock rule {} {}",
                flag_names(rule.access.iter()),
                rule.path.display()
            ));
        }
        for (syscall, action) in &self.seccomp {
            lines.push(action.describe(syscall));
        }
        lines.sort();
        lines.dedup();
        let mut text = lines.join("\n");
        text.push('\n');
        text
    }

    /// The first 16 lowercase hex digits of the description's SHA-256.
    pub fn digest(&self) -> String {
        Sha256::digest(self.description().as_bytes())[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Applies the profile to the calling process, which must be one thread. An error is the
    /// reason the process must not serve.
    pub fn apply(&self) -> Result<Applied, String> {
        use nix::sys::prctl;
        use nix::sys::resource::{Resource, setrlimit};

        let threads = std::fs::read_dir("/proc/self/task")
            .map_err(|e| format!("listing /proc/self/task: {e}"))?
            .count();
        if threads != 1 {
            return Err(format!(
                "it must be applied while the process is one thread, and it has {threads}"
            ));
        }
        let profile = self.digest();
        // First: while it may still lower it (the privileged supervisor's CAP_SYS_RESOURCE), and
        // while its /proc/self files are its own.
        let oom_score_adj = oom_score_adj(self.process.oom_score_adj())?;
        setrlimit(Resource::RLIMIT_CORE, 0, 0).map_err(|e| format!("RLIMIT_CORE: {e}"))?;
        prctl::set_no_new_privs().map_err(|e| format!("PR_SET_NO_NEW_PRIVS: {e}"))?;
        let namespaces = if self.namespaces {
            Some(namespaces()?)
        } else {
            None
        };
        // A build that profiles the idle server (tools/idle-order: the salsa binary's link order)
        // reads every process's counters from its memory, the keys process's too.
        if !self.dumpable && option_env!("SALSA_IDLE_PROFILE_BUILD").is_none() {
            prctl::set_dumpable(false).map_err(|e| format!("PR_SET_DUMPABLE: {e}"))?;
        }
        let bounding_cleared = capabilities(self.capabilities, matches!(namespaces, Some(Ok(()))))?;
        let (landlock_full, landlock_abi) = landlock(&self.landlock)?;
        seccomp::apply(&self.seccomp)?;
        let capabilities = match (self.capabilities, bounding_cleared) {
            (Capabilities::None, false) => "none (bounding set kept)",
            (keep, _) => keep.name(),
        };
        Ok(Applied {
            process: self.process,
            profile,
            namespaces,
            landlock_full,
            landlock_abi,
            capabilities,
            dumpable: self.dumpable,
            oom_score_adj,
        })
    }
}

/// Sets the calling process's `oom_score_adj` for its tier ([`Process::oom_score_adj`]), and
/// returns what it is then: [`oom_target`] of what it inherited.
fn oom_score_adj(tier: i16) -> Result<i16, String> {
    const FILE: &str = "/proc/self/oom_score_adj";
    let inherited: i16 = std::fs::read_to_string(FILE)
        .map_err(|e| format!("reading {FILE}: {e}"))?
        .trim()
        .parse()
        .map_err(|e| format!("reading {FILE}: {e}"))?;
    let want = oom_target(tier, inherited);
    match std::fs::write(FILE, want.to_string()) {
        Ok(()) => Ok(want),
        // Lowering it below what it inherited takes CAP_SYS_RESOURCE.
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Ok(inherited),
        Err(e) => Err(format!("writing {want} to {FILE}: {e}")),
    }
}

/// The `oom_score_adj` a process of `tier` asks for, having inherited `inherited`: a negative tier
/// as it is (the process may not be allowed it); a positive one counted above `inherited` when
/// that is above 0, so that the order holds where the protected ones can't go below it.
fn oom_target(tier: i16, inherited: i16) -> i16 {
    if tier < 0 {
        tier
    } else {
        tier.saturating_add(inherited.max(0)).min(OOM_MAX)
    }
}

/// What was applied, for the `sandbox applied` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub process: Process,
    /// The profile's digest.
    pub profile: String,
    /// None for a profile without namespaces; `Err` with unshare's errno if they weren't
    /// available.
    pub namespaces: Option<Result<(), Errno>>,
    /// Whether Landlock enforces everything the ruleset asks.
    pub landlock_full: bool,
    /// The kernel's Landlock ABI.
    pub landlock_abi: i32,
    /// `none`, `none (bounding set kept)` (unprivileged, without a user namespace, where the
    /// bounding set can't be emptied; with no new privileges it grants nothing), or
    /// `setuid,setgid,kill`.
    pub capabilities: &'static str,
    pub dumpable: bool,
    /// Its `oom_score_adj` once set: [`Process::oom_score_adj`]'s, or what it inherited when it
    /// may not lower it that far.
    pub oom_score_adj: i16,
}

impl Applied {
    /// `user,net`, `none (ERRNO)` or `off`.
    pub fn namespaces(&self) -> String {
        match self.namespaces {
            None => "off".into(),
            Some(Ok(())) => "user,net".into(),
            Some(Err(e)) => format!("none ({e})"),
        }
    }

    /// Whether the line is a warning: Landlock is partial, or namespaces were wanted but
    /// unavailable.
    pub fn degraded(&self) -> bool {
        !self.landlock_full || matches!(self.namespaces, Some(Err(_)))
    }

    /// Logs `sandbox applied`, at info, or at warn when [`Applied::degraded`]. An adapter's line
    /// names its session.
    pub fn log(&self, session: Option<&str>) {
        let process = self.process.name();
        let landlock = if self.landlock_full {
            "full"
        } else {
            "partial"
        };
        let namespaces = self.namespaces();
        // A field whose value is None isn't recorded: the line names no session.
        let session = session.map(tracing::field::display);
        macro_rules! line {
            ($level:ident) => {
                tracing::$level!(
                    session,
                    process = %process,
                    profile = %self.profile,
                    landlock = %landlock,
                    landlock_abi = self.landlock_abi,
                    seccomp = %"on",
                    namespaces = %namespaces,
                    capabilities = %self.capabilities,
                    dumpable = self.dumpable,
                    oom_score_adj = self.oom_score_adj,
                    core_limit = 0,
                    "sandbox applied"
                )
            };
        }
        if self.degraded() {
            line!(warn)
        } else {
            line!(info)
        }
    }
}

/// New user and network namespaces, in which the process keeps its uid and gid. `Err(errno)` if
/// unshare isn't allowed here: the process then runs without them.
fn namespaces() -> Result<Result<(), Errno>, String> {
    use nix::sched::{CloneFlags, unshare};
    let (uid, gid) = (nix::unistd::getuid(), nix::unistd::getgid());
    if let Err(e) = unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNET) {
        return Ok(Err(e));
    }
    // While still dumpable: a non-dumpable process's /proc/self files belong to root. setgroups
    // before gid_map, which an unprivileged process may write only after it.
    for (file, value) in [
        ("/proc/self/setgroups", "deny".to_owned()),
        ("/proc/self/uid_map", format!("{uid} {uid} 1")),
        ("/proc/self/gid_map", format!("{gid} {gid} 1")),
    ] {
        std::fs::write(file, &value).map_err(|e| format!("writing {value:?} to {file}: {e}"))?;
    }
    Ok(Ok(()))
}

/// Clears the ambient set, removes every capability but `keep`'s from the bounding set, then
/// sets the effective and permitted sets to `keep` and the inheritable set empty. In its own user
/// namespace, or as root, the process may change the bounding set; an unprivileged process
/// outside one gets EPERM, which leaves it as it is (false).
fn capabilities(keep: Capabilities, namespaced: bool) -> Result<bool, String> {
    use rustix::thread::{
        CapabilitySet, CapabilitySets, capability_is_in_bounding_set, clear_ambient_capability_set,
        remove_capability_from_bounding_set, set_capabilities,
    };
    let kept = keep.set();
    clear_ambient_capability_set()
        .map_err(|e| format!("clearing the ambient capabilities: {e}"))?;
    // Every capability the kernel knows: it answers EINVAL past the last one.
    let mut cleared = true;
    for cap in 0..64 {
        let set = CapabilitySet::from_bits_retain(1 << cap);
        if kept.contains(set) {
            continue;
        }
        match capability_is_in_bounding_set(set) {
            Ok(false) => {}
            Ok(true) => match remove_capability_from_bounding_set(set) {
                Ok(()) => {}
                Err(rustix::io::Errno::PERM) if !namespaced && keep == Capabilities::None => {
                    cleared = false;
                    break;
                }
                Err(e) => {
                    return Err(format!(
                        "dropping capability {cap} from the bounding set: {e}"
                    ));
                }
            },
            Err(rustix::io::Errno::INVAL) => break,
            Err(e) => return Err(format!("reading the bounding set: {e}")),
        }
    }
    set_capabilities(
        None,
        CapabilitySets {
            effective: kept,
            permitted: kept,
            inheritable: CapabilitySet::empty(),
        },
    )
    .map_err(|e| format!("setting the capabilities to {}: {e}", keep.name()))?;
    Ok(cleared)
}

/// Applies the ruleset: whether it is fully enforced, and the kernel's ABI. Below ABI 1 it is an
/// error.
fn landlock(l: &Landlock) -> Result<(bool, i32), String> {
    let err = |e: landlock::RulesetError| format!("Landlock: {e}");
    let mut ruleset = Ruleset::default();
    if !l.fs.is_empty() {
        ruleset = ruleset.handle_access(l.fs).map_err(err)?;
    }
    if !l.net.is_empty() {
        ruleset = ruleset.handle_access(l.net).map_err(err)?;
    }
    if !l.scopes.is_empty() {
        ruleset = ruleset.scope(l.scopes).map_err(err)?;
    }
    let mut created = ruleset.create().map_err(err)?;
    for rule in &l.rules {
        let fd = PathFd::new(&rule.path)
            .map_err(|e| format!("Landlock: {}: {e}", rule.path.display()))?;
        created = created
            .add_rule(PathBeneath::new(fd, rule.access))
            .map_err(err)?;
    }
    let status = created.restrict_self().map_err(err)?;
    let kernel_abi = match status.landlock {
        LandlockStatus::Available {
            effective_abi,
            kernel_abi,
        } => kernel_abi.unwrap_or(effective_abi as i32),
        _ => 0,
    };
    match status.ruleset {
        RulesetStatus::FullyEnforced => Ok((true, kernel_abi)),
        RulesetStatus::PartiallyEnforced => Ok((false, kernel_abi)),
        RulesetStatus::NotEnforced => Err(format!(
            "Landlock isn't enforced (the kernel's ABI is {kernel_abi}; at least 1 is needed)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The OOM killer's order: every session process above the broker, the broker above the
    /// keys process and the dialer, and those above the edge and the supervisor; positive tiers
    /// counted above a positive inheritance, so that the order holds where the protected two
    /// can't go below what they inherited.
    #[test]
    fn oom_tiers_keep_the_edge_and_the_supervisor_last() {
        use Process::*;
        let tier = Process::oom_score_adj;
        for session in [Adapter, Frame, Encode, Probe, Runner] {
            assert_eq!(tier(session), 500);
        }
        assert_eq!(tier(Broker), 300);
        assert_eq!((tier(Keys), tier(Dialer)), (100, 100));
        assert_eq!(
            (tier(Supervisor), tier(Edge)),
            (OOM_PROTECTED, OOM_PROTECTED)
        );
        // Privileged, the protected two at -900 and the rest as their tiers say.
        assert_eq!(oom_target(OOM_PROTECTED, 0), -900);
        assert_eq!(oom_target(500, -900), 500);
        assert_eq!(oom_target(100, 0), 100);
        // Started at 100 and unprivileged, the protected two stay at 100, and the rest above.
        assert_eq!(oom_target(100, 100), 200);
        assert_eq!(oom_target(500, 100), 600);
        assert_eq!(oom_target(500, 800), 1000);
        // The tier is in the description, and so in the digest.
        assert!(profile().description().contains("oom_score_adj -900\n"));
    }

    fn profile() -> Profile {
        let dir = std::env::temp_dir();
        let mut landlock = Landlock::new(
            all_fs(),
            AccessNet::BindTcp.into(),
            Scope::Signal | Scope::AbstractUnixSocket,
        );
        landlock.allow(&dir, AccessFs::ReadFile | AccessFs::ReadDir);
        landlock.allow(Path::new("/no/such/path"), AccessFs::ReadFile.into());
        Profile {
            process: Process::Edge,
            dumpable: true,
            namespaces: false,
            capabilities: Capabilities::None,
            landlock,
            seccomp: vec![
                ("listen", seccomp::Action::Kill),
                ("clone", seccomp::Action::KillUnlessThread),
                seccomp::CLONE3,
            ],
        }
    }

    /// `resolv.conf` as Ubuntu has it, a link into systemd-resolved's directory beneath /run: the
    /// rule is on that directory, and still lets a sandboxed process read the file a resolver
    /// renames over it. In /etc itself, or beneath /run but not in a directory of its own, and for
    /// a file not rewritten, the rule stays on the file.
    #[test]
    fn a_rewritten_resolver_file_is_granted_by_its_directory_beneath_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let run = root.join("run");
        let resolve = run.join("systemd/resolve");
        let etc = root.join("etc");
        std::fs::create_dir_all(&resolve).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        let stub = resolve.join("stub-resolv.conf");
        std::fs::write(&stub, "nameserver 127.0.0.53\n").unwrap();
        let link = etc.join("resolv.conf");
        std::os::unix::fs::symlink(&stub, &link).unwrap();
        assert_eq!(resolver_rule_in(&link, true, &run), Some(resolve.clone()));
        assert_eq!(resolver_rule_in(&link, false, &run), Some(stub.clone()));
        // Directly in the runtime directory: never the whole of it.
        let flat = run.join("resolv.conf");
        std::fs::write(&flat, "").unwrap();
        assert_eq!(resolver_rule_in(&flat, true, &run), Some(flat.clone()));
        // A regular file in etc: its own rule, not etc's.
        let plain = etc.join("hosts");
        std::fs::write(&plain, "").unwrap();
        assert_eq!(resolver_rule_in(&plain, true, &run), Some(plain.clone()));
        assert_eq!(resolver_rule_in(&etc.join("none"), true, &run), None);
        // A link out of /etc that isn't beneath /run keeps the file's rule.
        if let Some(path) = resolver_rule(Path::new("/etc/resolv.conf")) {
            let canonical = std::fs::canonicalize("/etc/resolv.conf").unwrap();
            assert!(
                path == canonical || (canonical.starts_with(&path) && path.starts_with("/run/")),
                "{}",
                path.display()
            );
        }
        for file in RESOLVER_FILES
            .iter()
            .filter(|f| !REWRITTEN_RESOLVER_FILES.contains(f))
        {
            assert_eq!(
                resolver_rule(Path::new(file)),
                std::fs::canonicalize(file).ok()
            );
        }
    }

    /// A resolver's file replaced by a rename changes the grants where its rule is on the file
    /// (a plain `resolv.conf` in /etc), and not where it is on the resolver's directory beneath
    /// /run; a file rewritten in place (dhcpcd's, Debian 12's dhclient-script's) changes nothing.
    #[test]
    fn a_resolver_file_renamed_over_changes_the_grants_its_rule_holds() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let run = root.join("run");
        let resolve = run.join("resolve");
        let etc = root.join("etc");
        std::fs::create_dir_all(&resolve).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        let stub = resolve.join("stub-resolv.conf");
        std::fs::write(&stub, "nameserver 127.0.0.53\n").unwrap();
        let linked = etc.join("linked.conf");
        std::os::unix::fs::symlink(&stub, &linked).unwrap();
        let plain = etc.join("resolv.conf");
        std::fs::write(&plain, "nameserver 192.0.2.1\n").unwrap();
        let grants = |file: &Path| ResolverGrants::of(resolver_rule_in(file, true, &run));
        let replace = |file: &Path| {
            let new = file.with_extension("new");
            std::fs::write(&new, "nameserver 192.0.2.2\n").unwrap();
            std::fs::rename(&new, file).unwrap();
        };

        let before = grants(&plain);
        assert_eq!(before.0.len(), 1);
        std::fs::write(&plain, "nameserver 192.0.2.3\n").unwrap();
        assert_eq!(grants(&plain), before, "written in place");
        replace(&plain);
        assert_ne!(grants(&plain), before, "renamed over");

        let before = grants(&linked);
        assert_eq!(before.0[0].0, resolve);
        replace(&stub);
        assert_eq!(
            grants(&linked),
            before,
            "renamed over in the resolver's directory"
        );

        // A file that appears, or goes, changes them too.
        let missing = etc.join("gai.conf");
        let before = grants(&missing);
        assert!(before.0.is_empty());
        std::fs::write(&missing, "").unwrap();
        assert_ne!(grants(&missing), before);
    }

    #[test]
    fn the_description_is_sorted_and_the_digest_follows_it() {
        let p = profile();
        let text = p.description();
        let lines: Vec<&str> = text.lines().collect();
        let mut sorted = lines.clone();
        sorted.sort();
        assert_eq!(lines, sorted);
        let tmp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        for want in [
            "process edge",
            "dumpable true",
            "namespaces none",
            "capabilities none",
            "landlock net bind-tcp",
            "landlock scopes abstract-unix-socket,signal",
            "seccomp kill listen",
            "seccomp kill clone unless-thread",
            "seccomp enosys clone3",
            &format!("landlock rule read-dir,read-file {}", tmp.display()),
        ] {
            assert!(lines.contains(&want), "{want:?} in {text}");
        }
        assert!(lines.iter().any(|l| l.starts_with("landlock fs ")
            && l.contains("execute")
            && l.contains("make-sym")
            && l.contains("truncate")));
        assert!(
            !text.contains("/no/such/path"),
            "a missing path gets no rule"
        );
        assert_eq!(p.digest().len(), 16);
        assert!(
            p.digest()
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(
            p.digest(),
            profile().digest(),
            "the same inputs, the same digest"
        );
        let mut q = profile();
        q.seccomp.push(("accept", seccomp::Action::Kill));
        assert_ne!(q.digest(), p.digest());
        let mut q = profile();
        q.landlock.rules[0].access = AccessFs::ReadFile.into();
        assert_ne!(q.digest(), p.digest());
        let mut q = profile();
        q.dumpable = false;
        assert_ne!(q.digest(), p.digest());
    }
}
