//! What every child of the supervisor does first: die with the supervisor,
//! refuse fds it shouldn't hold, and take ownership of the fds it was given.

use std::io;
use std::os::fd::{OwnedFd, RawFd};

use nix::sys::signal::Signal;

/// Sets `PR_SET_PDEATHSIG(SIGKILL)`, checks that the parent is still `parent`, and checks that no
/// fd other than 0–2 and `inherited` is open. The error is the reason to exit 1.
///
/// Call it before anything else, while the process has one thread: the death signal follows the
/// parent *thread* that started this process, and the fd list must not race anything opening fds.
pub fn start(parent: u32, inherited: &[RawFd]) -> Result<(), String> {
    nix::sys::prctl::set_pdeathsig(Signal::SIGKILL)
        .map_err(|e| format!("PR_SET_PDEATHSIG failed: {e}"))?;
    // If the supervisor died before the death signal took effect, the parent has changed.
    let ppid = nix::unistd::getppid().as_raw();
    if u32::try_from(ppid).ok() != Some(parent) {
        return Err(format!(
            "the parent is {ppid}, not the supervisor ({parent})"
        ));
    }
    // Anything else is a leak from the supervisor: refuse to run (fail closed) rather than hold
    // someone else's fd.
    match unexpected_fds(inherited) {
        Ok(fds) if fds.is_empty() => Ok(()),
        Ok(fds) => Err(format!(
            "unexpected inherited fds {fds:?}; only 0-2 and {inherited:?} are allowed"
        )),
        Err(e) => Err(format!("listing /proc/self/fd: {e}")),
    }
}

/// Open fds other than 0–2, `allowed`, and the directory being listed.
pub fn unexpected_fds(allowed: &[RawFd]) -> nix::Result<Vec<RawFd>> {
    use nix::fcntl::OFlag;
    use nix::sys::stat::Mode;
    use std::os::fd::AsRawFd;

    let mut dir = nix::dir::Dir::open(
        "/proc/self/fd",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    let own = dir.as_raw_fd();
    let mut fds = Vec::new();
    for entry in dir.iter() {
        let entry = entry?;
        let Some(fd) = entry
            .file_name()
            .to_str()
            .ok()
            .and_then(|name| name.parse::<RawFd>().ok())
        else {
            continue; // `.` and `..`
        };
        if fd > 2 && fd != own && !allowed.contains(&fd) {
            fds.push(fd);
        }
    }
    Ok(fds)
}

/// Takes ownership of inherited fds by number: each becomes an `OwnedFd` (a copy, close-on-exec,
/// that this process sent itself over a UNIX socket pair with `SCM_RIGHTS`), and the number is
/// closed.
///
/// No safe API owns an fd by its number; this one makes a new fd that is owned from the start.
/// Sending a number takes no ownership (`nix`'s `ScmRights`), and what arrives is owned
/// (`rustix`'s `recvmsg`). Not `pidfd_getfd` on the process's own pidfd: container runtimes'
/// default seccomp profiles (Docker's, containerd's) refuse it without `CAP_SYS_PTRACE`.
/// Call it once per fd, before anything could own or close the number.
pub fn claim(fds: &[RawFd]) -> io::Result<Vec<OwnedFd>> {
    use nix::sys::socket::{
        AddressFamily, ControlMessage, MsgFlags, SockFlag, SockType, UnixAddr, sendmsg, socketpair,
    };
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use std::mem::MaybeUninit;
    use std::os::fd::AsRawFd;

    let (tx, rx) = socketpair(
        AddressFamily::Unix,
        SockType::Datagram,
        None,
        SockFlag::SOCK_CLOEXEC,
    )?;
    let mut owned = Vec::with_capacity(fds.len());
    for &fd in fds {
        sendmsg::<UnixAddr>(
            tx.as_raw_fd(),
            &[io::IoSlice::new(&[0])],
            &[ControlMessage::ScmRights(&[fd])],
            MsgFlags::empty(),
            None,
        )?;
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut ancillary = RecvAncillaryBuffer::new(&mut space);
        let mut byte = [0u8; 1];
        recvmsg(
            &rx,
            &mut [io::IoSliceMut::new(&mut byte)],
            &mut ancillary,
            RecvFlags::CMSG_CLOEXEC,
        )?;
        let copy = ancillary.drain().find_map(|message| match message {
            RecvAncillaryMessage::ScmRights(mut rights) => rights.next(),
            _ => None,
        });
        owned.push(copy.ok_or_else(|| io::Error::other(format!("fd {fd} didn't arrive")))?);
        nix::unistd::close(fd)?;
    }
    Ok(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, IntoRawFd};
    use std::os::unix::net::UnixStream;

    /// A number becomes an owned, close-on-exec copy of the same socket, and the number is
    /// closed; a number that isn't open is an error.
    #[test]
    fn claim_owns_a_copy_and_closes_the_number() {
        use nix::fcntl::{FcntlArg, FdFlag, fcntl};
        let open = |fd: RawFd| std::fs::symlink_metadata(format!("/proc/self/fd/{fd}")).is_ok();
        let (mine, theirs) = UnixStream::pair().unwrap();
        let number = theirs.into_raw_fd();
        assert!(open(number));
        let copy = claim(&[number]).unwrap().pop().unwrap();
        assert_ne!(copy.as_raw_fd(), number);
        let flags = FdFlag::from_bits_truncate(fcntl(&copy, FcntlArg::F_GETFD).unwrap());
        assert!(flags.contains(FdFlag::FD_CLOEXEC));
        // Nextest runs each test in a process of its own: nothing else reuses the number.
        assert!(!open(number));
        let mut copy = UnixStream::from(copy);
        copy.write_all(b"hi").unwrap();
        let mut got = [0u8; 2];
        (&mine).read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hi");
        // Not `number`, which the socket pair inside may now reuse.
        assert!(!open(999));
        assert!(claim(&[999]).is_err());
    }
}
