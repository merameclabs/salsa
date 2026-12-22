//! `salsa encode`'s sandbox: the adapter's profile in every setting
//! ([`salsa_sandbox::contained`]), only its `process` differs. It is applied on the main thread
//! while that is the only thread: after the two `IpcHello`s, before any other message is read.

use salsa_sandbox::{Process, Profile};

/// `salsa encode`'s profile. It has no inputs.
pub fn profile() -> Result<Profile, String> {
    salsa_sandbox::contained(Process::Encode)
}
