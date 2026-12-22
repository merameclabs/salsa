//! The adapter's sandbox. The
//! adapter applies it to itself, on its main thread while it is still the only thread: after the
//! IPC hello and its first message, before it makes the session key, starts a thread, or dials.
//! Landlock and seccomp cover the calling thread and the threads it starts later, and
//! `unshare(CLONE_NEWUSER)` fails in a multithreaded process.
//!
//! [`salsa_sandbox::Profile::apply`] takes its steps: no core dumps; no new privileges; new user
//! and network namespaces where unprivileged ones are available; not dumpable; no capabilities;
//! Landlock with no file at all (every filesystem right handled, and no rule: the
//! adapter reads none), no TCP, and no signals or abstract UNIX sockets outside its own domain;
//! then the seccomp tripwires ([`salsa_sandbox::seccomp::adapter_table`]), last.

use salsa_sandbox::{Process, Profile};

/// The adapter's profile: [`salsa_sandbox::contained`]'s. It has no inputs.
pub fn profile() -> Result<Profile, String> {
    salsa_sandbox::contained(Process::Adapter)
}
