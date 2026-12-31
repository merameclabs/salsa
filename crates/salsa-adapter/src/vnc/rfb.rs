//! RFB on the wire: the client's handshake with VNC authentication,
//! Apple's ([`super::ard`]) or VeNCrypt's X.509 TLS ([`super::vencrypt`]), in RFB 3.8, 3.7 or
//! 3.3, the server's messages, read with every length checked, and the client's messages.
//!
//! The handshake runs on a blocking socket within one deadline. Nothing here holds a framebuffer:
//! a Raw rect is read in bands by the caller (`super::translate`).

use super::Socket;
use std::cell::Cell;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use des::Des;
use des::cipher::{BlockCipherEncrypt, KeyInit};
use salsa_ipc::FailCode;
use zeroize::Zeroizing;

use super::vencrypt::Sub;
use crate::pause::PAUSED_PAST;
use crate::{Failure, fail};

/// How long the handshake may take, from the dial to the encodings.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest reason or desktop name the adapter reads.
pub const MAX_TEXT: u32 = 4096;
/// The longest reason that reaches the log.
const MAX_LOGGED_REASON: usize = 256;
/// The largest framebuffer side, and area (8192 × 4096).
pub use salsa_proto::display::MAX_SIDE;
pub const MAX_AREA: u64 = 33_554_432;
/// The largest ServerCutText the adapter reads: 1 MiB of Latin-1. A longer one is skipped.
pub const MAX_CUT_TEXT: u32 = 1024 * 1024;
/// The largest cursor side.
pub use salsa_proto::cursor::MAX_CURSOR_SIDE;

/// Security types.
pub const SECURITY_NONE: u8 = 1;
pub const SECURITY_VNC: u8 = 2;
/// VeNCrypt: TLS, and an authentication inside it ([`super::vencrypt`]).
pub const SECURITY_VENCRYPT: u8 = 19;
/// Apple Remote Desktop: a user and password ([`super::ard`]).
pub const SECURITY_ARD: u8 = 30;

/// What the handshake authenticates with: the target's user, if it has one, and its password;
/// and, for VeNCrypt's TLS, its host (SNI, when it is a name, and the name a CA's certificate
/// must carry) and how its certificate is trusted.
#[derive(Clone, Copy, Default)]
pub struct Credentials<'a> {
    pub user: Option<&'a str>,
    pub password: Option<&'a [u8]>,
    pub host: &'a str,
    /// The server certificate's pin or CA: with one, the handshake takes VeNCrypt's X.509 TLS or
    /// nothing.
    pub cert: Option<&'a salsa_ipc::VncCert>,
}

impl<'a> Credentials<'a> {
    pub fn password(password: Option<&'a [u8]>) -> Self {
        Self {
            password,
            ..Self::default()
        }
    }

    /// A user and a password: what ARD needs.
    fn login(&self) -> Option<(&'a str, &'a [u8])> {
        Some((self.user?, self.password?))
    }
}

/// Encodings the adapter asks for, and accepts.
pub mod encoding {
    pub const RAW: i32 = 0;
    pub const COPY_RECT: i32 = 1;
    /// zlib-compressed tiles, decoded in the adapter.
    pub const ZRLE: i32 = 16;
    /// Four zlib streams with filters, and fill ([`super::super::tight`]), decoded in the adapter.
    /// Lossless while no JPEG quality level is asked for ([`JPEG_QUALITY`]). A person's session
    /// alone asks for it.
    pub const TIGHT: i32 = 7;
    /// Tight's JPEG quality level 8 of 0 to 9 (-32 to -23; TigerVNC's own viewer's on a fast
    /// link): a server then sends a photo-like rect as a JPEG, which the session passes on as it
    /// came (SWP's `jpeg`). A person's session asks for it while the edge says so
    /// (`ToAdapter::Jpeg`), and takes JPEG rects from its first ask on; an agent's never does.
    pub const JPEG_QUALITY: i32 = -24;
    pub const CURSOR: i32 = -239;
    pub const DESKTOP_SIZE: i32 = -223;
    /// ExtendedDesktopSize: the server's size with its screens, and why it changed. A server that
    /// sends one takes SetDesktopSize ([`super::set_desktop_size`]). A person's session alone asks
    /// for it: an agent's desktop keeps the size its observations use.
    pub const EXTENDED_DESKTOP_SIZE: i32 = -308;
    /// The Extended Clipboard (`0xC0A1E5CE`): UTF-8 cut text ([`super::super::cut`]). It draws
    /// nothing, and no rect has it.
    pub const EXTENDED_CLIPBOARD: i32 = 0xC0A1_E5CE_u32 as i32;
    /// QEMU's Extended Key Event: a server that has it confirms it with a rect of this encoding
    /// (QEMU's spans the screen, TigerVNC's is empty), and then takes keys as
    /// [`super::qemu_key_event`]s. It draws nothing. A person's session alone asks for it.
    pub const QEMU_KEY_EVENT: i32 = -258;
    /// QEMU's LED state: a rect with one byte, the server's lock states as `Sync.locks` has them
    /// (bit 0 Scroll Lock, bit 1 Num Lock, bit 2 Caps Lock). It draws nothing. A person's session
    /// alone asks for it.
    pub const LED_STATE: i32 = -261;
    /// Fence: the server may send a [`super::FENCE`] message, and a request among them is
    /// answered ([`super::fence_answer`]): TigerVNC and TurboVNC time the link to their client
    /// by it. It draws nothing, and no rect has it. A person's session alone asks for it.
    pub const FENCE: i32 = -312;
    /// ContinuousUpdates: a server that has it says so with an EndOfContinuousUpdates
    /// ([`super::CONTINUOUS_UPDATES`]), and then sends updates unasked while they are enabled
    /// ([`super::enable_continuous_updates`]). It draws nothing, and no rect has it. A person's
    /// session alone asks for it, with Fence, which the extension requires.
    pub const CONTINUOUS_UPDATES: i32 = -313;
    /// LastRect: a rect of this encoding (its header alone, all zeroes) ends its update, whose
    /// count is then 0xFFFF, as the server's encoder doesn't know it beforehand. TigerVNC writes
    /// one after an update whose count is 0 whether it was asked for or not (it makes such an
    /// update while it sends JPEG of a video and the client's pointer moves): a person's session
    /// asks for it, so that TigerVNC's counts are 0xFFFF and the marker is read as one. It draws
    /// nothing.
    pub const LAST_RECT: i32 = -224;
    /// ServerIdentity (LibVNCServer's `0xFFFE0003`): a server built on LibVNCServer, x11vnc
    /// among them, names itself in a rect whose width is the text's length in bytes and whose
    /// height is 0. It draws nothing. Every session asks for it: how such a server takes a
    /// shifted Tab ([`super::super::keyboard`]).
    pub const SERVER_IDENTITY: i32 = 0xFFFE_0003_u32 as i32;
}

