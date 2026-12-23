//! The supervisor's adapter handling, in-process, with a stand-in adapter
//! program and the test as the edge: it speaks the control channel itself.

use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_ipc::control::{FromSupervisor, ProcessKind, SessionClass, ToSupervisor};
use salsa_ipc::{Channel, IpcSocket};
use salsa_supervisor::Adapters;

const S1: &str = "s-000000000000000000000001";
const S2: &str = "s-000000000000000000000002";
const S3: &str = "s-000000000000000000000003";

fn python() -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join("python3"))
                .find(|p| p.is_file())
        })
        .expect("python3 is on PATH (the dev shell has it)")
}

/// A stand-in adapter: it records its start, its fds (by type), what fd 5 is open on and whether
/// for appending, its process group and its arguments in `DIR/SESSION.json`, then does what `DIR/SESSION.mode` says: `exit N`, `sigsys`
/// (it dies of SIGSYS, as seccomp would kill it), `traceable` (it lets any process of its uid
/// trace it, writes `DIR/SESSION.traceable`, and sleeps), or by default sleep for 30 s.
///
/// As a display process (`frame` or `encode`) it uses `DIR/SESSION.KIND.json` and
/// `.mode`, logs `SESSION KIND`, writes `KIND-ipc` on its fd 3, and the two talk over fd 4:
/// `salsa frame` sends `picture`, and `salsa encode` records what it reads as `picture`.
///
/// As `salsa replay` it reads fd 3 to its end, sends back as many bytes, and exits 0.
fn stand_in(dir: &Path) -> PathBuf {
    let script = dir.join("stand-in");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import fcntl, json, os, resource, signal, stat, sys, time\n\
             d = {dir:?}\n\
             if sys.argv[1] == 'replay':\n\
             \x20   import socket\n\
             \x20   s = socket.socket(fileno=3)\n\
             \x20   n = 0\n\
             \x20   while True:\n\
             \x20       b = s.recv(1 << 20)\n\
             \x20       if not b:\n\
             \x20           break\n\
             \x20       n += len(b)\n\
             \x20   s.sendall(b'v' * n)\n\
             \x20   sys.exit(0)\n\
             session = sys.argv[sys.argv.index('--session') + 1]\n\
             role = sys.argv[1]\n\
             name = session if role == 'adapter' else session + '.' + role\n\
             with open(os.path.join(d, 'started.log'), 'a') as f:\n\
             \x20   f.write((session if role == 'adapter' else session + ' ' + role) + '\\n')\n\
             def kind(fd):\n\
             \x20   try:\n\
             \x20       m = os.fstat(fd).st_mode\n\
             \x20   except OSError:\n\
             \x20       return None\n\
             \x20   return 'fifo' if stat.S_ISFIFO(m) else 'socket' if stat.S_ISSOCK(m) else 'other'\n\
             def target(fd):\n\
             \x20   try:\n\
             \x20       return os.readlink('/proc/self/fd/%d' % fd)\n\
             \x20   except OSError:\n\
             \x20       return None\n\
             env = open('/proc/self/environ', 'rb').read().split(b'\\0')\n\
             picture = None\n\
             if role != 'adapter':\n\
             \x20   os.write(3, (role + '-ipc').encode())\n\
             if role == 'frame':\n\
             \x20   os.write(4, b'picture')\n\
             if role == 'encode':\n\
             \x20   picture = os.read(4, 64).decode()\n\
             report = {{'fds': {{str(fd): kind(fd) for fd in range(64)}}, 'pid': os.getpid(),\n\
             \x20         'pgid': os.getpgrp(), 'argv': sys.argv[1:],\n\
             \x20         'stdio': [target(0), target(1)], 'fd5': target(5),\n\
             \x20         'fd5_append': kind(5) is not None and bool(fcntl.fcntl(5, fcntl.F_GETFL) & os.O_APPEND),\n\
             \x20         'env': [v.split(b'=')[0].decode() for v in env if v],\n\
             \x20         'tunables': os.environ.get('GLIBC_TUNABLES'), 'picture': picture}}\n\
             with open(os.path.join(d, name + '.json.tmp'), 'w') as f:\n\
             \x20   json.dump(report, f)\n\
             os.rename(os.path.join(d, name + '.json.tmp'), os.path.join(d, name + '.json'))\n\
             mode = 'sleep'\n\
             if os.path.exists(os.path.join(d, name + '.mode')):\n\
             \x20   mode = open(os.path.join(d, name + '.mode')).read().strip()\n\
             if mode.startswith('exit '):\n\
             \x20   sys.exit(int(mode[5:]))\n\
             if mode == 'sigsys':\n\
             \x20   resource.setrlimit(resource.RLIMIT_CORE, (0, 0))\n\
             \x20   os.kill(os.getpid(), signal.SIGSYS)\n\
             if mode == 'traceable':\n\
             \x20   import ctypes\n\
             \x20   ctypes.CDLL(None).prctl(0x59616d61, ctypes.c_ulong(-1), 0, 0, 0)\n\
             \x20   open(os.path.join(d, name + '.traceable'), 'w').close()\n\
             time.sleep(30)\n",
            python = python().display(),
            dir = dir.display().to_string(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// The names of the variables python3 sets itself, started with an empty environment.
fn interpreter_environment() -> Vec<String> {
    let out = std::process::Command::new(python())
        .env_clear()
        .args([
            "-I",
            "-c",
            "import sys; sys.stdout.buffer.write(open('/proc/self/environ', 'rb').read())",
        ])
        .output()
        .unwrap();
    out.stdout
        .split(|&b| b == 0)
        .filter(|v| !v.is_empty())
        .map(|v| String::from_utf8_lossy(v.split(|&b| b == b'=').next().unwrap()).into_owned())
        .collect()
}

/// Log lines, captured.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// Captures this thread's log lines until the guard drops. Every test installs one: a test
    /// that logs with no subscriber can leave a callsite disabled for the whole binary, and
    /// another test's capture then misses that line.
    fn start() -> (Self, tracing::subscriber::DefaultGuard) {
        let logs = Self::default();
        let writer = logs.clone();
        let guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .finish(),
        );
        (logs, guard)
    }
}

/// A supervisor in this process, and the edge's end of its control channel, after the hello.
async fn supervisor(dir: &Path) -> IpcSocket {
    let control = salsa_supervisor::in_process(Adapters::new(stand_in(dir))).unwrap();
    control.hello(Channel::Control).await.unwrap();
    control.send(&ToSupervisor::Ready).await.unwrap();
    control
}

async fn next(control: &IpcSocket) -> (FromSupervisor, Vec<OwnedFd>) {
    tokio::time::timeout(Duration::from_secs(10), control.recv_fds())
        .await
        .expect("the supervisor answers within 10 s")
        .unwrap()
        .expect("the control channel is open")
}

async fn spawn(control: &IpcSocket, session: &str, target: &str) -> (FromSupervisor, Vec<OwnedFd>) {
    control
        .send(&ToSupervisor::Spawn {
            session: session.into(),
            target: target.into(),
            owner: String::new(),
            recording: false,
            class: SessionClass::Terminal,
            gpu: false,
        })
        .await
        .unwrap();
    next(control).await
}

/// `Spawn` with `recording`, carrying `file` opened for appending.
async fn spawn_recording(
    control: &IpcSocket,
    session: &str,
    target: &str,
    file: &Path,
) -> (FromSupervisor, Vec<OwnedFd>) {
    use std::os::fd::AsFd;
    let fd: OwnedFd = std::fs::OpenOptions::new()
        .append(true)
        .open(file)
        .unwrap()
        .into();
    control
        .send_fds(
            &ToSupervisor::Spawn {
                session: session.into(),
                target: target.into(),
                owner: String::new(),
                recording: true,
                class: SessionClass::Agent,
                gpu: false,
            },
            &[fd.as_fd()],
        )
        .await
        .unwrap();
    drop(fd);
    next(control).await
}

fn report(dir: &Path, session: &str) -> serde_json::Value {
    report_of(dir, session)
}

