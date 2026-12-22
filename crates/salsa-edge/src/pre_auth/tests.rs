//! The caps' arithmetic, on their own: what a connection gets, and what is counted.

use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn pre_auth(per_address: u32, quic_retry_above: u32) -> Arc<PreAuth> {
    PreAuth::new(config::PreAuth {
        per_address,
        quic_retry_above,
        ..config::PreAuth::default()
    })
}

/// An address has `per_address` slots, over TCP and QUIC together; each slot given back makes
/// room again, and every refusal is counted by transport.
#[test]
fn an_address_has_its_share_and_no_more() {
    let p = pre_auth(3, 1000);
    let a = ip("192.0.2.1");
    let held: Vec<Slot> = (0..3)
        .map(|_| p.admit(Transport::Tcp, a).unwrap())
        .collect();
    assert!(p.admit(Transport::Tcp, a).is_none());
    assert!(matches!(p.admit_quic(a, true), QuicAdmit::Refuse));
    // Another address isn't touched.
    let other = p.admit(Transport::Tcp, ip("192.0.2.2")).unwrap();
    assert_eq!(p.open_from(a), 3);
    assert_eq!(p.refused(), [[1, 0], [1, 0]]);
    drop(held);
    assert_eq!(p.open_from(a), 0);
    let again = p.admit(Transport::Tcp, a).unwrap();
    assert_eq!(p.open_from(a), 1);
    // A missed deadline is counted, and gives its slot back.
    again.expired();
    other.expired();
    assert_eq!(p.open_from(a), 0);
    assert_eq!(p.refused(), [[1, 2], [1, 0]]);
    // No address keeps an entry once its slots are back.
    assert!(p.open.lock().unwrap().is_empty());
}

/// An IPv6 address is counted by its /64; an IPv4-mapped one as the IPv4 address it is.
#[test]
fn ipv6_counts_by_its_64_and_mapped_ipv4_as_ipv4() {
    let p = pre_auth(2, 1000);
    let _a = p.admit(Transport::Tcp, ip("2001:db8:1:2::1")).unwrap();
    let _b = p.admit(Transport::Tcp, ip("2001:db8:1:2:ffff::9")).unwrap();
    assert!(p.admit(Transport::Tcp, ip("2001:db8:1:2::7")).is_none());
    // The next /64 is another address.
    let _c = p.admit(Transport::Tcp, ip("2001:db8:1:3::1")).unwrap();
    let _d = p.admit(Transport::Tcp, ip("198.51.100.7")).unwrap();
    let _e = p.admit(Transport::Tcp, ip("::ffff:198.51.100.7")).unwrap();
    assert!(p.admit(Transport::Tcp, ip("198.51.100.7")).is_none());
    assert_eq!(p.open_from(ip("198.51.100.7")), 2);
}

/// `uncapped` addresses (the loopback ones by default) are never refused, and hold nothing.
#[test]
fn uncapped_addresses_are_never_refused() {
    let p = pre_auth(1, 1000);
    let held: Vec<Slot> = ["127.0.0.1", "::1", "::ffff:127.0.0.1"]
        .iter()
        .flat_map(|a| (0..5).map(|_| p.admit(Transport::Tcp, ip(a)).unwrap()))
        .collect();
    assert_eq!(held.len(), 15);
    assert!(p.open.lock().unwrap().is_empty());
    // Only the listed ones: 127.0.0.2 is an address like any other.
    let _one = p.admit(Transport::Tcp, ip("127.0.0.2")).unwrap();
    assert!(p.admit(Transport::Tcp, ip("127.0.0.2")).is_none());
    // An operator's list replaces the default.
    let p = PreAuth::new(config::PreAuth {
        per_address: 1,
        uncapped: vec![ip("10.0.0.5")],
        ..config::PreAuth::default()
    });
    let _a = p.admit(Transport::Tcp, ip("10.0.0.5")).unwrap();
    let _b = p.admit(Transport::Tcp, ip("10.0.0.5")).unwrap();
    let _c = p.admit(Transport::Tcp, ip("127.0.0.1")).unwrap();
    assert!(p.admit(Transport::Tcp, ip("127.0.0.1")).is_none());
}