/// The longest ServerIdentity taken, in bytes. LibVNCServer's own are under 100.
pub const MAX_IDENTITY: u16 = 1024;
/// What LibVNCServer's ServerIdentity holds, whatever program is built on it.
pub const LIBVNCSERVER: &[u8] = b"LibVNCServer";

/// 32 bpp, depth 24, little-endian, true colour, maxima 255, shifts 0, 8 and 16: every pixel
/// arrives as R, G, B, X.
pub const SET_PIXEL_FORMAT: [u8; 20] = [
    0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0,
];
/// The SetEncodings a session sends: an agent's lossless encodings only,
/// [`SET_ENCODINGS`]; a person's Tight first, then the same and ExtendedDesktopSize,
/// [`PERSON_ENCODINGS`], so that the page sizes the desktop, and the keyboard extensions (QEMU's
/// Extended Key Event and LED state), so that the page's keys go by their scancodes and its lock
/// states hold. An agent types keysyms (design §1, "Agents"). Tight is lossless as asked (no JPEG
/// quality level, which [`PERSON_JPEG_ENCODINGS`] adds later); a lossy encoding never joins an
/// agent's.
pub fn set_encodings(agent: bool) -> &'static [u8] {
    if agent {
        &SET_ENCODINGS
    } else {
        &PERSON_ENCODINGS
    }
}

/// ZRLE (lossless: an agent's too), CopyRect, Raw, Cursor, DesktopSize, the Extended Clipboard and
/// ServerIdentity. ZRLE comes first, so a server that has it uses it; Raw stays for one that doesn't.
pub const SET_ENCODINGS: [u8; 32] = [
    2, 0, 0, 7, 0, 0, 0, 16, 0, 0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x11, 0xff, 0xff, 0xff,
    0x21, 0xc0, 0xa1, 0xe5, 0xce, 0xff, 0xfe, 0x00, 0x03,
];
/// A person's: Tight, which a server that has it then uses (TigerVNC's and x11vnc's choice for
/// their own viewers), then [`SET_ENCODINGS`] with ExtendedDesktopSize before DesktopSize, so that
/// a server that has both uses the extended one, then QEMU's Extended Key Event and LED state,
/// then Fence and ContinuousUpdates (TigerVNC's and TurboVNC's), then LastRect, then
/// ServerIdentity.
pub const PERSON_ENCODINGS: [u8; 60] = [
    2, 0, 0, 14, 0, 0, 0, 7, 0, 0, 0, 16, 0, 0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x11, 0xff,
    0xff, 0xfe, 0xcc, 0xff, 0xff, 0xff, 0x21, 0xc0, 0xa1, 0xe5, 0xce, 0xff, 0xff, 0xfe, 0xfe, 0xff,
    0xff, 0xfe, 0xfb, 0xff, 0xff, 0xfe, 0xc8, 0xff, 0xff, 0xfe, 0xc7, 0xff, 0xff, 0xff, 0x20, 0xff,
    0xfe, 0x00, 0x03,
];
/// A person's while the edge asks for Tight's JPEG: [`PERSON_ENCODINGS`], then
/// [`encoding::JPEG_QUALITY`].
pub const PERSON_JPEG_ENCODINGS: [u8; 64] = [
    2, 0, 0, 15, 0, 0, 0, 7, 0, 0, 0, 16, 0, 0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x11, 0xff,
    0xff, 0xfe, 0xcc, 0xff, 0xff, 0xff, 0x21, 0xc0, 0xa1, 0xe5, 0xce, 0xff, 0xff, 0xfe, 0xfe, 0xff,
    0xff, 0xfe, 0xfb, 0xff, 0xff, 0xfe, 0xc8, 0xff, 0xff, 0xfe, 0xc7, 0xff, 0xff, 0xff, 0x20, 0xff,
    0xfe, 0x00, 0x03, 0xff, 0xff, 0xff, 0xe8,
];

/// What the handshake learned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connected {
    pub width: u16,
    pub height: u16,
    /// The security type used: `none`, `vnc` or `ard`.
    pub security: &'static str,
    /// The RFB version spoken: `3.3`, `3.7` or `3.8`.
    pub rfb: &'static str,
}

