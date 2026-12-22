//! The adapter's display tests: the connect-time scale, which sessions open Display Control, the
//! one-change-in-flight rule, and the monitor layout's bytes.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_displaycontrol::pdu::{
    DeviceScaleFactor, DisplayControlCapabilities, DisplayControlPdu, MonitorLayoutEntry,
};
use ironrdp_dvc::DvcProcessor as _;

use super::{Caps, DISP_ANSWER_TIMEOUT, Disp, Size};
use crate::rdp::tests::target;
use crate::rdp::{connect, gfx};

const CAPS: Caps = Caps {
    monitors: 1,
    area: 8192 * 8192,
};

fn size(width: u16, height: u16, scale: u16) -> Size {
    Size::new(width, height, scale)
}

/// `config` with scale 100, 150 and 200 gives the core data's desktop factors 100,
/// 150 and 200 and device factors 100, 140 and 180; `None` (an agent's session, the probe's)
/// gives 0 and none, as before.
#[test]
fn rdp_connects_with_the_desktop_scale_and_its_device_scale() {
    for (scale, device) in [
        (100, 100),
        (150, 140),
        (200, 180),
        (139, 100),
        (180, 180),
        (500, 180),
    ] {
        let config = connect::config(&target([7; 32]), 2560, 1600, false, None, Some(scale));
        assert_eq!(config.desktop_scale_factor, u32::from(scale), "{scale}");
        assert_eq!(config.device_scale_factor, Some(device), "{scale}");
        assert_eq!(
            (config.desktop_size.width, config.desktop_size.height),
            (2560, 1600)
        );
    }
    let config = connect::config(&target([7; 32]), 1024, 768, true, None, None);
    assert_eq!(config.desktop_scale_factor, 0);
    assert_eq!(config.device_scale_factor, None);
    assert_eq!(connect::scale_factors(None), (0, None));
}

/// A person's DRDYNVC client has the Display Control processor beside the graphics
/// relay; an agent's and `salsa rdp probe`'s have the relay alone. The dev stats' `disp` is null
/// without the channel.
#[test]
fn rdp_person_sessions_open_display_control_and_agents_and_the_probe_do_not() {
    let relay = || gfx::Relay::new(Arc::new(Mutex::new(gfx::Inbox::default())));
    let person = crate::rdp::drdynvc(relay(), crate::rdp::session_display_control(false), None);
    assert!(person.has_registered_dvc::<DisplayControlClient>());
    assert!(person.has_registered_dvc::<gfx::Relay>());
    let agent = crate::rdp::drdynvc(relay(), crate::rdp::session_display_control(true), None);
    assert!(!agent.has_registered_dvc::<DisplayControlClient>());
    assert!(agent.has_registered_dvc::<gfx::Relay>());
    let probe = crate::rdp::drdynvc(relay(), crate::rdp::watch::PROBE_DISPLAY_CONTROL, None);
    assert!(!probe.has_registered_dvc::<DisplayControlClient>());
    assert!(probe.has_registered_dvc::<gfx::Relay>());
    assert_eq!(
        super::client().channel_name(),
        "Microsoft::Windows::RDS::DisplayControl"
    );
    // The dev stats: null for an agent's session, the object for a person's.
    let stats = crate::rdp::Stats::default();
    let json: serde_json::Value = serde_json::from_str(&stats.json()).unwrap();
    assert!(json["disp"].is_null());
    *stats.disp.lock().unwrap() = Some(Disp::new(size(1280, 720, 150), size(1024, 768, 150)));
    let json: serde_json::Value = serde_json::from_str(&stats.json()).unwrap();
    assert_eq!(
        json["disp"],
        serde_json::json!({
            "ready": false, "caps": null,
            "wanted": {"width": 1280, "height": 720, "scale": 150},
            "desktop": {"width": 1024, "height": 768, "scale": 150},
            "last_sent": null, "in_flight": false, "sent": 0, "answered": 0, "timed_out": 0,
        })
    );
}

