//! What `salsa serve` reads from its config itself: `[cgroups]`,
//! each session class's cgroup limits, `[gpu]`, the GPU encode broker, and `[compartments]`,
//! privileged mode's account and adapter uids. They reach the supervisor from `salsa serve`, never
//! from the edge. The edge and the dialer accept the tables and ignore them (the edge reads
//! `[gpu] backend` alone).
//!
//! ```toml
//! [cgroups.terminal]          # each terminal session's adapter
//! memory_max_mib = 128        # memory.max, in MiB: 16–65536
//! pids_max = 32               # pids.max: 8–4096
//! cpu_percent = 100           # cpu.max: 5–6400, as "QUOTA 20000" with QUOTA = 200 × cpu_percent
//!
//! [cgroups.agent]             # each agent session's adapter, kill sessions included
//! memory_max_mib = 256
//! pids_max = 32
//! cpu_percent = 100
//!
//! [cgroups.full]              # each desktop session's adapter
//! memory_max_mib = 128
//! pids_max = 32
//! cpu_percent = 100
//!
//! [cgroups.lean]              # each lean rdp session's adapter: it runs alone
//! memory_max_mib = 128
//! pids_max = 32
//! cpu_percent = 100
//!
//! [cgroups.frame]             # each desktop session's salsa frame
//! memory_max_mib = 384
//! pids_max = 16
//! cpu_percent = 100
//!
//! [cgroups.encode]            # each desktop session's salsa encode
//! memory_max_mib = 1024
//! pids_max = 16
//! cpu_percent = 200
//!
//! [cgroups.broker]            # the GPU encode broker
//! memory_max_mib = 2048
//! pids_max = 256
//! cpu_percent = 400
//!
//! [gpu]                       # the GPU encode broker; absent: no broker
//! backend = "nvenc"           # required: "nvenc", or "software" (a stand-in for tests, --dev only)
//! device = 0                  # the CUDA device: 0–15
//! driver_dir = "/opt/salsa-nvidia"  # nvenc, optional: holds libcuda.so.1, and no libc.so.6
//! preset = "p1"               # nvenc, optional: "p1" to "p7"
//! sessions = 20               # people's desktops the broker encodes at once: 1–1024
//!
//! [compartments]
//! user = "salsa"                  # the account the keys process, the edge and the dialer run as
//! adapter_uids = "200000-209999"  # each adapter runs as a free uid FIRST–LAST, with the gid of
//!                                 # the same number
//! ```
//!
//! [`check`] applies its rules in order: `[cgroups]`; `[gpu]`; `[compartments]`'
//! keys and forms; root or not; the account; the range against the account; the state directory.
//! It is a pure function of the config's text, `--dev`, the host's answers and (for `[gpu]
//! driver_dir`) the files in that directory, so tests need no root.

use std::ops::RangeInclusive;
use std::path::Path;

use salsa_ipc::control::{ClassLimits, Classes, Compartments, GPU_PRESET, GpuBackend, GpuConfig};

use super::{bounded, toml_value};

/// A `[cgroups.CLASS]` key: its name, its range and its field.
type CgroupKey = (
    &'static str,
    RangeInclusive<u64>,
    fn(&mut ClassLimits) -> &mut u64,
);

/// `[cgroups.CLASS]`' keys and ranges. The defaults are [`Classes::default`]'s.
pub const CGROUP_KEYS: [CgroupKey; 3] = [
    ("memory_max_mib", 16..=65_536, |l| &mut l.memory_max_mib),
    ("pids_max", 8..=4096, |l| &mut l.pids_max),
    ("cpu_percent", 5..=6400, |l| &mut l.cpu_percent),
];

/// The classes `[cgroups]` holds, as its messages name them.
const CLASS_NAMES: &str = "terminal, agent, full, lean, frame, encode or broker";

/// The uids `adapter_uids` may name.
pub const ADAPTER_UIDS: RangeInclusive<u32> = 1000..=4_294_967_294;

/// `[compartments]`, its keys and forms checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompartmentsTable {
    pub user: String,
    /// FIRST and LAST.
    pub adapter_uids: (u32, u32),
}

/// The tables, from config text: the defaults, no `[gpu]` and no `[compartments]` for text that
/// isn't valid TOML, which the edge refuses.
fn tables(
    text: &str,
    dev: bool,
) -> Result<(Classes, Option<GpuConfig>, Option<CompartmentsTable>), String> {
    let Ok(mut doc) = text.parse::<toml::Table>() else {
        return Ok((Classes::default(), None, None));
    };
    let classes = cgroups(doc.remove("cgroups"))?;
    let gpu = gpu(doc.remove("gpu"), dev)?;
    let compartments = compartments(doc.remove("compartments"))?;
    Ok((classes, gpu, compartments))
}

