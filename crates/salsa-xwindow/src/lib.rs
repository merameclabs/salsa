//! The title of the window an act is in, from its desktop's X server:
//! what a desktop act's decision knows
//! as `context.window`. Read over any byte stream to the X server: the edge's connection to a
//! display's socket on its own machine, or the adapter's relay over SSH to the socket on the
//! desktop's machine.
//!
//! - **Which window:** an act that starts with the pointer at a point (a click, a move, a drag)
//!   is in the top-level window at that point, the one it clicks in (with a window manager, the
//!   click gives it the focus; with none, the keys follow the pointer there), not the one the
//!   pointer is over before it moves. Any other act is in the window with the input focus; when
//!   the focus follows the pointer (`PointerRoot`, an X server with no window manager) or is the
//!   root, the top-level window under the pointer. Its title is `_NET_WM_NAME` (UTF-8), else
//!   `WM_NAME` (`text.rs` says how it is read), on it or the nearest ancestor that has one, else
//!   on the first of its top-level window's descendants that has one (a window manager's frame
//!   holds the client's window). A title that can't be read as text is an error.
//! - **The read** speaks the X11 protocol's few requests, with the display's
//!   `MIT-MAGIC-COOKIE-1` when the caller has one (else no authorization: an X server that wants
//!   a cookie refuses), and gives up at the caller's deadline. The three atoms are asked at once,
//!   so that a read over a slow link takes few round trips.
//! - **The title** is cut at [`MAX_TITLE`] characters, its control characters made spaces
//!   ([`clean`]).

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;

/// How long a read of the title may take, the connection included.
pub const DEADLINE: Duration = Duration::from_secs(2);

/// The most characters of a title.
pub const MAX_TITLE: usize = 256;

/// The most bytes of one message read from the X server. A reply's length is the peer's word, and
/// the display's socket is whoever listens there: a longer one is a failure, not an allocation.
pub const MAX_REPLY: usize = 1 << 20;

/// The most windows looked at below a top-level window for a title.
const MAX_DESCENDANTS: usize = 64;

/// The predefined atoms `WM_NAME` and `STRING`.
const WM_NAME: u32 = 39;
const STRING: u32 = 31;

/// The focus values that aren't windows.
const FOCUS_NONE: u32 = 0;
const FOCUS_POINTER_ROOT: u32 = 1;

/// The one authorization protocol a read offers.
const MIT_MAGIC_COOKIE: &[u8] = b"MIT-MAGIC-COOKIE-1";

/// What a read failed on.
pub type Result<T> = std::result::Result<T, String>;

/// The title of the window at `at` (screen pixels), or of the window with the focus when `at` is
/// `None`, read over `stream` from an X server, with `cookie` (`MIT-MAGIC-COOKIE-1`'s 16 bytes)
/// when it has one, by `deadline`. Not yet [`clean`]ed.
pub async fn title<S>(
    stream: S,
    cookie: Option<&[u8]>,
    at: Option<(u16, u16)>,
    deadline: Instant,
) -> Result<String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut x = Conn::setup(stream, cookie, deadline).await?;
    x.title(at).await
}

/// `title` with each control character a space, cut at [`MAX_TITLE`] characters.
pub fn clean(title: &str) -> String {
    title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TITLE)
        .collect()
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| format!("a short message: no u16 at {at}"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("a short message: no u32 at {at}"))
}

/// `n` rounded up to a multiple of 4.
fn pad4(n: usize) -> usize {
    n.div_ceil(4) * 4
}

/// The connection setup's request: little-endian, protocol 11.0, with `cookie` as
/// `MIT-MAGIC-COOKIE-1` when there is one.
fn setup_request(cookie: Option<&[u8]>) -> Vec<u8> {
    let (name, data) = match cookie {
        Some(cookie) => (MIT_MAGIC_COOKIE, cookie),
        None => (&b""[..], &b""[..]),
    };
    let mut r = vec![b'l', 0, 11, 0, 0, 0];
    r.extend((name.len() as u16).to_le_bytes());
    r.extend((data.len() as u16).to_le_bytes());
    r.extend([0, 0]);
    r.extend(name);
    r.resize(12 + pad4(name.len()), 0);
    r.extend(data);
    r.resize(12 + pad4(name.len()) + pad4(data.len()), 0);
    r
}