/// A violation of the protocol: `target_protocol`.
pub fn violation(detail: impl Into<String>) -> Failure {
    fail(FailCode::TargetProtocol, detail)
}

/// The VNC authentication response: DES-ECB of each half of `challenge` under the password's
/// first 8 bytes, NUL-padded, each byte's bits reversed. The key is zeroized after use.
pub fn vnc_auth_response(password: &[u8], challenge: &[u8; 16]) -> [u8; 16] {
    let mut key = Zeroizing::new([0u8; 8]);
    for (k, p) in key.iter_mut().zip(password) {
        *k = p.reverse_bits();
    }
    let cipher = Des::new(&(*key).into());
    let mut response = [0u8; 16];
    let (halves, _) = challenge.as_chunks::<8>();
    for (out, half) in response.as_chunks_mut::<8>().0.iter_mut().zip(halves) {
        let mut block = des::cipher::Block::<Des>::from(*half);
        cipher.encrypt_block(&mut block);
        out.copy_from_slice(&block);
    }
    response
}

/// The handshake's deadline, which a pause of this process doesn't spend.
///
/// The reference machine's host stops the whole VM for up to 15 s: the VNC
/// server stops with the adapter, and the read's timeout ran out in the pause, so the handshake
/// failed as "timed out" with the greeting about to come. A read whose timeout fired more than
/// [`PAUSED_PAST`] late was paused: the server had no time to answer, so it gets the time it had
/// left when the read began, as the edge counts a pause as no one's silence (swp.rs, `drive`).
///
/// So was a read that ended with bytes that much after its timeout should have ended it. After
/// such a stop the timers of some CPUs stay late for as long again
/// (the server sat 14 s in a wait of 100 ms, and the adapter's 10 s timeout hadn't fired 5 s after
/// it was due), so the read ends with the server's late greeting, not at its timeout. The next
/// read found the deadline passed and failed as "timed out", though nothing had counted the time.
pub(super) struct Deadline {
    at: Cell<Instant>,
    /// A test's clock: how far ahead of the machine's it reads.
    #[cfg(test)]
    ahead: Cell<Duration>,
}

impl Deadline {
    fn after(timeout: Duration) -> Self {
        Self {
            at: Cell::new(Instant::now() + timeout),
            #[cfg(test)]
            ahead: Cell::default(),
        }
    }

    fn now(&self) -> Instant {
        #[cfg(test)]
        return Instant::now() + self.ahead.get();
        #[cfg(not(test))]
        Instant::now()
    }

    pub(super) fn left(&self) -> Duration {
        self.at.get().saturating_duration_since(self.now())
    }

    /// A wait of `asked` that began at `began` has ended, at its timeout or with bytes: whether
    /// it was paused, which puts the deadline `asked` after now.
    fn paused(&self, began: Instant, asked: Duration) -> bool {
        let now = self.now();
        if now.saturating_duration_since(began) < asked + PAUSED_PAST {
            return false;
        }
        tracing::info!(
            late_ms = (now - began - asked).as_millis() as u64,
            "the VNC handshake's wait ended late: this process was paused, not the server silent"
        );
        self.at.set(now + asked);
        true
    }
}

/// What [`read_by`] asks of the socket: a read that its timeout ends.
trait TimedRead: Read {
    fn read_timeout(&mut self, timeout: Duration) -> io::Result<()>;
}

impl TimedRead for Socket {
    fn read_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(timeout))
    }
}

/// Reads exactly `buf.len()` bytes before `deadline`: a timeout is `target_unreachable`, and the
/// end of the stream `target_protocol`.
pub(super) fn read_by(
    stream: &mut Socket,
    buf: &mut [u8],
    deadline: &Deadline,
) -> Result<(), Failure> {
    read_timed(stream, buf, deadline)
}

fn read_timed(
    stream: &mut impl TimedRead,
    buf: &mut [u8],
    deadline: &Deadline,
) -> Result<(), Failure> {
    let mut filled = 0;
    while filled < buf.len() {
        let left = deadline.left();
        if left.is_zero() {
            return Err(timed_out());
        }
        stream
            .read_timeout(left)
            .map_err(|e| fail(FailCode::TargetUnreachable, format!("the VNC socket: {e}")))?;
        let began = deadline.now();
        match stream.read(&mut buf[filled..]) {
            Ok(0) => {
                return Err(violation(
                    "the VNC server closed the connection in the handshake",
                ));
            }
            Ok(n) => {
                filled += n;
                // Bytes that came after the timeout should have ended the read: the timer was
                // late, and what it should have counted was a pause.
                deadline.paused(began, left);
            }
            // A read with a timeout ends in EINTR when this process is stopped and continued
            // (signal(7)), the deadline perhaps passed meanwhile: a pause too.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                deadline.paused(began, left);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if !deadline.paused(began, left) {
                    return Err(timed_out());
                }
            }
            Err(e) => {
                return Err(fail(
                    FailCode::TargetUnreachable,
                    format!("reading from the VNC server: {e}"),
                ));
            }
        }
    }
    Ok(())
}

fn timed_out() -> Failure {
    fail(FailCode::TargetUnreachable, "the VNC handshake timed out")
}

pub(super) fn write_all(stream: &mut Socket, bytes: &[u8]) -> Result<(), Failure> {
    stream.write_all(bytes).map_err(|e| {
        fail(
            FailCode::TargetUnreachable,
            format!("writing to the VNC server: {e}"),
        )
    })
}

