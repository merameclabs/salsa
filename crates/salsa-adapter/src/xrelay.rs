//! The title of the window an act is in on a desktop of the target's machine:
//! `ToAdapter::Window` on an agent session's SSH connection.
//!
//! - **How:** an exec channel runs [`RELAY`] on the target, which connects to X display `:N`'s
//!   socket there (`/tmp/.X11-unix/XN`, else its abstract twin), says so on its first line with
//!   the display's `MIT-MAGIC-COOKIE-1` when the account has one, then relays the channel's bytes
//!   to the socket and back. The X11 requests themselves are `salsa_xwindow`'s, as the edge's for
//!   a display on its own machine: one reader, two ways to the server.
//! - **Why a relay:** a session's certificate never permits forwarding, so
//!   no `direct-streamlocal` channel; an exec is what an agent session may do. The relay is
//!   python3's, which every Linux desktop has; with no python3 the read fails, and says so.
//! - **The cookie:** from `$XAUTHORITY` (an SSH session rarely has one), `~/.Xauthority` (a VNC
//!   server's session, `startx`), or GDM's `/run/user/UID/gdm/Xauthority`; for the display's
//!   number, this host's entry before a wildcard's, before another host's.
//! - **Bounded:** the whole read, the channel's open included, gives up at
//!   [`salsa_xwindow::DEADLINE`], and the channel closes as the read ends. It takes a short
//!   script's channel, as a file request does.

use tokio::io::AsyncReadExt;
use tokio::time::Instant;

/// The relay: `python3 -c RELAY N`. Its first line is `salsa-x ok COOKIE` (hex, or `-`), or
/// `salsa-x no REASON` when the socket can't be reached; then raw bytes both ways, until either
/// side ends. No single quote in it: it goes inside one.
pub(crate) const RELAY: &str = r#"import os,socket,struct,sys,threading
n=sys.argv[1]
def cookie():
    host=socket.gethostname().encode()
    paths=[os.environ.get("XAUTHORITY",""),os.path.expanduser("~/.Xauthority"),"/run/user/%d/gdm/Xauthority"%os.getuid()]
    for p in paths:
        try:
            b=open(p,"rb").read()
        except OSError:
            continue
        best=None
        i=0
        try:
            while i<len(b):
                fam=struct.unpack(">H",b[i:i+2])[0]
                i+=2
                f=[]
                for _ in range(4):
                    l=struct.unpack(">H",b[i:i+2])[0]
                    i+=2
                    f.append(b[i:i+l])
                    i+=l
                addr,num,name,data=f
                if name==b"MIT-MAGIC-COOKIE-1" and num in (n.encode(),b""):
                    r=0 if (fam==256 and addr==host) else 1 if fam==65535 else 2 if fam==256 else 9
                    if r<9 and (best is None or r<best[0]):
                        best=(r,data)
        except struct.error:
            pass
        if best:
            return best[1].hex()
    return "-"
def w(d):
    while d:
        d=d[os.write(1,d):]
s=None
why=""
for path in ("/tmp/.X11-unix/X"+n,"\0/tmp/.X11-unix/X"+n):
    try:
        s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
        s.connect(path)
        break
    except OSError as e:
        why=why or str(e)
        s=None
if s is None:
    w(("salsa-x no display :%s: %s\n"%(n,why)).encode())
    sys.exit(0)
w(("salsa-x ok %s\n"%cookie()).encode())
def up():
    try:
        while True:
            d=os.read(0,65536)
            if not d:
                break
            s.sendall(d)
    finally:
        os._exit(0)
threading.Thread(target=up,daemon=True).start()
try:
    while True:
        d=s.recv(65536)
        if not d:
            break
        w(d)
finally:
    os._exit(0)
"#;

/// The command the exec channel runs for display `:display`.
pub(crate) fn command(display: u32) -> String {
    format!("exec python3 -c '{RELAY}' {display}")
}

/// The longest first line the relay writes.
const MAX_LINE: usize = 512;

