//! Which addresses the dialer connects to: the destination policy ([`policy`]) and `[sandboxes]`'
//! allow-list ([`allow`]), which the edge checks a registered target against too.

pub mod allow;
pub mod policy;
