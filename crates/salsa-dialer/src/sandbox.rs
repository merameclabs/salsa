//! The dialer's sandbox, applied after it reads its config and builds its
//! policy, and before it builds its runtime, so it is still one thread. It stays dumpable, with no
//! namespaces, and inherits no core dumps and no new privileges from the tree. Then:
//! - no capabilities;
//! - Landlock: every filesystem right handled, and TCP bind; no signals or abstract UNIX sockets
//!   outside its domain. It reads `salsa.db` and its `-wal`, reads and writes the `-shm` (as
//!   SQLite's readers do), and reads the resolver's files. Nothing else;
//! - seccomp kills starting a program or a process, `unshare`, `pidfd_getfd`, `listen` and
//!   `accept`. It keeps `bind`, which `getifaddrs` and the resolver use on route netlink; the
//!   handled TCP bind still refuses any TCP port.

use std::path::Path;

use salsa_sandbox::seccomp::{self, Arch};
use salsa_sandbox::{AccessFs, AccessNet, Capabilities, Landlock, Process, Profile, Scope, all_fs};

/// The dialer's profile, for the store's file `store_file` (`<state>/salsa.db`, or `[store]
/// path`'s; `None` for a store on Postgres, which it reaches by a socket).
pub fn profile(store_file: Option<&Path>) -> Result<Profile, String> {
    let arch = Arch::required()?;
    let mut landlock = Landlock::new(
        all_fs(),
        AccessNet::BindTcp.into(),
        Scope::AbstractUnixSocket | Scope::Signal,
    );
    if let Some(store_file) = store_file {
        let [db, wal, shm] = salsa_config::store::store_files(store_file);
        landlock
            .allow(&db, AccessFs::ReadFile.into())
            .allow(&wal, AccessFs::ReadFile.into())
            .allow(&shm, AccessFs::ReadFile | AccessFs::WriteFile);
    }
    landlock.allow_resolver();
    let mut table = seccomp::programs(arch);
    table.extend(seccomp::kill(&[
        "unshare",
        "pidfd_getfd",
        "listen",
        "accept",
        "accept4",
    ]));
    table.push(seccomp::CLONE3);
    Ok(Profile {
        process: Process::Dialer,
        dumpable: true,
        namespaces: false,
        capabilities: Capabilities::None,
        landlock,
        seccomp: table,
    })
}