/// What the relay's first line says: the cookie (`None`: the account has none), or why the display
/// can't be reached.
pub(crate) fn first_line(line: &str) -> Result<Option<Vec<u8>>, String> {
    match line.strip_prefix("salsa-x ") {
        Some(rest) => match rest.split_once(' ') {
            Some(("ok", "-")) => Ok(None),
            // Not the value itself: an error is logged, and a cookie is a secret.
            Some(("ok", hex)) => from_hex(hex).map(Some).ok_or_else(|| {
                format!(
                    "the relay's cookie ({} characters) isn't hex of at most 64 bytes",
                    hex.len()
                )
            }),
            Some(("no", why)) => Err(why.to_owned()),
            _ => Err(format!("the relay said {line:?}")),
        },
        None => Err(format!("the relay said {line:?}")),
    }
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) || hex.len() > 2 * 64 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Reads the relay's first line from `stream`, by `deadline`.
async fn read_line<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
    deadline: Instant,
) -> Result<String, String> {
    let read = async {
        let mut line = Vec::new();
        loop {
            let b = match stream.read_u8().await {
                Ok(b) => b,
                Err(_) if line.is_empty() => {
                    return Err(
                        "the relay ended before it began: is python3 on the target?".to_owned()
                    );
                }
                Err(e) => return Err(format!("the relay's first line: {e}")),
            };
            if b == b'\n' {
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
            if line.len() == MAX_LINE {
                return Err("the relay's first line is too long".to_owned());
            }
            line.push(b);
        }
    };
    tokio::time::timeout_at(deadline, read)
        .await
        .map_err(|_| "no answer from the relay by the read's deadline".to_owned())?
}

/// The title of the window at `at` (else with the focus) on display `:display`, read over
/// `stream`, a channel that runs [`command`], by `deadline`.
pub(crate) async fn title<S>(
    mut stream: S,
    at: Option<(u16, u16)>,
    deadline: Instant,
) -> Result<String, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let cookie = first_line(&read_line(&mut stream, deadline).await?)?;
    salsa_xwindow::title(stream, cookie.as_deref(), at, deadline).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_relay_s_first_line_says_the_cookie_or_why_not() {
        assert_eq!(first_line("salsa-x ok -"), Ok(None));
        assert_eq!(
            first_line("salsa-x ok 00ff10"),
            Ok(Some(vec![0, 0xff, 0x10]))
        );
        assert_eq!(
            first_line("salsa-x no display :3: [Errno 2] No such file or directory"),
            Err("display :3: [Errno 2] No such file or directory".into())
        );
        assert!(first_line("salsa-x ok 0g").is_err());
        assert!(first_line("salsa-x ok 0").is_err());
        // A cookie it can't take isn't echoed: the error is logged.
        let long = "ab".repeat(65);
        let e = first_line(&format!("salsa-x ok {long}")).unwrap_err();
        assert!(!e.contains("abab"), "{e}");
        assert!(first_line("bash: python3: command not found").is_err());
    }

    #[test]
    fn the_relay_fits_in_single_quotes() {
        assert!(!RELAY.contains('\''));
        assert!(command(7).ends_with("' 7"));
    }

    /// The relay as a target runs it, against a fake X server on a socket of its own: what it
    /// relays, and the cookie it finds. Needs python3 (the dev shell's).
    #[tokio::test]
    async fn the_relay_reaches_a_display_and_reads_its_cookie() {
        let python = which("python3").expect("python3, the dev shell's");
        let dir = tempfile::tempdir().unwrap();
        // An .Xauthority with another display's, a wildcard's and this host's cookie for :7.
        let host = std::process::Command::new(&python)
            .args(["-c", "import socket;print(socket.gethostname())"])
            .output()
            .unwrap();
        let host = String::from_utf8(host.stdout).unwrap();
        let entry = |family: u16, addr: &[u8], num: &[u8], data: &[u8]| {
            let mut e = family.to_be_bytes().to_vec();
            for f in [addr, num, b"MIT-MAGIC-COOKIE-1", data] {
                e.extend((f.len() as u16).to_be_bytes());
                e.extend(f);
            }
            e
        };
        let mut auth = entry(256, host.trim().as_bytes(), b"8", &[8; 16]);
        auth.extend(entry(65535, b"", b"7", &[1; 16]));
        auth.extend(entry(256, host.trim().as_bytes(), b"7", &[7; 16]));
        std::fs::write(dir.path().join("auth"), auth).unwrap();
        // The relay's socket is under /tmp/.X11-unix, which a test can't own: run it with the
        // path rewritten to a directory of the test's.
        let socket_dir = dir.path().join("x");
        std::fs::create_dir(&socket_dir).unwrap();
        let relay = RELAY.replace("/tmp/.X11-unix", &socket_dir.display().to_string());
        let listener = std::os::unix::net::UnixListener::bind(socket_dir.join("X7")).unwrap();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = listener.accept().unwrap();
            let mut hello = [0u8; 4];
            s.read_exact(&mut hello).unwrap();
            s.write_all(b"pong").unwrap();
        });
        let mut child = tokio::process::Command::new(&python)
            .args(["-c", &relay, "7"])
            .env("XAUTHORITY", dir.path().join("auth"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = tokio::io::join(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        let line = read_line(&mut stream, deadline).await.unwrap();
        assert_eq!(first_line(&line), Ok(Some(vec![7; 16])));
        use tokio::io::AsyncWriteExt;
        stream.write_all(b"ping").await.unwrap();
        let mut pong = [0u8; 4];
        stream.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"pong");
        server.join().unwrap();
        // The server closed: the relay ends.
        assert!(child.wait().await.unwrap().success());

        // No such display: it says so.
        let mut child = tokio::process::Command::new(&python)
            .args(["-c", &relay, "9"])
            .env("XAUTHORITY", dir.path().join("auth"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = tokio::io::join(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let line = read_line(&mut stream, deadline).await.unwrap();
        let e = first_line(&line).unwrap_err();
        assert!(e.starts_with("display :9: "), "{e}");
        assert!(child.wait().await.unwrap().success());
    }

    fn which(program: &str) -> Result<std::path::PathBuf, ()> {
        std::env::var_os("PATH")
            .and_then(|path| {
                std::env::split_paths(&path)
                    .map(|d| d.join(program))
                    .find(|p| p.is_file())
            })
            .ok_or(())
    }
}
