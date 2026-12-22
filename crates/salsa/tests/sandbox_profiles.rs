//! Every process's profile, built by the process's own builder for given inputs: the one
//! `salsa-dev sandbox` calls too.

use std::collections::BTreeSet;
use std::path::PathBuf;

use salsa_sandbox::seccomp::{Action, Arch, adapter_table};
use salsa_sandbox::{
    AccessFs, AccessNet, BitFlags, Capabilities, Process, Profile, RESOLVER_FILES, Scope, all_fs,
};

/// A state directory as a running server leaves it, a web root and a file witness.
struct Inputs {
    _dir: tempfile::TempDir,
    state: PathBuf,
    web: PathBuf,
    witness: PathBuf,
}

fn inputs() -> Inputs {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let state = root.join("state");
    for sub in ["keys/vault", "tls", "spool", "anchors"] {
        std::fs::create_dir_all(state.join(sub)).unwrap();
    }
    for file in [
        "salsa.db",
        "salsa.db-wal",
        "salsa.db-shm",
        "keys/ssh-user-ca",
    ] {
        std::fs::write(state.join(file), "").unwrap();
    }
    let web = root.join("web");
    std::fs::create_dir(&web).unwrap();
    let witness = root.join("witness.jsonl");
    std::fs::write(&witness, "").unwrap();
    Inputs {
        _dir: dir,
        state,
        web,
        witness,
    }
}

/// The resolver's files that exist here, as rules name them.
fn resolver() -> Vec<(PathBuf, BitFlags<AccessFs>)> {
    RESOLVER_FILES
        .iter()
        .filter_map(|f| salsa_sandbox::resolver_rule(std::path::Path::new(f)))
        .map(|p| (p, AccessFs::ReadFile.into()))
        .collect()
}

fn rules(p: &Profile) -> BTreeSet<(PathBuf, u64)> {
    p.landlock
        .rules
        .iter()
        .map(|r| (r.path.clone(), r.access.bits()))
        .collect()
}

fn want_rules(rules: Vec<(PathBuf, BitFlags<AccessFs>)>) -> BTreeSet<(PathBuf, u64)> {
    rules.into_iter().map(|(p, a)| (p, a.bits())).collect()
}

fn table(p: &Profile) -> BTreeSet<(&'static str, Action)> {
    p.seccomp.iter().copied().collect()
}