/// A u32 length, then that many bytes of text, the length at most [`MAX_TEXT`]: printable ASCII
/// for the log, cut to 256 bytes. Nothing of it reaches the browser.
fn read_reason(stream: &mut Socket, deadline: &Deadline) -> Result<String, Failure> {
    let mut len = [0u8; 4];
    read_by(stream, &mut len, deadline)?;
    let len = u32::from_be_bytes(len);
    if len > MAX_TEXT {
        return Err(violation(format!("a reason of {len} bytes")));
    }
    let mut text = vec![0u8; len as usize];
    read_by(stream, &mut text, deadline)?;
    Ok(printable(&text))
}

/// Printable ASCII only, at most 256 bytes: what a log may show of the server's text.
pub fn printable(text: &[u8]) -> String {
    text.iter()
        .take(MAX_LOGGED_REASON)
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '?'
            }
        })
        .collect()
}

/// The RFB client handshake, through SetEncodings, within `timeout`. The password,
/// if any, leaves only as the DES response, encrypted with the user under ARD, or inside
/// VeNCrypt's TLS, to a server whose certificate is the target's pin. After VeNCrypt, `stream` is
/// the plain end of the TLS stream's relay ([`super::vencrypt`]).
///
/// A server that greets with 3.7 is answered in 3.7, and one with 3.3 to 3.6 in 3.3, as
/// RFC 6143 §7.1.1 has a client do; anything above 3.8 (Apple's 3.889) in 3.8. 3.3's server
/// picks the security type itself; neither 3.3 nor 3.7 sends a SecurityResult after None, or a
/// reason after a failure.
pub fn handshake(
    stream: &mut Socket,
    credentials: Credentials<'_>,
    timeout: Duration,
    agent: bool,
) -> Result<Connected, Failure> {
    let password = credentials.password;
    let deadline = &Deadline::after(timeout);
    let mut version = [0u8; 12];
    read_by(stream, &mut version, deadline)?;
    let minor = rfb_minor(&version).ok_or_else(|| {
        fail(
            FailCode::TargetUnsupported,
            format!(
                "the VNC server's greeting isn't RFB: {:?}",
                printable(&version)
            ),
        )
    })?;
    let rfb = match minor {
        8.. => Rfb::V38,
        7 => Rfb::V37,
        3..=6 => Rfb::V33,
        _ => {
            return Err(fail(
                FailCode::TargetUnsupported,
                format!("the VNC server speaks RFB 3.{minor}; Salsa speaks 3.3, 3.7 and 3.8"),
            ));
        }
    };
    write_all(stream, rfb.greeting())?;
    let chosen = match rfb {
        // 3.3 has no VeNCrypt: a target that checks its certificate refuses it before any type
        // is read.
        Rfb::V33 if credentials.cert.is_some() => {
            return Err(fail(
                FailCode::TargetUnsupported,
                "the target checks the VNC server's certificate (its cert_sha256 or cert_ca), and \
                 the server speaks RFB 3.3, which has no VeNCrypt: Salsa won't connect without TLS",
            ));
        }
        Rfb::V33 => server_chosen(stream, password, deadline)?,
        Rfb::V37 | Rfb::V38 => client_chosen(stream, credentials, deadline)?,
    };
    // VeNCrypt: TLS first (`stream` is its plain end from here), then its sub-type's own.
    let sub = if chosen == SECURITY_VENCRYPT {
        Some(super::vencrypt::negotiate(stream, credentials, deadline)?)
    } else {
        None
    };
    if chosen == SECURITY_VNC || sub == Some(Sub::X509Vnc) {
        let mut challenge = [0u8; 16];
        read_by(stream, &mut challenge, deadline)?;
        let response = vnc_auth_response(password.unwrap_or_default(), &challenge);
        write_all(stream, &response)?;
    }
    if chosen == SECURITY_ARD {
        let (user, password) = credentials.login().unwrap_or_default();
        ard_auth(stream, user, password, deadline)?;
    }
    if sub == Some(Sub::X509Plain) {
        let (user, password) = credentials.login().unwrap_or_default();
        write_all(stream, &super::vencrypt::plain_message(user, password)?)?;
    }
    // What a refusal says: ARD's and Plain's are of a user and a password.
    let (refused_log, refused) = match (chosen, sub) {
        (SECURITY_ARD, _) => (
            "ARD authentication failed",
            "ARD authentication failed: the server refused the user or password",
        ),
        (_, Some(Sub::X509Plain)) => (
            "VeNCrypt Plain authentication failed",
            "VeNCrypt Plain authentication failed: the server refused the user or password",
        ),
        (_, Some(Sub::X509None)) => (
            "the VNC server refused the connection",
            "the VNC server refused the connection (VeNCrypt X509None)",
        ),
        _ => ("VNC authentication failed", "VNC authentication failed"),
    };
    if chosen != SECURITY_NONE || rfb == Rfb::V38 {
        let mut result = [0u8; 4];
        read_by(stream, &mut result, deadline)?;
        match u32::from_be_bytes(result) {
            0 => {}
            1 => {
                if rfb == Rfb::V38 {
                    let reason = read_reason(stream, deadline)?;
                    tracing::info!(reason, "{refused_log}");
                }
                return Err(fail(FailCode::AuthFailed, refused));
            }
            other => return Err(violation(format!("a SecurityResult of {other}"))),
        }
    }
    // Shared: other viewers of the server stay connected.
    write_all(stream, &[1])?;
    let mut init = [0u8; 24];
    read_by(stream, &mut init, deadline)?;
    let width = u16::from_be_bytes([init[0], init[1]]);
    let height = u16::from_be_bytes([init[2], init[3]]);
    let name_len = u32::from_be_bytes([init[20], init[21], init[22], init[23]]);
    if name_len > MAX_TEXT {
        return Err(violation(format!("a desktop name of {name_len} bytes")));
    }
    let mut name = vec![0u8; name_len as usize];
    read_by(stream, &mut name, deadline)?;
    drop(name);
    check_size(width, height).map_err(|detail| {
        fail(
            FailCode::TargetUnsupported,
            format!("the VNC desktop is {detail}"),
        )
    })?;
    write_all(stream, &SET_PIXEL_FORMAT)?;
    write_all(stream, set_encodings(agent))?;
    stream
        .set_read_timeout(None)
        .map_err(|e| fail(FailCode::TargetUnreachable, format!("the VNC socket: {e}")))?;
    Ok(Connected {
        width,
        height,
        security: match (chosen, sub) {
            (_, Some(sub)) => sub.name(),
            (SECURITY_VNC, _) => "vnc",
            (SECURITY_ARD, _) => "ard",
            _ => "none",
        },
        rfb: rfb.name(),
    })
}

