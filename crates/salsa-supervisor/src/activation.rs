//! Sockets a service manager bound for `salsa serve` before it started: systemd's socket
//! activation (`LISTEN_PID`, `LISTEN_FDS`, and the fds from 3 on). A `.socket` unit with
//! `ListenStream=` on `--listen`'s address (and `ListenDatagram=` on it, for WebTransport) hands
//! `salsa serve` its port bound, so nothing else can take it between the pick and the start; the
//! checks start it the same way on the ports they hold (`tools/held_port.py`).
//!
//! Each socket is matched by its address: the TCP listener on `--listen`'s, the UDP socket on the
//! listener's. A listener on another address is refused, so that a unit and a config that
//! disagree say so at the start rather than serve somewhere else.

use std::ffi::OsStr;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::os::fd::{OwnedFd, RawFd};

use nix::sys::socket::{SockType, getsockopt, sockopt};

/// The first fd of the sockets passed (`SD_LISTEN_FDS_START`).
pub const FIRST: RawFd = 3;
/// More than this many is a mistake in the environment, not a socket unit.
const MAX: RawFd = 64;

/// The fds that `LISTEN_PID` and `LISTEN_FDS` pass to the process `pid`: none when `LISTEN_PID`
/// is unset or names another process (a parent's variables, inherited), as systemd's
/// `sd_listen_fds` reads them. Read it before anything closes or opens an fd.
pub fn fds(
    listen_pid: Option<&OsStr>,
    listen_fds: Option<&OsStr>,
    pid: u32,
) -> Result<Vec<RawFd>, String> {
    let Some(listen_pid) = listen_pid else {
        return Ok(Vec::new());
    };
    if listen_pid.to_str().and_then(|p| p.parse::<u32>().ok()) != Some(pid) {
        return Ok(Vec::new());
    }
    let n = listen_fds
        .and_then(OsStr::to_str)
        .and_then(|n| n.parse::<RawFd>().ok())
        .filter(|n| (0..=MAX).contains(n))
        .ok_or_else(|| {
            format!(
                "LISTEN_PID names this process, and LISTEN_FDS isn't a count of sockets from 0 to \
                 {MAX}: {listen_fds:?}"
            )
        })?;
    Ok((FIRST..FIRST + n).collect())
}

/// The sockets passed, sorted by kind.
#[derive(Debug, Default)]
pub struct Inherited {
    tcp: Vec<TcpListener>,
    udp: Vec<UdpSocket>,
}

impl Inherited {
    /// Sorts `fds`: each must be a TCP socket that listens, or a UDP socket.
    pub fn sort(fds: Vec<OwnedFd>) -> Result<Self, String> {
        let mut inherited = Self::default();
        for fd in fds {
            let kind = getsockopt(&fd, sockopt::SockType);
            let listening = getsockopt(&fd, sockopt::AcceptConn).unwrap_or(false);
            match kind {
                Ok(SockType::Stream) if listening => inherited.tcp.push(TcpListener::from(fd)),
                Ok(SockType::Datagram) => inherited.udp.push(UdpSocket::from(fd)),
                Ok(SockType::Stream) => {
                    return Err(format!(
                        "a TCP socket passed in LISTEN_FDS doesn't listen ({})",
                        TcpListener::from(fd)
                            .local_addr()
                            .map_or_else(|e| e.to_string(), |a| a.to_string())
                    ));
                }
                Ok(other) => {
                    return Err(format!(
                        "a socket passed in LISTEN_FDS is {other:?}, not TCP or UDP"
                    ));
                }
                Err(e) => return Err(format!("an fd passed in LISTEN_FDS isn't a socket: {e}")),
            }
        }
        Ok(inherited)
    }

    pub fn is_empty(&self) -> bool {
        self.tcp.is_empty() && self.udp.is_empty()
    }

    /// The listener on `addr`, and with `udp` the UDP socket on its address, if one was passed:
    /// `None` when none was. A listener on another address is an error, and so is a UDP socket on
    /// another address while `udp`; without `udp`, a UDP socket passed is closed.
    pub fn take(
        mut self,
        addr: SocketAddr,
        udp: bool,
    ) -> Result<(TcpListener, Option<UdpSocket>), String> {
        let at = |a: std::io::Result<SocketAddr>| a.ok() == Some(addr);
        let listener = match self.tcp.iter().position(|l| at(l.local_addr())) {
            Some(i) => self.tcp.swap_remove(i),
            None => {
                return Err(format!(
                    "the sockets passed in LISTEN_FDS listen on {}, not on --listen {addr}",
                    addrs(self.tcp.iter().map(TcpListener::local_addr))
                ));
            }
        };
        if !self.tcp.is_empty() {
            return Err(format!(
                "salsa serve listens on --listen {addr} alone, and LISTEN_FDS passed listeners on \
                 {} too",
                addrs(self.tcp.iter().map(TcpListener::local_addr))
            ));
        }
        if !udp {
            return Ok((listener, None));
        }
        let socket = self
            .udp
            .iter()
            .position(|u| at(u.local_addr()))
            .map(|i| self.udp.swap_remove(i));
        if !self.udp.is_empty() {
            return Err(format!(
                "WebTransport is served on UDP {addr} alone, and LISTEN_FDS passed UDP sockets on \
                 {} too",
                addrs(self.udp.iter().map(UdpSocket::local_addr))
            ));
        }
        Ok((listener, socket))
    }
}