/// The resize rule: nothing before the caps; one layout in flight, and `DesktopResize`s while
/// it waits send nothing; its `ResetGraphics` sends the newest, never the ones between; a wait
/// with no answer ends after 5 s, counted timed out; nothing during a reactivation, and what
/// waited goes at its end.
#[test]
fn disp_keeps_one_change_in_flight_and_sends_the_newest_once_answered() {
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    // The host kept its own size: the page's goes as the first layout, once the caps come.
    let mut d = Disp::new(size(1280, 720, 150), size(1024, 768, 150));
    assert_eq!(d.next(false, at(0)), None, "nothing before the caps");
    assert_eq!(d.deadline(), None);
    d.caps(CAPS);
    assert!(d.ready());
    assert_eq!(d.next(false, at(10)), Some(size(1280, 720, 150)));
    assert_eq!(d.next(false, at(11)), None, "one in flight");
    assert_eq!(d.deadline(), Some(at(10) + DISP_ANSWER_TIMEOUT));
    // Three while it waits: nothing goes.
    for (i, w) in [1400, 1500, 1600].into_iter().enumerate() {
        d.want(size(w, 900, 200));
        assert_eq!(d.next(false, at(20 + i as u64)), None, "{w}");
    }
    // Its ResetGraphics: the desktop is the answer, at the scale asked; the newest goes.
    d.layout(1280, 720);
    let j = d.json();
    assert_eq!(
        j["desktop"],
        serde_json::json!({"width": 1280, "height": 720, "scale": 150})
    );
    assert_eq!(j["answered"], 1);
    assert_eq!(d.next(false, at(100)), Some(size(1600, 900, 200)));
    d.layout(1600, 900);
    assert_eq!(
        d.next(false, at(200)),
        None,
        "the desktop is what is wanted"
    );
    let j = d.json();
    assert_eq!(j["sent"], 2, "the two between were never sent");
    assert_eq!(j["answered"], 2);
    assert_eq!(j["in_flight"], false);
    assert_eq!(
        j["desktop"],
        serde_json::json!({"width": 1600, "height": 900, "scale": 200})
    );

    // A wait with no answer ends after 5 s, unanswered; then the newest may go.
    d.want(size(1800, 1000, 100));
    assert_eq!(d.next(false, at(300)), Some(size(1800, 1000, 100)));
    d.want(size(1900, 1000, 100));
    assert!(!d.expire(at(300) + DISP_ANSWER_TIMEOUT - Duration::from_millis(1)));
    assert_eq!(d.next(false, at(400)), None);
    assert!(d.expire(at(300) + DISP_ANSWER_TIMEOUT));
    assert_eq!(d.json()["timed_out"], 1);
    assert_eq!(d.json()["in_flight"], false);
    assert_eq!(d.next(false, at(5400)), Some(size(1900, 1000, 100)));
    d.layout(1900, 1000);

    // During a reactivation nothing goes; at its end what waited does.
    d.want(size(1200, 800, 100));
    assert_eq!(d.next(true, at(6000)), None, "reactivating");
    assert_eq!(d.next(true, at(6001)), None, "still reactivating");
    assert_eq!(d.json()["in_flight"], false);
    assert_eq!(d.next(false, at(6100)), Some(size(1200, 800, 100)));
    let j = d.json();
    assert_eq!(j["sent"], 5);
    assert_eq!(j["timed_out"], 1);
}

/// A wanted size the desktop already is sends nothing; after a host answers with
/// another size than asked, or doesn't answer, the same wanted size isn't sent again, and a new
/// one is.
#[test]
fn disp_sends_nothing_the_desktop_already_is_or_the_host_already_refused() {
    let t0 = Instant::now();
    // A host that honoured the open's size, as Windows does: no layout.
    let mut d = Disp::new(size(1280, 720, 200), size(1280, 720, 200));
    d.caps(CAPS);
    assert_eq!(d.next(false, t0), None);
    d.want(size(1280, 720, 200));
    assert_eq!(d.next(false, t0), None);
    // A Layout with nothing in flight (the host's own resize) keeps the scale.
    d.layout(1024, 768);
    assert_eq!(
        d.json()["desktop"],
        serde_json::json!({"width": 1024, "height": 768, "scale": 200})
    );
    assert_eq!(d.json()["answered"], 0);
    // So the page's size goes again, once.
    assert_eq!(d.next(false, t0), Some(size(1280, 720, 200)));
    // The host answers with another size: it isn't asked again for the same.
    d.layout(1200, 700);
    assert_eq!(d.next(false, t0), None, "refused once, not asked again");
    d.want(size(1280, 720, 200));
    assert_eq!(d.next(false, t0), None);
    // A new size is.
    d.want(size(1440, 900, 200));
    assert_eq!(d.next(false, t0), Some(size(1440, 900, 200)));
    // No answer at all: the same isn't sent again after the timeout.
    assert!(d.expire(t0 + DISP_ANSWER_TIMEOUT));
    assert_eq!(d.next(false, t0 + DISP_ANSWER_TIMEOUT), None);
    // A different scale alone is a new request.
    d.want(size(1440, 900, 100));
    assert_eq!(
        d.next(false, t0 + DISP_ANSWER_TIMEOUT),
        Some(size(1440, 900, 100))
    );
    // A scale change of the same size the desktop has goes too: the desktop's scale differs.
    let mut d = Disp::new(size(1280, 720, 100), size(1280, 720, 100));
    d.caps(CAPS);
    d.want(size(1280, 720, 150));
    assert_eq!(d.next(false, t0), Some(size(1280, 720, 150)));
    let j = d.json();
    assert_eq!(j["sent"], 1);
    assert_eq!(
        j["last_sent"],
        serde_json::json!({"width": 1280, "height": 720, "scale": 150})
    );
}