/// The RFB version the client answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rfb {
    V33,
    V37,
    V38,
}

impl Rfb {
    fn greeting(self) -> &'static [u8; 12] {
        match self {
            Self::V33 => b"RFB 003.003\n",
            Self::V37 => b"RFB 003.007\n",
            Self::V38 => b"RFB 003.008\n",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::V33 => "3.3",
            Self::V37 => "3.7",
            Self::V38 => "3.8",
        }
    }
}

/// 3.7 and 3.8: the server lists its security types, and the client picks one: VeNCrypt when the
/// target pins a certificate (and nothing else then); otherwise ARD when the target has a user and
/// a password, VNC authentication when it has a password, None, or else VeNCrypt.
fn client_chosen(
    stream: &mut Socket,
    credentials: Credentials<'_>,
    deadline: &Deadline,
) -> Result<u8, Failure> {
    let password = credentials.password;
    let mut count = [0u8; 1];
    read_by(stream, &mut count, deadline)?;
    if count[0] == 0 {
        return Err(refused(stream, deadline));
    }
    let mut offered = vec![0u8; count[0].into()];
    read_by(stream, &mut offered, deadline)?;
    let has = |t: u8| offered.contains(&t);
    // A target that checks its certificate (a pin or a CA) takes VeNCrypt's X.509 TLS, or
    // nothing: never a type without TLS that a man in the middle could offer in its place.
    if credentials.cert.is_some() {
        if !has(SECURITY_VENCRYPT) {
            tracing::info!(offered = ?offered, "no VeNCrypt for a target with a certificate");
            return Err(fail(
                FailCode::TargetUnsupported,
                format!(
                    "the target checks the VNC server's certificate (its cert_sha256 or \
                     cert_ca), and the server offers security types {offered:?}, without \
                     VeNCrypt (19): Salsa won't connect without TLS"
                ),
            ));
        }
        write_all(stream, &[SECURITY_VENCRYPT])?;
        return Ok(SECURITY_VENCRYPT);
    }
    let chosen = match password {
        Some(_) if credentials.user.is_some() && has(SECURITY_ARD) => SECURITY_ARD,
        Some(_) if has(SECURITY_VNC) => SECURITY_VNC,
        _ if has(SECURITY_NONE) => SECURITY_NONE,
        None if has(SECURITY_VNC) || has(SECURITY_ARD) => return Err(no_password()),
        // VeNCrypt, without a pin: its sub-types say what Salsa can't do, or its certificate is
        // named for pinning.
        _ if has(SECURITY_VENCRYPT) => SECURITY_VENCRYPT,
        Some(_) if has(SECURITY_ARD) => {
            return Err(fail(
                FailCode::AuthFailed,
                "the VNC server asks for a user and a password (ARD), and the target has no user",
            ));
        }
        _ => {
            tracing::info!(offered = ?offered, "no security type Salsa speaks");
            return Err(fail(
                FailCode::TargetUnsupported,
                format!(
                    "the VNC server offers security types {offered:?}; Salsa speaks 1, 2, 19 and 30"
                ),
            ));
        }
    };
    write_all(stream, &[chosen])?;
    Ok(chosen)
}

/// ARD's exchange (security type 30), up to its SecurityResult: the server's group and key, then
/// the encrypted user and password and the client's key. The credentials are checked first, so
/// that nothing is sent for a pair ARD can't carry.
fn ard_auth(
    stream: &mut Socket,
    user: &str,
    password: &[u8],
    deadline: &Deadline,
) -> Result<(), Failure> {
    use super::ard;
    ard::check_credentials(user, password)?;
    let mut head = [0u8; 4];
    read_by(stream, &mut head, deadline)?;
    let generator = u16::from_be_bytes([head[0], head[1]]);
    let len = ard::check_key_len(u16::from_be_bytes([head[2], head[3]]))?;
    let mut prime = vec![0u8; len];
    read_by(stream, &mut prime, deadline)?;
    let mut server_public = vec![0u8; len];
    read_by(stream, &mut server_public, deadline)?;
    let mut private = Zeroizing::new([0u8; ard::PRIVATE_BYTES]);
    let mut fill = Zeroizing::new([0u8; 128]);
    for buf in [&mut private[..], &mut fill[..]] {
        getrandom::fill(buf).map_err(|e| fail(FailCode::Internal, format!("getrandom: {e}")))?;
    }
    let params = ard::Params {
        generator,
        prime,
        server_public,
    };
    let answer = ard::answer(&params, &private, user, password, &fill)?;
    let mut out = answer.ciphertext.to_vec();
    out.extend_from_slice(&answer.client_public);
    write_all(stream, &out)
}