/// The report of the stand-in named `name`: `SESSION` for an adapter, `SESSION.KIND` for a display
/// process.
fn report_of(dir: &Path, name: &str) -> serde_json::Value {
    let path = dir.join(format!("{name}.json"));
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(v) = serde_json::from_str(&text)
        {
            return v;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the stand-in {name} wrote no report");
}

#[tokio::test]
async fn supervisor_spawns_and_reaps_adapters() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let control = supervisor(dir).await;

    // An adapter that exits with status 7.
    std::fs::write(dir.join(format!("{S1}.mode")), "exit 7").unwrap();
    let (spawned, fds) = spawn(&control, S1, "dev-ssh").await;
    let FromSupervisor::Spawned {
        session,
        pid,
        display: None,
    } = spawned
    else {
        panic!("expected Spawned, got {spawned:?}");
    };
    assert_eq!(session, S1);
    assert_eq!(
        fds.len(),
        2,
        "Spawned carries the IPC end and the stderr pipe"
    );
    let (exited, none) = next(&control).await;
    assert!(none.is_empty());
    assert_eq!(
        exited,
        FromSupervisor::Exited {
            session: S1.into(),
            code: Some(7),
            signal: None,
            process: ProcessKind::Adapter,
        }
    );
    // What it saw: stdin and stdout /dev/null, stderr a pipe, 3 and 4 sockets, nothing above;
    // an environment with RUST_LOG at most, beside the supervisor's own GLIBC_TUNABLES; its own
    // process group; and its arguments, with this process as the parent.
    let r = report(dir, S1);
    assert_eq!(r["stdio"], serde_json::json!(["/dev/null", "/dev/null"]));
    // Whatever the interpreter (a wrapper, say) sets in an empty environment isn't ours.
    let own = interpreter_environment();
    assert!(
        std::env::var_os("PATH").is_some(),
        "the test has an environment to clear"
    );
    for var in r["env"].as_array().unwrap() {
        let var = var.as_str().unwrap();
        assert!(
            var == "RUST_LOG" || var == "GLIBC_TUNABLES" || own.iter().any(|o| o == var),
            "{var} reached the adapter: {r}"
        );
    }
    assert_eq!(
        r["tunables"], "glibc.malloc.hugetlb=0",
        "set by the supervisor: {r}"
    );
    assert_eq!(r["pid"], pid);
    assert_eq!(r["pgid"], r["pid"], "a process group of its own");
    assert_eq!(r["fds"]["2"], "fifo");
    assert_eq!(r["fds"]["3"], "socket");
    assert_eq!(r["fds"]["4"], "socket");
    for fd in 5..64 {
        assert_eq!(
            r["fds"][fd.to_string()],
            serde_json::Value::Null,
            "fd {fd}: {r}"
        );
    }
    let parent = std::process::id().to_string();
    assert_eq!(
        r["argv"],
        serde_json::json!(["adapter", "--session", S1, "--parent", parent])
    );
    // The IPC end and the pipe are ours: the stand-in has exited, so both read EOF.
    let mut buf = [0u8; 16];
    assert_eq!(nix::unistd::read(&fds[1], &mut buf).unwrap(), 0);
    drop(fds);

    // Kill gives signal 9.
    let (spawned, _fds) = spawn(&control, S2, "dev-ssh").await;
    assert!(
        matches!(spawned, FromSupervisor::Spawned { .. }),
        "{spawned:?}"
    );
    report(dir, S2);
    control
        .send(&ToSupervisor::Kill { session: S2.into() })
        .await
        .unwrap();
    assert_eq!(
        next(&control).await.0,
        FromSupervisor::Exited {
            session: S2.into(),
            code: None,
            signal: Some(9),
            process: ProcessKind::Adapter,
        }
    );
    // Killing it again, or an unknown session, does nothing.
    for session in [S2, "s-ffffffffffffffffffffffff"] {
        control
            .send(&ToSupervisor::Kill {
                session: session.into(),
            })
            .await
            .unwrap();
    }

    // A stand-in that dies of SIGSYS, as seccomp kills: the warning.
    std::fs::write(dir.join(format!("{S3}.mode")), "sigsys").unwrap();
    let (spawned, _fds) = spawn(&control, S3, "dev-ssh").await;
    let FromSupervisor::Spawned { pid, .. } = spawned else {
        panic!("expected Spawned, got {spawned:?}");
    };
    assert_eq!(
        next(&control).await.0,
        FromSupervisor::Exited {
            session: S3.into(),
            code: None,
            signal: Some(31),
            process: ProcessKind::Adapter,
        }
    );
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("adapter killed by seccomp"))
        .unwrap_or_else(|| panic!("no seccomp line in:\n{text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains(S3), "{line}");
    assert!(line.contains(&format!("pid={pid}")), "{line}");
    assert!(text.contains("adapter exited"), "{text}");
    // Each start names its session's class and its uid: the supervisor's, unprivileged.
    let started = text
        .lines()
        .find(|l| l.contains("adapter started") && l.contains(S1))
        .unwrap_or_else(|| panic!("no adapter started line for {S1} in:\n{text}"));
    assert!(started.contains(" class=terminal "), "{started}");
    assert!(
        started.contains(&format!("uid={}", nix::unistd::geteuid())),
        "{started}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("started.log")).unwrap(),
        format!("{S1}\n{S2}\n{S3}\n")
    );
}

#[tokio::test]
async fn supervisor_rejects_bad_requests() {
    let (_logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let control = supervisor(dir).await;
    let failed = |reply: &FromSupervisor, session: &str, mention: &str| match reply {
        FromSupervisor::SpawnFailed {
            session: s,
            message,
        } => {
            assert_eq!(s, session);
            assert!(message.contains(mention), "{message}");
        }
        other => panic!("expected SpawnFailed for {session}, got {other:?}"),
    };

    // Malformed session ids.
    for session in [
        "s-bad",
        "s-0123456789ABCDEF01234567",
        "s-../../../../../../../../",
        "x-000000000000000000000001",
        "",
    ] {
        let (reply, fds) = spawn(&control, session, "dev-ssh").await;
        failed(&reply, session, "session id");
        assert!(fds.is_empty());
    }
    // A malformed target name.
    for target in ["Dev_SSH", "-dev", "", "a/b", &"a".repeat(64)] {
        let (reply, _) = spawn(&control, S1, target).await;
        failed(&reply, S1, "target name");
    }
    // A bad request that carries a recording's fd fails the same way.
    let file = dir.join("bad.rec");
    std::fs::write(&file, b"").unwrap();
    let (reply, fds) = spawn_recording(&control, "s-bad", "dev-ssh", &file).await;
    failed(&reply, "s-bad", "session id");
    assert!(fds.is_empty());
    let (reply, _) = spawn_recording(&control, S2, "Dev_SSH", &file).await;
    failed(&reply, S2, "target name");
    // A duplicate live session.
    let (reply, _fds) = spawn(&control, S1, "dev-ssh").await;
    assert!(matches!(reply, FromSupervisor::Spawned { .. }), "{reply:?}");
    let (reply, _) = spawn(&control, S1, "dev-ssh").await;
    failed(&reply, S1, "already");

    // Only the one good request started anything.
    report(dir, S1);
    assert_eq!(
        std::fs::read_to_string(dir.join("started.log")).unwrap(),
        format!("{S1}\n")
    );
    // Once it is gone, its id may be used again.
    control
        .send(&ToSupervisor::Kill { session: S1.into() })
        .await
        .unwrap();
    assert!(matches!(
        next(&control).await.0,
        FromSupervisor::Exited {
            signal: Some(9),
            ..
        }
    ));
    let (reply, _fds) = spawn(&control, S1, "dev-ssh").await;
    assert!(matches!(reply, FromSupervisor::Spawned { .. }), "{reply:?}");
}

/// `salsa replay`'s socket is a byte stream each way, so a write
/// bigger than a socket's buffer (the edge's records in, the replay's video out, each through a
/// 256 KiB buffer) arrives whole. On a `SOCK_SEQPACKET` pair it failed with `EMSGSIZE` once the
/// video passed about 208 KB.
#[tokio::test]
async fn a_replay_is_sent_and_sends_a_byte_stream() {
    use std::io::{Read, Write};
    let (_logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let control = supervisor(dir).await;
    control
        .send(&ToSupervisor::SpawnReplay {
            recording: S1.into(),
        })
        .await
        .unwrap();
    let (reply, mut fds) = next(&control).await;
    assert!(
        matches!(&reply, FromSupervisor::ReplaySpawned { recording, .. } if recording == S1),
        "{reply:?}"
    );
    assert_eq!(fds.len(), 1);
    let socket = std::os::unix::net::UnixStream::from(fds.remove(0));
    let size = 1 << 20;
    let sent = std::thread::spawn({
        let mut writer = socket.try_clone().unwrap();
        move || {
            writer.write_all(&vec![b'r'; size]).unwrap();
            writer.shutdown(std::net::Shutdown::Write).unwrap();
        }
    });
    let read = tokio::task::spawn_blocking(move || {
        let mut back = Vec::new();
        (&socket).read_to_end(&mut back).unwrap();
        back
    });
    let back = tokio::time::timeout(Duration::from_secs(20), read)
        .await
        .expect("the replay answers within 20 s")
        .unwrap();
    sent.join().unwrap();
    assert_eq!(back.len(), size);
    assert!(back.iter().all(|&b| b == b'v'));
    assert_eq!(
        exited_of(&control, S1).await,
        (Some(0), None, ProcessKind::Replay)
    );
}

#[tokio::test]
async fn supervisor_passes_the_recording_fd() {
    let (_logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let control = supervisor(dir).await;
    let parent = std::process::id().to_string();

    // With recording: --recording, and fd 5 open on the file, for appending.
    let file = dir.join(format!("{S1}.rec"));
    std::fs::write(&file, b"header").unwrap();
    let (reply, _fds) = spawn_recording(&control, S1, "dev-ssh", &file).await;
    assert!(matches!(reply, FromSupervisor::Spawned { .. }), "{reply:?}");
    let r = report(dir, S1);
    assert_eq!(
        r["argv"],
        serde_json::json!([
            "adapter",
            "--session",
            S1,
            "--parent",
            parent,
            "--recording"
        ])
    );
    assert_eq!(r["fds"]["5"], "other", "{r}");
    assert_eq!(r["fd5"], file.display().to_string(), "{r}");
    assert_eq!(r["fd5_append"], true, "{r}");
    for fd in 6..64 {
        assert_eq!(
            r["fds"][fd.to_string()],
            serde_json::Value::Null,
            "fd {fd}: {r}"
        );
    }

    // The supervisor keeps no copy: only the stand-in holds the file open.
    let holders = || {
        let mut n = 0;
        for entry in std::fs::read_dir("/proc/self/fd").unwrap() {
            if std::fs::read_link(entry.unwrap().path()).is_ok_and(|t| t == file) {
                n += 1;
            }
        }
        n
    };
    assert_eq!(
        holders(),
        0,
        "the supervisor (this process) holds the recording's fd"
    );

    // Without: neither.
    let (reply, _fds2) = spawn(&control, S2, "dev-ssh").await;
    assert!(matches!(reply, FromSupervisor::Spawned { .. }), "{reply:?}");
    let r = report(dir, S2);
    assert_eq!(
        r["argv"],
        serde_json::json!(["adapter", "--session", S2, "--parent", parent])
    );
    assert_eq!(r["fds"]["5"], serde_json::Value::Null, "{r}");
    assert_eq!(r["fd5"], serde_json::Value::Null, "{r}");
}

#[tokio::test]
async fn adapter_uids_are_allocated_and_freed() {
    use salsa_supervisor::Uids;
    // The allocator: the lowest free uid of the range, never one outside it, and the message
    // when every one is in use.
    let mut uids = Uids::new(200_000, 200_002);
    for want in [200_000, 200_001, 200_002] {
        assert_eq!(uids.take(), Ok(want));
    }
    let full = Err("no free uid in [compartments] adapter_uids (3 in use)".to_owned());
    assert_eq!(uids.take(), full);
    uids.free(200_001);
    assert_eq!(uids.take(), Ok(200_001), "the lowest free one");
    uids.free(200_002);
    uids.free(200_000);
    assert_eq!(uids.take(), Ok(200_000));
    assert_eq!(uids.take(), Ok(200_002));
    assert_eq!(uids.take(), full);
    // Freeing one that isn't in use, or isn't in the range, changes nothing.
    uids.free(5);
    uids.free(199_999);
    assert_eq!(uids.in_use(), 3);
    assert_eq!(uids.take(), full);
    // The range's top end.
    let mut top = Uids::new(4_294_967_293, 4_294_967_294);
    assert_eq!(top.take(), Ok(4_294_967_293));
    assert_eq!(top.take(), Ok(4_294_967_294));
    assert_eq!(
        top.take(),
        Err("no free uid in [compartments] adapter_uids (2 in use)".to_owned())
    );
    // Any order of takes and frees: every uid in the range, and none twice.
    let mut uids = Uids::new(1000, 1009);
    let mut held = std::collections::BTreeSet::new();
    for step in 0u32..500 {
        if step.wrapping_mul(2_654_435_761) % 3 == 0 && !held.is_empty() {
            let pick = *held.iter().nth(step as usize % held.len()).unwrap();
            held.remove(&pick);
            uids.free(pick);
        } else if let Ok(uid) = uids.take() {
            assert!((1000..=1009).contains(&uid), "{uid}");
            assert!(held.insert(uid), "{uid} is in use already");
            assert_eq!(
                uid,
                (1000..=1009)
                    .find(|u| *u == uid || !held.contains(u))
                    .unwrap()
            );
        } else {
            assert_eq!(held.len(), 10);
        }
    }

    // Freed when its adapter is reaped, with real adapters: a range of one uid, this process's
    // own, which a child may take without privilege.
    let (logs, _guard) = Captured::start();
    let me = nix::unistd::geteuid().as_raw();
    assert_eq!(
        nix::unistd::getegid().as_raw(),
        me,
        "an adapter's gid is its uid's number: the test's user has gid = uid"
    );
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_uids(Uids::new(me, me)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();
    let (spawned, _fds) = spawn(&control, S1, "dev-ssh").await;
    assert!(
        matches!(spawned, FromSupervisor::Spawned { .. }),
        "{spawned:?}"
    );
    report(dir, S1);
    let (refused, _) = spawn(&control, S2, "dev-ssh").await;
    assert_eq!(
        refused,
        FromSupervisor::SpawnFailed {
            session: S2.into(),
            message: "no free uid in [compartments] adapter_uids (1 in use)".into(),
        }
    );
    control
        .send(&ToSupervisor::Kill { session: S1.into() })
        .await
        .unwrap();
    assert!(matches!(
        next(&control).await.0,
        FromSupervisor::Exited { .. }
    ));
    let (spawned, _fds) = spawn(&control, S2, "dev-ssh").await;
    assert!(
        matches!(spawned, FromSupervisor::Spawned { .. }),
        "the reaped adapter's uid is free again: {spawned:?}"
    );
    let text = logs.text();
    let started = text
        .lines()
        .find(|l| l.contains("adapter started") && l.contains(S2))
        .unwrap_or_else(|| panic!("no adapter started line for {S2} in:\n{text}"));
    assert!(started.contains(&format!("uid={me}")), "{started}");
}

/// A fake cgroup tree, as `cgroup.rs`'s tests make: `root/svc` is OWN, with the cpu, memory and
/// pids controllers and this process alone.
fn fake_cgroups() -> (
    tempfile::TempDir,
    PathBuf,
    salsa_supervisor::cgroup::Cgroups,
) {
    let root = tempfile::tempdir().unwrap();
    let own = root.path().join("svc");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("cgroup.controllers"), "cpu memory pids").unwrap();
    std::fs::write(
        own.join("cgroup.procs"),
        format!("{}\n", std::process::id()),
    )
    .unwrap();
    std::fs::write(own.join("cgroup.subtree_control"), "").unwrap();
    let cgroups =
        salsa_supervisor::cgroup::Cgroups::setup(root.path(), "0::/svc\n", std::process::id())
            .unwrap();
    (root, own, cgroups)
}

fn alive(pid: u32) -> bool {
    // A zombie isn't alive: the stand-ins are reaped by their watchers.
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !stat
            .rsplit(')')
            .next()
            .unwrap_or("")
            .trim_start()
            .starts_with('Z')
    })
}

/// A `full` session starts three processes with their fds and arguments,
/// each in a cgroup of its own with its class's limits and with a uid lease of its own; each exit
/// is reported with its kind; `Kill` kills all three; and a failed start of any one leaves none
/// running.
#[tokio::test]
async fn full_sessions_start_three_processes() {
    use std::os::fd::AsFd;
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_root, own, cgroups) = fake_cgroups();
    let control = salsa_supervisor::in_process(
        Adapters::new(stand_in(dir)).with_cgroups(Some(cgroups.clone())),
    )
    .unwrap();
    control.hello(Channel::Control).await.unwrap();
    let full = |session: &str| ToSupervisor::Spawn {
        session: session.into(),
        target: "dev-vnc".into(),
        owner: String::new(),
        recording: false,
        class: SessionClass::Full,
        // Without a broker, a person's desktop gets its own salsa encode as before.
        gpu: true,
    };

    // Three children, with their fds and arguments.
    control.send(&full(S1)).await.unwrap();
    let (spawned, fds) = next(&control).await;
    let FromSupervisor::Spawned {
        session,
        pid,
        display: Some(display),
    } = spawned
    else {
        panic!("expected Spawned with display, got {spawned:?}");
    };
    assert_eq!(session, S1);
    assert_eq!(
        fds.len(),
        4,
        "the adapter's two, then frame's and encode's IPC ends"
    );
    let parent = std::process::id().to_string();
    let adapter = report(dir, S1);
    let frame = report_of(dir, &format!("{S1}.frame"));
    let encode = report_of(dir, &format!("{S1}.encode"));
    assert_eq!(adapter["pid"], pid);
    assert_eq!(frame["pid"], display.frame);
    assert_eq!(encode["pid"], display.encode);
    for (r, kind) in [(&frame, "frame"), (&encode, "encode")] {
        assert_eq!(
            r["argv"],
            serde_json::json!([kind, "--session", S1, "--parent", parent]),
            "{r}"
        );
        assert_eq!(r["pgid"], r["pid"], "a process group of its own: {r}");
        assert_eq!(r["stdio"], serde_json::json!(["/dev/null", "/dev/null"]));
        assert_eq!(r["fds"]["2"], "fifo", "{r}");
        assert_eq!(r["fds"]["3"], "socket", "{r}");
        assert_eq!(r["fds"]["4"], "socket", "{r}");
        for fd in 5..64 {
            assert_eq!(
                r["fds"][fd.to_string()],
                serde_json::Value::Null,
                "fd {fd}: {r}"
            );
        }
        assert_eq!(
            r["tunables"], "glibc.malloc.hugetlb=0",
            "the adapter's environment: {r}"
        );
    }
    // fd 4 joins the two: what salsa frame sent, salsa encode read.
    assert_eq!(encode["picture"], "picture");
    // fd 3 of each leads to the edge: the IPC ends Spawned carried.
    let mut buf = [0u8; 64];
    for (fd, want) in [(&fds[2], "frame-ipc"), (&fds[3], "encode-ipc")] {
        let n = nix::unistd::read(fd.as_fd(), &mut buf).unwrap();
        assert_eq!(&buf[..n], want.as_bytes());
    }
    // Their cgroups, with their classes' defaults.
    let cat = |p: PathBuf| std::fs::read_to_string(p).unwrap();
    // (salsa encode's: two CPUs, for its encoder's threads.)
    for (name, memory, pids, cpu, member) in [
        (S1.to_owned(), "134217728", "32", "20000 20000", pid),
        (
            format!("{S1}.frame"),
            "402653184",
            "16",
            "20000 20000",
            display.frame,
        ),
        (
            format!("{S1}.encode"),
            "1073741824",
            "16",
            "40000 20000",
            display.encode,
        ),
    ] {
        let d = own.join(&name);
        assert_eq!(cat(d.join("memory.max")), memory, "{name}");
        assert_eq!(cat(d.join("pids.max")), pids, "{name}");
        assert_eq!(cat(d.join("cpu.max")), cpu, "{name}");
        assert_eq!(cat(d.join("memory.oom.group")), "1", "{name}");
        assert_eq!(cat(d.join("cgroup.procs")), member.to_string(), "{name}");
        // A real cgroup holds only the kernel's files, and rmdir removes it whole.
        for entry in std::fs::read_dir(&d).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
    }
    let text = logs.text();
    let started = text
        .lines()
        .find(|l| l.contains("adapter started") && l.contains(S1))
        .unwrap_or_else(|| panic!("no adapter started line in:\n{text}"));
    assert!(started.contains(" class=full "), "{started}");
    for (kind, p) in [("frame", display.frame), ("encode", display.encode)] {
        let line = text
            .lines()
            .find(|l| {
                l.contains("display process started") && l.contains(&format!("process={kind}"))
            })
            .unwrap_or_else(|| panic!("no display process started line for {kind} in:\n{text}"));
        assert!(line.contains(S1), "{line}");
        assert!(line.contains(&format!("pid={p}")), "{line}");
        assert!(
            line.contains(&format!("uid={}", nix::unistd::geteuid())),
            "{line}"
        );
    }

    // Each exit is reported with its kind: salsa frame exits 3; Kill takes the other two.
    std::fs::write(dir.join(format!("{S2}.frame.mode")), "exit 3").unwrap();
    control.send(&full(S2)).await.unwrap();
    let (spawned, fds2) = next(&control).await;
    let FromSupervisor::Spawned {
        display: Some(d2), ..
    } = spawned
    else {
        panic!("expected Spawned with display, got {spawned:?}");
    };
    assert_eq!(fds2.len(), 4);
    assert_eq!(
        next(&control).await.0,
        FromSupervisor::Exited {
            session: S2.into(),
            code: Some(3),
            signal: None,
            process: ProcessKind::Frame,
        }
    );
    assert!(alive(d2.encode), "the others run on until the edge acts");
    for name in [S2.to_owned(), format!("{S2}.encode")] {
        for entry in std::fs::read_dir(own.join(&name)).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
    }
    control
        .send(&ToSupervisor::Kill { session: S2.into() })
        .await
        .unwrap();
    let mut kinds = Vec::new();
    for _ in 0..2 {
        match next(&control).await.0 {
            FromSupervisor::Exited {
                session,
                signal: Some(9),
                process,
                ..
            } if session == S2 => kinds.push(process),
            other => panic!("expected S2's processes to be killed, got {other:?}"),
        }
    }
    kinds.sort_by_key(|k| k.name());
    assert_eq!(kinds, [ProcessKind::Adapter, ProcessKind::Encode]);
    // Reaped, their cgroups are removed. (S2.frame's fake one still held plain files when its
    // process exited, so its rmdir failed; a real one holds only the kernel's.)
    for name in [S2.to_owned(), format!("{S2}.encode")] {
        assert!(!own.join(&name).exists(), "{name} remained");
    }

    // Kill kills all three.
    control
        .send(&ToSupervisor::Kill { session: S1.into() })
        .await
        .unwrap();
    let mut kinds = Vec::new();
    for _ in 0..3 {
        match next(&control).await.0 {
            FromSupervisor::Exited {
                session,
                code: None,
                signal: Some(9),
                process,
            } if session == S1 => kinds.push(process),
            other => panic!("expected S1's processes to be killed, got {other:?}"),
        }
    }
    kinds.sort_by_key(|k| k.name());
    assert_eq!(
        kinds,
        [
            ProcessKind::Adapter,
            ProcessKind::Encode,
            ProcessKind::Frame
        ]
    );
    for p in [pid, display.frame, display.encode] {
        assert!(!alive(p), "{p} is still running");
    }
    let text = logs.text();
    for kind in ["frame", "encode"] {
        assert!(
            text.lines().any(|l| l.contains("display process exited")
                && l.contains(S1)
                && l.contains(&format!("process={kind}"))),
            "no display process exited line for {kind} in:\n{text}"
        );
    }
    for name in [S1.to_owned(), format!("{S1}.frame"), format!("{S1}.encode")] {
        assert!(!own.join(&name).exists(), "{name} remained");
    }

    // A failed start of the last one leaves none running: S3.encode's cgroup can't be made.
    std::fs::write(own.join(format!("{S3}.encode")), "in the way").unwrap();
    control.send(&full(S3)).await.unwrap();
    let (reply, none) = next(&control).await;
    match &reply {
        FromSupervisor::SpawnFailed { session, message } => {
            assert_eq!(session, S3);
            assert!(message.contains(&format!("{S3}.encode")), "{message}");
        }
        other => panic!("expected SpawnFailed, got {other:?}"),
    }
    assert!(none.is_empty());
    // The two that started (their `started` lines name their pids) were killed and reaped.
    let text = logs.text();
    let pids: Vec<u32> = text
        .lines()
        .filter(|l| l.contains(" started") && l.contains(S3))
        .map(pid_of)
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "the adapter and salsa frame started:\n{text}"
    );
    for p in pids {
        assert!(!alive(p), "{p} is still running after the failed spawn");
    }
    std::fs::remove_file(own.join(format!("{S3}.encode"))).unwrap();
    drop(control);

    // With too few free uids, the spawn fails with its message, and nothing it started
    // keeps running: a range of one uid, this process's own.
    let me = nix::unistd::geteuid().as_raw();
    let dir2 = tempfile::tempdir().unwrap();
    let dir2 = dir2.path();
    let control = salsa_supervisor::in_process(
        Adapters::new(stand_in(dir2)).with_uids(salsa_supervisor::Uids::new(me, me)),
    )
    .unwrap();
    control.hello(Channel::Control).await.unwrap();
    control.send(&full(S1)).await.unwrap();
    assert_eq!(
        next(&control).await.0,
        FromSupervisor::SpawnFailed {
            session: S1.into(),
            message: "no free uid in [compartments] adapter_uids (1 in use)".into(),
        }
    );
    let text = logs.text();
    let line = text
        .lines()
        .rfind(|l| l.contains("adapter started") && l.contains(S1))
        .unwrap_or_else(|| panic!("no adapter started line in:\n{text}"));
    assert!(
        !alive(pid_of(line)),
        "the adapter outlived the failed spawn"
    );
    // Its lease was freed: one process of a terminal session fits the range again.
    let (spawned, _fds) = spawn(&control, S2, "dev-ssh").await;
    assert!(
        matches!(spawned, FromSupervisor::Spawned { display: None, .. }),
        "{spawned:?}"
    );
    report(dir2, S2);
}