/// `[gpu]` from config text, checked as `salsa serve` checks it: for the tools that build the
/// broker's sandbox profile from a config (`salsa-dev sandbox broker`). None without the table,
/// or for text that isn't valid TOML.
pub fn gpu_table(text: &str, dev: bool) -> Result<Option<GpuConfig>, String> {
    match text.parse::<toml::Table>() {
        Ok(mut doc) => gpu(doc.remove("gpu"), dev),
        Err(_) => Ok(None),
    }
}

/// `[gpu]`'s keys.
const GPU_KEYS: [&str; 5] = ["backend", "device", "driver_dir", "preset", "sessions"];

/// `[gpu] sessions`' default: 32, unless half the L4's office capacity
/// at the default preset (two rungs a desktop) is lower, rounded down to a multiple of 4. S9's record
/// (`docs/reports/s9.json`): 40 office streams at 15 fps on P1, so 20.
pub const GPU_SESSIONS: u32 = 20;

/// A directory for the broker's `LD_LIBRARY_PATH`: an absolute path to a
/// directory that holds `libcuda.so.1`, and no `libc.so.6`, so that a Nix-built `salsa` never
/// loads another glibc. `name` is how the refusal names the setting: `[gpu] driver_dir` for
/// `salsa serve`, `salsa gpu: --driver-dir` for the tools, which check it before they run
/// themselves again with it.
pub fn check_driver_dir(name: &str, dir: &Path) -> Result<(), String> {
    if !(dir.is_absolute() && dir.is_dir()) {
        let quoted = format!("{:?}", dir.display().to_string());
        return Err(format!(
            "{name} is {quoted}; it must be an absolute path to a directory"
        ));
    }
    let shown = dir.display();
    if !dir.join("libcuda.so.1").exists() {
        return Err(format!("{name} {shown} holds no libcuda.so.1"));
    }
    if dir.join("libc.so.6").exists() {
        return Err(format!(
            "{name} {shown} holds libc.so.6: it must hold the NVIDIA driver's libraries alone"
        ));
    }
    Ok(())
}

