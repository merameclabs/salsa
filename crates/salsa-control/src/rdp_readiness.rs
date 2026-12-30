//! What `salsa rdp probe`, or a test of the target's connection from the app
//! (`admin_target_test`, a Video probe), learnt of an rdp target's host: its
//! stored readiness data, from which the edge picks a person's session's GFX profile and whether
//! it may force an `Epoch` (PLAN §5.2; `design/display-and-media.md` §2.2 and §7.3). Before,
//! `[rdp] profile` and `[rdp] epochs` chose for the whole server.
//!
//! - **One row a target, for the address it probed.** A probe adds what it saw to what earlier
//!   probes of the same host and port saw: a Video probe says whether the host allows AVC and
//!   sends H.264, and a probe with `--epoch` whether a re-advertise asked as its profile reset
//!   in-channel. A probe of another address (the target was edited) starts the row again, and
//!   the edge ignores a row whose address isn't the target's.
//! - **What no probe asked is `None`,** and counts as no: a target never probed gets the Text
//!   profile and no forced `Epoch`, as a server without `[rdp]` did.
//! - **Whether the host draws without the graphics pipeline** (xrdp hosts; Legacy RDP hosts) is
//!   kept apart, in `rdp_legacy`: a probe learns it, and so does a lean session's open that met
//!   such a host. A lean target whose host is legacy opens full, since only `salsa frame` draws
//!   its bitmaps.
//! - **The layout its Windows session was signed in with** is kept apart too, in `rdp_desks`. Windows
//!   tells no client the layout, and keeps it for as long as the account stays signed in; but it
//!   numbers its sessions, so the connection that first saw a session is the one that signed it in,
//!   unless that was done outside Salsa. An agent connects with that layout, and its shortcuts
//!   mean the letters they name.

use crate::db::{OptionalExtension as _, params};
use anyhow::Result;
use salsa_ipc::GfxProfile;

use crate::store::Store;

/// A target's stored readiness data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Readiness {
    /// The address probed.
    pub host: String,
    pub port: u16,
    /// A Video probe's: the host's confirm allows AVC (no `AVC_DISABLED`).
    pub avc: Option<bool>,
    /// A Video probe's: the host sent H.264 (AVC420 or AVC444), as Windows does for the whole
    /// screen under the `AVC444ModePreferred` group policy.
    pub h264: Option<bool>,
    /// A probe with `--epoch`'s: a re-advertise asked as Text, or as Video, was followed by a
    /// `ResetGraphics` (`epoch: reset in-channel`).
    pub reset_text: Option<bool>,
    pub reset_video: Option<bool>,
    /// When a probe last changed it, Unix seconds.
    pub probed_at: i64,
}

/// What one probe saw: each `None` is a question it didn't ask.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Finding {
    pub avc: Option<bool>,
    pub h264: Option<bool>,
    pub reset_text: Option<bool>,
    pub reset_video: Option<bool>,
    /// The host drew without the graphics pipeline (`true`), or opened it (`false`).
    pub legacy: Option<bool>,
}

