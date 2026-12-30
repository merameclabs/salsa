//! What a node keeps of its work, and where it sends it: the store's connections ([`db`]) and the
//! key what it holds there is sealed with ([`state`]), the keys process's client ([`keys`]), the
//! audit log ([`audit`]) and the events and flight records beside it ([`events`], [`flight`]), what
//! may cross a clipboard ([`clipboard`], [`dlp`]), the recordings' spool ([`spool`]) and anchors
//! ([`anchor`]), and what leaves the node: to witnesses ([`witness`]), a SIEM ([`siem`]), a principal's
//! own program ([`webhooks`]) and a bucket ([`storage`], [`s3`]). The certificate the node serves is here too ([`tls`], [`acme`]). It
//! knows no request and no session: `salsa-edge` does.

pub mod acme;
pub mod anchor;
pub mod audit;
pub mod clipboard;
pub mod db;
pub mod dlp;
pub mod events;
pub mod flight;
pub mod kept;
pub mod keys;
pub mod s3;
pub mod siem;
pub mod spool;
pub mod state;
pub mod storage;
#[cfg(test)]
mod storage_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod testlog;
pub mod tls;
pub mod webhooks;
pub mod witness;
