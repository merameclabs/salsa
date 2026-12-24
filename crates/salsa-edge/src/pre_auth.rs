//! What a connection may hold before it has proved anything (`design/reliability-and-scale.md`
//! §1, pre-auth hardening): caps on the connections of one address that haven't authenticated
//! yet, QUIC's Retry when many handshakes are under way, and the counts of what was refused.
//!
//! - **Unproven:** a TCP connection from its accept until its first request begins (its TLS
//!   handshake within [`TLS_HANDSHAKE`], then its first request within [`FIRST_REQUEST`]); a QUIC
//!   connection from its first Initial until its session request is answered (within
//!   [`QUIC_REQUEST`]); and an SWP connection, over either, from its upgrade until `Welcome`
//!   (the first-frame deadline, 5 s). Each holds a [`Slot`] of its address meanwhile.
//! - **One address** is an IPv4 address, or an IPv6 address's /64, which one host is usually
//!   given whole. `[pre_auth] per_address` slots at once (64 by default); past them a TCP
//!   connection is closed at its accept, a WebSocket upgrade answered 429, and a QUIC Initial
//!   from an address QUIC has validated refused (`CONNECTION_REFUSED`). One QUIC hasn't validated
//!   is sent a Retry instead: its source may be forged, and refusing it would shut out the
//!   address it names. `[pre_auth] uncapped` lists addresses no cap applies to: by default the
//!   host's own loopback addresses, from which a proxy on the host and local tools
//!   connect.
//! - **QUIC Retry:** with `[pre_auth] quic_retry_above` QUIC connections unproven (256 by
//!   default), a new client must prove its address first: one round trip, and nothing kept for a
//!   forged source.
//! - **Counted:** each refusal, by transport (`tcp`, `quic`) and reason (`per_address`, or
//!   `deadline`: a deadline above passed), and each Retry, since the edge started:
//!   `salsa.pre_auth.refused` and `salsa.pre_auth.retried` in the telemetry
//!   ([`crate::telemetry`]), and a `pre-auth refusals` warning at the first, then every
//!   [`LOG_EVERY`] while they go on ([`report`]), with the counts since the last and the address
//!   refused last.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config;

/// How long a TCP connection's TLS handshake may take.
pub(crate) const TLS_HANDSHAKE: Duration = Duration::from_secs(5);
/// How long a TCP connection may take to begin its first request once its handshake is done (or
/// once accepted, without TLS).
pub(crate) const FIRST_REQUEST: Duration = Duration::from_secs(5);
/// How long a QUIC connection's handshake and its session request may take together.
pub(crate) const QUIC_REQUEST: Duration = Duration::from_secs(5);
/// How often the `pre-auth refusals` warning is logged at most.
const LOG_EVERY: Duration = Duration::from_secs(10);

/// The transport a connection came on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transport {
    Tcp = 0,
    Quic = 1,
}

impl Transport {
    pub(crate) const ALL: [Self; 2] = [Self::Tcp, Self::Quic];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Quic => "quic",
        }
    }
}

/// Why a connection was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// Its address had `per_address` connections unproven.
    PerAddress = 0,
    /// It didn't finish its handshake, or begin its first request, in time.
    Deadline = 1,
}

impl Reason {
    pub(crate) const ALL: [Self; 2] = [Self::PerAddress, Self::Deadline];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::PerAddress => "per_address",
            Self::Deadline => "deadline",
        }
    }
}

/// What a new QUIC connection gets ([`PreAuth::admit_quic`]).
#[derive(Debug)]
pub(crate) enum QuicAdmit {
    /// Served, holding its slot.
    Slot(Slot),
    /// Asked to prove its address first.
    Retry,
    /// Refused: its validated address is at its cap.
    Refuse,
}

/// One address, as the caps count it: an IPv4 address, or an IPv6 address's /64.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    V4(u32),
    V6(u64),
}

