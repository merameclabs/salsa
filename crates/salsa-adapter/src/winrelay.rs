//! The title of the window an act is in on a Windows desktop:
//! `ToAdapter::WindowsTitle` on an agent session's SSH connection to the desktop's
//! own machine.
//!
//! - **Why a reader:** an SSH session on Windows runs in session 0, which has no desktop of its
//!   own and can't see another session's (session 0 isolation): `GetForegroundWindow` there is
//!   nothing. So the admin installs Salsa's window reader (`salsa window-reader`, a PowerShell
//!   script) as a task that starts at the account's logon, in its RDP session. It serves the
//!   titles there on a named pipe, `salsa-window-SID` (the account's SID), only to the account.
//! - **How:** an exec channel runs [`RELAY`] (`powershell -EncodedCommand`, not the exec mode's
//!   `/bin/sh -s`), which connects to the pipe, says so on its first line, then relays the
//!   channel's bytes to the pipe and back. The channel stays open for the session's reads: a
//!   PowerShell start takes about a second, most of a read's deadline, so it is paid once, as the
//!   reader's session opens (the edge's first read warms it).
//! - **The reader's lines:** an ask is `ID X Y` (the top-level window at that point of the
//!   screen, in pixels) or `ID -` (the foreground window); its answer `ID ok TITLE` or
//!   `ID no WHY`, in UTF-8. The ids match an answer to its ask.
//! - **Bounded:** a read gives up at its deadline, and the relay is dropped then (its state is
//!   unknown): the next read starts another. The relay's start has [`OPEN`] of its own, and one
//!   that failed isn't tried again for [`RETRY`].

use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::Instant;

/// The longest a relay's start may take: a PowerShell start on a busy machine.
pub(crate) const OPEN: Duration = Duration::from_secs(20);

/// How long after a relay's start failed another may start.
pub(crate) const RETRY: Duration = Duration::from_secs(5);

/// The relay, in session 0: its first line is `salsa-w ok` once it reached the account's reader,
/// else `salsa-w no WHY`; then raw bytes both ways, until either side ends. The pipe's name is
/// known, so another account's process could make it first and answer any title: the relay
/// takes only a pipe whose owner is the account (or Administrators or SYSTEM, which an elevated
/// or built-in administrator's objects get, and which could read the desktop anyway).
pub(crate) const RELAY: &str = r#"$ErrorActionPreference='Stop'
$o=[Console]::OpenStandardOutput()
function Say($t){$b=[Text.Encoding]::UTF8.GetBytes("salsa-w $t`n");$o.Write($b,0,$b.Length);$o.Flush()}
try{
$me=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$n='salsa-window-'+$me
$p=New-Object IO.Pipes.NamedPipeClientStream('.',$n,[IO.Pipes.PipeDirection]::InOut,[IO.Pipes.PipeOptions]::Asynchronous)
$p.Connect(1500)
$w=$p.GetAccessControl().GetOwner([Security.Principal.SecurityIdentifier]).Value
if(@($me,'S-1-5-32-544','S-1-5-18') -notcontains $w){throw "the pipe $n was made by $w, not by the account"}
}catch{Say('no '+($_.Exception.Message -replace '\s+',' '));exit}
Say 'ok'
$i=[Console]::OpenStandardInput()
[void][Threading.Tasks.Task]::WaitAny([Threading.Tasks.Task[]]@($i.CopyToAsync($p),$p.CopyToAsync($o)))
"#;

/// The command the exec channel runs: Windows' own PowerShell, with [`RELAY`] as UTF-16LE in
/// base64, which no shell (cmd.exe, OpenSSH's default, or PowerShell) quotes or reads.
pub(crate) fn command() -> String {
    use base64::Engine as _;
    let utf16: Vec<u8> = RELAY.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {}",
        base64::engine::general_purpose::STANDARD.encode(utf16)
    )
}

/// The longest line the relay or the reader writes: a title of 1024 UTF-16 units, and its id.
const MAX_LINE: usize = 4096;

/// What an error says when the relay reached no reader.
const NO_READER: &str = "no window reader in the account's session (salsa window-reader)";

