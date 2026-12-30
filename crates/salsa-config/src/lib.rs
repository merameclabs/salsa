//! What Salsa's processes read from the `--config` file ([`config`]), and the plain types and rules
//! its tables are checked into: the outage model ([`outage`]), a target's resyncs ([`resync`]), the
//! addresses the dialer may reach ([`dial`]) and where the store is ([`store`]). It opens no
//! socket and holds no state: the edge, the dialer and the CLI are built on it.

pub mod config;
pub mod dial;
pub mod outage;
pub mod resync;
pub mod store;
