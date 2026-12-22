//! Seccomp: a table of syscalls and what each does, compiled into tripwire filters.
//! The tables of every profile are built from the groups
//! here, and the adapter's table ([`adapter_table`]) lives here too.
//!
//! - **Filter A** kills the process (`SECCOMP_RET_KILL_PROCESS`) on every syscall of the table
//!   marked [`Action::Kill`], on `clone` unless it starts a thread ([`Action::KillUnlessThread`]),
//!   on a socket of an unusual kind ([`Action::KillUnusualSocket`]) or, in the GPU broker's, of
//!   any family but `AF_UNIX` ([`Action::KillUnlessUnix`]); everything else is allowed.
//! - **Filter B** makes `clone3` return ENOSYS ([`Action::Enosys`]), so glibc and Rust fall back
//!   to `clone`, whose flags filter A can see; and, in a table that has it, `clone` return ENOSYS
//!   unless it starts a thread ([`Action::EnosysUnlessThread`]: the GPU broker's).
//!
//! Both are built for the running architecture, and a syscall from another (32-bit compat)
//! kills: seccompiler's architecture check comes first.

use std::collections::BTreeMap;

use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};

/// What a syscall in a table does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    /// Kill the process.
    Kill,
    /// Kill the process unless the flags have `CLONE_THREAD` and none of [`CLONE_NAMESPACES`].
    KillUnlessThread,
    /// `socket`: kill the process unless the family is `AF_UNIX`, `AF_INET`, `AF_INET6` or
    /// `AF_NETLINK`, an IP socket is neither `SOCK_RAW` nor `SOCK_PACKET`, and a netlink socket is
    /// `NETLINK_ROUTE`.
    KillUnusualSocket,
    /// `socket`: kill the process unless the family is `AF_UNIX` (the GPU broker's:
    /// NVIDIA's driver listens on an abstract UNIX socket of its own, in the broker's private
    /// network namespace).
    KillUnlessUnix,
    /// Return ENOSYS.
    Enosys,
    /// `clone`: return ENOSYS unless the flags have `CLONE_THREAD` and none of
    /// [`CLONE_NAMESPACES`] (the same rules as [`Action::KillUnlessThread`]): a process can't be
    /// started, and a library that tries gets an error instead of killing the process. The GPU
    /// broker's, in place of `KillUnlessThread` (NVIDIA's `libcuda` spawns the setuid
    /// `nvidia-modprobe` when its device nodes look wrong inside a user namespace).
    EnosysUnlessThread,
}

impl Action {
    /// How the description names it: the action, then the condition after the syscall.
    pub(crate) fn describe(self, syscall: &str) -> String {
        match self {
            Action::Kill => format!("seccomp kill {syscall}"),
            Action::KillUnlessThread => format!("seccomp kill {syscall} unless-thread"),
            Action::KillUnusualSocket => format!(
                "seccomp kill {syscall} unless unix|inet|inet6|netlink, ip not raw|packet, \
                 netlink route"
            ),
            Action::KillUnlessUnix => format!("seccomp kill {syscall} unless unix"),
            Action::Enosys => format!("seccomp enosys {syscall}"),
            Action::EnosysUnlessThread => format!("seccomp enosys {syscall} unless-thread"),
        }
    }
}

/// A table: every syscall the filters name, and what it does.
pub type Table = Vec<(&'static str, Action)>;

/// The architectures the tables are written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    Aarch64,
    X86_64,
}

impl Arch {
    /// The running architecture.
    pub fn current() -> Option<Self> {
        match std::env::consts::ARCH {
            "aarch64" => Some(Self::Aarch64),
            "x86_64" => Some(Self::X86_64),
            _ => None,
        }
    }

    /// [`Arch::current`], or the error a profile builder gives on any other architecture.
    pub fn required() -> Result<Self, String> {
        Self::current().ok_or_else(|| "seccomp: the tables cover aarch64 and x86_64 only".into())
    }
}

/// The `clone` flags that make a new namespace; any of them kills.
pub const CLONE_NAMESPACES: [i32; 7] = [
    libc::CLONE_NEWNS,
    libc::CLONE_NEWUTS,
    libc::CLONE_NEWIPC,
    libc::CLONE_NEWUSER,
    libc::CLONE_NEWPID,
    libc::CLONE_NEWNET,
    libc::CLONE_NEWCGROUP,
];

/// Starting a program or a process: `execve`, `execveat`, `clone` unless it starts a thread, and
/// `fork` and `vfork` where they exist (x86_64).
pub fn programs(arch: Arch) -> Table {
    let mut t = vec![
        ("execve", Action::Kill),
        ("execveat", Action::Kill),
        ("clone", Action::KillUnlessThread),
    ];
    if arch == Arch::X86_64 {
        t.extend([("fork", Action::Kill), ("vfork", Action::Kill)]);
    }
    t
}