/// The root window of the first screen in a connection setup's successful reply (`reply` from
/// its first byte).
fn setup_root(reply: &[u8]) -> Result<u32> {
    match reply.first() {
        Some(1) => {}
        Some(0) => {
            let n = usize::from(*reply.get(1).unwrap_or(&0));
            let reason = reply.get(8..8 + n).unwrap_or_default();
            return Err(format!(
                "the X server refused the connection: {}",
                String::from_utf8_lossy(reason).trim()
            ));
        }
        Some(2) => return Err("the X server wants authorization".into()),
        _ => return Err("not an X server's setup reply".into()),
    }
    let vendor = usize::from(u16_at(reply, 24)?);
    let screens = *reply.get(28).ok_or("a short setup reply")?;
    let formats = usize::from(*reply.get(29).ok_or("a short setup reply")?);
    if screens == 0 {
        return Err("the X server has no screen".into());
    }
    u32_at(reply, 40 + pad4(vendor) + 8 * formats)
}

/// The atoms a title's read needs, 0 for one the X server hasn't.
#[derive(Debug, Clone, Copy, Default)]
struct Atoms {
    net_wm_name: u32,
    utf8: u32,
    compound: u32,
}

/// A property's value as text: UTF-8 (what isn't, replaced) when its type is `UTF8_STRING`,
/// Latin-1 when it is `STRING`, ISO 2022 when it is `COMPOUND_TEXT` ([`text::compound_text`]),
/// else UTF-8; an error when it can't be read so. `reply` is a `GetProperty` reply from its first
/// byte.
fn property_text(reply: &[u8], atoms: &Atoms) -> Result<Option<String>> {
    let format = *reply.get(1).ok_or("a short property reply")?;
    let kind = u32_at(reply, 8)?;
    let units = u32_at(reply, 16)? as usize;
    if kind == 0 || format != 8 {
        return Ok(None);
    }
    let value = reply
        .get(32..32 + units)
        .ok_or("a short property reply's value")?;
    Ok(Some(if kind == atoms.utf8 {
        String::from_utf8_lossy(value).into_owned()
    } else if kind == STRING {
        value.iter().map(|&b| char::from(b)).collect()
    } else if kind == atoms.compound {
        text::compound_text(value)?
    } else {
        String::from_utf8(value.to_vec())
            .map_err(|_| format!("a title of type {kind} that isn't UTF-8"))?
    }))
}

/// A connection to an X server, with the root window of its first screen.
struct Conn<S> {
    stream: S,
    root: u32,
    /// The sequence number of the last request sent.
    seq: u16,
    deadline: Instant,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Conn<S> {
    /// The connection's setup on `stream`, by `deadline`.
    async fn setup(stream: S, cookie: Option<&[u8]>, deadline: Instant) -> Result<Self> {
        let mut x = Self {
            stream,
            root: 0,
            seq: 0,
            deadline,
        };
        x.send(&setup_request(cookie)).await?;
        let mut reply = x.read(8).await?;
        let more = usize::from(u16_at(&reply, 6)?) * 4;
        reply.extend(x.read(more).await?);
        x.root = setup_root(&reply)?;
        Ok(x)
    }

    fn late(&self) -> String {
        "no answer by the read's deadline".into()
    }

    async fn send(&mut self, bytes: &[u8]) -> Result<()> {
        let write = async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        };
        match tokio::time::timeout_at(self.deadline, write).await {
            Ok(written) => written.map_err(|e| e.to_string()),
            Err(_) => Err(self.late()),
        }
    }