/// 3.3: the server names the one security type, as a u32; 0 is a refusal with a reason.
fn server_chosen(
    stream: &mut Socket,
    password: Option<&[u8]>,
    deadline: &Deadline,
) -> Result<u8, Failure> {
    let mut ty = [0u8; 4];
    read_by(stream, &mut ty, deadline)?;
    match u32::from_be_bytes(ty) {
        0 => Err(refused(stream, deadline)),
        1 => Ok(SECURITY_NONE),
        2 if password.is_none() => Err(no_password()),
        2 => Ok(SECURITY_VNC),
        other => {
            tracing::info!(security = other, "no security type Salsa speaks");
            Err(fail(
                FailCode::TargetUnsupported,
                format!(
                    "the VNC server asks for security type {other}; Salsa speaks 1 and 2 in RFB 3.3"
                ),
            ))
        }
    }
}

/// The server refused the connection, with a reason, which goes to the log only.
fn refused(stream: &mut Socket, deadline: &Deadline) -> Failure {
    match read_reason(stream, deadline) {
        Ok(reason) => {
            tracing::info!(reason, "the VNC server refused the connection");
            fail(
                FailCode::TargetUnsupported,
                "the VNC server refused the connection",
            )
        }
        Err(failure) => failure,
    }
}

fn no_password() -> Failure {
    fail(
        FailCode::AuthFailed,
        "the VNC server asks for a password, and the target has no password_ref",
    )
}

/// The minor version of an `RFB 003.NNN\n` greeting.
fn rfb_minor(greeting: &[u8; 12]) -> Option<u16> {
    let digits = |b: &[u8]| -> Option<u16> {
        b.iter().try_fold(0u16, |n, &d| {
            d.is_ascii_digit().then(|| n * 10 + u16::from(d - b'0'))
        })
    };
    if &greeting[..4] != b"RFB " || greeting[7] != b'.' || greeting[11] != b'\n' {
        return None;
    }
    (digits(&greeting[4..7])? == 3).then_some(())?;
    digits(&greeting[8..11])
}

/// ServerInit's and DesktopSize's limits: each side 1–8192, and the area at most 32 Mi pixels.
pub fn check_size(width: u16, height: u16) -> Result<(), String> {
    if !(1..=MAX_SIDE).contains(&width)
        || !(1..=MAX_SIDE).contains(&height)
        || u64::from(width) * u64::from(height) > MAX_AREA
    {
        return Err(format!("{width} × {height}"));
    }
    Ok(())
}

/// FramebufferUpdateRequest for the whole framebuffer.
pub fn update_request(incremental: bool, width: u16, height: u16) -> [u8; 10] {
    let [w0, w1] = width.to_be_bytes();
    let [h0, h1] = height.to_be_bytes();
    [3, u8::from(incremental), 0, 0, 0, 0, w0, w1, h0, h1]
}

/// The type of both ways' ContinuousUpdates message: the client's EnableContinuousUpdates
/// ([`enable_continuous_updates`]), and the server's EndOfContinuousUpdates, which is its type
/// alone. The server sends one when it first sees the pseudo-encoding (it has the extension),
/// and one each time the client disables them: no update follows it unasked.
pub const CONTINUOUS_UPDATES: u8 = 150;

/// EnableContinuousUpdates for the whole framebuffer, or their end. While they are enabled the
/// server sends updates unasked, ignores incremental requests and still answers a
/// non-incremental one.
pub fn enable_continuous_updates(enable: bool, width: u16, height: u16) -> [u8; 10] {
    let [w0, w1] = width.to_be_bytes();
    let [h0, h1] = height.to_be_bytes();
    [
        CONTINUOUS_UPDATES,
        u8::from(enable),
        0,
        0,
        0,
        0,
        w0,
        w1,
        h0,
        h1,
    ]
}

/// The type of both ways' Fence message: three bytes of padding, the flags, the payload's
/// length and the payload, which is at most [`MAX_FENCE_PAYLOAD`] bytes.
pub const FENCE: u8 = 248;
pub const MAX_FENCE_PAYLOAD: usize = 64;

/// A Fence's flags.
pub mod fence_flag {
    /// What came before the fence has taken effect before it is answered.
    pub const BLOCK_BEFORE: u32 = 1;
    /// The fence asks for an answer: the same payload, with the flags the receiver keeps.
    pub const REQUEST: u32 = 1 << 31;
}

/// The answer to the server's fence request of `flags` and `payload`: the same payload, and of
/// the flags BlockBefore alone. The reader has translated every update that came before the
/// fence when it reads it, which is what BlockBefore asks; BlockAfter and SyncNext, which
/// would hold the reader until the answer is written, aren't kept.
pub fn fence_answer(flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut m = vec![FENCE, 0, 0, 0];
    m.extend_from_slice(&(flags & fence_flag::BLOCK_BEFORE).to_be_bytes());
    m.push(payload.len().min(MAX_FENCE_PAYLOAD) as u8);
    m.extend_from_slice(&payload[..payload.len().min(MAX_FENCE_PAYLOAD)]);
    m
}

/// The first screen an ExtendedDesktopSize rect lists: what a SetDesktopSize keeps of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Screen {
    pub id: u32,
    pub flags: u32,
}

/// An ExtendedDesktopSize rect's `x`: why the size changed.
pub mod size_reason {
    /// The server's own change (or its first announcement).
    pub const SERVER: u16 = 0;
    /// This client's SetDesktopSize: the rect is its answer.
    pub const THIS_CLIENT: u16 = 1;
    /// Another client's.
    pub const OTHER_CLIENT: u16 = 2;
}