/// `[gpu]`, checked: its keys, `backend` (`software` only with `--dev`),
/// `device`, `sessions`, `preset` and `driver_dir`, which must be an absolute directory holding
/// `libcuda.so.1` and no `libc.so.6`.
fn gpu(table: Option<toml::Value>, dev: bool) -> Result<Option<GpuConfig>, String> {
    let Some(table) = table else {
        return Ok(None);
    };
    let toml::Value::Table(table) = table else {
        return Err(r#"[gpu] needs backend: "nvenc" or "software""#.into());
    };
    if let Some(key) = table.keys().find(|k| !GPU_KEYS.contains(&k.as_str())) {
        return Err(format!("[gpu] has no key {key}"));
    }
    let backend = match table.get("backend") {
        None => return Err(r#"[gpu] needs backend: "nvenc" or "software""#.into()),
        Some(v) => v.as_str().and_then(GpuBackend::parse).ok_or_else(|| {
            format!(
                r#"[gpu] backend is {}; it must be "nvenc" or "software""#,
                toml_value(v)
            )
        })?,
    };
    if backend == GpuBackend::Software && !dev {
        return Err(
            r#"[gpu] backend = "software" is a stand-in for tests, and needs --dev"#.into(),
        );
    }
    let device = table
        .get("device")
        .map_or(Ok(0), |v| bounded("gpu", "device", v, &(0..=15)))?;
    let sessions = table.get("sessions").map_or(Ok(GPU_SESSIONS), |v| {
        bounded("gpu", "sessions", v, &(1..=1024))
    })?;
    if backend == GpuBackend::Software
        && (table.contains_key("preset") || table.contains_key("driver_dir"))
    {
        return Err(r#"[gpu] preset and driver_dir apply to backend = "nvenc""#.into());
    }
    let preset = match table.get("preset") {
        None => (backend == GpuBackend::Nvenc).then(|| GPU_PRESET.to_string()),
        Some(v) => match v {
            toml::Value::String(p) if matches!(p.as_bytes(), [b'p', b'1'..=b'7']) => {
                Some(p.clone())
            }
            _ => {
                return Err(format!(
                    r#"[gpu] preset is {}; it must be "p1" to "p7""#,
                    toml_value(v)
                ));
            }
        },
    };
    let driver_dir = match table.get("driver_dir") {
        None => None,
        Some(v) => {
            let toml::Value::String(d) = v else {
                return Err(format!(
                    "[gpu] driver_dir is {}; it must be an absolute path to a directory",
                    toml_value(v)
                ));
            };
            check_driver_dir("[gpu] driver_dir", Path::new(d))?;
            Some(Path::new(d).to_path_buf())
        }
    };
    Ok(Some(GpuConfig {
        backend,
        device,
        driver_dir,
        preset,
        sessions,
    }))
}

/// `[cgroups]`, checked: every class and key optional; an unknown class or key, or a value that
/// isn't an integer in its range, is refused, naming it.
fn cgroups(table: Option<toml::Value>) -> Result<Classes, String> {
    let mut classes = Classes::default();
    let Some(table) = table else {
        return Ok(classes);
    };
    let toml::Value::Table(table) = table else {
        return Err(format!(
            "[cgroups] must be a table of classes: {CLASS_NAMES}"
        ));
    };
    for (class, keys) in table {
        let limits = match class.as_str() {
            "terminal" => &mut classes.terminal,
            "agent" => &mut classes.agent,
            "full" => &mut classes.full,
            "lean" => &mut classes.lean,
            "frame" => &mut classes.frame,
            "encode" => &mut classes.encode,
            "broker" => &mut classes.broker,
            _ => return Err(format!("[cgroups] has no class {class}: {CLASS_NAMES}")),
        };
        let toml::Value::Table(keys) = keys else {
            return Err(format!("[cgroups.{class}] must be a table"));
        };
        for (key, value) in keys {
            let Some((_, range, field)) = CGROUP_KEYS.iter().find(|(k, ..)| *k == key) else {
                return Err(format!("[cgroups.{class}] has no key {key}"));
            };
            *field(limits) = bounded(&format!("cgroups.{class}"), &key, &value, range)?;
        }
    }
    Ok(classes)
}

/// `[compartments]`' keys and forms: both keys, and nothing else; `adapter_uids` a range
/// `FIRST-LAST` within [`ADAPTER_UIDS`].
fn compartments(table: Option<toml::Value>) -> Result<Option<CompartmentsTable>, String> {
    let Some(table) = table else {
        return Ok(None);
    };
    let toml::Value::Table(mut table) = table else {
        return Err("[compartments] needs both user and adapter_uids".into());
    };
    if let Some(key) = table.keys().find(|k| *k != "user" && *k != "adapter_uids") {
        return Err(format!("[compartments] has no key {key}"));
    }
    let (Some(user), Some(uids)) = (table.remove("user"), table.remove("adapter_uids")) else {
        return Err("[compartments] needs both user and adapter_uids".into());
    };
    let toml::Value::String(user) = user else {
        return Err(format!(
            "[compartments] user is {}; it must be an account's name",
            toml_value(&user)
        ));
    };
    let range = match &uids {
        toml::Value::String(s) => s.split_once('-').and_then(|(first, last)| {
            let first: u32 = first.parse().ok()?;
            let last: u32 = last.parse().ok()?;
            (ADAPTER_UIDS.contains(&first) && ADAPTER_UIDS.contains(&last) && first <= last)
                .then_some((first, last))
        }),
        _ => None,
    };
    let Some(adapter_uids) = range else {
        return Err(format!(
            "[compartments] adapter_uids is {}; it must be a range FIRST-LAST of uids from {} to {}",
            toml_value(&uids),
            ADAPTER_UIDS.start(),
            ADAPTER_UIDS.end()
        ));
    };
    Ok(Some(CompartmentsTable { user, adapter_uids }))
}

/// What the host answers, asked in the order of the checks and only when needed.
pub trait Host {
    /// The effective uid `salsa serve` runs as.
    fn euid(&self) -> u32;
    /// An account's uid and primary gid, or None if there is no such account.
    fn account(&self, name: &str) -> Option<(u32, u32)>;
    /// A directory's owner, or None if it doesn't exist.
    fn owner(&self, path: &Path) -> Option<u32>;
}

/// This host: `geteuid`, `getpwnam` and `stat`.
pub struct System;

impl Host for System {
    fn euid(&self) -> u32 {
        nix::unistd::geteuid().as_raw()
    }

    fn account(&self, name: &str) -> Option<(u32, u32)> {
        let user = nix::unistd::User::from_name(name).ok()??;
        Some((user.uid.as_raw(), user.gid.as_raw()))
    }

    fn owner(&self, path: &Path) -> Option<u32> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| m.uid())
    }
}

/// What `salsa serve` reads from its config itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Serve {
    /// Each class's cgroup limits.
    pub classes: Classes,
    /// Privileged mode's account and uids.
    pub compartments: Option<Compartments>,
    /// The GPU encode broker.
    pub gpu: Option<GpuConfig>,
}

