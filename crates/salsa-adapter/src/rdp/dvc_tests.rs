//! Adapter tests: the server's data for a dynamic channel the client refused is dropped
//! before IronRDP, which would end the session on it, and the open channels' data passes.

use std::sync::{Arc, Mutex};

use ironrdp_dvc::DrdynvcClient;
use ironrdp_svc::SvcProcessor as _;

use super::{Guard, data_channel, open};
use crate::rdp::gfx;
use crate::rdp::tests::channel_chunk;

const DRDYNVC: u16 = 1005;
const FIRST: u32 = 0x1;
const LAST: u32 = 0x2;

/// A Create Request for `name` on channel `id` (1-byte id).
fn create(id: u8, name: &str) -> Vec<u8> {
    let mut pdu = vec![0x10, id];
    pdu.extend_from_slice(name.as_bytes());
    pdu.push(0);
    pdu
}

/// A Data PDU on channel `id` (1-byte id).
fn data(id: u8, payload: &[u8]) -> Vec<u8> {
    let mut pdu = vec![0x30, id];
    pdu.extend_from_slice(payload);
    pdu
}

/// A person's session's DRDYNVC client, as GNOME Remote Desktop leaves it: the graphics channel
/// (1) open, Telemetry (2) and `AUDIO_PLAYBACK_DVC` (3) refused, Display Control not created yet.
fn gnome_client() -> DrdynvcClient {
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let mut client = super::super::drdynvc(gfx::Relay::new(inbox), true, None);
    client.process(&[0x50, 0x00, 0x01, 0x00]).unwrap();
    client
        .process(&create(1, "Microsoft::Windows::RDS::Graphics"))
        .unwrap();
    client
        .process(&create(2, "Microsoft::Windows::RDS::Telemetry"))
        .unwrap();
    client.process(&create(3, "AUDIO_PLAYBACK_DVC")).unwrap();
    client
}

/// The channel a data message is for, by each id size and data command; any other command, an
/// id size of 3, and a message too short, give none.
#[test]
fn dvc_data_channel_reads_each_id_size() {
    assert_eq!(data_channel(&[0x30, 7, 1, 2]), Some(7));
    assert_eq!(data_channel(&[0x21, 0x34, 0x12, 0, 0]), Some(0x1234));
    assert_eq!(
        data_channel(&[0x32, 0x78, 0x56, 0x34, 0x12]),
        Some(0x1234_5678)
    );
    assert_eq!(data_channel(&[0x60, 9]), Some(9), "Data First Compressed");
    assert_eq!(data_channel(&[0x70, 9]), Some(9), "Data Compressed");
    for other in [0x10, 0x40, 0x50, 0x80] {
        assert_eq!(data_channel(&[other, 3, 0, 0, 0]), None, "{other:#x}");
    }
    assert_eq!(data_channel(&[0x33, 1, 2, 3, 4]), None);
    assert_eq!(data_channel(&[0x32, 1, 2]), None);
    assert_eq!(data_channel(&[0x30]), None);
    assert_eq!(data_channel(&[]), None);
}

/// `open` is true for the registered channels the server created, and false for a refused one,
/// one the server never created, and Display Control before its Create Request.
#[test]
fn dvc_open_is_the_clients_open_channels() {
    let mut client = gnome_client();
    assert!(open(&client, 1));
    for id in [2, 3, 4, 0] {
        assert!(!open(&client, id), "{id}");
    }
    client
        .process(&create(4, "Microsoft::Windows::RDS::DisplayControl"))
        .unwrap();
    assert!(open(&client, 4));
    // An agent's client has no Display Control channel: its Create is refused.
    let inbox = Arc::new(Mutex::new(gfx::Inbox::default()));
    let mut agent = super::super::drdynvc(gfx::Relay::new(inbox), false, None);
    agent.process(&[0x50, 0x00, 0x01, 0x00]).unwrap();
    agent
        .process(&create(4, "Microsoft::Windows::RDS::DisplayControl"))
        .unwrap();
    assert!(!open(&agent, 4));
}

/// GNOME Remote Desktop's sound Formats on the refused `AUDIO_PLAYBACK_DVC` end the session in
/// IronRDP, and the guard drops them, through the last chunk of a message in several; the open
/// graphics channel's data, another channel's frames, a chunk past a message's first, and a
/// compressed chunk pass.
#[test]
fn dvc_guard_drops_data_for_a_refused_channel() {
    let mut client = gnome_client();
    let formats = data(3, &[0x07, 0x00, 0x26, 0x00, 0, 0, 0, 0]);
    // Without the guard: the failure GNOME's sessions ended with.
    let err = client.process(&formats).unwrap_err();
    assert!(
        err.report()
            .to_string()
            .contains("access to non existing DVC channel"),
        "{}",
        err.report()
    );
    let mut guard = Guard::new(DRDYNVC);
    let admit = |guard: &mut Guard, frame: &[u8]| {
        let client = &client;
        guard.admit(frame, |id| open(client, id))
    };
    let whole = |pdu: &[u8]| channel_chunk(DRDYNVC, pdu.len() as u32, FIRST | LAST, pdu);
    assert!(!admit(&mut guard, &whole(&formats)));
    assert!(!admit(&mut guard, &whole(&data(2, &[1]))), "Telemetry's");
    assert_eq!(guard.dropped(), 2);
    // The graphics channel's data passes.
    let gfx_data = data(1, &[0xE0, 0x04, 0, 0, 0, 0]);
    assert!(admit(&mut guard, &whole(&gfx_data)));
    // A message in three chunks for the refused channel: all three dropped, the next one read.
    let big = data(3, &[0x02; 3000]);
    let total = big.len() as u32;
    assert!(!admit(
        &mut guard,
        &channel_chunk(DRDYNVC, total, FIRST, &big[..1600])
    ));
    assert!(!admit(
        &mut guard,
        &channel_chunk(DRDYNVC, total, 0, &big[1600..2800])
    ));
    assert!(!admit(
        &mut guard,
        &channel_chunk(DRDYNVC, total, LAST, &big[2800..])
    ));
    assert_eq!(guard.dropped(), 3);
    assert!(admit(&mut guard, &whole(&gfx_data)), "the next message");
    // A graphics message in two chunks passes whole.
    let gfx_big = data(1, &[0; 2000]);
    let total = gfx_big.len() as u32;
    assert!(admit(
        &mut guard,
        &channel_chunk(DRDYNVC, total, FIRST, &gfx_big[..1600])
    ));
    assert!(admit(
        &mut guard,
        &channel_chunk(DRDYNVC, total, LAST, &gfx_big[1600..])
    ));
    // Another static channel's frame, a non-data DRDYNVC PDU, a compressed chunk, and a frame
    // that isn't channel data, pass for their own processors to read.
    assert!(admit(
        &mut guard,
        &channel_chunk(1004, formats.len() as u32, FIRST | LAST, &formats)
    ));
    assert!(admit(&mut guard, &whole(&create(5, "Other"))));
    assert!(admit(
        &mut guard,
        &channel_chunk(DRDYNVC, 4, FIRST | LAST | 0x0020_0000, &formats)
    ));
    assert!(admit(&mut guard, &[3, 0, 0, 4]));
    assert_eq!(guard.dropped(), 3);
}