/// The `pid=N` of a log line.
fn pid_of(line: &str) -> u32 {
    line.split_whitespace()
        .find_map(|w| w.strip_prefix("pid="))
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no pid in {line}"))
}

/// A `lean` session starts its adapter alone, with no frame, encode or
/// picture pair (`Spawned` carries the adapter's two fds and no display), in a cgroup with
/// `[cgroups.lean]`'s limits; its `adapter started` line names the class; and `Kill` kills it.
#[tokio::test]
async fn lean_sessions_spawn_only_the_adapter() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_root, own, cgroups) = fake_cgroups();
    let lean = salsa_ipc::control::ClassLimits {
        memory_max_mib: 160,
        pids_max: 24,
        cpu_percent: 50,
    };
    let classes = salsa_ipc::control::Classes {
        lean,
        ..Default::default()
    };
    let control = salsa_supervisor::in_process(
        Adapters::new(stand_in(dir))
            .with_cgroups(Some(cgroups.clone()))
            .with_classes(classes),
    )
    .unwrap();
    control.hello(Channel::Control).await.unwrap();
    control
        .send(&ToSupervisor::Spawn {
            session: S1.into(),
            target: "dev-rdp".into(),
            owner: String::new(),
            recording: false,
            class: SessionClass::Lean,
            gpu: false,
        })
        .await
        .unwrap();
    let (spawned, fds) = next(&control).await;
    let FromSupervisor::Spawned {
        session,
        pid,
        display: None,
    } = spawned
    else {
        panic!("expected Spawned without display, got {spawned:?}");
    };
    assert_eq!(session, S1);
    assert_eq!(
        fds.len(),
        2,
        "the adapter's IPC end and its stderr, nothing else"
    );
    let adapter = report(dir, S1);
    assert_eq!(adapter["pid"], pid);
    // No display process: no report, and no cgroup, for either.
    for kind in ["frame", "encode"] {
        assert!(
            !dir.join(format!("{S1}.{kind}.json")).exists()
                && !own.join(format!("{S1}.{kind}")).exists(),
            "a {kind} for a lean session"
        );
    }
    // The adapter's cgroup has [cgroups.lean]'s limits, not [cgroups.full]'s.
    let cat = |p: PathBuf| std::fs::read_to_string(p).unwrap();
    let d = own.join(S1);
    assert_eq!(cat(d.join("memory.max")), (160u64 << 20).to_string());
    assert_eq!(cat(d.join("pids.max")), "24");
    assert_eq!(cat(d.join("cpu.max")), "10000 20000");
    assert_eq!(cat(d.join("cgroup.procs")), pid.to_string());
    for entry in std::fs::read_dir(&d).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let text = logs.text();
    let started = text
        .lines()
        .find(|l| l.contains("adapter started") && l.contains(S1))
        .unwrap_or_else(|| panic!("no adapter started line in:\n{text}"));
    assert!(started.contains(" class=lean "), "{started}");
    assert!(
        !text.contains("display process started"),
        "a display process started for a lean session:\n{text}"
    );
    // Kill takes the adapter, the session's one process.
    control
        .send(&ToSupervisor::Kill { session: S1.into() })
        .await
        .unwrap();
    match next(&control).await.0 {
        FromSupervisor::Exited {
            session,
            signal: Some(9),
            process: ProcessKind::Adapter,
            ..
        } if session == S1 => {}
        other => panic!("expected S1's adapter to be killed, got {other:?}"),
    }
    assert!(!alive(pid));
    assert!(!own.join(S1).exists(), "its cgroup remained");
}