impl Key {
    fn of(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            IpAddr::V4(v4) => Self::V4(v4.to_bits()),
            IpAddr::V6(v6) => Self::V6((v6.to_bits() >> 64) as u64),
        }
    }
}

/// What the telemetry exports.
#[derive(Debug, Default)]
struct Counts {
    /// By transport, then reason.
    refused: [[AtomicU64; 2]; 2],
    retried: AtomicU64,
}

/// When the last warning went out, the counts it had ([`PreAuth::refused`]'s, then the
/// Retries), and the address refused last since.
#[derive(Debug, Default)]
struct Logged {
    at: Option<Instant>,
    counts: ([[u64; 2]; 2], u64),
    last: Option<IpAddr>,
}

/// The node's unproven connections, by address, and its refusals.
#[derive(Debug)]
pub(crate) struct PreAuth {
    config: config::PreAuth,
    /// Unproven connections by address; an address with none has no entry.
    open: Mutex<HashMap<Key, u32>>,
    /// Unproven QUIC connections, every address's.
    quic: AtomicU64,
    counts: Counts,
    logged: Mutex<Logged>,
}

/// An unproven connection's place in its address's cap, given back when it is dropped. An
/// uncapped address's holds none.
#[derive(Debug)]
pub(crate) struct Slot {
    pre_auth: Arc<PreAuth>,
    key: Option<Key>,
    transport: Transport,
    ip: IpAddr,
}

impl Slot {
    /// The address its connection came from.
    pub(crate) fn ip(&self) -> IpAddr {
        self.ip
    }

    /// Its connection missed a deadline, and is closed: counted, and its slot given back.
    pub(crate) fn expired(self) {
        self.pre_auth
            .count(self.transport, Reason::Deadline, self.ip);
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if self.transport == Transport::Quic {
            self.pre_auth.quic.fetch_sub(1, Ordering::Relaxed);
        }
        let Some(key) = self.key else { return };
        let mut open = self.pre_auth.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = open.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                open.remove(&key);
            }
        }
    }
}

impl PreAuth {
    pub(crate) fn new(config: config::PreAuth) -> Arc<Self> {
        Arc::new(Self {
            config,
            open: Mutex::default(),
            quic: AtomicU64::new(0),
            counts: Counts::default(),
            logged: Mutex::default(),
        })
    }

    /// A slot for an unproven connection on `transport` from `ip`, unless its address has
    /// `per_address` already: then the refusal is counted, and `None`.
    pub(crate) fn admit(self: &Arc<Self>, transport: Transport, ip: IpAddr) -> Option<Slot> {
        let slot = self.take(transport, ip);
        if slot.is_none() {
            self.count(transport, Reason::PerAddress, ip);
        }
        slot
    }

    /// What a new QUIC connection from `ip` gets, `validated` when its Initial carried a token
    /// that proves its address: a Retry when it isn't and either its address is at its cap or
    /// `quic_retry_above` connections are unproven; a refusal when it is and its address is at
    /// its cap; else its slot.
    pub(crate) fn admit_quic(self: &Arc<Self>, ip: IpAddr, validated: bool) -> QuicAdmit {
        let busy = self.quic.load(Ordering::Relaxed) >= u64::from(self.config.quic_retry_above);
        if busy && !validated {
            self.counts.retried.fetch_add(1, Ordering::Relaxed);
            self.log(ip);
            return QuicAdmit::Retry;
        }
        match self.take(Transport::Quic, ip) {
            Some(slot) => QuicAdmit::Slot(slot),
            None if validated => {
                self.count(Transport::Quic, Reason::PerAddress, ip);
                QuicAdmit::Refuse
            }
            None => {
                self.counts.retried.fetch_add(1, Ordering::Relaxed);
                self.log(ip);
                QuicAdmit::Retry
            }
        }
    }