/// The client after the host's caps: `monitors` and its two area factors.
fn client_with(monitors: u32, a: u32, b: u32) -> DisplayControlClient {
    let mut client = super::client();
    let caps = DisplayControlPdu::Caps(DisplayControlCapabilities::new(monitors, a, b).unwrap());
    let out = client
        .process(3, &ironrdp_core::encode_vec(&caps).unwrap())
        .unwrap();
    assert!(out.is_empty(), "the client answers the caps with nothing");
    assert!(client.ready());
    client
}

/// The one monitor of the layout `encode_layout` makes for `size` on channel 3.
fn layout_monitor(client: &DisplayControlClient, size: Size) -> MonitorLayoutEntry {
    let messages = super::encode_layout(client, 3, size).unwrap();
    assert_eq!(messages.len(), 1);
    let bytes = messages[0].encode_unframed_pdu().unwrap();
    // DRDYNVC's data PDU: its header (Cmd 3, a one-byte channel id), then the channel's PDU.
    assert_eq!(bytes[0] >> 4, 3, "a DYNVC_DATA PDU");
    assert_eq!(bytes[0] & 0b11, 0, "a one-byte channel id");
    assert_eq!(bytes[1], 3);
    match ironrdp_core::decode::<DisplayControlPdu>(&bytes[2..]).unwrap() {
        DisplayControlPdu::MonitorLayout(layout) => {
            assert_eq!(layout.monitors().len(), 1);
            layout.monitors()[0].clone()
        }
        other => panic!("expected a monitor layout, got {other:?}"),
    }
}

/// One primary monitor at (0, 0) with the size, the scale and its device scale, and
/// no physical size; a host whose caps allow a smaller area gets a smaller monitor of the same
/// aspect.
#[test]
fn disp_monitor_layout_is_one_primary_monitor_fitted_to_the_hosts_caps() {
    let client = client_with(1, 8192, 8192);
    for (s, device) in [
        (size(2560, 1600, 200), DeviceScaleFactor::Scale180Percent),
        (size(1600, 900, 150), DeviceScaleFactor::Scale140Percent),
        (size(1024, 768, 100), DeviceScaleFactor::Scale100Percent),
        (size(600, 1000, 100), DeviceScaleFactor::Scale100Percent),
    ] {
        let m = layout_monitor(&client, s);
        assert!(m.is_primary(), "{s:?}");
        assert_eq!(m.position(), Some((0, 0)), "{s:?}");
        assert_eq!(m.dimensions(), (u32::from(s.width), u32::from(s.height)));
        assert_eq!(m.desktop_scale_factor(), Some(u32::from(s.scale)));
        assert_eq!(m.device_scale_factor(), Some(device), "{s:?}");
        assert_eq!(m.physical_dimensions(), None, "{s:?}");
    }
    // A host whose largest monitor is 1920 × 1080: a 3840 × 2160 ask is fitted, keeping its aspect.
    let small = client_with(1, 1920, 1080);
    let m = layout_monitor(&small, size(3840, 2160, 200));
    let (w, h) = m.dimensions();
    assert!(u64::from(w) * u64::from(h) <= 1920 * 1080, "{w}x{h}");
    assert!(w < 3840 && h < 2160, "{w}x{h}");
    assert_eq!(w % 2, 0, "{w}");
    let aspect = f64::from(w) / f64::from(h);
    assert!((aspect - 16.0 / 9.0).abs() < 0.01, "{w}x{h}");
    assert!(m.is_primary());
    assert_eq!(m.position(), Some((0, 0)));
    assert_eq!(m.desktop_scale_factor(), Some(200));
}
