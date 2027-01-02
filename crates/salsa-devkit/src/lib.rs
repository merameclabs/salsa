//! The part of Salsa's developer tools that doesn't need the edge's code: an SWP client, a
//! service principal's client of the agent API, probes, and the test servers (an SSH server with
//! its own accounts, a KDC proxy, VNC and RDP test hosts, an S3 bucket). Never shipped.
//!
//! salsa-dev re-exports each module under its old path (`salsa_dev::client`). The crates whose
//! tests use them take them from here, because salsa-dev depends on salsa-edge: a dev-dependency
//! on it made every edit in the edge recompile salsa-dev before the edge's own tests could start,
//! and linked a second copy of the edge into them.

pub mod agent;
pub mod authsshd;
pub mod cert;
pub mod client;
pub mod fleet;
pub mod gfx;
pub mod kdc;
pub mod probe;
pub mod rdp;
pub mod rdp_broker;
pub mod s3;
pub mod term;
pub mod testenv;
pub mod ticket;
pub mod vnc;
pub mod xrdp;

/// Writes `line` and a newline in one write, so a check that reads the file as it grows never
/// sees half a line.
pub fn write_line(
    w: &mut impl std::io::Write,
    line: impl std::fmt::Display,
) -> std::io::Result<()> {
    w.write_all(format!("{line}\n").as_bytes())
}