impl Finding {
    /// Whether the probe learnt anything to store.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What a probe's report (`salsa rdp probe`'s, or a test of the target's connection's) says
    /// it learnt: under the Video profile, whether the host allows AVC and sent H.264; with
    /// `--epoch`, whether the re-advertise, asked as its profile, reset in-channel (a re-advertise
    /// that got no reset, no answer, or ended the session is a no). `asked` is the profile the
    /// re-advertise asked as (`--epoch-profile`, else `--profile`).
    /// A host that named Windows in its Demand Active (the report's `windows`) is a no whatever
    /// followed: Windows doesn't reset on a re-advertise, so a `ResetGraphics` after one
    /// is its own, such as its first logon settling,
    /// and a target stored as resetting would get in-channel `Epoch`s that corrupt or end its
    /// sessions.
    /// A host that drew without the graphics pipeline is legacy (xrdp hosts), and one whose
    /// pipeline opened isn't. Nothing when it drew neither way.
    pub fn of_report(report: &serde_json::Value, asked: GfxProfile) -> Self {
        if report["legacy"].is_object() {
            return Self {
                legacy: Some(true),
                ..Self::default()
            };
        }
        let gfx = &report["gfx"];
        if !gfx.is_object() {
            return Self::default();
        }
        let mut finding = Self {
            legacy: Some(false),
            ..Self::default()
        };
        if report["profile"].as_str() == Some("video") {
            finding.avc = gfx["avc"].as_bool();
            finding.h264 = Some(gfx["h264"]["views"].as_u64().unwrap_or(0) > 0);
        }
        let epoch = &report["epoch"];
        if epoch["readvertised_ms"].is_number() {
            let windows = report["windows"].as_bool() == Some(true);
            let reset = Some(epoch["reset"].as_bool() == Some(true) && !windows);
            match asked {
                GfxProfile::Video => finding.reset_video = reset,
                GfxProfile::Text => finding.reset_text = reset,
            }
        }
        finding
    }
}

impl Readiness {
    /// What is stored of a host that draws without the graphics pipeline, in the probe's words.
    pub const LEGACY: &str =
        "its host draws without the graphics pipeline (its sessions are full, served as V)";

    /// Whether the row is for this address: a row for another is a host the target no longer
    /// names.
    pub fn is_for(&self, host: &str, port: u16) -> bool {
        self.host == host && self.port == port
    }

    /// Whether the host takes the Video profile: a Video probe found AVC allowed.
    pub fn allows_video(&self) -> bool {
        self.avc == Some(true)
    }

    /// Whether a re-advertise asked as this profile resets in-channel: the hub may force an
    /// `Epoch` in a session of that profile (`"in-channel"`).
    pub fn resets(&self, video: bool) -> bool {
        self.reset(video) == Some(true)
    }

    /// What a probe found of a re-advertise asked as this profile: it reset in-channel, it
    /// didn't (the session's `Epoch`s are ARC reconnects), or `None` when no probe asked.
    pub fn reset(&self, video: bool) -> Option<bool> {
        if video {
            self.reset_video
        } else {
            self.reset_text
        }
    }

    /// One line for the admin: what is stored, in the probe's words.
    pub fn summary(&self) -> String {
        let video = match (self.avc, self.h264) {
            (None, _) => "video not probed".to_owned(),
            (Some(false), _) => "video declined (AVC_DISABLED)".to_owned(),
            (Some(true), Some(true)) => "video allowed, H.264 sent".to_owned(),
            (Some(true), _) => "video allowed, no H.264 seen".to_owned(),
        };
        let epoch = |reset: Option<bool>| match reset {
            None => "not probed",
            Some(true) => "reset in-channel",
            Some(false) => "no in-channel reset",
        };
        format!(
            "{video}; epoch as text: {}; epoch as video: {}",
            epoch(self.reset_text),
            epoch(self.reset_video)
        )
    }
}

impl Store {
    /// Whether `target`'s host at `host`:`port` draws without the graphics pipeline, if a probe or
    /// a session saw it there.
    pub fn rdp_legacy(&self, target: &str, host: &str, port: u16) -> Result<Option<bool>> {
        Ok(self
            .conn
            .query_row(
                "SELECT legacy FROM rdp_legacy WHERE target = ?1 AND host = ?2 AND port = ?3",
                params![target, host, port],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|n| n != 0))
    }

    /// Records whether `target`'s host at `host`:`port` draws without the graphics pipeline, at
    /// `now`, in place of what was seen before (at any address).
    pub fn record_rdp_legacy(
        &self,
        target: &str,
        host: &str,
        port: u16,
        legacy: bool,
        now: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO rdp_legacy (target, host, port, legacy, seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (target) DO UPDATE SET host = ?2, port = ?3, legacy = ?4, seen_at = ?5",
            params![target, host, port, legacy, now],
        )?;
        Ok(())
    }