/// A running lean session's display processes start on `SpawnDisplay`
/// (`DisplaySpawned` with their two IPC ends, each in a cgroup of its own, talking over their
/// picture pair), a second one is refused while they run, `KillDisplay` kills them alone (the
/// adapter goes on), and they start again once both are reaped. A session with no adapter is
/// refused.
#[tokio::test]
async fn a_lean_session_s_display_starts_and_stops_while_it_runs() {
    use std::os::fd::AsFd;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_root, own, cgroups) = fake_cgroups();
    let control = salsa_supervisor::in_process(
        Adapters::new(stand_in(dir)).with_cgroups(Some(cgroups.clone())),
    )
    .unwrap();
    control.hello(Channel::Control).await.unwrap();
    control
        .send(&ToSupervisor::Spawn {
            session: S1.into(),
            target: "dev-rdp".into(),
            owner: String::new(),
            recording: false,
            class: SessionClass::Lean,
            gpu: false,
        })
        .await
        .unwrap();
    let FromSupervisor::Spawned {
        pid, display: None, ..
    } = next(&control).await.0
    else {
        panic!("expected a lean Spawned");
    };
    let promote = ToSupervisor::SpawnDisplay {
        session: S1.into(),
        gpu: true,
    };
    let parent = std::process::id().to_string();
    for round in 0..2 {
        control.send(&promote).await.unwrap();
        let (spawned, fds) = next(&control).await;
        let FromSupervisor::DisplaySpawned { session, display } = spawned else {
            panic!("round {round}: expected DisplaySpawned, got {spawned:?}");
        };
        assert_eq!(session, S1);
        assert_eq!(display.encoder, Encoder::Process, "no broker here");
        assert_eq!(fds.len(), 2, "frame's and encode's IPC ends");
        let frame = report_of(dir, &format!("{S1}.frame"));
        let encode = report_of(dir, &format!("{S1}.encode"));
        assert_eq!(frame["pid"], display.frame);
        assert_eq!(encode["pid"], display.encode);
        for (r, kind) in [(&frame, "frame"), (&encode, "encode")] {
            assert_eq!(
                r["argv"],
                serde_json::json!([kind, "--session", S1, "--parent", parent]),
                "{r}"
            );
            assert_eq!(r["fds"]["3"], "socket", "{r}");
            assert_eq!(r["fds"]["4"], "socket", "{r}");
            assert!(own.join(format!("{S1}.{kind}")).exists(), "its cgroup");
        }
        assert_eq!(encode["picture"], "picture");
        let mut buf = [0u8; 64];
        for (fd, want) in [(&fds[0], "frame-ipc"), (&fds[1], "encode-ipc")] {
            let n = nix::unistd::read(fd.as_fd(), &mut buf).unwrap();
            assert_eq!(&buf[..n], want.as_bytes());
        }
        // A second one while they run is refused.
        control.send(&promote).await.unwrap();
        match next(&control).await.0 {
            FromSupervisor::SpawnFailed { session, message } => {
                assert_eq!(session, S1);
                assert!(message.contains("still run"), "{message}");
            }
            other => panic!("expected SpawnFailed, got {other:?}"),
        }
        // KillDisplay takes the two, and not the adapter. (A fake cgroup's files would keep
        // its rmdir from working, as a real one's don't.)
        for kind in ["frame", "encode"] {
            for entry in std::fs::read_dir(own.join(format!("{S1}.{kind}"))).unwrap() {
                std::fs::remove_file(entry.unwrap().path()).unwrap();
            }
        }
        control
            .send(&ToSupervisor::KillDisplay { session: S1.into() })
            .await
            .unwrap();
        let mut exited = Vec::new();
        while exited.len() < 2 {
            match next(&control).await.0 {
                FromSupervisor::Exited {
                    session,
                    signal: Some(9),
                    process,
                    ..
                } if session == S1 => exited.push(process),
                other => panic!("expected the display's exits, got {other:?}"),
            }
        }
        exited.sort_by_key(|k| k.name());
        assert_eq!(exited, [ProcessKind::Encode, ProcessKind::Frame]);
        assert!(!alive(display.frame) && !alive(display.encode));
        assert!(alive(pid), "the adapter goes on");
        for kind in ["frame", "encode"] {
            assert!(
                !own.join(format!("{S1}.{kind}")).exists(),
                "its cgroup remained"
            );
        }
        for entry in [ProcessKind::Frame, ProcessKind::Encode] {
            let _ = std::fs::remove_file(dir.join(format!("{S1}.{}.json", entry.name())));
        }
    }
    // A session with no adapter has nothing to promote.
    control
        .send(&ToSupervisor::SpawnDisplay {
            session: S2.into(),
            gpu: false,
        })
        .await
        .unwrap();
    match next(&control).await.0 {
        FromSupervisor::SpawnFailed { session, message } => {
            assert_eq!(session, S2);
            assert!(message.contains("no adapter"), "{message}");
        }
        other => panic!("expected SpawnFailed, got {other:?}"),
    }
    control
        .send(&ToSupervisor::Kill { session: S1.into() })
        .await
        .unwrap();
    match next(&control).await.0 {
        FromSupervisor::Exited {
            process: ProcessKind::Adapter,
            ..
        } => {}
        other => panic!("expected the adapter's exit, got {other:?}"),
    }
}