/// Each screen's bytes in ExtendedDesktopSize and SetDesktopSize: id, x, y, width, height, flags.
pub const SCREEN_BYTES: usize = 16;

/// SetDesktopSize (message 251) for a framebuffer of `width` × `height` that is one screen, at
/// the origin, with the server's first screen's id and flags.
pub fn set_desktop_size(width: u16, height: u16, screen: Screen) -> [u8; 24] {
    let mut m = [0u8; 24];
    m[0] = 251;
    m[2..4].copy_from_slice(&width.to_be_bytes());
    m[4..6].copy_from_slice(&height.to_be_bytes());
    m[6] = 1;
    m[8..12].copy_from_slice(&screen.id.to_be_bytes());
    // x and y are 0.
    m[16..18].copy_from_slice(&width.to_be_bytes());
    m[18..20].copy_from_slice(&height.to_be_bytes());
    m[20..24].copy_from_slice(&screen.flags.to_be_bytes());
    m
}

/// KeyEvent.
pub fn key_event(down: bool, keysym: u32) -> [u8; 8] {
    let [k0, k1, k2, k3] = keysym.to_be_bytes();
    [4, u8::from(down), 0, 0, k0, k1, k2, k3]
}

/// QEMU's Extended Key Event: the keysym and the key's XT scancode, which QEMU's keyboard (and
/// TigerVNC's with `RawKeyboard`) types whatever the keysym, in the guest's layout. `code` is a
/// set-1 scancode as SWP carries it: a key with the 0xE0 prefix (0xE0nn) goes as 0x80 | nn.
pub fn qemu_key_event(down: bool, keysym: u32, code: u16) -> [u8; 12] {
    let xt = if code >> 8 == 0xE0 {
        0x80 | u32::from(code & 0x7F)
    } else {
        u32::from(code & 0x7F)
    };
    let [k0, k1, k2, k3] = keysym.to_be_bytes();
    let [x0, x1, x2, x3] = xt.to_be_bytes();
    [255, 0, 0, u8::from(down), k0, k1, k2, k3, x0, x1, x2, x3]
}

/// PointerEvent.
pub fn pointer_event(mask: u8, x: u16, y: u16) -> [u8; 6] {
    let [x0, x1] = x.to_be_bytes();
    let [y0, y1] = y.to_be_bytes();
    [5, mask, x0, x1, y0, y1]
}

/// A rect's header in a FramebufferUpdate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub encoding: i32,
}

impl Rect {
    pub fn parse(b: &[u8; 12]) -> Self {
        let u = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        Self {
            x: u(0),
            y: u(2),
            width: u(4),
            height: u(6),
            encoding: i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        }
    }

    /// Whether the rect lies within a framebuffer of `width` × `height`.
    pub fn within(&self, width: u16, height: u16) -> bool {
        u32::from(self.x) + u32::from(self.width) <= u32::from(width)
            && u32::from(self.y) + u32::from(self.height) <= u32::from(height)
    }
}

/// Reads after the handshake: the end of the stream is its own error, so the session can tell
/// the target closing from a message cut short.
pub struct Reader {
    stream: Socket,
}

/// Why a read after the handshake stopped.
#[derive(Debug)]
pub enum ReadError {
    /// The stream ended, or was reset, between messages: the target closed it.
    Closed,
    /// The stream ended inside a message, or broke: `target_protocol` or the socket's error.
    Cut(String),
}

impl Reader {
    pub fn new(stream: Socket) -> Self {
        Self { stream }
    }

    /// The first byte of a message: [`ReadError::Closed`] if the stream ended cleanly before it.
    pub fn message_type(&mut self) -> Result<u8, ReadError> {
        let mut b = [0u8; 1];
        loop {
            match self.stream.read(&mut b) {
                Ok(0) => return Err(ReadError::Closed),
                Ok(_) => return Ok(b[0]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // A server killed with a request of ours unread resets the connection instead of
                // closing it: x11vnc on SIGTERM, say.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    return Err(ReadError::Closed);
                }
                Err(e) => return Err(ReadError::Cut(format!("reading from the VNC server: {e}"))),
            }
        }
    }