    /// The keyboard layout (its id) of the Windows session `target`'s account was last seen in at
    /// its address now, if Salsa saw one.
    pub fn rdp_keyboard(&self, target: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT d.keyboard FROM rdp_desks d JOIN targets t ON t.name = d.target
                 WHERE d.target = ?1 AND d.host = t.host AND d.port = t.port",
                params![target],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// `target`'s account is in Windows' session `logon`, through a connection that asked for
    /// `keyboard`: that is the session's layout when it is one Salsa hasn't seen, and a session it
    /// has seen keeps its own.
    pub fn record_rdp_desk(&self, target: &str, logon: u32, keyboard: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO rdp_desks (target, host, port, logon, keyboard)
             SELECT name, host, port, ?2, ?3 FROM targets WHERE name = ?1
             ON CONFLICT (target) DO UPDATE SET host = excluded.host, port = excluded.port,
               logon = excluded.logon, keyboard = excluded.keyboard
             WHERE rdp_desks.logon <> excluded.logon OR rdp_desks.host <> excluded.host
               OR rdp_desks.port <> excluded.port",
            params![target, i64::from(logon), keyboard],
        )?;
        Ok(())
    }

    /// `target`'s stored readiness data, if a probe stored any.
    pub fn rdp_readiness(&self, target: &str) -> Result<Option<Readiness>> {
        let flag = |v: Option<i64>| v.map(|n| n != 0);
        Ok(self
            .conn
            .query_row(
                "SELECT host, port, avc, h264, reset_text, reset_video, probed_at
                 FROM rdp_readiness WHERE target = ?1",
                params![target],
                |r| {
                    Ok(Readiness {
                        host: r.get(0)?,
                        port: u16::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                        avc: flag(r.get(2)?),
                        h264: flag(r.get(3)?),
                        reset_text: flag(r.get(4)?),
                        reset_video: flag(r.get(5)?),
                        probed_at: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    /// Stores what a probe of `target` at `host`:`port` found, at `now`: whether its host draws
    /// without the graphics pipeline, kept apart, and the rest over its readiness data. Returns
    /// the readiness data as it is now, when the finding had something for it.
    pub fn record_rdp_finding(
        &self,
        target: &str,
        host: &str,
        port: u16,
        mut finding: Finding,
        now: i64,
    ) -> Result<Option<Readiness>> {
        if let Some(legacy) = finding.legacy.take() {
            self.record_rdp_legacy(target, host, port, legacy, now)?;
        }
        if finding.is_empty() {
            return Ok(None);
        }
        self.record_rdp_readiness(target, host, port, &finding, now)
            .map(Some)
    }

    /// Adds what a probe of `target` at `host`:`port` saw to its stored readiness data, at `now`:
    /// over what earlier probes of that address saw, or in place of a row for another address.
    /// Returns the row as it is now.
    pub fn record_rdp_readiness(
        &self,
        target: &str,
        host: &str,
        port: u16,
        finding: &Finding,
        now: i64,
    ) -> Result<Readiness> {
        let old = self
            .rdp_readiness(target)?
            .filter(|r| r.is_for(host, port))
            .unwrap_or_default();
        let new = Readiness {
            host: host.to_owned(),
            port,
            avc: finding.avc.or(old.avc),
            h264: finding.h264.or(old.h264),
            reset_text: finding.reset_text.or(old.reset_text),
            reset_video: finding.reset_video.or(old.reset_video),
            probed_at: now,
        };
        self.conn.execute(
            "INSERT INTO rdp_readiness
               (target, host, port, avc, h264, reset_text, reset_video, probed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (target) DO UPDATE SET host = ?2, port = ?3, avc = ?4, h264 = ?5,
               reset_text = ?6, reset_video = ?7, probed_at = ?8",
            params![
                target,
                new.host,
                new.port,
                new.avc,
                new.h264,
                new.reset_text,
                new.reset_video,
                new.probed_at
            ],
        )?;
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(target: &str) -> (tempfile::TempDir, Store) {
        use crate::inventory::{Entry, Source, Target};
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let entry = Entry {
            group: None,
            target: Target::rdp(
                target.into(),
                "h".into(),
                3389,
                "u".into(),
                Some("pw".into()),
                "0".repeat(64),
                Vec::new(),
                crate::rdp_login::RdpLogin::default(),
            ),
            roles: Vec::new(),
            source: Source::Cli,
        };
        store.add_target(&entry, false, 1).unwrap();
        (dir, store)
    }

    #[test]
    fn rdp_readiness_merges_by_address_and_goes_with_its_target() {
        let (_dir, store) = store_with("win");
        assert_eq!(store.rdp_readiness("win").unwrap(), None);
        let video = Finding {
            avc: Some(true),
            h264: Some(true),
            ..Finding::default()
        };
        let r = store
            .record_rdp_readiness("win", "h", 3389, &video, 10)
            .unwrap();
        assert!(r.allows_video() && !r.resets(true) && !r.resets(false));
        // An epoch probe of the same address adds to it.
        let epoch = Finding {
            reset_video: Some(true),
            ..Finding::default()
        };
        store
            .record_rdp_readiness("win", "h", 3389, &epoch, 20)
            .unwrap();
        let r = store.rdp_readiness("win").unwrap().unwrap();
        assert_eq!(
            (r.avc, r.h264, r.reset_text, r.reset_video, r.probed_at),
            (Some(true), Some(true), None, Some(true), 20)
        );
        assert!(r.resets(true) && !r.resets(false) && r.is_for("h", 3389));
        assert_eq!(
            r.summary(),
            "video allowed, H.264 sent; epoch as text: not probed; epoch as video: reset in-channel"
        );
        // Another address starts again.
        let text = Finding {
            reset_text: Some(false),
            ..Finding::default()
        };
        let r = store
            .record_rdp_readiness("win", "h2", 3389, &text, 30)
            .unwrap();
        assert_eq!(
            (r.avc, r.h264, r.reset_text, r.reset_video),
            (None, None, Some(false), None)
        );
        assert!(!r.is_for("h", 3389) && !r.allows_video());
        // Removing the target removes its row.
        let mut store = store;
        assert!(store.remove_target("win").unwrap());
        assert_eq!(store.rdp_readiness("win").unwrap(), None);
    }

    #[test]
    fn a_windows_session_keeps_the_layout_it_was_signed_in_with() {
        let (_dir, store) = store_with("win");
        let keyboard = || store.rdp_keyboard("win").unwrap();
        assert_eq!(keyboard(), None);
        store.record_rdp_desk("win", 2, "de").unwrap();
        // An agent's connection, or another person's, to the same session.
        store.record_rdp_desk("win", 2, "us").unwrap();
        assert_eq!(keyboard().as_deref(), Some("de"));
        // Signed out and in again: another session.
        store.record_rdp_desk("win", 3, "fr").unwrap();
        assert_eq!(keyboard().as_deref(), Some("fr"));
        // The target names another computer.
        store
            .conn
            .execute("UPDATE targets SET host = 'h2'", params![])
            .unwrap();
        assert_eq!(keyboard(), None);
        store.record_rdp_desk("win", 3, "us").unwrap();
        assert_eq!(keyboard().as_deref(), Some("us"));
        store.record_rdp_desk("gone", 1, "us").unwrap();
        assert_eq!(store.rdp_keyboard("gone").unwrap(), None);
    }

    /// xrdp hosts: whether the host draws without the graphics pipeline is kept for the address
    /// it was seen at, replaced by what is seen later, and goes with its target.
    #[test]
    fn rdp_legacy_is_kept_for_its_address() {
        let (_dir, mut store) = store_with("xrdp");
        assert_eq!(store.rdp_legacy("xrdp", "h", 3389).unwrap(), None);
        store
            .record_rdp_legacy("xrdp", "h", 3389, true, 10)
            .unwrap();
        assert_eq!(store.rdp_legacy("xrdp", "h", 3389).unwrap(), Some(true));
        assert_eq!(store.rdp_legacy("xrdp", "h", 3390).unwrap(), None);
        assert_eq!(store.rdp_legacy("xrdp", "h2", 3389).unwrap(), None);
        // A probe that found the pipeline open says no.
        store
            .record_rdp_legacy("xrdp", "h", 3389, false, 20)
            .unwrap();
        assert_eq!(store.rdp_legacy("xrdp", "h", 3389).unwrap(), Some(false));
        // Another address replaces it.
        store
            .record_rdp_legacy("xrdp", "h2", 3389, true, 30)
            .unwrap();
        assert_eq!(store.rdp_legacy("xrdp", "h", 3389).unwrap(), None);
        assert_eq!(store.rdp_legacy("xrdp", "h2", 3389).unwrap(), Some(true));
        assert!(store.remove_target("xrdp").unwrap());
        assert_eq!(store.rdp_legacy("xrdp", "h2", 3389).unwrap(), None);
    }

    /// What a report says the probe learnt, by its profile and `--epoch`.
    #[test]
    fn a_report_s_finding() {
        use GfxProfile::{Text, Video};
        use serde_json::json;
        let report = |profile: &str, avc: bool, views: u64, epoch: serde_json::Value| json!({"profile": profile, "gfx": {"avc": avc, "h264": {"views": views}}, "epoch": epoch});
        // A Video probe: AVC and H.264, and no epoch asked.
        let f = Finding::of_report(&report("video", true, 3, json!(null)), Video);
        assert_eq!(
            (f.avc, f.h264, f.reset_text, f.reset_video),
            (Some(true), Some(true), None, None)
        );
        let f = Finding::of_report(&report("video", false, 0, json!(null)), Video);
        assert_eq!((f.avc, f.h264), (Some(false), Some(false)));
        // A Text probe says nothing of AVC; its epoch asked as Text reset.
        let reset = json!({"readvertised_ms": 500, "reset": true});
        let f = Finding::of_report(&report("text", false, 0, reset.clone()), Text);
        assert_eq!(
            (f.avc, f.h264, f.reset_text, f.reset_video),
            (None, None, Some(true), None)
        );
        // Asked as Video from a Text probe (--epoch-profile video).
        let f = Finding::of_report(&report("text", false, 0, reset), Video);
        assert_eq!((f.reset_text, f.reset_video), (None, Some(true)));
        // No reset, no answer, or the session ended after the re-advertise: a no.
        for epoch in [
            json!({"readvertised_ms": 500, "reset": false}),
            json!({"readvertised_ms": 500, "reset": null}),
        ] {
            assert_eq!(
                Finding::of_report(&report("text", false, 0, epoch), Text).reset_text,
                Some(false)
            );
        }
        // A Windows host: whatever followed, a no.
        let mut windows = report(
            "text",
            false,
            0,
            json!({"readvertised_ms": 500, "reset": true}),
        );
        windows["windows"] = json!(true);
        let f = Finding::of_report(&windows, Text);
        assert_eq!((f.reset_text, f.reset_video), (Some(false), None));
        assert_eq!(Finding::of_report(&windows, Video).reset_video, Some(false));
        windows["windows"] = json!(false);
        assert_eq!(Finding::of_report(&windows, Text).reset_text, Some(true));
        // The watch ended before the re-advertise: not asked, but the pipeline opened.
        let f = Finding::of_report(
            &report("text", false, 0, json!({"readvertised_ms": null})),
            Text,
        );
        assert_eq!(
            f,
            Finding {
                legacy: Some(false),
                ..Finding::default()
            }
        );
        // The pipeline didn't open: nothing.
        assert!(Finding::of_report(&json!({"profile": "video", "gfx": null}), Video).is_empty());
        // xrdp hosts: it drew without it, and nothing else is asked of it.
        let legacy = json!({"profile": "video", "gfx": null, "legacy": {"frames": 3}});
        assert_eq!(
            Finding::of_report(&legacy, Video),
            Finding {
                legacy: Some(true),
                ..Finding::default()
            }
        );
    }
}
