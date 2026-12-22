//! Autodetect's tests: the person's link in the answers, and what passes to IronRDP.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use ironrdp_core::{decode, encode_vec};
use ironrdp_pdu::Action;
use ironrdp_pdu::mcs::{self, McsMessage};
use ironrdp_pdu::rdp::autodetect::{
    AutoDetectReqPdu, AutoDetectRequest, AutoDetectResponse, AutoDetectRspPdu,
    BW_RESULTS_CONTINUOUS,
};
use ironrdp_pdu::x224::X224;

use super::*;

const MESSAGE: u16 = 1008;
const IO: u16 = 1003;
const USER: u16 = 1007;

/// A server PDU on `channel` carrying `user_data`.
fn indication(channel: u16, user_data: Vec<u8>) -> Vec<u8> {
    encode_vec(&X224(McsMessage::SendDataIndication(
        mcs::SendDataIndication {
            initiator_id: 1002,
            channel_id: channel,
            user_data: Cow::Owned(user_data),
        },
    )))
    .unwrap()
}

/// The server's autodetect request on the message channel.
fn request(request: AutoDetectRequest) -> Vec<u8> {
    indication(
        MESSAGE,
        encode_vec(&AutoDetectReqPdu::new(request)).unwrap(),
    )
}

/// The response in a client PDU, on the message channel from the user's channel.
fn response(frame: &[u8]) -> AutoDetectResponse {
    let X224(message) = decode::<X224<McsMessage<'_>>>(frame).unwrap();
    let McsMessage::SendDataRequest(data) = message else {
        panic!("not a send data request: {message:?}");
    };
    assert_eq!((data.initiator_id, data.channel_id), (USER, MESSAGE));
    decode::<AutoDetectRspPdu>(&data.user_data)
        .unwrap()
        .response
}

fn answered(i: Intercepted) -> Option<Vec<u8>> {
    match i {
        Intercepted::Answered(a) => a,
        Intercepted::Pass => panic!("passed to IronRDP"),
    }
}

fn link(rtt_ms: u64, kbps: u32) -> Link {
    Link {
        rtt: Duration::from_millis(rtt_ms),
        kbps,
    }
}

#[test]
fn an_rtt_request_with_no_link_is_answered_at_once() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    let now = Instant::now();
    let out = answered(a.frame(
        Action::X224,
        &request(AutoDetectRequest::rtt_continuous(7)),
        now,
    ))
    .expect("answered now");
    assert_eq!(
        response(&out),
        AutoDetectResponse::RttResponse { sequence_number: 7 }
    );
    assert_eq!(a.due(), None);
}

#[test]
fn an_rtt_answer_waits_the_link_s_rtt_in_order() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    a.set_link(link(80, 0));
    let t0 = Instant::now();
    let r1 = request(AutoDetectRequest::rtt_continuous(1));
    let r2 = request(AutoDetectRequest::rtt_continuous(2));
    assert_eq!(answered(a.frame(Action::X224, &r1, t0)), None);
    // The link got faster: the second answer still goes after the first.
    a.set_link(link(20, 0));
    assert_eq!(
        answered(a.frame(Action::X224, &r2, t0 + Duration::from_millis(10))),
        None
    );
    assert_eq!(a.due(), Some(t0 + Duration::from_millis(80)));
    assert!(a.take_due(t0 + Duration::from_millis(79)).is_empty());
    let due = a.take_due(t0 + Duration::from_millis(80));
    let numbers: Vec<_> = due.iter().map(|f| response(f)).collect();
    assert_eq!(
        numbers,
        [
            AutoDetectResponse::RttResponse { sequence_number: 1 },
            AutoDetectResponse::RttResponse { sequence_number: 2 },
        ]
    );
    assert_eq!(a.due(), None);
    let report = a.report();
    let report = report.lock().unwrap();
    assert_eq!((report.rtt_answers, report.rtt_delayed), (2, 2));
}