// --- The GPU encode broker at the supervisor ---------------------------------------------------

use salsa_ipc::broker::{FromBroker, ToBroker};
use salsa_ipc::control::Encoder;
use salsa_supervisor::broker::{BoxFuture, Broker, BrokerInfo, BrokerProcess};

/// The fake broker's pid in `DisplayPids`.
const BROKER_PID: u32 = 4242;

/// What the scripted broker does with each session's `Attach` and `Detach`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plays {
    /// `Attached`, and `Detached{failed: None}` at a `Detach`.
    Attach,
    /// `Refused`, closing the fds.
    Refuse,
    /// Nothing at an `Attach`; after the test's `late()`, `Attached`.
    Silent,
    /// `Attached`, then nothing at a `Detach`.
    Deaf,
}

/// A scripted broker on the other end of the supervisor's channel: what it received, and how it
/// answers each session.
#[derive(Default)]
struct Script {
    plays: std::collections::HashMap<String, Plays>,
    /// Each session's two fds, as the Attach carried them: the encode channel, the picture
    /// channel.
    attached: Vec<(String, Vec<OwnedFd>)>,
    detaches: Vec<String>,
}

/// The broker process stand-in: its "exit" is the test's to fire.
struct FakeProcess {
    exit: Option<tokio::sync::oneshot::Receiver<(Option<i32>, Option<i32>)>>,
    status: Option<(Option<i32>, Option<i32>)>,
}

impl BrokerProcess for FakeProcess {
    fn wait(&mut self) -> BoxFuture<'_, (Option<i32>, Option<i32>)> {
        Box::pin(async move {
            if let Some(s) = self.status {
                return s;
            }
            let s = match self.exit.as_mut() {
                Some(rx) => rx.await.unwrap_or((None, Some(9))),
                None => std::future::pending().await,
            };
            self.status = Some(s);
            s
        })
    }

    fn kill(&mut self) {
        self.status.get_or_insert((None, Some(9)));
    }
}

/// A scripted broker with `sessions` places, and the test's handles: the script, the broker's
/// end of the channel (for unprompted messages), and its exit.
struct Fake {
    script: Arc<Mutex<Script>>,
    channel: Arc<IpcSocket>,
    exit: Option<tokio::sync::oneshot::Sender<(Option<i32>, Option<i32>)>>,
}

impl Fake {
    fn plays(&self, session: &str, plays: Plays) {
        self.script
            .lock()
            .unwrap()
            .plays
            .insert(session.into(), plays);
    }

    fn attached(&self) -> Vec<String> {
        self.script
            .lock()
            .unwrap()
            .attached
            .iter()
            .map(|(s, _)| s.clone())
            .collect()
    }

    fn detaches(&self) -> Vec<String> {
        self.script.lock().unwrap().detaches.clone()
    }

    /// `session`'s fds, as its Attach carried them.
    fn fds(&self, session: &str) -> Vec<OwnedFd> {
        let mut script = self.script.lock().unwrap();
        let i = script
            .attached
            .iter()
            .position(|(s, _)| s == session)
            .expect("an Attach of that session");
        std::mem::take(&mut script.attached[i].1)
    }

    async fn send(&self, m: FromBroker) {
        self.channel.send(&m).await.unwrap();
    }
}

async fn fake_broker(sessions: u32) -> (Broker, Fake) {
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let theirs = Arc::new(IpcSocket::from_owned(theirs).unwrap());
    let peer = theirs.clone();
    let hello = tokio::spawn(async move { peer.hello(Channel::Broker).await });
    ours.hello(Channel::Broker).await.unwrap();
    hello.await.unwrap().unwrap();
    let script = Arc::new(Mutex::new(Script::default()));
    let (exit, exit_rx) = tokio::sync::oneshot::channel();
    let broker = Broker::new(
        ours,
        BrokerInfo {
            pid: BROKER_PID,
            backend: "nvenc".into(),
            device: 0,
            name: "Test GPU".into(),
            sessions,
        },
        Box::new(FakeProcess {
            exit: Some(exit_rx),
            status: None,
        }),
    );
    {
        let script = script.clone();
        let channel = theirs.clone();
        tokio::spawn(async move {
            while let Ok(Some((m, fds))) = channel.recv_fds::<ToBroker>().await {
                let answer = {
                    let mut s = script.lock().unwrap();
                    match m {
                        ToBroker::Attach { session } => {
                            let plays = s.plays.get(&session).copied().unwrap_or(Plays::Attach);
                            match plays {
                                Plays::Attach | Plays::Deaf => {
                                    s.attached.push((session.clone(), fds));
                                    Some(FromBroker::Attached { session })
                                }
                                Plays::Refuse => Some(FromBroker::Refused {
                                    session,
                                    reason: "a test's refusal".into(),
                                }),
                                Plays::Silent => {
                                    s.attached.push((session, fds));
                                    None
                                }
                            }
                        }
                        ToBroker::Detach { session } => {
                            s.detaches.push(session.clone());
                            match s.plays.get(&session) {
                                Some(Plays::Deaf) => None,
                                _ => Some(FromBroker::Detached {
                                    session,
                                    failed: None,
                                }),
                            }
                        }
                        ToBroker::Shutdown => return,
                    }
                };
                if let Some(answer) = answer {
                    channel.send(&answer).await.unwrap();
                }
            }
        });
    }
    (
        broker,
        Fake {
            script,
            channel: theirs,
            exit: Some(exit),
        },
    )
}

/// A person's desktop (`gpu`), or an agent's.
fn desktop(session: &str, gpu: bool) -> ToSupervisor {
    ToSupervisor::Spawn {
        session: session.into(),
        target: "dev-vnc".into(),
        owner: String::new(),
        recording: false,
        class: SessionClass::Full,
        gpu,
    }
}

/// A desktop's `Spawned`: its display pids, and the edge's fds.
async fn spawned_desktop(
    control: &IpcSocket,
    session: &str,
    gpu: bool,
) -> (salsa_ipc::control::DisplayPids, Vec<OwnedFd>) {
    control.send(&desktop(session, gpu)).await.unwrap();
    loop {
        match next(control).await {
            (
                FromSupervisor::Spawned {
                    session: s,
                    display: Some(d),
                    ..
                },
                fds,
            ) if s == session => return (d, fds),
            // Another session's process ended meanwhile.
            (FromSupervisor::Exited { session: s, .. }, _) if s != session => {}
            other => panic!("expected {session}'s Spawned with display, got {other:?}"),
        }
    }
}

/// Whether `session`'s `role` stand-in started.
fn started(dir: &Path, session: &str, role: &str) -> bool {
    std::fs::read_to_string(dir.join("started.log"))
        .unwrap_or_default()
        .lines()
        .any(|l| l == format!("{session} {role}"))
}

/// The next `Exited` for `session`, skipping the others'.
async fn exited_of(control: &IpcSocket, session: &str) -> (Option<i32>, Option<i32>, ProcessKind) {
    loop {
        if let (
            FromSupervisor::Exited {
                session: s,
                code,
                signal,
                process,
            },
            _,
        ) = next(control).await
            && s == session
        {
            return (code, signal, process);
        }
    }
}

/// Reads what arrived on `fd` (a datagram), within 5 s.
async fn read_on(fd: OwnedFd) -> Vec<u8> {
    let socket = IpcSocket::from_owned(fd).unwrap();
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(5), socket.recv_datagram(&mut buf))
        .await
        .expect("something within 5 s")
        .unwrap();
    buf[..n].to_vec()
}

const S4: &str = "s-000000000000000000000004";
const S5: &str = "s-000000000000000000000005";