/// Reads a line from `stream`, by `deadline`; `None` at the stream's end.
async fn read_line<S: AsyncBufRead + Unpin>(
    stream: &mut S,
    deadline: Instant,
) -> Result<Option<String>, String> {
    let read = async {
        let mut line = Vec::new();
        loop {
            let buf = stream
                .fill_buf()
                .await
                .map_err(|e| format!("the relay: {e}"))?;
            if buf.is_empty() {
                return Ok(None);
            }
            let (take, end) = match buf.iter().position(|&b| b == b'\n') {
                Some(i) => (i + 1, true),
                None => (buf.len(), false),
            };
            line.extend_from_slice(&buf[..take]);
            stream.consume(take);
            if line.len() > MAX_LINE + 1 {
                return Err("the relay's line is too long".to_owned());
            }
            if end {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
            }
        }
    };
    tokio::time::timeout_at(deadline, read)
        .await
        .map_err(|_| "no answer from the relay by the read's deadline".to_owned())?
}

/// A relay to the account's window reader, over a channel that runs [`command`].
pub(crate) struct Relay<S> {
    stream: BufReader<S>,
    next: u64,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Relay<S> {
    /// The relay on `stream`, once its first line says it reached the reader, by `deadline`.
    /// Lines before it (PowerShell's own, if any) are passed over.
    pub(crate) async fn open(stream: S, deadline: Instant) -> Result<Self, String> {
        let mut stream = BufReader::new(stream);
        let mut last = None;
        loop {
            let Some(line) = read_line(&mut stream, deadline).await? else {
                return Err(match last {
                    Some(line) => format!("the relay ended, saying {line:?}"),
                    None => "the relay ended before it began: is this a Windows machine with \
                             PowerShell?"
                        .to_owned(),
                });
            };
            match line.strip_prefix("salsa-w ") {
                Some("ok") => return Ok(Self { stream, next: 0 }),
                Some(rest) => {
                    let why = rest.strip_prefix("no ").unwrap_or(rest);
                    return Err(format!("{NO_READER}: {why}"));
                }
                None => last = Some(line),
            }
        }
    }

    /// The title of the top-level window at `at`, else of the foreground window, by `deadline`.
    pub(crate) async fn title(
        &mut self,
        at: Option<(u16, u16)>,
        deadline: Instant,
    ) -> Result<String, String> {
        self.next += 1;
        let id = self.next.to_string();
        let ask = match at {
            Some((x, y)) => format!("{id} {x} {y}\n"),
            None => format!("{id} -\n"),
        };
        let write = async {
            let s = self.stream.get_mut();
            s.write_all(ask.as_bytes()).await?;
            s.flush().await
        };
        tokio::time::timeout_at(deadline, write)
            .await
            .map_err(|_| "the relay took no ask by the read's deadline".to_owned())?
            .map_err(|e| format!("the relay: {e}"))?;
        loop {
            let line = read_line(&mut self.stream, deadline)
                .await?
                .ok_or("the relay ended: the reader or its session did")?;
            let Some((rid, rest)) = line.split_once(' ') else {
                return Err(format!("the reader said {line:?}"));
            };
            // An earlier ask's answer: not this one's.
            if rid != id {
                continue;
            }
            return match rest.split_once(' ').unwrap_or((rest, "")) {
                ("ok", title) => Ok(title.to_owned()),
                ("no", why) => Err(format!("the reader: {why}")),
                _ => Err(format!("the reader said {line:?}")),
            };
        }
    }
}

/// A session's relay, and when its last start failed.
pub(crate) struct Slot<S> {
    pub(crate) relay: Option<Relay<S>>,
    pub(crate) failed: Option<(Instant, String)>,
}

impl<S> Default for Slot<S> {
    fn default() -> Self {
        Self {
            relay: None,
            failed: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn the_command_carries_the_relay_as_utf16_base64() {
        use base64::Engine as _;
        let c = command();
        let (head, b64) = c.rsplit_once(' ').unwrap();
        assert_eq!(
            head,
            "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand"
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), RELAY);
        // cmd.exe's limit for a command line is 8191 characters.
        assert!(c.len() < 4000, "{}", c.len());
        // The pipe the reader serves (`salsa window-reader`): its test pins the same name.
        assert!(RELAY.is_ascii());
        assert!(RELAY.contains(
            "$me=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value\n\
             $n='salsa-window-'+$me\n"
        ));
        // A pipe of that name that another account made first is refused, not relayed to.
        assert!(RELAY.contains(
            "$w=$p.GetAccessControl().GetOwner([Security.Principal.SecurityIdentifier]).Value\n\
             if(@($me,'S-1-5-32-544','S-1-5-18') -notcontains $w){throw "
        ));
    }

    /// A fake relay and reader on the other end of a duplex stream: says `first`, then answers
    /// each ask with `answer(ask)`.
    fn fake(first: &'static str, answer: fn(&str) -> Vec<String>) -> tokio::io::DuplexStream {
        let (ours, mut theirs) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            theirs.write_all(first.as_bytes()).await.unwrap();
            let mut lines = BufReader::new(theirs);
            loop {
                let mut ask = String::new();
                if lines.read_line(&mut ask).await.unwrap() == 0 {
                    break;
                }
                for line in answer(ask.trim_end()) {
                    lines.get_mut().write_all(line.as_bytes()).await.unwrap();
                }
            }
        });
        ours
    }