/// Reading or changing another process's memory.
pub const OTHER_PROCESSES: [&str; 3] = ["ptrace", "process_vm_readv", "process_vm_writev"];

/// Mounting and changing roots.
pub const MOUNTS: [&str; 11] = [
    "mount",
    "umount2",
    "pivot_root",
    "chroot",
    "open_tree",
    "move_mount",
    "fsopen",
    "fsconfig",
    "fsmount",
    "fspick",
    "mount_setattr",
];

/// The kernel's surface that no Salsa process uses.
pub const KERNEL_SURFACE: [&str; 21] = [
    "bpf",
    "perf_event_open",
    "userfaultfd",
    "io_uring_setup",
    "io_uring_enter",
    "io_uring_register",
    "keyctl",
    "add_key",
    "request_key",
    "init_module",
    "finit_module",
    "delete_module",
    "kexec_load",
    "kexec_file_load",
    "reboot",
    "swapon",
    "swapoff",
    "acct",
    "quotactl",
    "name_to_handle_at",
    "open_by_handle_at",
];

/// Kills each of `names`.
pub fn kill(names: &[&'static str]) -> Table {
    names.iter().map(|n| (*n, Action::Kill)).collect()
}

/// The adapter's table, which the keys process applies too,
/// for `arch`.
pub fn adapter_table(arch: Arch) -> Table {
    let mut t = kill(&["socket", "connect", "bind", "listen", "accept", "accept4"]);
    t.extend(programs(arch));
    t.extend(kill(&OTHER_PROCESSES));
    t.extend(kill(&["pidfd_getfd", "unshare", "setns"]));
    t.extend(kill(&MOUNTS));
    t.extend(kill(&KERNEL_SURFACE));
    t.push(CLONE3);
    t
}

/// Filter B: `clone3` returns ENOSYS, so that `clone`'s flags are seen. Every table that kills
/// `clone` has it.
pub const CLONE3: (&str, Action) = ("clone3", Action::Enosys);

/// A syscall's number on the running architecture, from libc.
pub fn number(name: &str) -> Option<i64> {
    Some(match name {
        "socket" => libc::SYS_socket,
        "connect" => libc::SYS_connect,
        "bind" => libc::SYS_bind,
        "listen" => libc::SYS_listen,
        "accept" => libc::SYS_accept,
        "accept4" => libc::SYS_accept4,
        "execve" => libc::SYS_execve,
        "execveat" => libc::SYS_execveat,
        "clone" => libc::SYS_clone,
        #[cfg(target_arch = "x86_64")]
        "fork" => libc::SYS_fork,
        #[cfg(target_arch = "x86_64")]
        "vfork" => libc::SYS_vfork,
        "ptrace" => libc::SYS_ptrace,
        "process_vm_readv" => libc::SYS_process_vm_readv,
        "process_vm_writev" => libc::SYS_process_vm_writev,
        "pidfd_getfd" => libc::SYS_pidfd_getfd,
        "unshare" => libc::SYS_unshare,
        "setns" => libc::SYS_setns,
        "mount" => libc::SYS_mount,
        "umount2" => libc::SYS_umount2,
        "pivot_root" => libc::SYS_pivot_root,
        "chroot" => libc::SYS_chroot,
        "open_tree" => libc::SYS_open_tree,
        "move_mount" => libc::SYS_move_mount,
        "fsopen" => libc::SYS_fsopen,
        "fsconfig" => libc::SYS_fsconfig,
        "fsmount" => libc::SYS_fsmount,
        "fspick" => libc::SYS_fspick,
        "mount_setattr" => libc::SYS_mount_setattr,
        "bpf" => libc::SYS_bpf,
        "perf_event_open" => libc::SYS_perf_event_open,
        "userfaultfd" => libc::SYS_userfaultfd,
        "io_uring_setup" => libc::SYS_io_uring_setup,
        "io_uring_enter" => libc::SYS_io_uring_enter,
        "io_uring_register" => libc::SYS_io_uring_register,
        "keyctl" => libc::SYS_keyctl,
        "add_key" => libc::SYS_add_key,
        "request_key" => libc::SYS_request_key,
        "init_module" => libc::SYS_init_module,
        "finit_module" => libc::SYS_finit_module,
        "delete_module" => libc::SYS_delete_module,
        "kexec_load" => libc::SYS_kexec_load,
        "kexec_file_load" => libc::SYS_kexec_file_load,
        "reboot" => libc::SYS_reboot,
        "swapon" => libc::SYS_swapon,
        "swapoff" => libc::SYS_swapoff,
        "acct" => libc::SYS_acct,
        "quotactl" => libc::SYS_quotactl,
        "name_to_handle_at" => libc::SYS_name_to_handle_at,
        "open_by_handle_at" => libc::SYS_open_by_handle_at,
        "clone3" => libc::SYS_clone3,
        _ => return None,
    })
}

/// `clone`'s rules: any one matching kills. The flags are its first argument on both
/// architectures; every flag is in their low 32 bits.
fn clone_rules() -> Result<Vec<SeccompRule>, seccompiler::BackendError> {
    let flag = |mask: i32, value: i32| {
        SeccompCondition::new(
            0,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::MaskedEq(mask as u32 as u64),
            value as u32 as u64,
        )
        .and_then(|c| SeccompRule::new(vec![c]))
    };
    // Not a thread: CLONE_THREAD is clear.
    let mut rules = vec![flag(libc::CLONE_THREAD, 0)?];
    for ns in CLONE_NAMESPACES {
        rules.push(flag(ns, ns)?);
    }
    Ok(rules)
}

/// The obsolete `SOCK_PACKET` type, which libc marks deprecated: the filter must still refuse it.
const SOCK_PACKET: i32 = 10;

/// `socket`'s rules for [`Action::KillUnusualSocket`]: any one matching kills. The family is the
/// first argument, the type the second (masked by `0xf`, below `SOCK_NONBLOCK` and
/// `SOCK_CLOEXEC`), and the protocol the third.
fn socket_rules() -> Result<Vec<SeccompRule>, seccompiler::BackendError> {
    let arg = |index: u8, op: SeccompCmpOp, value: i32| {
        SeccompCondition::new(index, SeccompCmpArgLen::Dword, op, value as u32 as u64)
    };
    let mut rules = Vec::new();
    // A family other than the four.
    let mut other = Vec::new();
    for family in [
        libc::AF_UNIX,
        libc::AF_INET,
        libc::AF_INET6,
        libc::AF_NETLINK,
    ] {
        other.push(arg(0, SeccompCmpOp::Ne, family)?);
    }
    rules.push(SeccompRule::new(other)?);
    // A raw or packet IP socket.
    for family in [libc::AF_INET, libc::AF_INET6] {
        for kind in [libc::SOCK_RAW, SOCK_PACKET] {
            rules.push(SeccompRule::new(vec![
                arg(0, SeccompCmpOp::Eq, family)?,
                arg(1, SeccompCmpOp::MaskedEq(0xf), kind)?,
            ])?);
        }
    }
    // Netlink but route.
    rules.push(SeccompRule::new(vec![
        arg(0, SeccompCmpOp::Eq, libc::AF_NETLINK)?,
        arg(2, SeccompCmpOp::Ne, libc::NETLINK_ROUTE)?,
    ])?);
    Ok(rules)
}

/// `table`'s filters, compiled for the running architecture: A, then B if the table has an
/// [`Action::Enosys`] or [`Action::EnosysUnlessThread`] entry. A syscall may appear more than once; an unconditional kill wins.
pub fn filters(table: &[(&'static str, Action)]) -> Result<Vec<BpfProgram>, String> {
    let target: TargetArch = std::env::consts::ARCH
        .try_into()
        .map_err(|e| format!("seccomp: {e}"))?;
    let err = |e: seccompiler::BackendError| format!("seccomp: {e}");
    // None: unconditional.
    let mut kill: BTreeMap<i64, Option<Vec<SeccompRule>>> = BTreeMap::new();
    let mut enosys: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    for (name, action) in table {
        let nr = number(name).ok_or_else(|| format!("seccomp: no syscall number for {name}"))?;
        let conditional = match action {
            Action::Enosys => {
                enosys.insert(nr, Vec::new());
                continue;
            }
            Action::EnosysUnlessThread => {
                // An unconditional ENOSYS for the same syscall wins (no rules: always).
                let rules = clone_rules().map_err(err)?;
                match enosys.get_mut(&nr) {
                    Some(r) if r.is_empty() => {}
                    Some(r) => r.extend(rules),
                    None => {
                        enosys.insert(nr, rules);
                    }
                }
                continue;
            }
            Action::Kill => None,
            Action::KillUnlessThread => Some(clone_rules().map_err(err)?),
            Action::KillUnusualSocket => Some(socket_rules().map_err(err)?),
            Action::KillUnlessUnix => Some(vec![
                SeccompCondition::new(
                    0,
                    SeccompCmpArgLen::Dword,
                    SeccompCmpOp::Ne,
                    libc::AF_UNIX as u32 as u64,
                )
                .and_then(|c| SeccompRule::new(vec![c]))
                .map_err(err)?,
            ]),
        };
        match (kill.get_mut(&nr), conditional) {
            (Some(None), _) => {}
            (Some(Some(rules)), Some(more)) => rules.extend(more),
            (_, conditional) => {
                kill.insert(nr, conditional);
            }
        }
    }
    let kill: BTreeMap<i64, Vec<SeccompRule>> = kill
        .into_iter()
        .map(|(nr, rules)| (nr, rules.unwrap_or_default()))
        .collect();
    let compile = |rules, matched| -> Result<BpfProgram, String> {
        SeccompFilter::new(rules, SeccompAction::Allow, matched, target)
            .and_then(BpfProgram::try_from)
            .map_err(err)
    };
    let mut programs = vec![compile(kill, SeccompAction::KillProcess)?];
    if !enosys.is_empty() {
        programs.push(compile(enosys, SeccompAction::Errno(libc::ENOSYS as u32))?);
    }
    Ok(programs)
}

/// Installs `table`'s filters on the calling thread, which the threads and processes it starts
/// later inherit.
pub fn apply(table: &[(&'static str, Action)]) -> Result<(), String> {
    for filter in filters(table)? {
        seccompiler::apply_filter(&filter).map_err(|e| format!("seccomp: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected table, written out by hand.
    fn decision_8(arch: Arch) -> Vec<(&'static str, Action)> {
        let mut kill = vec![
            "socket", "connect", "bind", "listen", "accept", "accept4", "execve", "execveat",
        ];
        if arch == Arch::X86_64 {
            kill.extend(["fork", "vfork"]);
        }
        kill.extend([
            "ptrace",
            "process_vm_readv",
            "process_vm_writev",
            "pidfd_getfd",
            "unshare",
            "setns",
            "mount",
            "umount2",
            "pivot_root",
            "chroot",
            "open_tree",
            "move_mount",
            "fsopen",
            "fsconfig",
            "fsmount",
            "fspick",
            "mount_setattr",
            "bpf",
            "perf_event_open",
            "userfaultfd",
            "io_uring_setup",
            "io_uring_enter",
            "io_uring_register",
            "keyctl",
            "add_key",
            "request_key",
            "init_module",
            "finit_module",
            "delete_module",
            "kexec_load",
            "kexec_file_load",
            "reboot",
            "swapon",
            "swapoff",
            "acct",
            "quotactl",
            "name_to_handle_at",
            "open_by_handle_at",
        ]);
        let mut t: Vec<_> = kill.into_iter().map(|n| (n, Action::Kill)).collect();
        t.push(("clone", Action::KillUnlessThread));
        t.push(("clone3", Action::Enosys));
        t.sort();
        t
    }

    #[test]
    fn adapter_seccomp_table() {
        for arch in [Arch::Aarch64, Arch::X86_64] {
            let mut ours = adapter_table(arch);
            let count = ours.len();
            ours.sort();
            ours.dedup();
            assert_eq!(ours.len(), count, "{arch:?}: no syscall twice");
            assert_eq!(ours, decision_8(arch), "{arch:?}");
        }
        // fork and vfork exist only on x86_64; aarch64 forks with clone, which the clone rules
        // cover.
        assert!(
            !adapter_table(Arch::Aarch64)
                .iter()
                .any(|(n, _)| *n == "fork" || *n == "vfork")
        );
        // The clone rules: no CLONE_THREAD, or any namespace flag.
        assert_eq!(
            CLONE_NAMESPACES,
            [
                0x0002_0000, // CLONE_NEWNS
                0x0400_0000, // CLONE_NEWUTS
                0x0800_0000, // CLONE_NEWIPC
                0x1000_0000, // CLONE_NEWUSER
                0x2000_0000, // CLONE_NEWPID
                0x4000_0000, // CLONE_NEWNET
                0x0200_0000, // CLONE_NEWCGROUP
            ]
        );
        assert_eq!(libc::CLONE_THREAD, 0x0001_0000);
        assert_eq!(clone_rules().unwrap().len(), 1 + CLONE_NAMESPACES.len());

        // The running architecture: every name has a number, distinct, and both filters
        // compile. Filter B is clone3 alone.
        let arch = Arch::current().expect("the machine is aarch64 or x86_64");
        let numbers: Vec<i64> = adapter_table(arch)
            .iter()
            .map(|(n, _)| number(n).unwrap_or_else(|| panic!("{n} has no number")))
            .collect();
        let mut distinct = numbers.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), numbers.len());
        assert_eq!(number("clone3"), Some(libc::SYS_clone3));
        assert_eq!(
            adapter_table(arch)
                .iter()
                .filter(|(_, a)| *a == Action::Enosys)
                .map(|(n, _)| *n)
                .collect::<Vec<_>>(),
            ["clone3"]
        );
        let [a, b] = <[BpfProgram; 2]>::try_from(filters(&adapter_table(arch)).unwrap()).unwrap();
        assert!(a.len() > b.len());
        // Each filter starts with the architecture check, which kills a foreign syscall.
        assert_eq!(a[..3], b[..3]);
    }
}