/// The bandwidth answer reports the target leg's bytes over the time they take at the link's
/// rate: 125,000 bytes at 1,000 kbit/s take a second, though the target leg carried them in 5
/// ms.
#[test]
fn a_bandwidth_answer_reports_the_link_s_rate() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    a.set_link(link(0, 1_000));
    let t0 = Instant::now();
    assert_eq!(
        answered(a.frame(
            Action::X224,
            &request(AutoDetectRequest::bw_start_continuous(3)),
            t0
        )),
        None
    );
    // Graphics: 125,000 bytes in all, on the io channel and as fast-path.
    let data = indication(IO, vec![0; 60_000]);
    let fast = vec![0; 125_000 - 2 * data.len()];
    assert_eq!(a.frame(Action::X224, &data, t0), Intercepted::Pass);
    assert_eq!(a.frame(Action::X224, &data, t0), Intercepted::Pass);
    assert_eq!(a.frame(Action::FastPath, &fast, t0), Intercepted::Pass);
    let stop = request(AutoDetectRequest::bw_stop_continuous(4));
    let t1 = t0 + Duration::from_millis(5);
    let out = answered(a.frame(Action::X224, &stop, t1)).expect("answered now");
    let stop_len = u32::try_from(stop.len()).unwrap();
    let bytes = 125_000 + stop_len;
    assert_eq!(
        response(&out),
        AutoDetectResponse::BandwidthMeasureResults {
            sequence_number: 4,
            response_type: BW_RESULTS_CONTINUOUS,
            time_delta_ms: (bytes * 8).div_ceil(1_000),
            byte_count: bytes,
        }
    );
    let report = a.report();
    let report = report.lock().unwrap();
    assert_eq!(report.last_measured_ms, 5);
    assert_eq!(report.last_kbps, 999);
}

/// With no bound the target leg's own time stands, as IronRDP would answer.
#[test]
fn a_bandwidth_answer_with_no_bound_is_the_target_leg_s() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    let t0 = Instant::now();
    a.frame(
        Action::X224,
        &request(AutoDetectRequest::bw_start_continuous(1)),
        t0,
    );
    a.frame(Action::FastPath, &[0; 10_000], t0);
    let stop = request(AutoDetectRequest::bw_stop_continuous(2));
    let out =
        answered(a.frame(Action::X224, &stop, t0 + Duration::from_millis(40))).expect("answered");
    let AutoDetectResponse::BandwidthMeasureResults {
        time_delta_ms,
        byte_count,
        ..
    } = response(&out)
    else {
        panic!("not a bandwidth answer");
    };
    assert_eq!(time_delta_ms, 40);
    assert_eq!(byte_count, 10_000 + u32::try_from(stop.len()).unwrap());
}

/// A link faster than the target leg's time changes nothing: the answer never reports more
/// than the target leg carried.
#[test]
fn reported_time_is_the_longer_of_the_two() {
    assert_eq!(reported_ms(125_000, 5, 1_000), 1_000);
    assert_eq!(reported_ms(125_000, 2_000, 1_000), 2_000);
    assert_eq!(reported_ms(125_000, 5, 0), 5);
    assert_eq!(reported_ms(0, 0, 1_000), 1);
    assert_eq!(reported_ms(1, 0, 1_000), 1);
    assert_eq!(kbps(125_000, 1_000), 1_000);
    assert_eq!(kbps(125_000, 0), 1_000_000);
}

#[test]
fn a_stop_with_no_start_reports_nothing_measured() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    a.set_link(link(0, 1_000));
    let out = answered(a.frame(
        Action::X224,
        &request(AutoDetectRequest::bw_stop_continuous(9)),
        Instant::now(),
    ))
    .expect("answered");
    assert_eq!(
        response(&out),
        AutoDetectResponse::BandwidthMeasureResults {
            sequence_number: 9,
            response_type: BW_RESULTS_CONTINUOUS,
            time_delta_ms: 1,
            byte_count: 0,
        }
    );
}

#[test]
fn the_target_s_result_reaches_the_report() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    let out = answered(a.frame(
        Action::X224,
        &request(AutoDetectRequest::netchar_result(5, 12, 4_000, 30)),
        Instant::now(),
    ));
    assert_eq!(out, None);
    let json = a.report().lock().unwrap().json();
    assert_eq!(json["results"], 1);
    assert_eq!(json["result"]["base_rtt_ms"], 12);
    assert_eq!(json["result"]["bandwidth_kbps"], 4_000);
    assert_eq!(json["result"]["average_rtt_ms"], 30);
}

/// What isn't a continuous request on the message channel is IronRDP's: other channels' data,
/// a session with no message channel, connect-time requests.
#[test]
fn what_isn_t_continuous_autodetect_passes() {
    let now = Instant::now();
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    let rtt = request(AutoDetectRequest::rtt_continuous(1));
    assert_eq!(
        a.frame(Action::X224, &indication(IO, vec![1, 2, 3]), now),
        Intercepted::Pass
    );
    // The message channel's other PDUs (a heartbeat's header: SEC_HEARTBEAT).
    assert_eq!(
        a.frame(
            Action::X224,
            &indication(MESSAGE, vec![0x00, 0x20, 0, 0, 0, 0, 0, 0]),
            now
        ),
        Intercepted::Pass
    );
    // Connect-time requests are the connector's: not answered here (and not by IronRDP's
    // active stage either).
    assert_eq!(
        a.frame(
            Action::X224,
            &request(AutoDetectRequest::rtt_connect_time(2)),
            now
        ),
        Intercepted::Answered(None)
    );
    let mut none = Autodetect::new(None, USER);
    assert_eq!(none.frame(Action::X224, &rtt, now), Intercepted::Pass);
}

