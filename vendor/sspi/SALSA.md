# sspi 0.23.0, with one backported fix

This is sspi 0.23.0 from crates.io (MIT OR Apache-2.0, Devolutions), vendored and
used through `[patch.crates-io]` in the workspace's `Cargo.toml`. Its only change is the client
half of sspi 0.23.1's fix for Devolutions/sspi-rs#772:

- `src/kerberos/utils.rs`: `validate_mic_token` takes `enforce_seq_number`.
- `src/kerberos/mod.rs`: `verify_mic_token` doesn't enforce the sequence number on a client: a
  Windows acceptor (Windows Server 2025's AD) signs its SPNEGO `mechListMIC` with
  sequence number 0 when the client didn't ask for sequence detection, as CredSSP's client
  doesn't. The MIC's checksum is still checked, and an acceptor still checks the initiator's
  sequence number.
- `src/pku2u/mod.rs`: PKU2U enforces it, as before.

Every other file under `src/` is as published. The published crate's files that no build reads
are left out: `Cargo.lock`, `Cargo.toml.orig`, `.cargo_vcs_info.json`, `CHANGELOG.md`, `tools/`
and its repository's settings (`.github/`, `.gitignore`, `cliff.toml`, `clippy.toml`,
`release-plz.toml`, `rustfmt.toml`, `rust-toolchain.toml`, `Info.plist`).

Without it, every Kerberos login to a Windows host failed after its tickets: "invalid MIC token
sequence number: expected N but got 0". sspi 0.23.1 has the fix, but changes `KerberosConfig` and
more, which IronRDP 0.12's connector doesn't compile against. Drop this directory, and the patch
entry, once Salsa moves to an IronRDP on sspi 0.23.1 or later.