    async fn read(&mut self, n: usize) -> Result<Vec<u8>> {
        if n > MAX_REPLY {
            return Err(format!("a message of {n} bytes; at most {MAX_REPLY}"));
        }
        let mut buf = vec![0; n];
        match tokio::time::timeout_at(self.deadline, self.stream.read_exact(&mut buf)).await {
            Ok(Ok(_)) => Ok(buf),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                Err("the X server closed the connection".into())
            }
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err(self.late()),
        }
    }

    /// Sends requests, and reads their replies in order, each from its first byte; an X error is
    /// `None`.
    async fn ask_all(&mut self, requests: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>> {
        self.send(&requests.concat()).await?;
        let mut replies = Vec::with_capacity(requests.len());
        for _ in requests {
            self.seq = self.seq.wrapping_add(1);
            replies.push(self.reply().await?);
        }
        Ok(replies)
    }

    /// Sends a request and reads its reply, from its first byte. An X error is `Ok(None)`.
    async fn ask(&mut self, request: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut replies = self.ask_all(&[request.to_vec()]).await?;
        Ok(replies.pop().flatten())
    }

    /// The reply to request number `self.seq`, past any event.
    async fn reply(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let mut head = self.read(32).await?;
            match head[0] {
                0 | 1 if u16_at(&head, 2)? != self.seq => {
                    return Err("an answer out of sequence".into());
                }
                0 => return Ok(None),
                1 => {
                    let more = u32_at(&head, 4)? as usize * 4;
                    head.extend(self.read(more).await?);
                    return Ok(Some(head));
                }
                // A GenericEvent has a length; any other event is 32 bytes. None is asked for.
                35 => {
                    let more = u32_at(&head, 4)? as usize * 4;
                    self.read(more).await?;
                }
                _ => {}
            }
        }
    }

    /// The atoms a title needs, asked at once; 0 for a name the server has none of.
    async fn atoms(&mut self) -> Result<Atoms> {
        let requests: Vec<Vec<u8>> = ["_NET_WM_NAME", "UTF8_STRING", "COMPOUND_TEXT"]
            .iter()
            .map(|name| {
                let n = name.len();
                // InternAtom, only-if-exists.
                let mut r = vec![16, 1];
                r.extend((((8 + pad4(n)) / 4) as u16).to_le_bytes());
                r.extend((n as u16).to_le_bytes());
                r.extend([0, 0]);
                r.extend(name.as_bytes());
                r.resize(8 + pad4(n), 0);
                r
            })
            .collect();
        let atom = |reply: &Option<Vec<u8>>| match reply {
            Some(reply) => u32_at(reply, 8),
            None => Ok(0),
        };
        let replies = self.ask_all(&requests).await?;
        Ok(Atoms {
            net_wm_name: atom(&replies[0])?,
            utf8: atom(&replies[1])?,
            compound: atom(&replies[2])?,
        })
    }

    async fn window_request(&mut self, opcode: u8, window: u32) -> Result<Option<Vec<u8>>> {
        let mut r = vec![opcode, 0, 2, 0];
        r.extend(window.to_le_bytes());
        self.ask(&r).await
    }

    /// Each window's title (`_NET_WM_NAME`, else `WM_NAME`) and its parent and children (`None`
    /// when it is gone), asked at once: one round trip for a level of a tree.
    async fn probe(&mut self, windows: &[u32], atoms: &Atoms) -> Result<Vec<Probed>> {
        let property = |window: u32, property: u32| {
            let mut r = vec![20, 0, 6, 0];
            for v in [window, property, 0, 0, MAX_TITLE as u32] {
                r.extend(v.to_le_bytes());
            }
            r
        };
        let names: Vec<u32> = [atoms.net_wm_name, WM_NAME]
            .into_iter()
            .filter(|&p| p != 0)
            .collect();
        let mut requests = Vec::with_capacity(windows.len() * (names.len() + 1));
        for &w in windows {
            requests.extend(names.iter().map(|&p| property(w, p)));
            let mut tree = vec![15, 0, 2, 0];
            tree.extend(w.to_le_bytes());
            requests.push(tree);
        }
        let mut replies = self.ask_all(&requests).await?.into_iter();
        let mut probed = Vec::with_capacity(windows.len());
        for _ in windows {
            let mut name = None;
            for _ in &names {
                if let Some(reply) = replies.next().flatten()
                    && name.is_none()
                    && let Some(text) = property_text(&reply, atoms)?
                    && !text.is_empty()
                {
                    name = Some(text);
                }
            }
            let tree = match replies.next().flatten() {
                Some(reply) => {
                    let parent = u32_at(&reply, 12)?;
                    let n = usize::from(u16_at(&reply, 16)?);
                    let children = (0..n)
                        .map(|i| u32_at(&reply, 32 + 4 * i))
                        .collect::<Result<_>>()?;
                    Some((parent, children))
                }
                None => None,
            };
            probed.push(Probed { name, tree });
        }
        Ok(probed)
    }

    /// The top-level window at `(x, y)` on the root, 0 for none (the root itself).
    async fn top_level_at(&mut self, (x, y): (u16, u16)) -> Result<u32> {
        let mut r = vec![40, 0, 4, 0];
        r.extend(self.root.to_le_bytes());
        r.extend(self.root.to_le_bytes());
        r.extend(x.to_le_bytes());
        r.extend(y.to_le_bytes());
        Ok(match self.ask(&r).await? {
            Some(reply) => u32_at(&reply, 8)?,
            None => 0,
        })
    }

    /// The title of the window at `at`, else of the window with the focus.
    async fn title(&mut self, at: Option<(u16, u16)>) -> Result<String> {
        let atoms = self.atoms().await?;
        let window = match at {
            Some(point) => self.top_level_at(point).await?,
            None => self.focus_window().await?,
        };
        self.title_of(window, &atoms).await
    }

    /// The window with the input focus, or under the pointer when the focus follows it; 0 for
    /// none.
    async fn focus_window(&mut self) -> Result<u32> {
        let focus = match self.ask(&[43, 0, 1, 0]).await? {
            Some(reply) => u32_at(&reply, 8)?,
            None => FOCUS_NONE,
        };
        Ok(match focus {
            FOCUS_NONE => 0,
            f if f == FOCUS_POINTER_ROOT || f == self.root => {
                match self.window_request(38, self.root).await? {
                    Some(reply) => u32_at(&reply, 12)?,
                    None => 0,
                }
            }
            f => f,
        })
    }

    /// The title of `window` (0: none), its ancestors' or its top-level window's descendants'.
    /// Each ancestor is a round trip, and each level of descendants one more, so that a read over
    /// a slow link (a window manager's frame, its decorations and the client inside) stays within
    /// its deadline.
    async fn title_of(&mut self, window: u32, atoms: &Atoms) -> Result<String> {
        if window == 0 {
            return Ok(String::new());
        }
        // The window, then its ancestors up to its top-level window.
        let mut at = window;
        let children = loop {
            let Probed { name, tree } = self.probe(&[at], atoms).await?.remove(0);
            if let Some(name) = name {
                return Ok(name);
            }
            match tree {
                Some((parent, _)) if parent != 0 && parent != self.root => at = parent,
                Some((_, children)) => break children,
                None => return Ok(String::new()),
            }
        };
        // The top-level window's descendants, a level at a time, at most MAX_DESCENDANTS.
        let mut level = children;
        let mut seen = 1;
        while !level.is_empty() && seen <= MAX_DESCENDANTS {
            level.truncate(MAX_DESCENDANTS + 1 - seen);
            let mut next = Vec::new();
            for probed in self.probe(&level, atoms).await? {
                if let Some(name) = probed.name {
                    return Ok(name);
                }
                seen += 1;
                if let Some((_, children)) = probed.tree {
                    next.extend(children);
                }
            }
            level = next;
        }
        Ok(String::new())
    }
}

/// A window's title and tree, as [`Conn::probe`] read them.
struct Probed {
    name: Option<String>,
    tree: Option<(u32, Vec<u32>)>,
}

mod text;

#[cfg(test)]
mod tests;
