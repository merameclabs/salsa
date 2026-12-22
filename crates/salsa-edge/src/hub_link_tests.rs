//! The link's hub tests: the link a person's rdp session's autodetect answers from. The hubs are
//! real; their adapter and display processes are played ([`super::testing`]).

use std::time::Duration;

use salsa_ipc::ToAdapter;
use salsa_proto::control::Egress;

use super::link::{AdapterLink, MIN_KBPS, TOP_RUNG_SHARE, link};
use super::passthrough_tests::{dev_state, display, frame, start, video_stats};
use super::primary_tests::{received, take, visibility};
use super::testing::{Conn, PlayedHub, rdp_desktop, settle};
use super::*;

fn l(rtt_ms: u32, kbps: u32) -> AdapterLink {
    AdapterLink { rtt_ms, kbps }
}

/// The rule: a visible primary's smoothed RTT and capacity (kbit/s, at least the floor), else
/// the target leg's RTT and twice the native rung's rate, or no bound.
#[test]
fn the_link_is_the_primary_s_or_the_top_rung_s() {
    let ms = Duration::from_millis;
    // 250 kB/s is 2,000 kbit/s.
    assert_eq!(
        link(Some((Some(ms(80)), Some(250_000.0))), None),
        l(80, 2_000)
    );
    // The native rung's rate doesn't count while a primary paces.
    assert_eq!(
        link(Some((Some(ms(80)), Some(250_000.0))), Some(500_000)),
        l(80, 2_000)
    );
    // A trickle is floored; no sample yet is the target leg's.
    assert_eq!(
        link(Some((Some(ms(30)), Some(100.0))), None),
        l(30, MIN_KBPS)
    );
    assert_eq!(link(Some((None, None)), None), l(0, 0));
    // No primary: the target leg's RTT, the rung's rate times the share.
    assert_eq!(link(None, Some(1_500_000)), l(0, 1_500 * TOP_RUNG_SHARE));
    assert_eq!(link(None, None), l(0, 0));
}

/// The adapter hears of a change of 5 ms or 10%, and always of a bound coming or going.
#[test]
fn a_small_change_isn_t_told() {
    assert!(!l(80, 2_000).differs(l(80, 2_000)));
    assert!(!l(84, 2_000).differs(l(80, 2_000)));
    assert!(l(85, 2_000).differs(l(80, 2_000)));
    assert!(l(75, 2_000).differs(l(80, 2_000)));
    assert!(!l(80, 2_199).differs(l(80, 2_000)));
    assert!(l(80, 2_200).differs(l(80, 2_000)));
    assert!(l(80, 1_800).differs(l(80, 2_000)));
    assert!(l(80, 0).differs(l(80, 2_000)));
    assert!(l(80, 150).differs(l(80, 0)));
}

/// The `Link`s the hub sent the adapter since the last call.
fn links(played: &mut PlayedHub) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    while let Ok(m) = played.adapter.try_recv() {
        if let ToAdapter::Link { rtt_ms, kbps } = m {
            out.push((rtt_ms, kbps));
        }
    }
    out
}

/// A person's passthrough primary's link reaches the adapter once its frames come back: RTT
/// answers wait its round trip, and bandwidth answers report its link. Hidden, the target leg's
/// RTT is answered again.
#[tokio::test(start_paused = true)]
async fn a_visible_primary_s_link_reaches_the_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path()).await;
    let (mut conn, link) = Conn::new();
    let (mut played, controller, _frame) =
        rdp_desktop(state.audit.clone(), false, Egress::Passthrough, link).await;
    let hub = played.hub.clone();
    display(&played, &start()).await;
    take(&mut conn);
    settle(&hub).await;
    assert_eq!(links(&mut played), [], "no sample: nothing to tell");
    // Frames 2 to 6, 100 ms apart, each back 80 ms after the transport took it.
    for n in 2..=6 {
        display(&played, &frame(n)).await;
        take(&mut conn);
        settle(&hub).await;
        tokio::time::advance(Duration::from_millis(80)).await;
        received(&hub, &controller, 1, n).await;
        tokio::time::advance(Duration::from_millis(20)).await;
        settle(&hub).await;
    }
    let told = links(&mut played);
    let &(rtt, kbps) = told.last().expect("the adapter was told the link");
    assert_eq!(rtt, 80, "{told:?}");
    assert!(kbps >= MIN_KBPS, "{told:?}");
    // The same link again is told nothing.
    display(&played, &frame(7)).await;
    take(&mut conn);
    settle(&hub).await;
    tokio::time::advance(Duration::from_millis(80)).await;
    received(&hub, &controller, 1, 7).await;
    assert_eq!(links(&mut played), [], "nothing changed enough");
    let video = video_stats(&mut played).await;
    assert_eq!(video["link"]["rtt_ms"], 80);
    assert!(video["primary"]["srtt_ms"].is_number());
    assert!(video["primary"]["capacity_kbps"].is_number());
    // Hidden: the target leg's RTT.
    visibility(&hub, &controller, 1, Visibility::Hidden).await;
    let told = links(&mut played);
    assert_eq!(told.last().map(|t| t.0), Some(0), "{told:?}");
}
