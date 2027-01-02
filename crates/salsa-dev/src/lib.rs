//! Developer tools for Salsa: an SWP client, a service principal's client of the agent API,
//! probes, benches and test environments.
//! Never shipped.
//!
//! The clients, probes and test servers that don't need the edge's code are salsa-devkit's,
//! re-exported here under their old paths. The edge's, the keys process's and the adapter's tests
//! take them from salsa-devkit, which doesn't depend on salsa-edge: an edit in the edge then
//! rebuilds neither this crate nor those tests' copy of it before they compile.

pub use salsa_devkit::{
    agent, authsshd, cert, client, fleet, gfx, kdc, probe, rdp, rdp_broker, s3, term, testenv,
    ticket, vnc, write_line, xrdp,
};

pub mod bench;
pub mod delay;
pub mod desktop;
pub mod drawing;
pub mod flood;
pub mod fuzz;
pub mod idp;
pub mod mcp;
pub mod node;
pub mod picture;
pub mod proxmox;
pub mod query_probe;
pub mod rec;
pub mod s3env;
pub mod sandbox;
pub mod script;
pub mod seed;
pub mod sound;
pub mod ticket_cmd;
pub mod tone;
pub mod watch;
pub mod wsproxy;