/// People's desktops attach to the broker, with the encode and picture channels'
/// ends, and no salsa encode; an agent's desktop, and people's beyond `[gpu] sessions`, get their
/// own salsa encode.
#[tokio::test]
async fn people_desktops_attach_to_the_broker_until_it_is_full() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, fake) = fake_broker(2).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();

    // An agent's desktop: its own salsa encode, no Attach.
    let (agent, _agent_fds) = spawned_desktop(&control, S5, false).await;
    assert_eq!(agent.encoder, Encoder::Process);
    report_of(dir, &format!("{S5}.encode"));
    assert!(fake.attached().is_empty());

    // Two people's desktops: the broker's, with no salsa encode.
    for s in [S1, S2] {
        let (pids, fds) = spawned_desktop(&control, s, true).await;
        assert_eq!(pids.encoder, Encoder::Broker { device: 0 });
        assert_eq!(pids.encode, BROKER_PID, "the encoder's pid is the broker's");
        let frame = report_of(dir, &format!("{s}.frame"));
        assert_eq!(pids.frame, frame["pid"]);
        assert_eq!(fds.len(), 4);
        // The broker's picture end is salsa frame's fd 4's peer: what salsa frame sent there.
        let mut theirs = fake.fds(s);
        assert_eq!(theirs.len(), 2);
        let picture = theirs.pop().unwrap();
        let encode = theirs.pop().unwrap();
        assert_eq!(read_on(picture).await, b"picture");
        // The broker's encode end is the edge's encode end's peer.
        nix::unistd::write(&fds[3], b"from-the-edge").unwrap();
        assert_eq!(read_on(encode).await, b"from-the-edge");
    }
    assert_eq!(fake.attached(), [S1, S2]);
    // Full: the third gets its own salsa encode, and no Attach is sent.
    let (third, _fds3) = spawned_desktop(&control, S3, true).await;
    assert_eq!(third.encoder, Encoder::Process);
    let encode = report_of(dir, &format!("{S3}.encode"));
    assert_eq!(third.encode, encode["pid"]);
    assert_eq!(
        encode["picture"], "picture",
        "its own salsa encode on the picture pair"
    );
    assert_eq!(fake.attached(), [S1, S2], "no Attach when full");
    for s in [S1, S2] {
        assert!(!started(dir, s, "encode"), "{s} has no salsa encode");
    }
    let text = logs.text();
    for s in [S1, S2] {
        assert!(
            text.lines().any(|l| l.contains("display attached")
                && l.contains(s)
                && l.contains("process=\"broker\"")
                && l.contains(&format!("pid={BROKER_PID}"))
                && l.contains("device=0")),
            "{text}"
        );
    }
    assert!(
        text.contains(&format!(
            "gpu broker full (2 of 2); session {S3} gets its own salsa encode"
        )),
        "{text}"
    );
    // A session that ends frees a place: the next person's desktop attaches.
    fake.send(FromBroker::Detached {
        session: S1.into(),
        failed: None,
    })
    .await;
    assert_eq!(
        exited_of(&control, S1).await,
        (Some(0), None, ProcessKind::Broker)
    );
    let (pids, _fds) = spawned_desktop(&control, S4, true).await;
    assert_eq!(pids.encoder, Encoder::Broker { device: 0 });
    drop(fake.exit);
}

/// A refused Attach gives the session its own salsa encode on the same ends; one the
/// broker doesn't answer within 2 s gets a Detach, and its own salsa encode on new pairs, so that
/// the broker's late Attached gives it no second encoder and holds no place.
#[tokio::test]
async fn a_refused_attach_gets_its_own_salsa_encode() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, fake) = fake_broker(1).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();

    fake.plays(S1, Plays::Refuse);
    let (pids, _fds) = spawned_desktop(&control, S1, true).await;
    assert_eq!(pids.encoder, Encoder::Process);
    let encode = report_of(dir, &format!("{S1}.encode"));
    assert_eq!(pids.encode, encode["pid"]);
    assert_eq!(
        encode["picture"], "picture",
        "salsa frame and salsa encode joined"
    );
    assert!(
        logs.text().contains(&format!(
            "gpu broker refused session {S1}: a test's refusal; it gets its own salsa encode"
        )),
        "{}",
        logs.text()
    );

    // No answer: 2 s, a Detach, and its own salsa encode on pairs the broker doesn't hold.
    fake.plays(S2, Plays::Silent);
    let asked = std::time::Instant::now();
    let (pids, fds) = spawned_desktop(&control, S2, true).await;
    assert!(asked.elapsed() >= Duration::from_millis(1900));
    assert_eq!(pids.encoder, Encoder::Process);
    let encode = report_of(dir, &format!("{S2}.encode"));
    assert_eq!(encode["picture"], "picture");
    for _ in 0..100 {
        if fake.detaches() == [S2] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.detaches(), [S2], "a Detach after the timeout");
    assert!(
        logs.text().contains(&format!(
            "gpu broker refused session {S2}: no answer within"
        )),
        "{}",
        logs.text()
    );
    // The ends the broker got lead nowhere: their peers were dropped.
    let mut stale = fake.fds(S2);
    let picture = IpcSocket::from_owned(stale.pop().unwrap()).unwrap();
    let mut buf = [0u8; 16];
    assert_eq!(picture.recv_datagram(&mut buf).await.unwrap(), 0, "closed");
    // The edge's encode end leads to the session's own salsa encode, not the broker.
    let mut b = [0u8; 64];
    let n = nix::unistd::read(&fds[3], &mut b).unwrap();
    assert_eq!(&b[..n], b"encode-ipc");
    // The broker's late Attached holds no place: the next desktop still attaches.
    fake.send(FromBroker::Attached { session: S2.into() }).await;
    let (pids, _fds) = spawned_desktop(&control, S3, true).await;
    assert_eq!(pids.encoder, Encoder::Broker { device: 0 });
    drop(fake.exit);
}

/// Kill kills the adapter and salsa frame, and sends Detach; the broker's Detached
/// is the encoder's Exited.
#[tokio::test]
async fn kill_detaches_a_broker_session() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, fake) = fake_broker(4).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();
    let (_pids, _fds) = spawned_desktop(&control, S1, true).await;
    report_of(dir, &format!("{S1}.frame"));
    control
        .send(&ToSupervisor::Kill { session: S1.into() })
        .await
        .unwrap();
    let mut ended = std::collections::BTreeSet::new();
    while ended.len() < 3 {
        let (code, _, process) = exited_of(&control, S1).await;
        if process == ProcessKind::Broker {
            assert_eq!(code, Some(0), "detached, not failed");
        }
        assert!(ended.insert(format!("{process:?}")), "{process:?} twice");
    }
    assert_eq!(
        ended.into_iter().collect::<Vec<_>>(),
        ["Adapter", "Broker", "Frame"]
    );
    assert_eq!(fake.detaches(), [S1]);
    let text = logs.text();
    assert!(
        text.lines().any(|l| l.contains("display detached")
            && l.contains(S1)
            && l.contains("process=\"broker\"")
            && l.contains("reason=closed")),
        "{text}"
    );
    drop(fake.exit);
}

/// The broker's `Detached` is reported as the session's `Exited{process: Broker}`,
/// code 0 when closed and 1 when failed; a Detach it doesn't answer within 2 s is reported anyway,
/// at warn; and each end is reported once.
#[tokio::test]
async fn a_detached_session_is_reported_exited() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, fake) = fake_broker(4).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();
    // The edge keeps each session's fds, as it would.
    let mut held = Vec::new();
    for s in [S1, S2] {
        held.push(spawned_desktop(&control, s, true).await);
    }
    fake.send(FromBroker::Detached {
        session: S1.into(),
        failed: Some("bad picture memfd".into()),
    })
    .await;
    assert_eq!(
        exited_of(&control, S1).await,
        (Some(1), None, ProcessKind::Broker)
    );
    assert!(
        logs.text().lines().any(|l| l.contains("display detached")
            && l.contains(S1)
            && l.contains("reason=failed: bad picture memfd")),
        "{}",
        logs.text()
    );
    // A Detach the broker doesn't answer.
    fake.plays(S2, Plays::Deaf);
    control
        .send(&ToSupervisor::Kill { session: S2.into() })
        .await
        .unwrap();
    let asked = std::time::Instant::now();
    loop {
        let (code, signal, process) = exited_of(&control, S2).await;
        if process == ProcessKind::Broker {
            assert_eq!((code, signal), (Some(0), None));
            break;
        }
    }
    assert!(asked.elapsed() >= Duration::from_millis(1900));
    assert!(
        logs.text()
            .contains("the gpu broker didn't answer the session's Detach"),
        "{}",
        logs.text()
    );
    // Its late Detached reports nothing more: the next message is S3's.
    fake.send(FromBroker::Detached {
        session: S2.into(),
        failed: None,
    })
    .await;
    control.send(&desktop(S3, false)).await.unwrap();
    loop {
        match next(&control).await.0 {
            FromSupervisor::Spawned { session, .. } if session == S3 => break,
            FromSupervisor::Exited {
                session, process, ..
            } => assert!(
                !(session == S2 && process == ProcessKind::Broker),
                "S2's end reported twice"
            ),
            other => panic!("{other:?}"),
        }
    }
    drop(fake.exit);
}

/// The edge's `Gpu`, answered with what the broker does.
async fn gpu_state(control: &IpcSocket) -> Option<salsa_ipc::control::GpuState> {
    control.send(&ToSupervisor::Gpu).await.unwrap();
    match next(control).await.0 {
        FromSupervisor::Gpu(state) => state,
        other => panic!("Gpu's answer: {other:?}"),
    }
}

