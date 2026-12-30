//! What the configuration file leaves to the hub: a target's epochs.

use crate::config::{Config, Mode};

const TARGET: &str = "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 2222\n\
     user = \"dev\"\nhost_key_sha256 = \"SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg\"\n";

/// Per target: forced `Epoch`s are off for a target
/// no probe found resetting, and in-channel for one whose probe did, asked as the session's
/// profile (`hub::rdp_profile`); `[rdp] epochs`, the whole server's switch, is refused with
/// where it went, whatever its value, and an unknown `[rdp]` key still names the keys.
#[test]
fn rdp_epochs_is_off_by_default_and_takes_in_channel() {
    use crate::epochs::RdpEpochs;
    use salsa_control::rdp_readiness::Readiness;
    use salsa_proto::control::Egress;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("oidc-secret");
    std::fs::write(&secret, "s\n").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    let oidc = "[oidc]\nissuer = \"https://127.0.0.1:5556/dex\"\nclient_id = \"salsa\"\n\
                client_secret_file = \"oidc-secret\"\n";
    for (mode, base) in [
        (Mode::Dev, TARGET.to_owned()),
        (Mode::Login, oidc.to_owned()),
    ] {
        let parse = |rdp: &str| Config::parse_mode(&format!("{rdp}\n{base}"), dir.path(), mode);
        for value in ["\"off\"", "\"in-channel\"", "\"always\"", "true"] {
            let e = format!(
                "{:#}",
                parse(&format!("[rdp]\nepochs = {value}")).unwrap_err()
            );
            assert_eq!(
                e,
                "[rdp] epochs was removed: the hub forces an Epoch in a target's sessions \
                 when salsa rdp probe --epoch found that its host resets in-channel",
                "{mode:?}"
            );
        }
        let e = format!("{:#}", parse("[rdp]\nepoch = \"off\"").unwrap_err());
        assert!(
            e.contains("epoch") && e.contains("`h264_decoder`"),
            "{mode:?}: {e}"
        );
    }
    let epochs = |r: Option<&Readiness>| {
        crate::hub::rdp_profile(r, false, true, Egress::Passthrough, false, false, None).1
    };
    // Off by default: never probed, or probed without --epoch.
    assert_eq!(epochs(None), RdpEpochs::Off);
    assert_eq!(epochs(Some(&Readiness::default())), RdpEpochs::Off);
    // By ARC reconnects for a host found not to reset, as every Windows Server.
    let unreset = Readiness {
        reset_text: Some(false),
        ..Readiness::default()
    };
    assert_eq!(epochs(Some(&unreset)), RdpEpochs::Reconnect);
    assert!(RdpEpochs::Reconnect.makes_epochs() && !RdpEpochs::Off.makes_epochs());
    // In-channel for a host that reset when asked as Text, the profile of these sessions.
    let reset = Readiness {
        reset_text: Some(true),
        ..Readiness::default()
    };
    assert_eq!(epochs(Some(&reset)), RdpEpochs::InChannel);
    assert_eq!(RdpEpochs::default(), RdpEpochs::Off);
    assert_eq!(
        [
            RdpEpochs::Off.as_str(),
            RdpEpochs::InChannel.as_str(),
            RdpEpochs::Reconnect.as_str()
        ],
        ["off", "in-channel", "reconnect"]
    );
}
