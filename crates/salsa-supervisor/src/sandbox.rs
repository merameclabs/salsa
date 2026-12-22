//! The tree-wide profile. `salsa serve` applies it once, on its main thread
//! while it is one thread, after it binds the listener and sets cgroups up, and before it starts
//! any child. Seccomp filters and Landlock domains pass across `fork` and `execve`, so every child
//! inherits it and adds its own, and nothing can loosen what it forbids. So it forbids only what
//! no Salsa process needs:
//! - Landlock handles `Execute`, the `Make*` rights of device nodes, FIFOs, sockets and symlinks,
//!   and TCP bind, with `Execute` granted on the salsa binary and its ELF interpreter alone;
//!   and no signals or abstract UNIX sockets outside the tree. File reads and writes are each
//!   child's to confine;
//! - seccomp kills ptrace and the other process-memory calls, `setns`, mounts, the kernel's
//!   surface, and a socket other than UNIX, IP (not raw or packet) and route netlink. `clone3`
//!   returns ENOSYS.
//!
//! The supervisor stays dumpable (the gates read its `/proc`), with no namespaces. Children are
//! started by executing `/proc/self/exe` ([`SELF_EXE`]), so the file the rule names is the one
//! that runs, even after a rebuild replaces the binary on disk.

use std::path::Path;

use salsa_sandbox::seccomp::{self, Action};
use salsa_sandbox::{AccessFs, AccessNet, Capabilities, Landlock, Process, Profile, Scope};

/// What every child is started as: this process's own executable.
pub const SELF_EXE: &str = "/proc/self/exe";

/// The supervisor's profile, which is the tree's: `program` is the salsa binary, and
/// `privileged` keeps `CAP_SETUID`, `CAP_SETGID` and `CAP_KILL`.
pub fn profile(program: &Path, privileged: bool) -> Result<Profile, String> {
    let mut landlock = Landlock::new(
        AccessFs::Execute
            | AccessFs::MakeChar
            | AccessFs::MakeBlock
            | AccessFs::MakeFifo
            | AccessFs::MakeSock
            | AccessFs::MakeSym,
        AccessNet::BindTcp.into(),
        Scope::AbstractUnixSocket | Scope::Signal,
    );
    landlock.allow(program, AccessFs::Execute.into());
    if let Some(interpreter) = salsa_sandbox::elf::interpreter(program)? {
        landlock.allow(&interpreter, AccessFs::Execute.into());
    }
    if !landlock
        .rules
        .iter()
        .any(|r| r.access.contains(AccessFs::Execute))
    {
        return Err(format!("{} doesn't exist", program.display()));
    }
    let mut table = seccomp::kill(&seccomp::OTHER_PROCESSES);
    table.extend(seccomp::kill(&["setns"]));
    table.extend(seccomp::kill(&seccomp::MOUNTS));
    table.extend(seccomp::kill(&seccomp::KERNEL_SURFACE));
    table.push(("socket", Action::KillUnusualSocket));
    table.push(seccomp::CLONE3);
    Ok(Profile {
        process: Process::Supervisor,
        dumpable: true,
        namespaces: false,
        capabilities: if privileged {
            Capabilities::SetuidSetgidKill
        } else {
            Capabilities::None
        },
        landlock,
        seccomp: table,
    })
}