/// `salsa serve`'s checks, on the config's text (None without `--config`), `--dev`
/// and the state directory: each class's limits, `[gpu]`, and privileged mode if it runs
/// as root with `[compartments]`. The error is the refusal's message.
pub fn check(
    text: Option<&str>,
    state_dir: &Path,
    host: &dyn Host,
    dev: bool,
) -> Result<Serve, String> {
    let (classes, gpu, table) = match text {
        Some(text) => tables(text, dev)?,
        None => (Classes::default(), None, None),
    };
    let serve = |compartments| Serve {
        classes,
        compartments,
        gpu: gpu.clone(),
    };
    let euid = host.euid();
    let table = match (table, euid) {
        (None, 0) => {
            return Err(
                "salsa serve runs as root, so the config needs [compartments] with user \
                 and adapter_uids: only the supervisor runs as root"
                    .into(),
            );
        }
        (None, _) => return Ok(serve(None)),
        (Some(_), uid) if uid != 0 => {
            return Err(format!(
                "[compartments] gives each adapter a uid of its own, which needs salsa serve to \
                 run as root; it runs as uid {uid}"
            ));
        }
        (Some(table), _) => table,
    };
    let name = &table.user;
    let Some((uid, gid)) = host.account(name) else {
        return Err(format!(
            "[compartments] user {name} isn't an account on this host"
        ));
    };
    if uid == 0 {
        return Err(format!(
            "[compartments] user {name} is uid 0; it must be an unprivileged account"
        ));
    }
    let (first, last) = table.adapter_uids;
    let held = [uid, gid]
        .into_iter()
        .find(|id| (first..=last).contains(id));
    if let Some(held) = held {
        return Err(format!(
            "[compartments] adapter_uids {first}-{last} holds {held}, user {name}'s uid or gid"
        ));
    }
    let dir = state_dir.display();
    match host.owner(state_dir) {
        None => {
            return Err(format!(
                "the state directory {dir} doesn't exist; with [compartments], make it for user \
                 {name} first: install -d -o {name} -m 0700 {dir}"
            ));
        }
        Some(owner) if owner != uid => {
            return Err(format!(
                "the state directory {dir} belongs to uid {owner}; with [compartments] it must \
                 belong to user {name} (uid {uid}): chown -R {name} {dir}"
            ));
        }
        Some(_) => {}
    }
    Ok(serve(Some(Compartments {
        user: table.user,
        uid,
        gid,
        adapter_uids: table.adapter_uids,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// A host with these answers.
    struct Fake {
        euid: u32,
        accounts: Vec<(&'static str, u32, u32)>,
        owner: Option<u32>,
    }

    impl Host for Fake {
        fn euid(&self) -> u32 {
            self.euid
        }
        fn account(&self, name: &str) -> Option<(u32, u32)> {
            self.accounts
                .iter()
                .find(|(n, ..)| *n == name)
                .map(|(_, u, g)| (*u, *g))
        }
        fn owner(&self, _: &Path) -> Option<u32> {
            self.owner
        }
    }

    fn root() -> Fake {
        Fake {
            euid: 0,
            accounts: vec![
                ("salsa", 990, 985),
                ("root", 0, 0),
                ("nobody", 65534, 65534),
            ],
            owner: Some(990),
        }
    }

    const TARGET: &str = "[[target]]\nname = \"t\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 22\n\
        user = \"u\"\nhost_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n";

    /// `[gpu]` and `[cgroups.broker]`: every key, its default and each refusal,
    /// in the order they are checked; `software` only with `--dev`; and `[gpu]`
    /// after `[cgroups]`, before `[compartments]`.
    #[test]
    fn config_gpu_table() {
        let state = Path::new("/var/lib/salsa");
        let user = Fake {
            euid: 1000,
            ..root()
        };
        let gpu = |text: &str, dev: bool| check(Some(text), state, &user, dev).map(|s| s.gpu);
        let refused = |text: &str, dev: bool| gpu(text, dev).unwrap_err();

        // Absent: no broker.
        assert_eq!(gpu("", false), Ok(None));
        assert_eq!(check(None, state, &user, true).map(|s| s.gpu), Ok(None));
        // nvenc's defaults: device 0, preset p1, sessions 20 (S9's record), no driver_dir.
        assert_eq!(
            gpu("[gpu]\nbackend = \"nvenc\"", false),
            Ok(Some(GpuConfig {
                backend: GpuBackend::Nvenc,
                device: 0,
                driver_dir: None,
                preset: Some("p1".into()),
                sessions: 20,
            }))
        );
        // software (--dev): no preset.
        assert_eq!(
            gpu(
                "[gpu]\nbackend = \"software\"\ndevice = 15\nsessions = 1",
                true
            ),
            Ok(Some(GpuConfig {
                backend: GpuBackend::Software,
                device: 15,
                driver_dir: None,
                preset: None,
                sessions: 1,
            }))
        );
        // A driver directory: absolute, holding libcuda.so.1 and no libc.so.6.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("libcuda.so.1"), b"").unwrap();
        let d = dir.path().display();
        let every = format!(
            "[gpu]\nbackend = \"nvenc\"\ndevice = 3\ndriver_dir = \"{d}\"\npreset = \"p7\"\nsessions = 1024"
        );
        assert_eq!(
            gpu(&every, false),
            Ok(Some(GpuConfig {
                backend: GpuBackend::Nvenc,
                device: 3,
                driver_dir: Some(dir.path().to_path_buf()),
                preset: Some("p7".into()),
                sessions: 1024,
            }))
        );

        // The refusals, each as the Interfaces word it.
        let cases: &[(&str, bool, String)] = &[
            ("[gpu]\ndevice = 0", true, r#"[gpu] needs backend: "nvenc" or "software""#.into()),
            ("[gpu]\nbackend = \"cuda\"", true, r#"[gpu] backend is "cuda"; it must be "nvenc" or "software""#.into()),
            ("[gpu]\nbackend = 1", true, r#"[gpu] backend is 1; it must be "nvenc" or "software""#.into()),
            ("[gpu]\nbackend = \"software\"", false, r#"[gpu] backend = "software" is a stand-in for tests, and needs --dev"#.into()),
            ("[gpu]\nbackend = \"nvenc\"\ndevice = 16", true, "[gpu] device is 16; it must be an integer from 0 to 15".into()),
            ("[gpu]\nbackend = \"nvenc\"\ndevice = -1", true, "[gpu] device is -1; it must be an integer from 0 to 15".into()),
            ("[gpu]\nbackend = \"nvenc\"\ndevice = \"0\"", true, r#"[gpu] device is "0"; it must be an integer from 0 to 15"#.into()),
            ("[gpu]\nbackend = \"software\"\nsessions = 0", true, "[gpu] sessions is 0; it must be an integer from 1 to 1024".into()),
            ("[gpu]\nbackend = \"software\"\nsessions = 1025", true, "[gpu] sessions is 1025; it must be an integer from 1 to 1024".into()),
            ("[gpu]\nbackend = \"nvenc\"\npreset = \"p8\"", true, r#"[gpu] preset is "p8"; it must be "p1" to "p7""#.into()),
            ("[gpu]\nbackend = \"nvenc\"\npreset = \"P1\"", true, r#"[gpu] preset is "P1"; it must be "p1" to "p7""#.into()),
            ("[gpu]\nbackend = \"nvenc\"\ndriver_dir = \"lib\"", true, r#"[gpu] driver_dir is "lib"; it must be an absolute path to a directory"#.into()),
            ("[gpu]\nbackend = \"nvenc\"\ndriver_dir = \"/nonexistent/salsa-nvidia\"", true, r#"[gpu] driver_dir is "/nonexistent/salsa-nvidia"; it must be an absolute path to a directory"#.into()),
            ("[gpu]\nbackend = \"software\"\npreset = \"p1\"", true, r#"[gpu] preset and driver_dir apply to backend = "nvenc""#.into()),
            (&format!("[gpu]\nbackend = \"software\"\ndriver_dir = \"{d}\""), true, r#"[gpu] preset and driver_dir apply to backend = "nvenc""#.into()),
            ("[gpu]\nbackend = \"software\"\nengines = 2", true, "[gpu] has no key engines".into()),
            ("[gpu]\nbackend = \"nvenc\"\nengines = 2", true, "[gpu] has no key engines".into()),
        ];
        for (text, dev, want) in cases {
            assert_eq!(&refused(text, *dev), want, "{text}");
        }
        // The driver directory's files.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            refused(
                &format!(
                    "[gpu]\nbackend = \"nvenc\"\ndriver_dir = \"{}\"",
                    empty.path().display()
                ),
                false
            ),
            format!(
                "[gpu] driver_dir {} holds no libcuda.so.1",
                empty.path().display()
            )
        );
        // A file is no directory, whatever it holds.
        let file = dir.path().join("libcuda.so.1");
        assert_eq!(
            refused(
                &format!(
                    "[gpu]\nbackend = \"nvenc\"\ndriver_dir = \"{}\"",
                    file.display()
                ),
                false
            ),
            format!(
                "[gpu] driver_dir is \"{}\"; it must be an absolute path to a directory",
                file.display()
            )
        );
        // salsa gpu's --driver-dir is checked the same way, under its own name.
        assert_eq!(
            check_driver_dir("salsa gpu: --driver-dir", Path::new("lib")),
            Err(
                r#"salsa gpu: --driver-dir is "lib"; it must be an absolute path to a directory"#
                    .into()
            )
        );
        assert_eq!(
            check_driver_dir("salsa gpu: --driver-dir", dir.path()),
            Ok(())
        );
        std::fs::write(dir.path().join("libc.so.6"), b"").unwrap();
        assert_eq!(
            check_driver_dir("salsa gpu: --driver-dir", dir.path()),
            Err(format!(
                "salsa gpu: --driver-dir {d} holds libc.so.6: it must hold the NVIDIA driver's libraries alone"
            ))
        );
        assert_eq!(
            refused(&every, false),
            format!(
                "[gpu] driver_dir {d} holds libc.so.6: it must hold the NVIDIA driver's libraries alone"
            )
        );

        // [cgroups.broker]: its defaults and the other classes' ranges and messages.
        let classes = |text: &str| check(Some(text), state, &user, false).map(|s| s.classes);
        assert_eq!(
            classes("").unwrap().broker,
            ClassLimits {
                memory_max_mib: 2048,
                pids_max: 256,
                cpu_percent: 400
            }
        );
        assert_eq!(
            classes("[cgroups.broker]\nmemory_max_mib = 4096\npids_max = 512\ncpu_percent = 800")
                .unwrap()
                .broker,
            ClassLimits {
                memory_max_mib: 4096,
                pids_max: 512,
                cpu_percent: 800
            }
        );
        assert_eq!(
            classes("[cgroups.broker]\nmemory_max_mib = 8"),
            Err(
                "[cgroups.broker] memory_max_mib is 8; it must be an integer from 16 to 65536"
                    .into()
            )
        );
        assert_eq!(
            classes("[cgroups.desktop]\npids_max = 32"),
            Err("[cgroups] has no class desktop: terminal, agent, full, lean, frame, encode or broker".into())
        );

        // The order: [cgroups], then [gpu], then [compartments] and root.
        let both = "[cgroups.broker]\npids_max = 1\n[gpu]\nbackend = \"cuda\"";
        assert!(refused(both, true).starts_with("[cgroups.broker]"));
        let gpu_first = "[gpu]\nbackend = \"software\"\n[compartments]\nuser = 5";
        assert!(refused(gpu_first, false).starts_with("[gpu] backend = \"software\""));
        // Login mode refuses the stand-in before anything about root.
        assert!(
            check(Some("[gpu]\nbackend = \"software\""), state, &root(), false)
                .unwrap_err()
                .starts_with("[gpu] backend = \"software\"")
        );
    }

    /// A desktop session's three tables, `[cgroups.full]`, `[cgroups.frame]`
    /// and `[cgroups.encode]`: their defaults, their ranges and messages, and the unknown-class
    /// message that names them.
    #[test]
    fn config_full_session_classes() {
        let state = Path::new("/var/lib/salsa");
        let user = Fake {
            euid: 1000,
            ..root()
        };
        let classes = |text: &str| check(Some(text), state, &user, false).map(|s| s.classes);
        let defaults = Classes::default();
        let limits = |memory_max_mib, pids_max, cpu_percent| ClassLimits {
            memory_max_mib,
            pids_max,
            cpu_percent,
        };
        assert_eq!(defaults.full, limits(128, 32, 100));
        assert_eq!(defaults.frame, limits(384, 16, 100));
        assert_eq!(defaults.encode, limits(1024, 16, 200));
        assert_eq!(defaults.frame.memory_max(), 402_653_184);
        assert_eq!(defaults.encode.memory_max(), 1_073_741_824);
        // Each process of a full session takes its own table.
        use salsa_ipc::control::{ProcessKind, SessionClass};
        assert_eq!(defaults.of(SessionClass::Full), defaults.full);
        for (kind, want) in [
            (ProcessKind::Adapter, defaults.full),
            (ProcessKind::Frame, defaults.frame),
            (ProcessKind::Encode, defaults.encode),
        ] {
            assert_eq!(defaults.of_process(SessionClass::Full, kind), want);
        }
        // Overrides, each table on its own.
        let set = classes(
            "[cgroups.full]\nmemory_max_mib = 64\n\n[cgroups.frame]\npids_max = 8\n\n\
             [cgroups.encode]\ncpu_percent = 6400",
        )
        .unwrap();
        assert_eq!(set.full, limits(64, 32, 100));
        assert_eq!(set.frame, limits(384, 8, 100));
        assert_eq!(set.encode, limits(1024, 16, 6400));
        assert_eq!(
            (set.terminal, set.agent),
            (defaults.terminal, defaults.agent)
        );
        // The ranges and messages, for each.
        for class in ["full", "frame", "encode"] {
            for (key, low, high) in [
                ("memory_max_mib", 16, 65536),
                ("pids_max", 8, 4096),
                ("cpu_percent", 5, 6400),
            ] {
                for bad in [low - 1, high + 1] {
                    assert_eq!(
                        classes(&format!("[cgroups.{class}]\n{key} = {bad}")),
                        Err(format!(
                            "[cgroups.{class}] {key} is {bad}; it must be an integer from {low} to {high}"
                        ))
                    );
                }
            }
            assert_eq!(
                classes(&format!("[cgroups.{class}]\nmemory = 64")),
                Err(format!("[cgroups.{class}] has no key memory"))
            );
        }
        assert_eq!(
            classes("[cgroups.video]\npids_max = 32"),
            Err(
                "[cgroups] has no class video: terminal, agent, full, lean, frame, encode or broker".into()
            )
        );
    }

    #[test]
    fn cgroups_config_is_checked() {
        let state = Path::new("/var/lib/salsa");
        let user = Fake {
            euid: 1000,
            ..root()
        };
        let classes = |text: &str| check(Some(text), state, &user, false).map(|s| s.classes);
        // The defaults: no table, an empty one, or no config.
        let defaults = Classes::default();
        assert_eq!(defaults.terminal.memory_max_mib, 128);
        assert_eq!(defaults.agent.memory_max_mib, 256);
        for class in [defaults.terminal, defaults.agent] {
            assert_eq!((class.pids_max, class.cpu_percent), (32, 100));
        }
        // The defaults for a desktop session's three processes.
        assert_eq!(
            [defaults.full, defaults.frame, defaults.encode].map(|c| (
                c.memory_max_mib,
                c.pids_max,
                c.cpu_percent
            )),
            [(128, 32, 100), (384, 16, 100), (1024, 16, 200)]
        );
        assert_eq!(classes(""), Ok(defaults));
        assert_eq!(classes("[cgroups]"), Ok(defaults));
        assert_eq!(classes("[cgroups.agent]"), Ok(defaults));
        assert_eq!(
            check(None, state, &user, false).map(|s| s.classes),
            Ok(defaults)
        );
        // Overrides, per class.
        let set = classes("[cgroups.terminal]\ncpu_percent = 10\npids_max = 12\n\n[cgroups.agent]\nmemory_max_mib = 16")
            .unwrap();
        assert_eq!(
            set.terminal,
            ClassLimits {
                memory_max_mib: 128,
                pids_max: 12,
                cpu_percent: 10
            }
        );
        assert_eq!(set.agent.memory_max_mib, 16);
        assert_eq!(set.agent.pids_max, 32);
        // Each range's ends, and one past them.
        for (key, low, high) in [
            ("memory_max_mib", 16, 65536),
            ("pids_max", 8, 4096),
            ("cpu_percent", 5, 6400),
        ] {
            for class in ["terminal", "agent", "full", "lean", "frame", "encode"] {
                for ok in [low, high] {
                    assert!(classes(&format!("[cgroups.{class}]\n{key} = {ok}")).is_ok());
                }
                for bad in [low - 1, high + 1] {
                    assert_eq!(
                        classes(&format!("[cgroups.{class}]\n{key} = {bad}")),
                        Err(format!(
                            "[cgroups.{class}] {key} is {bad}; it must be an integer from {low} to {high}"
                        ))
                    );
                }
            }
        }
        // Values print as TOML.
        assert_eq!(
            classes("[cgroups.terminal]\ncpu_percent = \"50\""),
            Err(
                "[cgroups.terminal] cpu_percent is \"50\"; it must be an integer from 5 to 6400"
                    .into()
            )
        );
        assert_eq!(
            classes("[cgroups.agent]\npids_max = 1.5"),
            Err("[cgroups.agent] pids_max is 1.5; it must be an integer from 8 to 4096".into())
        );
        assert_eq!(
            classes("[cgroups.terminal]\nmemory_max = 64"),
            Err("[cgroups.terminal] has no key memory_max".into())
        );
        assert_eq!(
            classes("[cgroups.desktop]\npids_max = 32"),
            Err(
                "[cgroups] has no class desktop: terminal, agent, full, lean, frame, encode or broker"
                    .into()
            )
        );
        assert_eq!(
            classes("cgroups = 3"),
            Err(
                "[cgroups] must be a table of classes: terminal, agent, full, lean, frame, encode or broker"
                    .into()
            )
        );
        // [cgroups] is checked first, and as root too.
        assert_eq!(
            check(Some("[cgroups.desktop]\npids_max = 32"), state, &root(), false),
            Err(
                "[cgroups] has no class desktop: terminal, agent, full, lean, frame, encode or broker"
                    .into()
            )
        );
        // Text that isn't TOML is the edge's to refuse.
        assert_eq!(classes("[cgroups"), Ok(defaults));
        // Both modes, and the dialer's parse, accept the table.
        let dir = tempfile::tempdir().unwrap();
        let text = format!(
            "[cgroups.terminal]\npids_max = 12\n\n[cgroups.agent]\ncpu_percent = 50\n\n{TARGET}"
        );
        Config::parse(&text, dir.path()).unwrap();
        let path = dir.path().join("salsa.toml");
        std::fs::write(&path, &text).unwrap();
        Config::load_targets(&path).unwrap();
        Config::load_mode(&path, crate::config::Mode::Dev).unwrap();
    }

    #[test]
    fn compartments_config_is_checked() {
        let state = Path::new("/var/lib/salsa");
        let good = "[compartments]\nuser = \"salsa\"\nadapter_uids = \"200000-209999\"";
        let enabled = Compartments {
            user: "salsa".into(),
            uid: 990,
            gid: 985,
            adapter_uids: (200_000, 209_999),
        };
        assert_eq!(
            check(Some(good), state, &root(), false),
            Ok(Serve {
                classes: Classes::default(),
                compartments: Some(enabled.clone()),
                gpu: None,
            })
        );
        // Its keys and forms, before root or not.
        let user = Fake {
            euid: 1000,
            ..root()
        };
        let form = |text: &str| {
            let err = check(Some(text), state, &user, false).unwrap_err();
            assert_eq!(
                check(Some(text), state, &root(), false).unwrap_err(),
                err,
                "{text}"
            );
            err
        };
        assert_eq!(
            form("[compartments]\nuser = \"salsa\""),
            "[compartments] needs both user and adapter_uids"
        );
        assert_eq!(
            form("[compartments]\nadapter_uids = \"200000-200001\""),
            "[compartments] needs both user and adapter_uids"
        );
        assert_eq!(
            form(&format!("{good}\nuids = 5")),
            "[compartments] has no key uids"
        );
        for bad in [
            "\"70000\"",
            "\"300000-200000\"",
            "\"100-2000\"",
            "\"999-2000\"",
            "\"200000-4294967295\"",
            "\"200000-\"",
            "\"-200000\"",
            "\"x\"",
            "200000",
        ] {
            assert_eq!(
                form(&format!(
                    "[compartments]\nuser = \"salsa\"\nadapter_uids = {bad}"
                )),
                format!(
                    "[compartments] adapter_uids is {bad}; it must be a range FIRST-LAST of uids \
                     from 1000 to 4294967294"
                )
            );
        }
        for ok in ["1000-1000", "4294967294-4294967294", "1000-4294967294"] {
            let text = format!("[compartments]\nuser = \"salsa\"\nadapter_uids = \"{ok}\"");
            assert!(check(Some(&text), state, &root(), false).is_ok(), "{ok}");
        }
        // Root or not.
        assert_eq!(
            check(Some(good), state, &user, false),
            Err(
                "[compartments] gives each adapter a uid of its own, which needs salsa serve to \
                 run as root; it runs as uid 1000"
                    .into()
            )
        );
        let root_needs = "salsa serve runs as root, so the config needs [compartments] with user \
            and adapter_uids: only the supervisor runs as root";
        assert_eq!(check(None, state, &root(), false), Err(root_needs.into()));
        assert_eq!(
            check(
                Some("[cgroups.agent]\npids_max = 32"),
                state,
                &root(),
                false
            ),
            Err(root_needs.into())
        );
        assert_eq!(
            check(None, state, &user, false),
            Ok(Serve {
                classes: Classes::default(),
                compartments: None,
                gpu: None
            })
        );
        // The account.
        let with_user = |name: &str, uids: &str| {
            format!("[compartments]\nuser = \"{name}\"\nadapter_uids = \"{uids}\"")
        };
        assert_eq!(
            check(
                Some(&with_user("nosuch", "200000-200999")),
                state,
                &root(),
                false
            ),
            Err("[compartments] user nosuch isn't an account on this host".into())
        );
        assert_eq!(
            check(
                Some(&with_user("root", "200000-200999")),
                state,
                &root(),
                false
            ),
            Err("[compartments] user root is uid 0; it must be an unprivileged account".into())
        );
        // The range against the account: its uid first, else its gid.
        // A range below the account's ids holds neither.
        assert!(
            check(
                Some(&with_user("salsa", "1000-200000")),
                state,
                &root(),
                false
            )
            .is_ok()
        );
        let host = Fake {
            accounts: vec![("salsa", 5000, 6000)],
            owner: Some(5000),
            ..root()
        };
        assert_eq!(
            check(Some(&with_user("salsa", "4000-7000")), state, &host, false),
            Err("[compartments] adapter_uids 4000-7000 holds 5000, user salsa's uid or gid".into())
        );
        assert_eq!(
            check(Some(&with_user("salsa", "5500-7000")), state, &host, false),
            Err("[compartments] adapter_uids 5500-7000 holds 6000, user salsa's uid or gid".into())
        );
        assert_eq!(
            check(Some(&with_user("salsa", "4000-4999")), state, &host, false)
                .map(|s| s.compartments.is_some()),
            Ok(true)
        );
        // The state directory.
        let missing = Fake {
            owner: None,
            ..root()
        };
        assert_eq!(
            check(Some(good), state, &missing, false),
            Err(
                "the state directory /var/lib/salsa doesn't exist; with [compartments], make it \
                 for user salsa first: install -d -o salsa -m 0700 /var/lib/salsa"
                    .into()
            )
        );
        let roots = Fake {
            owner: Some(0),
            ..root()
        };
        assert_eq!(
            check(Some(good), state, &roots, false),
            Err(
                "the state directory /var/lib/salsa belongs to uid 0; with [compartments] it must \
                 belong to user salsa (uid 990): chown -R salsa /var/lib/salsa"
                    .into()
            )
        );
        // The edge, in both modes, and the dialer accept the table.
        let dir = tempfile::tempdir().unwrap();
        let text = format!("{good}\n\n{TARGET}");
        Config::parse(&text, dir.path()).unwrap();
        let path = dir.path().join("salsa.toml");
        std::fs::write(&path, &text).unwrap();
        Config::load_targets(&path).unwrap();
    }
}