/// The GPU broker's telemetry: the edge's `Gpu` gets the broker's backend, device and name, the
/// desktops attached against `[gpu] sessions`, and its latest `Usage`; None without a broker, and
/// once the broker has exited.
#[tokio::test]
async fn the_edge_learns_what_the_broker_is_doing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let control = salsa_supervisor::in_process(Adapters::new(stand_in(dir))).unwrap();
    control.hello(Channel::Control).await.unwrap();
    assert_eq!(gpu_state(&control).await, None, "no broker");

    let (broker, fake) = fake_broker(2).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();
    let (_pids, _fds) = spawned_desktop(&control, S1, true).await;
    let state = gpu_state(&control).await.expect("a broker");
    assert_eq!(
        state,
        salsa_ipc::control::GpuState {
            backend: "nvenc".into(),
            device: 0,
            name: "Test GPU".into(),
            attached: 1,
            capacity: 2,
            usage: None,
        }
    );
    let usage = salsa_ipc::broker::GpuUsage {
        encoder_percent: Some(37),
        memory_used: Some(1 << 30),
        memory_total: Some(24 << 30),
        encoder_sessions: Some(3),
        encoder_fps: Some(58),
        encoder_latency_us: Some(1200),
    };
    fake.send(FromBroker::Usage(usage)).await;
    let mut state = gpu_state(&control).await.unwrap();
    for _ in 0..100 {
        if state.usage.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        state = gpu_state(&control).await.unwrap();
    }
    assert_eq!(state.usage, Some(usage));

    let mut fake = fake;
    fake.exit.take().unwrap().send((Some(1), None)).unwrap();
    // Its session ends with it.
    loop {
        if let FromSupervisor::Exited { session, .. } = next(&control).await.0 {
            assert_eq!(session, S1);
            break;
        }
    }
    assert_eq!(gpu_state(&control).await, None, "the broker has gone");
}

/// When the broker exits, every session it encoded ends with its code and signal, and
/// the others go on; with nothing to start it again, later desktops get their own salsa encode.
#[tokio::test]
async fn a_broker_that_exits_ends_its_sessions_alone() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, fake) = fake_broker(4).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();
    // The edge keeps each session's fds, as it would.
    let mut held = Vec::new();
    for s in [S1, S2] {
        held.push(spawned_desktop(&control, s, true).await);
    }
    let (own, _fds) = spawned_desktop(&control, S3, false).await;
    assert_eq!(own.encoder, Encoder::Process);
    let mut fake = fake;
    fake.exit.take().unwrap().send((None, Some(9))).unwrap();
    let mut ended = std::collections::BTreeSet::new();
    while ended.len() < 2 {
        match next(&control).await.0 {
            FromSupervisor::Exited {
                session,
                code,
                signal,
                process: ProcessKind::Broker,
            } => {
                assert_eq!((code, signal), (None, Some(9)));
                ended.insert(session);
            }
            other => panic!("only the broker's sessions end: {other:?}"),
        }
    }
    assert_eq!(ended.into_iter().collect::<Vec<_>>(), [S1, S2]);
    assert!(
        logs.text().contains(
            "gpu broker exited code=none signal=9; desktops encode in software until it is \
                 started again"
        ),
        "{}",
        logs.text()
    );
    // S3's processes go on; a new person's desktop gets its own salsa encode, with no Attach.
    let alive_s3 = report_of(dir, &format!("{S3}.encode"))["pid"]
        .as_u64()
        .unwrap() as u32;
    assert!(alive(alive_s3));
    let (pids, _fds) = spawned_desktop(&control, S4, true).await;
    assert_eq!(pids.encoder, Encoder::Process);
    report_of(dir, &format!("{S4}.encode"));
    assert_eq!(fake.attached(), [S1, S2]);
}

