//! One session as the edge runs it, below its hub: the adapter's process, asked of the supervisor
//! ([`supervisor`]), its certificates ([`certs`]), its messages ([`session`]), the display
//! processes beside a desktop's ([`display`]) and its recording ([`recording`]); and the plain
//! state a desktop's hub decides by, which holds no I/O ([`primary`], [`degraded`], [`epochs`],
//! [`budget`], [`hub_floor`], [`hub_alive`], [`pack`], [`audio`], [`dgram`]). It knows no request and no person: `salsa-edge`
//! does.

pub mod audio;
pub mod budget;
pub mod certs;
pub mod degraded;
pub mod dgram;
pub mod display;
pub mod epochs;
pub mod hub_alive;
pub mod hub_floor;
pub mod pack;
pub mod primary;
pub mod recording;
pub mod session;
pub mod supervisor;