    /// A slot from `ip`, if its address has room (or isn't capped).
    fn take(self: &Arc<Self>, transport: Transport, ip: IpAddr) -> Option<Slot> {
        let ip = ip.to_canonical();
        let key = (!self.config.uncapped.contains(&ip)).then(|| Key::of(ip));
        if let Some(key) = key {
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            let n = open.entry(key).or_insert(0);
            if *n >= self.config.per_address {
                return None;
            }
            *n += 1;
        }
        if transport == Transport::Quic {
            self.quic.fetch_add(1, Ordering::Relaxed);
        }
        Some(Slot {
            pre_auth: self.clone(),
            key,
            transport,
            ip,
        })
    }

    fn count(&self, transport: Transport, reason: Reason, ip: IpAddr) {
        self.counts.refused[transport as usize][reason as usize].fetch_add(1, Ordering::Relaxed);
        self.log(ip);
    }

    /// Refusals since the edge started, by transport and reason.
    pub(crate) fn refused(&self) -> [[u64; 2]; 2] {
        let r = &self.counts.refused;
        let load = |a: &AtomicU64| a.load(Ordering::Relaxed);
        [
            [load(&r[0][0]), load(&r[0][1])],
            [load(&r[1][0]), load(&r[1][1])],
        ]
    }

    /// Retries sent since the edge started.
    pub(crate) fn retried(&self) -> u64 {
        self.counts.retried.load(Ordering::Relaxed)
    }

    /// Unproven connections from `ip`'s address now.
    #[cfg(test)]
    pub(crate) fn open_from(&self, ip: IpAddr) -> u32 {
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.get(&Key::of(ip)).copied().unwrap_or(0)
    }

    /// A refusal or a Retry for `ip`: the `pre-auth refusals` warning now, unless one went out
    /// within [`LOG_EVERY`] ([`report`] then says it).
    fn log(&self, ip: IpAddr) {
        let mut logged = self.logged.lock().unwrap_or_else(|e| e.into_inner());
        logged.last = Some(ip);
        if logged.at.is_none_or(|at| at.elapsed() >= LOG_EVERY) {
            self.warn(&mut logged);
        }
    }

    /// The `pre-auth refusals` warning, if the last went out [`LOG_EVERY`] ago and anything was
    /// refused or retried since.
    fn warn_if_due(&self) {
        let mut logged = self.logged.lock().unwrap_or_else(|e| e.into_inner());
        if logged.at.is_some_and(|at| at.elapsed() >= LOG_EVERY) {
            self.warn(&mut logged);
        }
    }

    /// The `pre-auth refusals` warning, if anything was refused or retried since the last: the
    /// counts since, and the address refused last.
    fn warn(&self, logged: &mut Logged) {
        let counts = (self.refused(), self.retried());
        if counts == logged.counts {
            return;
        }
        let since = |t: Transport, r: Reason| {
            counts.0[t as usize][r as usize] - logged.counts.0[t as usize][r as usize]
        };
        tracing::warn!(
            tcp_per_address = since(Transport::Tcp, Reason::PerAddress),
            tcp_deadline = since(Transport::Tcp, Reason::Deadline),
            quic_per_address = since(Transport::Quic, Reason::PerAddress),
            quic_deadline = since(Transport::Quic, Reason::Deadline),
            quic_retried = counts.1 - logged.counts.1,
            last = %logged.last.map_or_else(String::new, |ip| ip.to_string()),
            "pre-auth refusals"
        );
        logged.at = Some(Instant::now());
        logged.counts = counts;
    }
}

/// Says every [`LOG_EVERY`] what was refused since the last `pre-auth refusals` warning, if
/// anything was, until `stop`: a flood's refusals after its first are said within that.
pub(crate) async fn report(pre_auth: Arc<PreAuth>, stop: tokio_util::sync::CancellationToken) {
    let mut every = tokio::time::interval(LOG_EVERY);
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = every.tick() => {}
        }
        pre_auth.warn_if_due();
    }
}

#[cfg(test)]
mod tests;
