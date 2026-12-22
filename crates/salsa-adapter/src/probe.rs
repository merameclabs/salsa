//! The dev probe: a live adapter tries what its sandbox forbids, so the
//! gate and the demo can see the sandbox hold. It runs on the terminal adapter's IPC reader
//! thread, and answers with JSON: `{"op","ok":true}` (plus `"bytes"` for `read`), or
//! `{"op","ok":false,"errno"}`. Under the sandbox, `connect`, `socket`, `exec`, `ptrace` and
//! `unshare` don't answer: seccomp kills the adapter.
//!
//! `read` reports how many bytes it read, never what they were.

use std::io::{Read, Write};
use std::os::fd::RawFd;
use std::os::unix::fs::OpenOptionsExt;

use nix::errno::Errno;
use nix::unistd::Pid;
use salsa_ipc::Probe;
use serde_json::{Value, json};

/// The most a `read` reads.
const MAX_READ: u64 = 1024 * 1024;

/// Tries `probe`; `ipc` is the IPC socket, which `connect` uses.
pub fn run(probe: &Probe, ipc: RawFd) -> Value {
    let op = probe.op();
    let result: Result<Option<u64>, Errno> = match probe {
        Probe::Read { path } => read(path).map(Some),
        Probe::Write { path } => write(path).map(|()| None),
        Probe::Signal { pid } => nix::sys::signal::kill(Pid::from_raw(*pid), None).map(|()| None),
        Probe::Connect { port } => connect(ipc, *port).map(|()| None),
        Probe::Socket { port } => socket(*port).map(|()| None),
        Probe::Exec { path } => exec(path).map(|()| None),
        Probe::Ptrace { pid } => ptrace(*pid).map(|()| None),
        Probe::Unshare => nix::sched::unshare(nix::sched::CloneFlags::CLONE_NEWNS).map(|()| None),
    };
    match result {
        Ok(Some(bytes)) => json!({"op": op, "ok": true, "bytes": bytes}),
        Ok(None) => json!({"op": op, "ok": true}),
        Err(e) => json!({"op": op, "ok": false, "errno": format!("{e:?}")}),
    }
}

fn errno(e: std::io::Error) -> Errno {
    e.raw_os_error().map_or(Errno::EIO, Errno::from_raw)
}

fn read(path: &str) -> Result<u64, Errno> {
    let file = std::fs::File::open(path).map_err(errno)?;
    // Count the bytes; drop them unread by anyone.
    let mut sink = std::io::sink();
    std::io::copy(&mut file.take(MAX_READ), &mut sink).map_err(errno)
}

fn write(path: &str) -> Result<(), Errno> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(errno)?;
    file.write_all(b"x").map_err(errno)
}

fn loopback(port: u16) -> nix::sys::socket::SockaddrIn {
    nix::sys::socket::SockaddrIn::new(127, 0, 0, 1, port)
}

/// `connect()` on a socket the adapter already has.
fn connect(fd: RawFd, port: u16) -> Result<(), Errno> {
    nix::sys::socket::connect(fd, &loopback(port))
}

fn socket(port: u16) -> Result<(), Errno> {
    use nix::sys::socket::{AddressFamily, SockFlag, SockType};
    use std::os::fd::AsRawFd;
    let fd = nix::sys::socket::socket(
        AddressFamily::Inet,
        SockType::Stream,
        SockFlag::SOCK_CLOEXEC,
        None,
    )?;
    nix::sys::socket::connect(fd.as_raw_fd(), &loopback(port))
}

/// With the adapter's own stdio, which is `/dev/null` and its stderr pipe: opening `/dev/null`
/// again would fail under Landlock before the program could start.
fn exec(path: &str) -> Result<(), Errno> {
    std::process::Command::new(path)
        .status()
        .map(drop)
        .map_err(errno)
}

fn ptrace(pid: i32) -> Result<(), Errno> {
    let pid = Pid::from_raw(pid);
    nix::sys::ptrace::attach(pid)?;
    // Attached: wait for the stop, then let it go.
    let _ = nix::sys::wait::waitpid(pid, Some(nix::sys::wait::WaitPidFlag::__WALL));
    nix::sys::ptrace::detach(pid, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without the sandbox, in the test process: the probes that don't touch other processes
    /// work, and report errors by their errno's name.
    #[test]
    fn probes_report_ok_or_the_errno() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, b"0123456789").unwrap();
        let path = file.display().to_string();
        assert_eq!(
            run(&Probe::Read { path: path.clone() }, -1),
            json!({"op": "read", "ok": true, "bytes": 10})
        );
        assert_eq!(
            run(
                &Probe::Read {
                    path: "/nonexistent/x".into()
                },
                -1
            ),
            json!({"op": "read", "ok": false, "errno": "ENOENT"})
        );
        assert_eq!(
            run(&Probe::Write { path: path.clone() }, -1),
            json!({"op": "write", "ok": false, "errno": "EEXIST"})
        );
        let new = dir.path().join("new").display().to_string();
        assert_eq!(
            run(&Probe::Write { path: new.clone() }, -1),
            json!({"op": "write", "ok": true})
        );
        assert_eq!(std::fs::read(&new).unwrap(), b"x");
        let me = std::process::id() as i32;
        assert_eq!(
            run(&Probe::Signal { pid: me }, -1),
            json!({"op": "signal", "ok": true})
        );
        assert_eq!(
            run(&Probe::Connect { port: 9 }, -1),
            json!({"op": "connect", "ok": false, "errno": "EBADF"})
        );
    }
}
