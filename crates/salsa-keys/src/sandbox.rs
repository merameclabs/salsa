//! The keys process's sandbox,
//! applied once its keys are in memory and its current-thread runtime is built, which starts no
//! thread, and before the channel is served. [`salsa_sandbox::Profile::apply`] takes its steps:
//! no core dumps; no new privileges; new user and network namespaces with identity maps, or none
//! at warn; not dumpable; no capabilities; Landlock with every filesystem right handled and one
//! rule, reading files and listing directories beneath the vault's directory (and
//! making, writing, truncating and removing its files), no TCP, and no
//! signals or abstract UNIX sockets outside its domain; then the adapter's seccomp filters.
//! So it opens no socket and starts no process, and reads and writes
//! nothing but `keys/vault/` after its start.

use std::path::Path;

use salsa_sandbox::seccomp::{Arch, adapter_table};
use salsa_sandbox::{AccessFs, AccessNet, Capabilities, Landlock, Process, Profile, Scope, all_fs};

use crate::store::KEYS_DIR;
use crate::vault::VAULT_DIR;

/// The keys process's profile, for the state directory `state_dir`.
pub fn profile(state_dir: &Path) -> Result<Profile, String> {
    let arch = Arch::required()?;
    let mut landlock = Landlock::new(
        all_fs(),
        AccessNet::BindTcp | AccessNet::ConnectTcp,
        Scope::AbstractUnixSocket | Scope::Signal,
    );
    // It also writes the vault at the edge's request: it makes a
    // temporary file, writes it, links or renames it into place, and removes files, beneath
    // `keys/vault/` alone.
    landlock.allow(
        &state_dir.join(KEYS_DIR).join(VAULT_DIR),
        AccessFs::ReadFile
            | AccessFs::ReadDir
            | AccessFs::WriteFile
            | AccessFs::Truncate
            | AccessFs::MakeReg
            | AccessFs::RemoveFile,
    );
    Ok(Profile {
        process: Process::Keys,
        dumpable: false,
        namespaces: true,
        capabilities: Capabilities::None,
        landlock,
        seccomp: adapter_table(arch),
    })
}