/// A broker that exits is started again a second later. Its sessions
/// end as before (the edge restarts their displays); meanwhile a person's desktop gets its own
/// salsa encode; once the new one is ready, people's desktops attach to it.
#[tokio::test]
async fn a_broker_that_exits_is_started_again() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, mut fake) = fake_broker(4).await;
    let (second_tx, second_rx) = tokio::sync::oneshot::channel::<Fake>();
    let second_tx = Arc::new(Mutex::new(Some(second_tx)));
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let again: salsa_supervisor::broker::Again = {
        let (second_tx, starts) = (second_tx.clone(), starts.clone());
        Arc::new(move || {
            let (second_tx, starts) = (second_tx.clone(), starts.clone());
            Box::pin(async move {
                starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (broker, fake) = fake_broker(4).await;
                if let Some(tx) = second_tx.lock().unwrap().take() {
                    let _ = tx.send(fake);
                }
                Some(broker)
            })
        })
    };
    let control = salsa_supervisor::in_process(
        Adapters::new(stand_in(dir))
            .with_broker(Some(broker))
            .with_broker_again(again),
    )
    .unwrap();
    control.hello(Channel::Control).await.unwrap();
    let _held = spawned_desktop(&control, S1, true).await;
    fake.exit.take().unwrap().send((None, Some(9))).unwrap();
    match next(&control).await.0 {
        FromSupervisor::Exited {
            session,
            process: ProcessKind::Broker,
            ..
        } => assert_eq!(session, S1),
        other => panic!("the broker's session ends: {other:?}"),
    }
    // Before it is started again, a person's desktop gets its own salsa encode.
    let (pids, _fds) = spawned_desktop(&control, S2, true).await;
    assert_eq!(pids.encoder, Encoder::Process);
    let second = tokio::time::timeout(Duration::from_secs(5), second_rx)
        .await
        .expect("started again within 5 s")
        .unwrap();
    assert!(
        logs.text().contains("gpu broker starts again in 1s"),
        "{}",
        logs.text()
    );
    // Once it runs, a person's desktop attaches to it.
    // (The fake answers as it is made: the supervisor takes it as its broker soon after.)
    let mut attached = None;
    for n in 3..60u32 {
        let session = format!("s-{n:024}");
        let (pids, _fds) = spawned_desktop(&control, &session, true).await;
        if pids.encoder != Encoder::Process {
            assert_eq!(pids.encode, BROKER_PID);
            attached = Some(session);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let attached = attached.expect("a desktop attached to the new broker");
    assert_eq!(second.attached(), [attached]);
    assert_eq!(starts.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// A session the broker detached just before it exited is reported as detached
/// (code 0), though the supervisor sees the broker's exit first; the others end with the
/// broker's own code and signal.
#[tokio::test]
async fn a_detached_session_is_reported_as_such_though_the_broker_exits_at_once() {
    let (_logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (broker, mut fake) = fake_broker(4).await;
    let control =
        salsa_supervisor::in_process(Adapters::new(stand_in(dir)).with_broker(Some(broker)))
            .unwrap();
    control.hello(Channel::Control).await.unwrap();
    let mut held = Vec::new();
    for s in [S1, S2] {
        held.push(spawned_desktop(&control, s, true).await);
    }
    // Its exit first, then what it had sent: the supervisor reads the exit before the message.
    fake.exit.take().unwrap().send((None, Some(9))).unwrap();
    fake.send(FromBroker::Detached {
        session: S1.into(),
        failed: None,
    })
    .await;
    let mut ended = std::collections::BTreeMap::new();
    while ended.len() < 2 {
        match next(&control).await.0 {
            FromSupervisor::Exited {
                session,
                code,
                signal,
                process: ProcessKind::Broker,
            } => {
                ended.insert(session, (code, signal));
            }
            other => panic!("only the broker's sessions end: {other:?}"),
        }
    }
    assert_eq!(
        ended.into_iter().collect::<Vec<_>>(),
        [
            (S1.to_string(), (Some(0), None)),
            (S2.to_string(), (None, Some(9)))
        ]
    );
}

/// A stand-in `salsa broker`: it records its argv, uid, gid, process group, stdio and environment
/// in `DIR/broker.json`, does the channel's hello, sends `Ready`, and exits 0 at `Shutdown` or the
/// channel's end.
fn broker_stand_in(dir: &Path) -> PathBuf {
    let script = dir.join("broker-stand-in");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import json, os, socket, sys\n\
             d = {dir:?}\n\
             def target(fd):\n\
             \x20   try:\n\
             \x20       return os.readlink('/proc/self/fd/%d' % fd)\n\
             \x20   except OSError:\n\
             \x20       return None\n\
             env = dict(v.split(b'=', 1) for v in open('/proc/self/environ', 'rb').read().split(b'\\0') if v)\n\
             report = {{'argv': sys.argv[1:], 'uid': os.getuid(), 'gid': os.getgid(), 'pid': os.getpid(),\n\
             \x20         'pgid': os.getpgrp(), 'stdin': target(0),\n\
             \x20         'env': {{k.decode(): v.decode() for k, v in env.items()}}}}\n\
             json.dump(report, open(os.path.join(d, 'broker.json'), 'w'))\n\
             s = socket.socket(fileno=3)\n\
             s.recv(64)\n\
             s.send(bytes([0, {version}]))\n\
             def string(t):\n\
             \x20   b = t.encode()\n\
             \x20   return bytes([len(b)]) + b\n\
             s.send(bytes([0, {ready}]) + string('software') + bytes([0]) + string('software') + string('openh264') + bytes([0]))\n\
             while True:\n\
             \x20   m = s.recv(64)\n\
             \x20   if not m or m[1:2] == bytes([{shutdown}]):\n\
             \x20       sys.exit(0)\n",
            python = python().display(),
            dir = dir.display().to_string(),
            version = salsa_ipc::broker::BROKER_IPC_VERSION,
            ready = salsa_ipc::tag::<salsa_ipc::broker::FromBroker>("Ready"),
            shutdown = salsa_ipc::tag::<salsa_ipc::broker::ToBroker>("Shutdown"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// The broker starts with `--parent`, its backend, device, driver directory and
/// preset; in a process group of its own, stdin /dev/null, the adapter's cleared environment plus
/// `LD_LIBRARY_PATH` from `driver_dir`; in privileged mode as `[compartments] user`'s uid and gid
/// (here this test's own, which needs no root); in its cgroup with `[cgroups.broker]`'s limits;
/// ready before `start` returns, with its `gpu broker ready` line; and stopped by `Shutdown`.
#[tokio::test]
async fn privileged_broker_runs_as_the_compartments_user() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let program = broker_stand_in(dir);
    let (_root, own, cgroups) = fake_cgroups();
    let driver = tempfile::tempdir().unwrap();
    let gpu = salsa_ipc::control::GpuConfig {
        backend: salsa_ipc::control::GpuBackend::Nvenc,
        device: 3,
        driver_dir: Some(driver.path().to_path_buf()),
        preset: Some("p4".into()),
        sessions: 7,
    };
    let me = (
        nix::unistd::geteuid().as_raw(),
        nix::unistd::getegid().as_raw(),
    );
    let parent = std::process::id().to_string();
    let limits = salsa_ipc::control::Classes::default().broker;
    let mut broker = salsa_supervisor::broker::start(
        &program,
        &parent,
        &gpu,
        Some(me),
        Some(cgroups.clone()),
        limits,
    )
    .await
    .expect("the stand-in is ready");
    let r = report_of(dir, "broker");
    assert_eq!(
        (r["uid"].as_u64(), r["gid"].as_u64()),
        (Some(u64::from(me.0)), Some(u64::from(me.1)))
    );
    assert_eq!(
        r["argv"],
        serde_json::json!([
            "broker",
            "--parent",
            parent,
            "--backend",
            "nvenc",
            "--device",
            "3",
            "--driver-dir",
            driver.path().display().to_string(),
            "--preset",
            "p4"
        ])
    );
    assert_eq!(r["pgid"], r["pid"], "a process group of its own");
    assert_eq!(r["stdin"], "/dev/null");
    assert_eq!(
        r["env"]["LD_LIBRARY_PATH"],
        driver.path().display().to_string()
    );
    assert_eq!(r["env"]["GLIBC_TUNABLES"], "glibc.malloc.hugetlb=0");
    let interpreter = interpreter_environment();
    for key in r["env"].as_object().unwrap().keys() {
        assert!(
            ["LD_LIBRARY_PATH", "GLIBC_TUNABLES", "RUST_LOG"].contains(&key.as_str())
                || interpreter.contains(key),
            "the broker's environment has {key}: {r}"
        );
    }
    assert_eq!(broker.info().pid, r["pid"].as_u64().unwrap() as u32);
    assert_eq!(broker.info().sessions, 7);
    // Its cgroup: [cgroups.broker]'s defaults, holding it.
    let cat = |p: PathBuf| std::fs::read_to_string(p).unwrap();
    let cg = own.join("broker");
    assert_eq!(cat(cg.join("memory.max")), "2147483648");
    assert_eq!(cat(cg.join("pids.max")), "256");
    assert_eq!(cat(cg.join("cpu.max")), "80000 20000");
    assert_eq!(cat(cg.join("cgroup.procs")), r["pid"].to_string());
    let text = logs.text();
    let ready = text
        .lines()
        .find(|l| l.contains("gpu broker ready"))
        .unwrap_or_else(|| panic!("no ready line: {text}"));
    for part in [
        "backend=software",
        "device=0",
        "name=\"software\"",
        "driver=\"openh264\"",
        "preset=none",
        "sessions=7",
        &format!("pid={}", r["pid"]),
    ] {
        assert!(ready.contains(part), "{part} in {ready}");
    }
    // Shutdown: it exits, is reaped, and its cgroup goes.
    for entry in std::fs::read_dir(&cg).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    broker.shutdown().await;
    assert!(!alive(r["pid"].as_u64().unwrap() as u32));
    assert!(!cg.exists(), "its cgroup was removed");
}

/// A broker that can't serve sends `Unavailable{reason}` and exits 1 at once, so its
/// exit and its answer reach the supervisor together. The supervisor logs the reason every time,
/// not "it exited before it was ready" (that race lost the reason once).
#[tokio::test]
async fn an_unavailable_broker_is_logged_with_its_reason_though_it_exits_at_once() {
    let (logs, _guard) = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("unavailable-broker");
    std::fs::write(
        &script,
        format!(
            "#!{python} -I\n\
             import socket, sys\n\
             s = socket.socket(fileno=3)\n\
             s.recv(64)\n\
             s.send(bytes([0, {version}]))\n\
             reason = b'no NVIDIA driver: libcuda.so.1 can not be loaded'\n\
             s.send(bytes([0, {unavailable}, len(reason)]) + reason)\n\
             sys.exit(1)\n",
            python = python().display(),
            version = salsa_ipc::broker::BROKER_IPC_VERSION,
            unavailable = salsa_ipc::tag::<salsa_ipc::broker::FromBroker>("Unavailable"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let gpu = salsa_ipc::control::GpuConfig {
        backend: salsa_ipc::control::GpuBackend::Nvenc,
        device: 0,
        driver_dir: None,
        preset: Some("p1".into()),
        sessions: 4,
    };
    let parent = std::process::id().to_string();
    let limits = salsa_ipc::control::Classes::default().broker;
    // Each time, this test's one thread is held for 400 ms once the supervisor waits for the
    // broker, as a busy host would hold it: the broker answers and exits meanwhile, so the
    // supervisor finds both at once, and tokio's select would take either first.
    const TIMES: usize = 20;
    for _ in 0..TIMES {
        let (broker, ()) = tokio::join!(
            salsa_supervisor::broker::start(&script, &parent, &gpu, None, None, limits),
            async {
                tokio::time::sleep(Duration::from_millis(5)).await;
                std::thread::sleep(Duration::from_millis(400));
            }
        );
        assert!(broker.is_none(), "an unavailable broker isn't started");
    }
    let text = logs.text();
    let said = text
        .lines()
        .filter(|l| {
            l.contains(
                "gpu broker unavailable: no NVIDIA driver: libcuda.so.1 can not be loaded; \
                 desktops encode in software",
            )
        })
        .count();
    assert_eq!(said, TIMES, "{text}");
}

/// A tracer of `pid` in a process of its own, which never waits for it: a traced process's zombie
/// is its tracer's to reap, so its parent can't reap it, as it can't reap one with a thread inside
/// `fdatasync` on a disk that doesn't answer, SIGKILL or not. It traces until it is killed.
fn tracer(pid: u32) -> std::process::Child {
    use std::io::BufRead;
    let mut tracer = std::process::Command::new(python())
        .args([
            "-I",
            "-c",
            "import ctypes, sys\n\
             libc = ctypes.CDLL(None, use_errno=True)\n\
             if libc.ptrace(0x4206, ctypes.c_long(int(sys.argv[1])), None, None) != 0:\n\
             \x20   sys.exit('PTRACE_SEIZE: errno %d' % ctypes.get_errno())\n\
             print('seized', flush=True)\n\
             sys.stdin.read()\n",
            &pid.to_string(),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(tracer.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "seized\n", "the tracer didn't seize {pid}");
    tracer
}

/// A stop gives up on a process it can't reap by its deadline, and names it (`salsa serve` logs
/// those it left); the others are reaped.
#[tokio::test]
async fn reap_until_names_what_it_cant_reap() {
    let _logs = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(format!("{S1}.mode")), "traceable").unwrap();
    let mut adapters = Adapters::new(stand_in(dir.path()));
    let mut pids = Vec::new();
    for session in [S1, S2] {
        let dial = salsa_supervisor::Dial::Target {
            name: "t",
            owner: "",
        };
        let started = adapters
            .spawn(session, dial, None, SessionClass::Terminal, false)
            .await
            .unwrap();
        pids.push(started.pid);
    }
    let traceable = dir.path().join(format!("{S1}.traceable"));
    // The deadline moves on by a look's lateness over a second: the host stops the whole VM for
    // about 15 s, and a stop inside this wait spent the stand-in's 10 s
    // with it stopped too, as `salsa-dev`'s desktop `Deadline` counts a pause as no one's silence.
    let mut ready = tokio::time::Instant::now() + Duration::from_secs(10);
    while !traceable.exists() {
        assert!(
            alive(pids[0]),
            "the stand-in exited before it became traceable"
        );
        let now = tokio::time::Instant::now();
        assert!(
            now < ready,
            "the stand-in never became traceable (it {} its report)",
            if dir.path().join(format!("{S1}.json")).exists() {
                "wrote"
            } else {
                "hadn't written"
            }
        );
        let due = now + Duration::from_millis(10);
        tokio::time::sleep_until(due).await;
        let late = tokio::time::Instant::now().saturating_duration_since(due);
        if late >= Duration::from_secs(1) {
            ready += late;
        }
    }
    let mut tracer = tracer(pids[0]);

    let start = tokio::time::Instant::now();
    let left = adapters
        .reap_until(start + Duration::from_millis(500))
        .await;
    let took = start.elapsed();
    assert_eq!(
        left,
        vec![format!("adapter of session {S1} (pid {})", pids[0])]
    );
    assert!(
        took >= Duration::from_millis(500),
        "it gave up after {took:?}"
    );
    assert!(took < Duration::from_secs(2), "it gave up after {took:?}");
    // S2's adapter was reaped: its pid is gone.
    assert!(!alive(pids[1]), "S2's adapter wasn't reaped");

    // Once the tracer is gone, the process is its parent's to reap again.
    tracer.kill().unwrap();
    tracer.wait().unwrap();
    assert!(
        adapters
            .reap_until(tokio::time::Instant::now() + Duration::from_secs(10))
            .await
            .is_empty()
    );
}

/// Edge-restart survival: when the edge dies, a kept desktop's adapter runs on, and its display
/// processes are killed and reaped (their channels went with the edge: the next edge starts its
/// own), so that the next edge's `SpawnDisplay` for it is taken; an unkept session ends whole.
#[tokio::test]
async fn a_kept_desktop_s_display_ends_with_its_edge() {
    let _logs = Captured::start();
    let dir = tempfile::tempdir().unwrap();
    let mut adapters = Adapters::new(stand_in(dir.path()));
    let mut started = Vec::new();
    for session in [S1, S2] {
        let dial = salsa_supervisor::Dial::Target {
            name: "dev-vnc",
            owner: "",
        };
        started.push(
            adapters
                .spawn(session, dial, None, SessionClass::Full, false)
                .await
                .unwrap(),
        );
    }
    let fds = started[0]
        .fds
        .iter()
        .map(|fd| fd.try_clone().unwrap())
        .collect();
    adapters
        .keep(S1, ProcessKind::Adapter, b"{}".to_vec(), fds)
        .unwrap();
    adapters
        .end_unkept(tokio::time::Instant::now() + Duration::from_secs(5))
        .await;
    let display = |s: &salsa_supervisor::Started| {
        let d = s.display.as_ref().unwrap();
        [d.pids.frame, d.pids.encode]
    };
    assert!(alive(started[0].pid), "the kept adapter runs on");
    for pid in display(&started[0]).into_iter().chain(display(&started[1])) {
        assert!(!alive(pid), "a display process ({pid}) outlived its edge");
    }
    assert!(
        !alive(started[1].pid),
        "the unkept adapter outlived its edge"
    );
    assert_eq!(adapters.kept().len(), 1, "S1 is still kept");
    let again = adapters.spawn_display(S1, false).await.unwrap();
    assert!(alive(again.pids.frame) && alive(again.pids.encode));
    adapters.kill_all();
    adapters.reap_all().await;
}
