//! How a target's kind and class become a session's `Open`, over the hub's own.

use salsa_ipc::ToAdapter;
use salsa_ipc::control::SessionClass;

use crate::session::class_of;

/// A person's lean rdp desktop runs as `Lean`, and its adapter is told so (`OpenRdp.lean`):
/// it advertises no codec only `salsa frame` decodes, so that a host which would send RemoteFX
/// inside GFX (FreeRDP's shadow server) sends passthrough's codecs. A full desktop, and an
/// agent's under a lean class, aren't lean.
#[test]
fn a_lean_rdp_desktop_s_adapter_is_told_it_is_lean() {
    use crate::hub::keyboard_tests::adapter_open;
    use salsa_control::inventory::TargetKind;
    let lean_of = |agent: bool, lean: bool| {
        let mut open = adapter_open(TargetKind::Rdp, None, agent);
        let class = class_of(&mut open, lean);
        match open {
            ToAdapter::OpenRdp { lean, .. } => (class, lean),
            other => panic!("expected OpenRdp, got {other:?}"),
        }
    };
    assert_eq!(lean_of(false, true), (SessionClass::Lean, true));
    assert_eq!(lean_of(false, false), (SessionClass::Full, false));
    assert_eq!(lean_of(true, true), (SessionClass::Full, false));
    let mut vnc = adapter_open(TargetKind::Vnc, None, false);
    assert_eq!(class_of(&mut vnc, true), SessionClass::Full);
}