fn kills(names: &[&'static str]) -> Vec<(&'static str, Action)> {
    names.iter().map(|n| (*n, Action::Kill)).collect()
}

/// Starting a program or a process.
fn programs() -> Vec<(&'static str, Action)> {
    let mut t = kills(&["execve", "execveat"]);
    t.push(("clone", Action::KillUnlessThread));
    if Arch::current() == Some(Arch::X86_64) {
        t.extend(kills(&["fork", "vfork"]));
    }
    t
}

const MOUNTS: [&str; 11] = [
    "mount",
    "umount2",
    "pivot_root",
    "chroot",
    "open_tree",
    "move_mount",
    "fsopen",
    "fsconfig",
    "fsmount",
    "fspick",
    "mount_setattr",
];

/// The kernel-surface group.
const KERNEL: [&str; 21] = [
    "bpf",
    "perf_event_open",
    "userfaultfd",
    "io_uring_setup",
    "io_uring_enter",
    "io_uring_register",
    "keyctl",
    "add_key",
    "request_key",
    "init_module",
    "finit_module",
    "delete_module",
    "kexec_load",
    "kexec_file_load",
    "reboot",
    "swapon",
    "swapoff",
    "acct",
    "quotactl",
    "name_to_handle_at",
    "open_by_handle_at",
];

fn scopes() -> BitFlags<Scope> {
    Scope::AbstractUnixSocket | Scope::Signal
}

fn exe() -> PathBuf {
    std::fs::read_link("/proc/self/exe").unwrap()
}

/// The edge's, with `--web-root` (`Some`) or with the built-in web client (`None`).
fn edge(i: &Inputs, web: Option<&std::path::Path>) -> Profile {
    salsa_edge::sandbox::edge_profile(
        &i.state,
        Some(&i.state.join("salsa.db")),
        web,
        std::slice::from_ref(&i.witness),
        None,
    )
    .unwrap()
}

#[test]
fn sandbox_profiles_follow_the_tables() {
    let i = inputs();
    let all: BTreeSet<_> = [
        "socket",
        "connect",
        "bind",
        "listen",
        "accept",
        "accept4",
        "execve",
        "execveat",
        "clone",
        "fork",
        "vfork",
        "unshare",
        "pidfd_getfd",
    ]
    .into_iter()
    .collect();

    // The supervisor's, which is the tree's.
    let program = exe();
    let sup = salsa_supervisor::sandbox::profile(&program, false).unwrap();
    assert_eq!(sup.process, Process::Supervisor);
    assert!(sup.dumpable && !sup.namespaces);
    assert_eq!(sup.capabilities, Capabilities::None);
    assert_eq!(
        salsa_supervisor::sandbox::profile(&program, true)
            .unwrap()
            .capabilities,
        Capabilities::SetuidSetgidKill
    );
    assert_eq!(
        sup.landlock.fs,
        AccessFs::Execute
            | AccessFs::MakeChar
            | AccessFs::MakeBlock
            | AccessFs::MakeFifo
            | AccessFs::MakeSock
            | AccessFs::MakeSym
    );
    assert_eq!(sup.landlock.net, AccessNet::BindTcp);
    assert_eq!(sup.landlock.scopes, scopes());
    let interp = salsa_sandbox::elf::interpreter(&program)
        .unwrap()
        .expect("the tests are linked dynamically");
    assert_eq!(
        rules(&sup),
        want_rules(vec![
            (program.clone(), AccessFs::Execute.into()),
            (
                std::fs::canonicalize(&interp).unwrap(),
                AccessFs::Execute.into()
            ),
        ])
    );
    let mut tree = kills(&["ptrace", "process_vm_readv", "process_vm_writev", "setns"]);
    tree.extend(kills(&MOUNTS));
    tree.extend(kills(&KERNEL));
    tree.push(("socket", Action::KillUnusualSocket));
    tree.push(("clone3", Action::Enosys));
    assert_eq!(table(&sup), tree.into_iter().collect());
    // What some child needs isn't killed tree-wide.
    for (name, _) in &sup.seccomp {
        assert!(
            !all.contains(name) || *name == "socket",
            "the tree kills {name}"
        );
    }

    // The keys process's.
    let keys = salsa_keys::sandbox::profile(&i.state).unwrap();
    assert_eq!(keys.process, Process::Keys);
    assert!(!keys.dumpable && keys.namespaces);
    assert_eq!(keys.landlock.fs, all_fs());
    assert_eq!(
        keys.landlock.net,
        AccessNet::BindTcp | AccessNet::ConnectTcp
    );
    assert_eq!(keys.landlock.scopes, scopes());
    // It writes the vault at the edge's request, beneath keys/vault/ alone.
    assert_eq!(
        rules(&keys),
        want_rules(vec![(
            i.state.join("keys/vault"),
            AccessFs::ReadFile
                | AccessFs::ReadDir
                | AccessFs::WriteFile
                | AccessFs::Truncate
                | AccessFs::MakeReg
                | AccessFs::RemoveFile
        )])
    );
    let arch = Arch::current().unwrap();
    assert_eq!(table(&keys), adapter_table(arch).into_iter().collect());

    // The dialer's.
    let dialer = salsa_edge::dialer::sandbox::profile(Some(&i.state.join("salsa.db"))).unwrap();
    assert_eq!(dialer.process, Process::Dialer);
    assert!(dialer.dumpable && !dialer.namespaces);
    assert_eq!(dialer.capabilities, Capabilities::None);
    assert_eq!(dialer.landlock.fs, all_fs());
    assert_eq!(dialer.landlock.net, AccessNet::BindTcp);
    assert_eq!(dialer.landlock.scopes, scopes());
    let mut want = vec![
        (i.state.join("salsa.db"), AccessFs::ReadFile.into()),
        (i.state.join("salsa.db-wal"), AccessFs::ReadFile.into()),
        (
            i.state.join("salsa.db-shm"),
            AccessFs::ReadFile | AccessFs::WriteFile,
        ),
    ];
    want.extend(resolver());
    assert_eq!(rules(&dialer), want_rules(want));
    let mut t = programs();
    t.extend(kills(&[
        "unshare",
        "pidfd_getfd",
        "listen",
        "accept",
        "accept4",
    ]));
    t.push(("clone3", Action::Enosys));
    assert_eq!(table(&dialer), t.into_iter().collect());

    // The edge's; edge_profile_keeps_out_of_keys checks its rules.
    let e = edge(&i, Some(&i.web));
    assert!(rules(&e).iter().any(|(p, _)| p == &i.web));
    // Without --web-root the edge serves the client built into the binary, and no rule names a
    // web directory; the rest is the same.
    let built_in = edge(&i, None);
    assert!(rules(&built_in).iter().all(|(p, _)| !p.starts_with(&i.web)));
    let mut with_web = rules(&built_in);
    with_web.insert((
        i.web.clone(),
        (AccessFs::ReadFile | AccessFs::ReadDir).bits(),
    ));
    assert_eq!(with_web, rules(&e));
    assert_eq!(table(&built_in), table(&e));
    assert_eq!(e.process, Process::Edge);
    assert!(e.dumpable && !e.namespaces);
    assert_eq!(e.landlock.fs, all_fs());
    assert_eq!(e.landlock.net, AccessNet::BindTcp);
    assert_eq!(e.landlock.scopes, scopes());
    let mut t = programs();
    t.extend(kills(&["unshare", "pidfd_getfd", "listen"]));
    t.push(("clone3", Action::Enosys));
    assert_eq!(table(&e), t.into_iter().collect());

    // The adapter's: no file, no TCP, its own table.
    let adapter = salsa_adapter::sandbox::profile().unwrap();
    assert_eq!(adapter.process, Process::Adapter);
    assert!(!adapter.dumpable && adapter.namespaces);
    assert_eq!(adapter.landlock.fs, all_fs());
    assert_eq!(
        adapter.landlock.net,
        AccessNet::BindTcp | AccessNet::ConnectTcp
    );
    assert_eq!(adapter.landlock.scopes, scopes());
    assert!(adapter.landlock.rules.is_empty());
    assert_eq!(table(&adapter), adapter_table(arch).into_iter().collect());

    // A desktop session's display processes: the adapter's in every
    // setting, only the process differs.
    let frame = salsa_frame::sandbox::profile().unwrap();
    let encode = salsa_encode::sandbox::profile().unwrap();
    assert_eq!(frame.process, Process::Frame);
    assert_eq!(encode.process, Process::Encode);
    for p in [&frame, &encode] {
        assert_eq!(
            (p.dumpable, p.namespaces, p.capabilities),
            (adapter.dumpable, adapter.namespaces, adapter.capabilities)
        );
        assert_eq!(p.landlock, adapter.landlock);
        assert_eq!(p.seccomp, adapter.seccomp);
    }

    // `salsa rdp probe` applies the adapter's profile to itself: the same
    // in every setting, under its own name.
    let probe = salsa_sandbox::contained(Process::Probe).unwrap();
    assert_eq!(probe.process, Process::Probe);
    assert_eq!(Process::Probe.name(), "probe");
    assert_eq!(
        (probe.dumpable, probe.namespaces, probe.capabilities),
        (adapter.dumpable, adapter.namespaces, adapter.capabilities)
    );
    assert_eq!(probe.landlock, adapter.landlock);
    assert_eq!(probe.seccomp, adapter.seccomp);

    // An agent run's runner (Agents in the app): the adapter's in every setting, under its own name. Its
    // seccomp table kills socket and connect: it reaches nothing but the edge.
    let runner = salsa_edge::runner::profile().unwrap();
    assert_eq!(runner.process, Process::Runner);
    assert_eq!(Process::Runner.name(), "agent-run");
    assert_eq!(
        (runner.dumpable, runner.namespaces, runner.capabilities),
        (adapter.dumpable, adapter.namespaces, adapter.capabilities)
    );
    assert_eq!(runner.landlock, adapter.landlock);
    assert_eq!(runner.seccomp, adapter.seccomp);
    let runner_table = table(&runner);
    for call in ["socket", "connect"] {
        assert!(runner_table.contains(&(call, Action::Kill)), "{call}");
    }

    // The description: the same for the same inputs; the digest changes with any rule or entry.
    let profiles = [sup, keys, dialer, e, adapter, frame, encode];
    let digests: BTreeSet<String> = profiles.iter().map(Profile::digest).collect();
    assert_eq!(
        digests.len(),
        profiles.len(),
        "each process's profile differs"
    );
    for p in &profiles {
        let text = p.description();
        assert!(
            text.contains(&format!("process {}\n", p.process.name())),
            "{text}"
        );
        let lines: Vec<&str> = text.lines().collect();
        let mut sorted = lines.clone();
        sorted.sort();
        assert_eq!(lines, sorted, "sorted");
        assert!(p.digest().len() == 16 && p.digest().chars().all(|c| c.is_ascii_hexdigit()));
    }
    assert_eq!(
        edge(&i, Some(&i.web)).description(),
        edge(&i, Some(&i.web)).description(),
        "the same inputs, the same text"
    );
    assert_eq!(
        salsa_keys::sandbox::profile(&i.state).unwrap().digest(),
        salsa_keys::sandbox::profile(&i.state).unwrap().digest()
    );
    let base = edge(&i, Some(&i.web));
    assert_ne!(
        edge(&i, None).digest(),
        base.digest(),
        "the web root is in the digest"
    );
    let mut changed = base.clone();
    changed.landlock.rules[0].access = AccessFs::ReadFile.into();
    assert_ne!(changed.digest(), base.digest(), "a rule's rights");
    let mut changed = base.clone();
    changed.landlock.rules.pop();
    assert_ne!(changed.digest(), base.digest(), "a rule fewer");
    let mut changed = base.clone();
    changed.seccomp.push(("accept", Action::Kill));
    assert_ne!(changed.digest(), base.digest(), "an entry more");
    let mut changed = base.clone();
    changed.seccomp[0].1 = Action::Enosys;
    assert_ne!(changed.digest(), base.digest(), "an entry's action");
    // A missing input gets no rule: the witness file, deleted.
    std::fs::remove_file(&i.witness).unwrap();
    assert_eq!(
        edge(&i, Some(&i.web)).landlock.rules.len(),
        base.landlock.rules.len() - 1
    );
    assert_ne!(edge(&i, Some(&i.web)).digest(), base.digest());
}

/// The GPU broker's profile is the adapter's under its own name; for nvenc,
/// plus the driver's rules alone: read on the directories of the driver's libraries (`driver_dir`
/// and its entries' resolved targets' directories, or the loader's directories when it is unset),
/// read, write and device ioctls on the NVIDIA device nodes that exist, and read on
/// `/proc/driver/nvidia` if it exists. Its seccomp table is the adapter's.
#[test]
fn broker_profile_is_contained_with_the_driver_rules() {
    use salsa_broker::sandbox::{GLIBC_STUBS, LOADER_DIRS, OWN_PROC_READS, glibc_stubs, profile};
    use salsa_ipc::control::GpuBackend;
    let arch = Arch::required().unwrap();
    let adapter = salsa_adapter::sandbox::profile().unwrap();
    let same_as_adapter = |p: &Profile| {
        assert_eq!(p.process, Process::Broker);
        assert_eq!(Process::Broker.name(), "broker");
        assert_eq!(
            (p.dumpable, p.namespaces, p.capabilities),
            (false, true, Capabilities::None)
        );
        assert_eq!(p.landlock.fs, all_fs());
        assert_eq!(p.landlock.net, AccessNet::BindTcp | AccessNet::ConnectTcp);
        assert_eq!(p.landlock.scopes, scopes());
    };
    // The software stand-in's seccomp table is the adapter's; nvenc's is the adapter's with the
    // driver's changes (the log's Decisions): socket kills unless AF_UNIX, bind and
    // listen are allowed (libcuda's abstract socket, in the broker's own network namespace),
    // connect returns ENOSYS (libcuda's look for an MPS daemon), and so does a clone that starts
    // a process (libcuda's spawn of nvidia-modprobe). No other entry changes, so execve, fork,
    // vfork, accept, ptrace and the mounts still kill.
    let adapter_seccomp: BTreeSet<(&'static str, Action)> =
        adapter_table(arch).into_iter().collect();
    assert_eq!(adapter_seccomp, table(&adapter));
    let mut nvenc_seccomp = adapter_seccomp.clone();
    for (gone, now) in [
        (
            ("socket", Action::Kill),
            Some(("socket", Action::KillUnlessUnix)),
        ),
        (("bind", Action::Kill), None),
        (("listen", Action::Kill), None),
        (("connect", Action::Kill), Some(("connect", Action::Enosys))),
        (
            ("clone", Action::KillUnlessThread),
            Some(("clone", Action::EnosysUnlessThread)),
        ),
    ] {
        assert!(nvenc_seccomp.remove(&gone), "{gone:?}");
        nvenc_seccomp.extend(now);
    }
    for kept in [
        "execve", "execveat", "accept", "accept4", "ptrace", "mount", "unshare", "setns",
    ] {
        assert!(nvenc_seccomp.contains(&(kept, Action::Kill)), "{kept}");
    }
    // The software stand-in: the adapter's, with no rule.
    let software = profile(GpuBackend::Software, 0, None).unwrap();
    same_as_adapter(&software);
    assert_eq!(table(&software), adapter_seccomp);
    assert!(software.landlock.rules.is_empty());
    assert_eq!(
        // Its name and its place in the OOM killer's order alone differ: the broker, which many
        // sessions share, is picked after a session's own processes.
        software
            .description()
            .replace("process broker", "process adapter")
            .replace("oom_score_adj 300", "oom_score_adj 500"),
        adapter.description()
    );

    // nvenc with a driver directory of symlinks into another directory, as a GPU host's can be.
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let driver = root.join("salsa-nvidia");
    let libs = root.join("lib");
    std::fs::create_dir_all(&driver).unwrap();
    std::fs::create_dir_all(&libs).unwrap();
    for lib in ["libcuda.so.580.95.05", "libnvidia-encode.so.580.95.05"] {
        std::fs::write(libs.join(lib), b"").unwrap();
    }
    std::os::unix::fs::symlink(
        libs.join("libcuda.so.580.95.05"),
        driver.join("libcuda.so.1"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        libs.join("libnvidia-encode.so.580.95.05"),
        driver.join("libnvidia-encode.so.1"),
    )
    .unwrap();
    let nvenc = profile(GpuBackend::Nvenc, 2, Some(&driver)).unwrap();
    same_as_adapter(&nvenc);
    assert_eq!(table(&nvenc), nvenc_seccomp);
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let device = AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::IoctlDev;
    let existing = |path: &str, access: BitFlags<AccessFs>| {
        std::fs::canonicalize(path).ok().map(|p| (p, access))
    };
    let driver_rules = |libraries: Vec<(PathBuf, BitFlags<AccessFs>)>| {
        let mut want = libraries;
        for node in [
            "/dev/nvidiactl",
            "/dev/nvidia-uvm",
            "/dev/nvidia-uvm-tools",
            "/dev/nvidia2",
        ] {
            want.extend(existing(node, device));
        }
        want.extend(existing("/proc/driver/nvidia", read));
        // The broker's own /proc/self files, unresolved.
        for file in OWN_PROC_READS {
            want.push((
                PathBuf::from("/proc/self").join(file),
                AccessFs::ReadFile.into(),
            ));
        }
        // The C library's stubs that the driver's libraries name, beside this process's libc.
        for stub in glibc_stubs() {
            want.extend(existing(stub.to_str().unwrap(), AccessFs::ReadFile.into()));
        }
        want_rules(want)
    };
    assert_eq!(
        rules(&nvenc),
        driver_rules(vec![(driver.clone(), read), (libs.clone(), read)])
    );
    // Only these: no rule beyond the driver's (the device nodes and /proc/driver/nvidia are
    // absent on a machine without the driver, and get none).
    for rule in &nvenc.landlock.rules {
        let p = rule.path.to_string_lossy();
        assert!(
            rule.path == driver
                || rule.path == libs
                || p.starts_with("/dev/nvidia")
                || p == "/proc/driver/nvidia"
                || OWN_PROC_READS
                    .iter()
                    .any(|f| p == format!("/proc/self/{f}"))
                || GLIBC_STUBS
                    .iter()
                    .any(|n| rule.access == BitFlags::from(AccessFs::ReadFile) && p.ends_with(n)),
            "{}",
            rule.path.display()
        );
    }
    // Without driver_dir: the loader's directories that exist.
    let loader = profile(GpuBackend::Nvenc, 2, None).unwrap();
    same_as_adapter(&loader);
    assert_eq!(table(&loader), nvenc_seccomp);
    assert_eq!(
        rules(&loader),
        driver_rules(
            LOADER_DIRS
                .iter()
                .filter_map(|d| existing(d, read))
                .collect()
        )
    );
    // Each differs from the others, and from the adapter's.
    let digests: BTreeSet<String> = [&adapter, &software, &nvenc, &loader]
        .iter()
        .map(|p| p.digest())
        .collect();
    assert_eq!(digests.len(), 4);
}