fn addrs(addrs: impl Iterator<Item = std::io::Result<SocketAddr>>) -> String {
    let addrs: Vec<String> = addrs
        .map(|a| a.map_or_else(|e| format!("({e})"), |a| a.to_string()))
        .collect();
    if addrs.is_empty() {
        "no TCP address".to_owned()
    } else {
        addrs.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(s: &str) -> Option<&OsStr> {
        Some(OsStr::new(s))
    }

    #[test]
    fn listen_fds_are_read_for_this_process_alone() {
        assert_eq!(fds(None, os("2"), 7), Ok(vec![]));
        assert_eq!(fds(os("8"), os("2"), 7), Ok(vec![]));
        assert_eq!(fds(os("x"), os("2"), 7), Ok(vec![]));
        assert_eq!(fds(os("7"), os("2"), 7), Ok(vec![3, 4]));
        assert_eq!(fds(os("7"), os("0"), 7), Ok(vec![]));
        for bad in [None, os("-1"), os("two"), os("65")] {
            let err = fds(os("7"), bad, 7).unwrap_err();
            assert!(err.contains("LISTEN_FDS"), "{err}");
        }
    }

    fn listener() -> TcpListener {
        TcpListener::bind("127.0.0.1:0").unwrap()
    }

    fn sorted(fds: Vec<OwnedFd>) -> Inherited {
        Inherited::sort(fds).unwrap()
    }

    #[test]
    fn the_sockets_on_the_listen_address_are_taken() {
        let l = listener();
        let addr = l.local_addr().unwrap();
        let u = UdpSocket::bind(addr).unwrap();
        let inherited = sorted(vec![OwnedFd::from(u), OwnedFd::from(l)]);
        let (l, u) = inherited.take(addr, true).unwrap();
        assert_eq!(l.local_addr().unwrap(), addr);
        assert_eq!(u.unwrap().local_addr().unwrap(), addr);
    }

    #[test]
    fn a_listener_alone_leaves_the_udp_socket_to_the_server() {
        let l = listener();
        let addr = l.local_addr().unwrap();
        let (_, u) = sorted(vec![OwnedFd::from(l)]).take(addr, true).unwrap();
        assert!(u.is_none());
    }

    #[test]
    fn without_webtransport_a_udp_socket_passed_is_closed() {
        let l = listener();
        let addr = l.local_addr().unwrap();
        let u = UdpSocket::bind(addr).unwrap();
        let (_, u) = sorted(vec![OwnedFd::from(l), OwnedFd::from(u)])
            .take(addr, false)
            .unwrap();
        assert!(u.is_none());
        // Closed: the port is free again.
        UdpSocket::bind(addr).unwrap();
    }

    #[test]
    fn a_listener_elsewhere_is_refused() {
        let (a, b) = (listener(), listener());
        let (addr_a, addr_b) = (a.local_addr().unwrap(), b.local_addr().unwrap());
        let err = sorted(vec![OwnedFd::from(b)])
            .take(addr_a, true)
            .unwrap_err();
        assert!(
            err.contains(&format!("listen on {addr_b}, not on --listen {addr_a}")),
            "{err}"
        );
        let b = TcpListener::bind("127.0.0.1:0").unwrap();
        let err = sorted(vec![OwnedFd::from(a), OwnedFd::from(b)])
            .take(addr_a, true)
            .unwrap_err();
        assert!(err.contains("passed listeners on"), "{err}");
    }

    #[test]
    fn a_udp_socket_elsewhere_is_refused() {
        let l = listener();
        let addr = l.local_addr().unwrap();
        let u = UdpSocket::bind("127.0.0.1:0").unwrap();
        let err = sorted(vec![OwnedFd::from(l), OwnedFd::from(u)])
            .take(addr, true)
            .unwrap_err();
        assert!(err.contains("UDP sockets on"), "{err}");
    }

    #[test]
    fn a_socket_that_does_not_listen_is_refused() {
        let s = nix::sys::socket::socket(
            nix::sys::socket::AddressFamily::Inet,
            SockType::Stream,
            nix::sys::socket::SockFlag::SOCK_CLOEXEC,
            None,
        )
        .unwrap();
        let err = Inherited::sort(vec![s]).unwrap_err();
        assert!(err.contains("doesn't listen"), "{err}");
        let file = OwnedFd::from(tempfile::tempfile().unwrap());
        let err = Inherited::sort(vec![file]).unwrap_err();
        assert!(err.contains("isn't a socket"), "{err}");
    }
}