/// QUIC: past `quic_retry_above` unproven connections, every client whose address isn't
/// validated is sent a Retry; at its address's cap, one whose address is validated is refused,
/// and one whose isn't is sent a Retry (its source may be forged). Each is counted.
#[test]
fn quic_retries_unvalidated_clients_when_busy_and_refuses_validated_ones_at_the_cap() {
    let p = pre_auth(2, 3);
    let (a, b) = (ip("203.0.113.1"), ip("203.0.113.2"));
    let QuicAdmit::Slot(a1) = p.admit_quic(a, false) else {
        panic!("a slot")
    };
    let QuicAdmit::Slot(_a2) = p.admit_quic(a, true) else {
        panic!("a slot")
    };
    // At a's cap: a Retry for an unvalidated Initial, a refusal for a validated one.
    assert!(matches!(p.admit_quic(a, false), QuicAdmit::Retry));
    assert!(matches!(p.admit_quic(a, true), QuicAdmit::Refuse));
    let QuicAdmit::Slot(_b1) = p.admit_quic(b, false) else {
        panic!("a slot")
    };
    // Three unproven: b, though under its cap, must prove its address first.
    assert!(matches!(p.admit_quic(b, false), QuicAdmit::Retry));
    let QuicAdmit::Slot(_b2) = p.admit_quic(b, true) else {
        panic!("a validated address is served")
    };
    assert_eq!(p.quic.load(Ordering::Relaxed), 4);
    drop(a1);
    assert_eq!(p.quic.load(Ordering::Relaxed), 3);
    assert_eq!(p.retried(), 2);
    assert_eq!(p.refused(), [[0, 0], [1, 0]]);
    // TCP slots aren't QUIC's half-open ones.
    let _t = p.admit(Transport::Tcp, ip("203.0.113.3")).unwrap();
    assert_eq!(p.quic.load(Ordering::Relaxed), 3);
    // With 0, every unvalidated client proves its address.
    let p = pre_auth(2, 0);
    assert!(matches!(p.admit_quic(a, false), QuicAdmit::Retry));
    assert!(matches!(p.admit_quic(a, true), QuicAdmit::Slot(_)));
}

/// The warning: at the first refusal, then what came since, at most every [`LOG_EVERY`], and
/// nothing while nothing is refused.
#[test]
fn refusals_are_said_at_once_then_every_ten_seconds() {
    let (logs, _guard) = crate::testlog::Logs::capture();
    let p = pre_auth(1, 1000);
    let (a, b) = (ip("192.0.2.1"), ip("192.0.2.2"));
    let _a = p.admit(Transport::Tcp, a).unwrap();
    assert!(p.admit(Transport::Tcp, a).is_none());
    let lines = logs.lines("pre-auth refusals");
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("tcp_per_address=1 "), "{}", lines[0]);
    assert!(lines[0].contains("last=192.0.2.1"), "{}", lines[0]);
    // Within the 10 s: counted, said later.
    let _b = p.admit(Transport::Tcp, b).unwrap();
    for _ in 0..3 {
        assert!(p.admit(Transport::Tcp, b).is_none());
    }
    assert!(matches!(p.admit_quic(b, false), QuicAdmit::Retry));
    p.warn_if_due();
    assert_eq!(logs.count("pre-auth refusals"), 1);
    // 10 s on, what came since.
    let ago = Instant::now() - LOG_EVERY;
    p.logged.lock().unwrap().at = Some(ago);
    p.warn_if_due();
    let lines = logs.lines("pre-auth refusals");
    assert_eq!(lines.len(), 2);
    assert!(lines[1].contains("tcp_per_address=3 "), "{}", lines[1]);
    assert!(lines[1].contains("quic_retried=1 "), "{}", lines[1]);
    assert!(lines[1].contains("last=192.0.2.2"), "{}", lines[1]);
    // Nothing new: nothing said.
    p.logged.lock().unwrap().at = Some(ago);
    p.warn_if_due();
    assert_eq!(logs.count("pre-auth refusals"), 2);
}