    #[tokio::test]
    async fn a_relay_asks_by_point_or_for_the_foreground_and_matches_answers_by_id() {
        let stream = fake("#< CLIXML\r\nsalsa-w ok\r\n", |ask| {
            let (id, rest) = ask.split_once(' ').unwrap();
            match rest {
                "-" => vec![format!("{id} ok Notepad\n")],
                // A stale answer first, which is passed over.
                "10 20" => vec![
                    "0 ok stale\n".into(),
                    format!("{id} ok Submit CHG0001 for approval - Google Chrome\n"),
                ],
                "0 0" => vec![format!("{id} ok \n")],
                "1 1" => vec![format!("{id} ok\n")],
                _ => vec![format!("{id} no bad ask {rest:?}\n")],
            }
        });
        let mut relay = Relay::open(stream, soon()).await.unwrap();
        assert_eq!(relay.title(None, soon()).await.unwrap(), "Notepad");
        assert_eq!(
            relay.title(Some((10, 20)), soon()).await.unwrap(),
            "Submit CHG0001 for approval - Google Chrome"
        );
        assert_eq!(relay.title(Some((0, 0)), soon()).await.unwrap(), "");
        assert_eq!(relay.title(Some((1, 1)), soon()).await.unwrap(), "");
        let e = relay.title(Some((7, 7)), soon()).await.unwrap_err();
        assert!(e.starts_with("the reader: bad ask"), "{e}");
    }

    #[tokio::test]
    async fn a_relay_with_no_reader_says_so() {
        let stream = fake("salsa-w no The operation has timed out.\n", |_| Vec::new());
        let e = Relay::open(stream, soon()).await.err().unwrap();
        assert_eq!(e, format!("{NO_READER}: The operation has timed out."));
        // A shell that isn't Windows' says something else, and ends.
        let (ours, mut theirs) = tokio::io::duplex(1024);
        theirs
            .write_all(b"sh: powershell.exe: not found\n")
            .await
            .unwrap();
        drop(theirs);
        let e = Relay::open(ours, soon()).await.err().unwrap();
        assert!(e.contains("powershell.exe: not found"), "{e}");
        let (ours, theirs) = tokio::io::duplex(1024);
        drop(theirs);
        let e = Relay::open(ours, soon()).await.err().unwrap();
        assert!(e.contains("before it began"), "{e}");
    }

    #[tokio::test]
    async fn a_read_gives_up_at_its_deadline_and_on_the_relay_s_end() {
        // Answers nothing.
        let stream = fake("salsa-w ok\n", |_| Vec::new());
        let mut relay = Relay::open(stream, soon()).await.unwrap();
        let started = Instant::now();
        let e = relay
            .title(None, Instant::now() + Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(e.contains("deadline"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(2));

        // Ends after its first line.
        let (ours, mut theirs) = tokio::io::duplex(1024);
        theirs.write_all(b"salsa-w ok\n").await.unwrap();
        let mut relay = Relay::open(ours, soon()).await.unwrap();
        let mut ask = [0u8; 4];
        let reading = tokio::spawn(async move { relay.title(None, soon()).await });
        theirs.read_exact(&mut ask).await.unwrap();
        assert_eq!(&ask, b"1 -\n");
        drop(theirs);
        let e = reading.await.unwrap().unwrap_err();
        assert!(e.contains("the relay ended"), "{e}");
    }

    #[tokio::test]
    async fn a_line_without_end_is_cut_off() {
        let (ours, mut theirs) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let _ = theirs.write_all(&[b'x'; 2 * MAX_LINE]).await;
            std::future::pending::<()>().await;
        });
        let e = Relay::open(ours, soon()).await.err().unwrap();
        assert!(e.contains("too long"), "{e}");
    }
}