#[test]
fn a_shared_report_keeps_what_was_counted() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    a.frame(
        Action::X224,
        &request(AutoDetectRequest::rtt_continuous(1)),
        Instant::now(),
    );
    let stats = std::sync::Arc::new(crate::rdp::Stats::default());
    a.share(std::sync::Arc::clone(&stats));
    a.set_link(link(5, 2_000));
    let json = stats.autodetect.lock().unwrap().json();
    assert_eq!(json["rtt_answers"], 1);
    assert_eq!(json["link"]["rtt_ms"], 5);
    assert_eq!(json["link"]["kbps"], 2_000);
}

/// The link's rate is the display stream's (what the edge measures), and the target's bytes
/// come compressed: the answer reports the target's bytes over the time the person's link takes
/// to carry the display stream they became. 50 kB from the target became 125 kB of display
/// messages, a second at 1,000 kbit/s: the target reads 400 kbit/s of its own bytes.
#[test]
fn a_bandwidth_answer_times_the_display_stream_the_window_became() {
    use std::sync::atomic::Ordering;
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    let stats = std::sync::Arc::new(crate::rdp::Stats::default());
    stats.display_bytes.store(7_777, Ordering::Relaxed);
    a.share(std::sync::Arc::clone(&stats));
    a.set_link(link(0, 1_000));
    let t0 = Instant::now();
    a.frame(
        Action::X224,
        &request(AutoDetectRequest::bw_start_continuous(1)),
        t0,
    );
    let stop = request(AutoDetectRequest::bw_stop_continuous(2));
    a.frame(Action::FastPath, &vec![0; 50_000 - stop.len()], t0);
    stats.display_bytes.fetch_add(125_000, Ordering::Relaxed);
    let out =
        answered(a.frame(Action::X224, &stop, t0 + Duration::from_millis(3))).expect("answered");
    assert_eq!(
        response(&out),
        AutoDetectResponse::BandwidthMeasureResults {
            sequence_number: 2,
            response_type: BW_RESULTS_CONTINUOUS,
            time_delta_ms: 1_000,
            byte_count: 50_000,
        }
    );
    let json = stats.autodetect.lock().unwrap().json();
    assert_eq!(json["last_bandwidth"]["display_bytes"], 125_000);
    assert_eq!(json["last_bandwidth"]["kbps"], 400);
}

/// The edge's `Link` reaches the session as its event; the VNC adapter drops it.
#[test]
fn the_edge_s_link_is_an_rdp_session_s_event() {
    let link = salsa_ipc::ToAdapter::Link {
        rtt_ms: 120,
        kbps: 3_000,
    };
    assert!(crate::vnc::rdp_only(&link));
    match super::super::route(link) {
        Some(super::super::Event::Link(l)) => {
            assert_eq!(l, self::link(120, 3_000));
        }
        _ => panic!("not routed as the session's link"),
    }
}

/// The target fills the queue of RTT answers that wait for the link: past [`WAITING_MAX`], a
/// request is dropped unanswered rather than held, and the answers that wait still go in order.
#[test]
fn rtt_answers_that_wait_are_bounded() {
    let mut a = Autodetect::new(Some(MESSAGE), USER);
    a.set_link(link(1_000, 0));
    let t0 = Instant::now();
    for n in 0..WAITING_MAX + 10 {
        let r = request(AutoDetectRequest::rtt_continuous(n as u16));
        assert_eq!(answered(a.frame(Action::X224, &r, t0)), None);
    }
    {
        let report = a.report();
        let report = report.lock().unwrap();
        assert_eq!(report.rtt_answers, WAITING_MAX as u64);
        assert_eq!(report.rtt_dropped, 10);
    }
    let due = a.take_due(t0 + Duration::from_secs(1));
    assert_eq!(due.len(), WAITING_MAX);
    assert_eq!(
        response(due.last().unwrap()),
        AutoDetectResponse::RttResponse {
            sequence_number: (WAITING_MAX - 1) as u16
        }
    );
    // Once they have gone, a request waits again.
    let r = request(AutoDetectRequest::rtt_continuous(9_999));
    a.frame(Action::X224, &r, t0 + Duration::from_secs(1));
    assert!(a.due().is_some());
}