    /// Exactly `buf.len()` bytes, inside a message.
    pub fn exact(&mut self, buf: &mut [u8]) -> Result<(), ReadError> {
        match self.stream.read_exact(buf) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(ReadError::Cut(
                "the VNC server's message ended early".into(),
            )),
            Err(e) => Err(ReadError::Cut(format!("reading from the VNC server: {e}"))),
        }
    }

    /// Reads and drops `n` bytes, which may be a clipboard's text: the buffer is zeroized.
    pub fn skip(&mut self, mut n: u64) -> Result<(), ReadError> {
        let mut buf = Zeroizing::new([0u8; 4096]);
        while n > 0 {
            let take = n.min(buf.len() as u64) as usize;
            self.exact(&mut buf[..take])?;
            n -= take as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greetings() {
        assert_eq!(rfb_minor(b"RFB 003.008\n"), Some(8));
        assert_eq!(rfb_minor(b"RFB 003.889\n"), Some(889));
        assert_eq!(rfb_minor(b"RFB 003.003\n"), Some(3));
        assert_eq!(rfb_minor(b"RFB 004.001\n"), None);
        assert_eq!(rfb_minor(b"SSH-2.0-Open"), None);
        assert_eq!(rfb_minor(b"RFB 003.0x8\n"), None);
    }

    #[test]
    fn messages_on_the_wire() {
        assert_eq!(
            update_request(true, 1024, 768),
            [3, 1, 0, 0, 0, 0, 4, 0, 3, 0]
        );
        assert_eq!(key_event(true, 0xFF0D), [4, 1, 0, 0, 0, 0, 0xFF, 0x0D]);
        // QEMU's Extended Key Event: 255, 0, down as a u16, the keysym, the XT scancode; Left
        // Arrow's 0xE04B goes as 0xCB, as noVNC and QEMU number it.
        assert_eq!(
            qemu_key_event(true, 0x61, 0x1E),
            [255, 0, 0, 1, 0, 0, 0, 0x61, 0, 0, 0, 0x1E]
        );
        assert_eq!(
            qemu_key_event(false, 0xFF51, 0xE04B),
            [255, 0, 0, 0, 0, 0, 0xFF, 0x51, 0, 0, 0, 0xCB]
        );
        assert_eq!(pointer_event(9, 900, 700), [5, 9, 3, 0x84, 2, 0xBC]);
        assert_eq!(check_size(8192, 4096), Ok(()));
        assert!(check_size(8192, 4097).is_err());
        assert!(check_size(0, 1).is_err());
        assert_eq!(printable(b"bad\x1b[0m\xff"), "bad?[0m?");
    }
}

#[cfg(test)]
mod deadline_tests {
    use super::*;

    /// A wait whose timeout fired on time is the server's silence; one that ended a second or more
    /// late was this process's pause (the host stopped the VM), and the server gets the time it
    /// had left again. A whole handshake that stalls still times out (`vnc::tests`).
    #[test]
    fn a_pause_of_the_adapter_is_not_the_servers_silence() {
        let asked = Duration::from_secs(10);
        let deadline = Deadline::after(Duration::from_millis(1));
        let on_time = Instant::now() - asked - Duration::from_millis(200);
        assert!(!deadline.paused(on_time, asked));
        assert!(deadline.left() < Duration::from_millis(2));

        let late = Instant::now() - asked - Duration::from_secs(5);
        assert!(deadline.paused(late, asked));
        let left = deadline.left();
        assert!(left > Duration::from_secs(9) && left <= asked, "{left:?}");
    }

    /// A stream each of whose reads takes a time by the deadline's clock, whatever timeout it was
    /// given, and then ends with bytes or as a timeout: a socket whose timer may be late.
    struct Stream<'a> {
        deadline: &'a Deadline,
        reads: std::collections::VecDeque<(Duration, Option<usize>)>,
    }

    impl Read for Stream<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let (took, bytes) = self
                .reads
                .pop_front()
                .expect("a read the test didn't expect");
            let ahead = &self.deadline.ahead;
            ahead.set(ahead.get() + took);
            match bytes {
                Some(n) => Ok(n.min(buf.len())),
                None => Err(io::ErrorKind::WouldBlock.into()),
            }
        }
    }

    impl TimedRead for Stream<'_> {
        fn read_timeout(&mut self, _: Duration) -> io::Result<()> {
            Ok(())
        }
    }

    /// The greeting's 12 bytes, read from a stream whose reads take and give these.
    fn read_greeting(
        deadline: &Deadline,
        reads: &[(Duration, Option<usize>)],
    ) -> Result<(), Failure> {
        let mut stream = Stream {
            deadline,
            reads: reads.iter().copied().collect(),
        };
        let read = read_timed(&mut stream, &mut [0u8; 12], deadline);
        assert!(
            stream.reads.is_empty(),
            "{} reads not made",
            stream.reads.len()
        );
        read
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    /// After a stop of the VM the server's greeting came 14 s late,
    /// and the adapter's timeout of 10 s, as late, hadn't ended the read. The bytes that end it
    /// 15 s in show the pause, and the server has again what it had left: the rest of the
    /// handshake isn't "timed out" at its first read.
    #[test]
    fn bytes_after_a_late_timeout_were_a_pause() {
        let deadline = Deadline::after(S(10));
        let read = read_greeting(&deadline, &[(S(15), Some(6)), (S(1), Some(6))]);
        assert_eq!(read, Ok(()));
        let left = deadline.left();
        assert!(left > S(8) && left <= S(9), "{left:?}");
    }

    /// A server that then says no more still fails, when what it had left has passed.
    #[test]
    fn after_a_pause_shown_by_late_bytes_silence_still_ends() {
        let deadline = Deadline::after(S(10));
        let read = read_greeting(&deadline, &[(S(15), Some(6)), (S(10), None)]);
        assert_eq!(read, Err(timed_out()));
    }

    /// Bytes late by less than a pause are a slow server's, as a timeout that fired on time is a
    /// silent one's: the next read has no time left.
    #[test]
    fn bytes_a_little_after_the_deadline_are_late() {
        let late = S(10) + PAUSED_PAST - Duration::from_millis(100);
        let deadline = Deadline::after(S(10));
        assert_eq!(
            read_greeting(&deadline, &[(late, Some(6))]),
            Err(timed_out())
        );
        // And bytes in time take what they took.
        let deadline = Deadline::after(S(10));
        let read = read_greeting(&deadline, &[(S(4), Some(6)), (S(4), Some(6))]);
        assert_eq!(read, Ok(()));
        let left = deadline.left();
        assert!(left > S(1) && left <= S(2), "{left:?}");
        let deadline = Deadline::after(S(10));
        let read = read_greeting(&deadline, &[(S(4), Some(6)), (S(6), None)]);
        assert_eq!(read, Err(timed_out()));
    }
}
