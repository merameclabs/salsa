//! An RFB server of the client's own: what a stream carries when the
//! client offers the computer's screen itself ([`crate::desktop`]) rather than relaying a VNC
//! server. It runs over the stream in the process: nothing listens on a port.
//!
//! - **Handshake:** RFB 3.8 (3.7 and 3.3 too), security type None: the stream reaches only the
//!   Salsa server that enrolled the computer, over its token, and Salsa's policy decides who uses
//!   it. The pixel format offered is 32 bpp, depth 24, `0x00RRGGBB`; a client's SetPixelFormat
//!   may ask for any 32 bpp true-colour format, and nothing else.
//! - **Updates:** one per FramebufferUpdateRequest. A request that isn't incremental gets the whole
//!   screen; an incremental one gets the 64 × 64 tiles that changed since the last update, as soon
//!   as any has (the screen is read again every [`POLL`] while a request waits). Each run of
//!   changed tiles in a row is one rect, in ZRLE (one zlib stream for the connection; a tile of
//!   one colour is a solid tile, any other raw CPIXELs) when the client asked for it and its
//!   format has three-byte CPIXELs, else Raw. A screen that changed size is a DesktopSize rect,
//!   when the client takes it, then the whole screen; else the session ends.
//! - **Input:** each KeyEvent and PointerEvent goes to the screen as it is read. Cut text is read
//!   and dropped.

use std::io;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use flate2::{Compress, Compression, FlushCompress};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::desktop::{Frame, Screen};

/// How often the screen is read again while an incremental request waits.
pub const POLL: Duration = Duration::from_millis(50);
/// A tile's side, ZRLE's and the change detection's.
const TILE: usize = 64;
/// The longest cut text read (and dropped).
const MAX_CUT: usize = 16 << 20;

const ENCODING_RAW: i32 = 0;
const ENCODING_ZRLE: i32 = 16;
const ENCODING_DESKTOP_SIZE: i32 = -223;

/// A pixel format, as RFB writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelFormat {
    pub bpp: u8,
    pub depth: u8,
    pub big_endian: bool,
    pub true_colour: bool,
    pub max: [u16; 3],
    pub shift: [u8; 3],
}

impl PixelFormat {
    /// What the server offers: `0x00RRGGBB`, little-endian.
    pub const NATIVE: Self = Self {
        bpp: 32,
        depth: 24,
        big_endian: false,
        true_colour: true,
        max: [255, 255, 255],
        shift: [16, 8, 0],
    };

    fn parse(b: &[u8; 16]) -> Self {
        Self {
            bpp: b[0],
            depth: b[1],
            big_endian: b[2] != 0,
            true_colour: b[3] != 0,
            max: [
                u16::from_be_bytes([b[4], b[5]]),
                u16::from_be_bytes([b[6], b[7]]),
                u16::from_be_bytes([b[8], b[9]]),
            ],
            shift: [b[10], b[11], b[12]],
        }
    }

    fn bytes(&self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0] = self.bpp;
        b[1] = self.depth;
        b[2] = u8::from(self.big_endian);
        b[3] = u8::from(self.true_colour);
        for i in 0..3 {
            b[4 + 2 * i..6 + 2 * i].copy_from_slice(&self.max[i].to_be_bytes());
            b[10 + i] = self.shift[i];
        }
        b
    }

    /// Whether the server can write it: 32 bpp true colour, each channel inside the pixel.
    fn served(&self) -> bool {
        self.bpp == 32
            && self.true_colour
            && (0..3).all(|i| self.max[i] > 0 && u32::from(self.shift[i]) + bits(self.max[i]) <= 32)
    }

    /// The bytes of a CPIXEL's three within the pixel's four, when the depth is 24 or less and
    /// every channel is in the low three bytes (ZRLE's three-byte CPIXEL; a viewer reads any
    /// other as four bytes).
    fn cpixel(&self) -> Option<std::ops::Range<usize>> {
        let low =
            self.depth <= 24 && (0..3).all(|i| u32::from(self.shift[i]) + bits(self.max[i]) <= 24);
        low.then_some(if self.big_endian { 1..4 } else { 0..3 })
    }

    /// A `0x00RRGGBB` pixel in this format, as its four bytes.
    fn pixel(&self, rgb: u32) -> [u8; 4] {
        let mut value = 0u32;
        for i in 0..3 {
            let c = rgb >> (16 - 8 * i) & 0xff;
            let max = u32::from(self.max[i]);
            let c = if max == 255 { c } else { (c * max + 127) / 255 };
            value |= c << self.shift[i];
        }
        if self.big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        }
    }
}

fn bits(max: u16) -> u32 {
    16 - max.leading_zeros()
}

/// A message from the viewer.
#[derive(Debug, PartialEq, Eq)]
enum ToServer {
    PixelFormat(PixelFormat),
    Encodings(Vec<i32>),
    Request { incremental: bool },
    Key { keysym: u32, down: bool },
    Pointer { mask: u8, x: u16, y: u16 },
}

async fn read_message<R: AsyncRead + Unpin>(r: &mut R) -> Result<Option<ToServer>> {
    let kind = loop {
        let kind = match r.read_u8().await {
            Ok(kind) => kind,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if kind != 6 {
            break kind;
        }
        // ClientCutText, read and dropped.
        let mut b = [0u8; 7];
        r.read_exact(&mut b).await?;
        // Negative: the Extended Clipboard's, whose length is its absolute value.
        let len = i32::from_be_bytes([b[3], b[4], b[5], b[6]]).unsigned_abs() as usize;
        if len > MAX_CUT {
            bail!("cut text of {len} bytes");
        }
        tokio::io::copy(&mut r.take(len as u64), &mut tokio::io::sink()).await?;
    };
    Ok(Some(match kind {
        0 => {
            let mut b = [0u8; 19];
            r.read_exact(&mut b).await?;
            let pf: [u8; 16] = b[3..].try_into().expect("16 bytes");
            ToServer::PixelFormat(PixelFormat::parse(&pf))
        }
        2 => {
            let _pad = r.read_u8().await?;
            let n = r.read_u16().await?;
            let mut encodings = Vec::with_capacity(usize::from(n));
            for _ in 0..n {
                encodings.push(r.read_i32().await?);
            }
            ToServer::Encodings(encodings)
        }
        3 => {
            let mut b = [0u8; 9];
            r.read_exact(&mut b).await?;
            ToServer::Request {
                incremental: b[0] != 0,
            }
        }
        4 => {
            let mut b = [0u8; 7];
            r.read_exact(&mut b).await?;
            ToServer::Key {
                keysym: u32::from_be_bytes([b[3], b[4], b[5], b[6]]),
                down: b[0] != 0,
            }
        }
        5 => {
            let mut b = [0u8; 5];
            r.read_exact(&mut b).await?;
            ToServer::Pointer {
                mask: b[0],
                x: u16::from_be_bytes([b[1], b[2]]),
                y: u16::from_be_bytes([b[3], b[4]]),
            }
        }
        other => bail!("a message of type {other}, which RFB 3.8 has no client send"),
    }))
}

/// The protocol's handshake, through ClientInit: the minor version spoken.
async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) -> Result<u8> {
    s.write_all(b"RFB 003.008\n").await?;
    let mut version = [0u8; 12];
    s.read_exact(&mut version).await?;
    let minor = std::str::from_utf8(&version)
        .ok()
        .and_then(|v| v.strip_prefix("RFB 003."))
        .and_then(|v| v.strip_suffix('\n'))
        .and_then(|v| v.parse::<u16>().ok())
        .ok_or_else(|| {
            anyhow!(
                "the viewer's version is {:?}",
                String::from_utf8_lossy(&version)
            )
        })?;
    let minor = match minor {
        8.. => 8,
        7 => 7,
        3..=6 => 3,
        _ => bail!("the viewer speaks RFB 3.{minor}"),
    };
    if minor == 3 {
        s.write_u32(1).await?;
    } else {
        s.write_all(&[1, 1]).await?;
        let chosen = s.read_u8().await?;
        if chosen != 1 {
            if minor == 8 {
                let why = b"security type None alone";
                s.write_u32(1).await?;
                s.write_u32(why.len() as u32).await?;
                s.write_all(why).await?;
            }
            bail!("the viewer chose security type {chosen}");
        }
        if minor == 8 {
            s.write_u32(0).await?;
        }
    }
    let _shared = s.read_u8().await?;
    Ok(minor)
}

/// The session's own state: what the viewer asked for, and what it has.
struct Session {
    format: PixelFormat,
    zrle: bool,
    desktop_size: bool,
    /// The frame the viewer has, when it has one of this size.
    shown: Option<Frame>,
    zlib: Compress,
    /// Reused buffers: a tile's uncompressed ZRLE, and its deflated bytes.
    raw: Vec<u8>,
    deflated: Vec<u8>,
}

impl Session {
    /// The update for a request, or None when an incremental one finds nothing changed.
    fn update(&mut self, now: &Frame, incremental: bool) -> Result<Option<Vec<u8>>> {
        if let Some(shown) = &self.shown
            && (shown.width, shown.height) != (now.width, now.height)
        {
            if !self.desktop_size {
                bail!(
                    "the screen is {} × {} now, and the viewer takes no DesktopSize",
                    now.width,
                    now.height
                );
            }
            self.shown = None;
            let mut out = vec![0, 0, 0, 1];
            rect_header(&mut out, 0, 0, now.width, now.height, ENCODING_DESKTOP_SIZE);
            return Ok(Some(out));
        }
        let rects = match &self.shown {
            Some(shown) if incremental => changed(shown, now),
            _ => changed(&Frame::default(), now),
        };
        if rects.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(4 + rects.len() * 64);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(rects.len() as u16).to_be_bytes());
        let cpixel = self.format.cpixel().filter(|_| self.zrle);
        for &(x, y, w, h) in &rects {
            match cpixel.clone() {
                Some(bytes) => {
                    rect_header(&mut out, x, y, w, h, ENCODING_ZRLE);
                    self.zrle_rect(&mut out, now, (x, y, w, h), bytes)?;
                }
                None => {
                    rect_header(&mut out, x, y, w, h, ENCODING_RAW);
                    for row in usize::from(y)..usize::from(y + h) {
                        let start = row * usize::from(now.width) + usize::from(x);
                        for &p in &now.pixels[start..start + usize::from(w)] {
                            out.extend_from_slice(&self.format.pixel(p));
                        }
                    }
                }
            }
        }
        self.shown = Some(now.clone());
        Ok(Some(out))
    }

    fn zrle_rect(
        &mut self,
        out: &mut Vec<u8>,
        frame: &Frame,
        (x, y, w, h): (u16, u16, u16, u16),
        cpixel: std::ops::Range<usize>,
    ) -> Result<()> {
        self.raw.clear();
        let stride = usize::from(frame.width);
        let (x, y, w, h) = (
            usize::from(x),
            usize::from(y),
            usize::from(w),
            usize::from(h),
        );
        for ty in (y..y + h).step_by(TILE) {
            let th = TILE.min(y + h - ty);
            for tx in (x..x + w).step_by(TILE) {
                let tw = TILE.min(x + w - tx);
                let first = frame.pixels[ty * stride + tx];
                let solid = (ty..ty + th).all(|row| {
                    frame.pixels[row * stride + tx..row * stride + tx + tw]
                        .iter()
                        .all(|&p| p == first)
                });
                if solid {
                    self.raw.push(1);
                    self.raw
                        .extend_from_slice(&self.format.pixel(first)[cpixel.clone()]);
                } else {
                    self.raw.push(0);
                    for row in ty..ty + th {
                        for &p in &frame.pixels[row * stride + tx..row * stride + tx + tw] {
                            self.raw
                                .extend_from_slice(&self.format.pixel(p)[cpixel.clone()]);
                        }
                    }
                }
            }
        }
        deflate(&mut self.zlib, &self.raw, &mut self.deflated)?;
        out.extend_from_slice(&(self.deflated.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.deflated);
        Ok(())
    }
}

/// Deflates `input` whole into `out`, then a sync flush, on the connection's one stream.
fn deflate(zlib: &mut Compress, input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    let start = zlib.total_in();
    loop {
        if out.capacity() - out.len() < 1024 {
            out.reserve(input.len() / 2 + 4096);
        }
        let done = (zlib.total_in() - start) as usize;
        zlib.compress_vec(&input[done..], out, FlushCompress::Sync)
            .context("deflating an update")?;
        // The flush is whole once the input is taken and the output wasn't filled.
        if (zlib.total_in() - start) as usize == input.len() && out.len() < out.capacity() {
            return Ok(());
        }
    }
}

fn rect_header(out: &mut Vec<u8>, x: u16, y: u16, w: u16, h: u16, encoding: i32) {
    for v in [x, y, w, h] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&encoding.to_be_bytes());
}

/// The rects of tiles that differ between `old` and `new` (all of them when `old` is another
/// size): each run of changed tiles in a row of tiles is one rect.
fn changed(old: &Frame, new: &Frame) -> Vec<(u16, u16, u16, u16)> {
    let same_size = (old.width, old.height) == (new.width, new.height);
    let (w, h) = (usize::from(new.width), usize::from(new.height));
    let mut rects = Vec::new();
    for ty in (0..h).step_by(TILE) {
        let th = TILE.min(h - ty);
        let mut run: Option<usize> = None;
        for tx in (0..w).step_by(TILE).chain(std::iter::once(w)) {
            let dirty = tx < w && {
                let tw = TILE.min(w - tx);
                !same_size
                    || (ty..ty + th).any(|row| {
                        let at = row * w + tx;
                        old.pixels[at..at + tw] != new.pixels[at..at + tw]
                    })
            };
            match (dirty, run) {
                (true, None) => run = Some(tx),
                (false, Some(start)) => {
                    rects.push((start as u16, ty as u16, (tx - start) as u16, th as u16));
                    run = None;
                }
                _ => {}
            }
        }
    }
    rects
}

/// Reads the screen, off the runtime's async threads when it can.
fn capture(screen: &mut dyn Screen, frame: &mut Frame) -> io::Result<()> {
    match tokio::runtime::Handle::current().runtime_flavor() {
        tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| screen.capture(frame))
        }
        _ => screen.capture(frame),
    }
}

/// Serves `screen` over `stream` until the viewer leaves (Ok) or the protocol breaks (Err).
pub async fn serve<S>(stream: S, mut screen: Box<dyn Screen>, name: &str) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut stream = stream;
    handshake(&mut stream).await?;
    let mut frame = Frame::default();
    capture(screen.as_mut(), &mut frame).context("reading the screen")?;
    // A viewer refuses a desktop with no pixels (Salsa's adapter: each side 1 to 8192).
    if frame.width == 0 || frame.height == 0 {
        bail!("the screen is {} × {}", frame.width, frame.height);
    }
    let mut init = Vec::with_capacity(24 + name.len());
    init.extend_from_slice(&frame.width.to_be_bytes());
    init.extend_from_slice(&frame.height.to_be_bytes());
    init.extend_from_slice(&PixelFormat::NATIVE.bytes());
    init.extend_from_slice(&(name.len() as u32).to_be_bytes());
    init.extend_from_slice(name.as_bytes());
    stream.write_all(&init).await?;

    let (mut reader, mut writer) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::channel::<Result<ToServer>>(64);
    let read = tokio::spawn(async move {
        loop {
            match read_message(&mut reader).await {
                Ok(Some(message)) => {
                    if tx.send(Ok(message)).await.is_err() {
                        return;
                    }
                }
                Ok(None) => return,
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            }
        }
    });
    let mut session = Session {
        format: PixelFormat::NATIVE,
        zrle: false,
        desktop_size: false,
        shown: None,
        zlib: Compress::new(Compression::new(3), true),
        raw: Vec::new(),
        deflated: Vec::new(),
    };
    // The request waiting for an update (whether it is incremental), and when to look again.
    let mut waiting: Option<bool> = None;
    let mut next = Instant::now();
    let result = loop {
        tokio::select! {
            message = rx.recv() => {
                let message = match message {
                    None => break Ok(()),
                    Some(Err(e)) => break Err(e),
                    Some(Ok(message)) => message,
                };
                match message {
                    ToServer::PixelFormat(format) => {
                        if !format.served() {
                            break Err(anyhow!("the viewer asks for a pixel format this server doesn't write: {format:?}"));
                        }
                        session.format = format;
                        session.shown = None;
                    }
                    ToServer::Encodings(encodings) => {
                        session.zrle = encodings.contains(&ENCODING_ZRLE);
                        session.desktop_size = encodings.contains(&ENCODING_DESKTOP_SIZE);
                    }
                    ToServer::Request { incremental } => {
                        // A full request stands over an incremental one.
                        waiting = Some(incremental && waiting.unwrap_or(true));
                        if !incremental {
                            next = Instant::now();
                        }
                    }
                    ToServer::Key { keysym, down } => screen.key(keysym, down),
                    ToServer::Pointer { mask, x, y } => screen.pointer(mask, x, y),
                }
            }
            () = tokio::time::sleep_until(next), if waiting.is_some() => {
                let incremental = waiting.unwrap_or(false);
                if let Err(e) = capture(screen.as_mut(), &mut frame) {
                    break Err(anyhow!("reading the screen: {e}"));
                }
                next = Instant::now() + POLL;
                match session.update(&frame, incremental) {
                    Err(e) => break Err(e),
                    Ok(None) => {}
                    Ok(Some(update)) => {
                        waiting = None;
                        if let Err(e) = writer.write_all(&update).await {
                            break Err(e.into());
                        }
                    }
                }
            }
        }
    };
    read.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Held, Steady, TestPattern};
    use flate2::{Decompress, FlushDecompress};
    use std::sync::{Arc, Mutex};

    /// A screen whose frame and input the test holds.
    #[derive(Clone, Default)]
    struct Shared {
        frame: Arc<Mutex<Frame>>,
        input: Arc<Mutex<Vec<String>>>,
    }

    impl Screen for Shared {
        fn capture(&mut self, frame: &mut Frame) -> io::Result<()> {
            *frame = self.frame.lock().unwrap().clone();
            Ok(())
        }
        fn key(&mut self, keysym: u32, down: bool) {
            self.input
                .lock()
                .unwrap()
                .push(format!("key {keysym:#x} {down}"));
        }
        fn pointer(&mut self, mask: u8, x: u16, y: u16) {
            self.input
                .lock()
                .unwrap()
                .push(format!("pointer {mask} {x} {y}"));
        }
    }

    fn solid(width: u16, height: u16, rgb: u32) -> Frame {
        Frame {
            width,
            height,
            pixels: vec![rgb; usize::from(width) * usize::from(height)],
        }
    }

    /// The viewer's side: what Salsa's adapter does, read back into a framebuffer.
    struct Viewer {
        s: tokio::io::DuplexStream,
        zlib: Decompress,
        width: u16,
        height: u16,
        fb: Vec<[u8; 3]>,
    }

    /// Salsa's adapter's pixel format: R, G, B, X.
    const RGBX: [u8; 16] = [32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0];

    impl Viewer {
        async fn connect(
            screen: Box<dyn Screen>,
            encodings: &[i32],
        ) -> (Self, tokio::task::JoinHandle<Result<()>>) {
            let (a, mut s) = tokio::io::duplex(1 << 20);
            let server = tokio::spawn(serve(a, screen, "test"));
            let mut version = [0u8; 12];
            s.read_exact(&mut version).await.unwrap();
            assert_eq!(&version, b"RFB 003.008\n");
            s.write_all(b"RFB 003.008\n").await.unwrap();
            let mut types = [0u8; 2];
            s.read_exact(&mut types).await.unwrap();
            assert_eq!(types, [1, 1]);
            s.write_u8(1).await.unwrap();
            assert_eq!(s.read_u32().await.unwrap(), 0);
            s.write_u8(1).await.unwrap();
            let mut init = [0u8; 24];
            s.read_exact(&mut init).await.unwrap();
            let name_len = u32::from_be_bytes(init[20..24].try_into().unwrap());
            let mut name = vec![0u8; name_len as usize];
            s.read_exact(&mut name).await.unwrap();
            assert_eq!(name, b"test");
            assert_eq!(init[4..20], PixelFormat::NATIVE.bytes());
            let (width, height) = (
                u16::from_be_bytes([init[0], init[1]]),
                u16::from_be_bytes([init[2], init[3]]),
            );
            let mut set = vec![0u8, 0, 0, 0];
            set.extend_from_slice(&RGBX);
            s.write_all(&set).await.unwrap();
            let mut enc = vec![2u8, 0];
            enc.extend_from_slice(&(encodings.len() as u16).to_be_bytes());
            for e in encodings {
                enc.extend_from_slice(&e.to_be_bytes());
            }
            s.write_all(&enc).await.unwrap();
            let viewer = Self {
                s,
                zlib: Decompress::new(true),
                width,
                height,
                fb: vec![[0; 3]; usize::from(width) * usize::from(height)],
            };
            (viewer, server)
        }

        async fn request(&mut self, incremental: bool) {
            let mut m = vec![3u8, u8::from(incremental), 0, 0, 0, 0];
            m.extend_from_slice(&self.width.to_be_bytes());
            m.extend_from_slice(&self.height.to_be_bytes());
            self.s.write_all(&m).await.unwrap();
        }

        /// Reads one update: its rects' encodings.
        async fn update(&mut self) -> Vec<(i32, (u16, u16, u16, u16))> {
            let mut head = [0u8; 4];
            self.s.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], 0);
            let n = u16::from_be_bytes([head[2], head[3]]);
            let mut rects = Vec::new();
            for _ in 0..n {
                let mut r = [0u8; 12];
                self.s.read_exact(&mut r).await.unwrap();
                let v = |i: usize| u16::from_be_bytes([r[i], r[i + 1]]);
                let (x, y, w, h) = (v(0), v(2), v(4), v(6));
                let encoding = i32::from_be_bytes(r[8..12].try_into().unwrap());
                rects.push((encoding, (x, y, w, h)));
                match encoding {
                    ENCODING_RAW => {
                        let mut px = vec![0u8; usize::from(w) * usize::from(h) * 4];
                        self.s.read_exact(&mut px).await.unwrap();
                        for (i, p) in px.chunks(4).enumerate() {
                            let (dx, dy) = (i % usize::from(w), i / usize::from(w));
                            self.set(x, y, dx, dy, [p[0], p[1], p[2]]);
                        }
                    }
                    ENCODING_ZRLE => {
                        let len = self.s.read_u32().await.unwrap() as usize;
                        let mut z = vec![0u8; len];
                        self.s.read_exact(&mut z).await.unwrap();
                        let mut data =
                            Vec::with_capacity(usize::from(w) * usize::from(h) * 3 + 4096);
                        self.zlib
                            .decompress_vec(&z, &mut data, FlushDecompress::Sync)
                            .unwrap();
                        let mut at = 0;
                        for ty in (0..usize::from(h)).step_by(TILE) {
                            for tx in (0..usize::from(w)).step_by(TILE) {
                                let (tw, th) =
                                    (TILE.min(usize::from(w) - tx), TILE.min(usize::from(h) - ty));
                                let sub = data[at];
                                at += 1;
                                for i in 0..tw * th {
                                    let p = match sub {
                                        1 => [data[at], data[at + 1], data[at + 2]],
                                        0 => [
                                            data[at + 3 * i],
                                            data[at + 3 * i + 1],
                                            data[at + 3 * i + 2],
                                        ],
                                        other => panic!("subencoding {other}"),
                                    };
                                    self.set(x, y, tx + i % tw, ty + i / tw, p);
                                }
                                at += if sub == 1 { 3 } else { 3 * tw * th };
                            }
                        }
                        assert_eq!(at, data.len(), "the rect's tiles are its data exactly");
                    }
                    ENCODING_DESKTOP_SIZE => {
                        self.width = w;
                        self.height = h;
                        self.fb = vec![[0; 3]; usize::from(w) * usize::from(h)];
                    }
                    other => panic!("encoding {other}"),
                }
            }
            rects
        }

        fn set(&mut self, x: u16, y: u16, dx: usize, dy: usize, p: [u8; 3]) {
            let at = (usize::from(y) + dy) * usize::from(self.width) + usize::from(x) + dx;
            self.fb[at] = p;
        }

        fn assert_shows(&self, frame: &Frame) {
            assert_eq!((self.width, self.height), (frame.width, frame.height));
            for (i, (&got, &want)) in self.fb.iter().zip(&frame.pixels).enumerate() {
                let want = [(want >> 16) as u8, (want >> 8) as u8, want as u8];
                assert_eq!(got, want, "pixel {i}");
            }
        }
    }

    /// A screen like Windows' own (`windows::OwnScreen`, which only Windows can run): read, or
    /// not (`None`: the secure desktop of a lock), through `Steady` and the process's `Held`.
    struct Lockable {
        screen: Arc<Mutex<Option<Frame>>>,
        held: Arc<Held>,
        monitor: Option<(u16, u16)>,
        steady: Steady,
    }

    impl Lockable {
        /// As `OwnScreen::new`: a first capture of its own, into a frame it drops.
        fn open(
            screen: &Arc<Mutex<Option<Frame>>>,
            held: &Arc<Held>,
            monitor: Option<(u16, u16)>,
        ) -> io::Result<Box<dyn Screen>> {
            let mut me = Self {
                screen: screen.clone(),
                held: held.clone(),
                monitor,
                steady: Steady::default(),
            };
            me.capture(&mut Frame::default())?;
            Ok(Box::new(me))
        }
    }

    impl Screen for Lockable {
        fn capture(&mut self, frame: &mut Frame) -> io::Result<()> {
            let (screen, monitor) = (self.screen.clone(), self.monitor);
            self.steady.capture(
                &self.held,
                frame,
                |frame| match &*screen.lock().unwrap() {
                    Some(now) => {
                        *frame = now.clone();
                        Ok(())
                    }
                    None => Err(io::Error::other("the secure desktop")),
                },
                || monitor,
            )
        }
        fn key(&mut self, _: u32, _: bool) {}
        fn pointer(&mut self, _: u8, _: u16, _: u16) {}
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_opened_while_the_screen_is_locked_gets_a_picture() {
        let encodings = [ENCODING_ZRLE, ENCODING_RAW, ENCODING_DESKTOP_SIZE];
        let screen = Arc::new(Mutex::new(None));
        let held = Arc::new(Held::new());
        // Locked, with no session open before: black, at the monitor's size.
        let (mut first, _server) = Viewer::connect(
            Lockable::open(&screen, &held, Some((4, 3))).unwrap(),
            &encodings,
        )
        .await;
        first.request(false).await;
        first.update().await;
        first.assert_shows(&solid(4, 3, 0));
        // Nor the monitor's size known: the session can't be had.
        assert!(Lockable::open(&screen, &Arc::new(Held::new()), None).is_err());

        // Unlocked, a session shows the screen; locked, it keeps its last picture.
        let picture = solid(5, 2, 0x12_3456);
        *screen.lock().unwrap() = Some(picture.clone());
        let (mut open, _server) = Viewer::connect(
            Lockable::open(&screen, &held, Some((4, 3))).unwrap(),
            &encodings,
        )
        .await;
        open.request(false).await;
        open.update().await;
        open.assert_shows(&picture);
        *screen.lock().unwrap() = None;
        open.request(false).await;
        open.update().await;
        open.assert_shows(&picture);
        // A session opened meanwhile starts from that picture, not the monitor's black.
        let (mut late, _server) = Viewer::connect(
            Lockable::open(&screen, &held, Some((4, 3))).unwrap(),
            &encodings,
        )
        .await;
        assert_eq!((late.width, late.height), (5, 2));
        late.request(false).await;
        late.update().await;
        late.assert_shows(&picture);

        // Unlocked again: the screen as it is, and nothing held.
        let after = solid(5, 2, 0xab_cdef);
        *screen.lock().unwrap() = Some(after.clone());
        late.request(true).await;
        late.update().await;
        late.assert_shows(&after);
        assert_eq!(held.stand_in(None), None);
    }

    #[tokio::test]
    async fn a_viewer_gets_the_screen_then_what_changed() {
        for encodings in [
            vec![ENCODING_ZRLE, ENCODING_RAW, ENCODING_DESKTOP_SIZE],
            vec![ENCODING_RAW, ENCODING_DESKTOP_SIZE],
        ] {
            let zrle = encodings.contains(&ENCODING_ZRLE);
            let want = if zrle { ENCODING_ZRLE } else { ENCODING_RAW };
            let screen = Shared::default();
            let mut picture = TestPattern::default();
            let mut frame = Frame::default();
            picture.capture(&mut frame).unwrap();
            *screen.frame.lock().unwrap() = frame.clone();
            let (mut v, server) = Viewer::connect(Box::new(screen.clone()), &encodings).await;
            assert_eq!((v.width, v.height), (640, 480));
            // The whole screen first: each row of tiles one rect.
            v.request(false).await;
            let rects = v.update().await;
            assert_eq!(rects.len(), 8);
            assert!(
                rects
                    .iter()
                    .all(|(e, r)| *e == want && r.0 == 0 && r.2 == 640)
            );
            v.assert_shows(&frame);
            // Nothing changed: an incremental request waits; a change answers it, with its tile.
            v.request(true).await;
            tokio::time::sleep(POLL * 3).await;
            frame.pixels[100 * 640 + 200] = 0x123456;
            frame.pixels[300 * 640 + 639] = 0xabcdef;
            *screen.frame.lock().unwrap() = frame.clone();
            let rects = v.update().await;
            assert_eq!(
                rects,
                vec![(want, (192, 64, 64, 64)), (want, (576, 256, 64, 64))]
            );
            v.assert_shows(&frame);
            // A non-incremental request is answered at once, changed or not.
            v.request(false).await;
            assert_eq!(v.update().await.len(), 8);
            v.assert_shows(&frame);
            // A screen that changed size: DesktopSize, then the whole screen.
            let bigger = solid(700, 130, 0x00ff00);
            *screen.frame.lock().unwrap() = bigger.clone();
            v.request(true).await;
            assert_eq!(
                v.update().await,
                vec![(ENCODING_DESKTOP_SIZE, (0, 0, 700, 130))]
            );
            v.request(false).await;
            let rects = v.update().await;
            assert_eq!(
                rects.iter().map(|r| r.1).collect::<Vec<_>>(),
                vec![(0, 0, 700, 64), (0, 64, 700, 64), (0, 128, 700, 2)]
            );
            v.assert_shows(&bigger);
            drop(v);
            server.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn input_reaches_the_screen_in_order() {
        let screen = Shared::default();
        *screen.frame.lock().unwrap() = solid(64, 64, 0);
        let (mut v, server) = Viewer::connect(Box::new(screen.clone()), &[ENCODING_RAW]).await;
        // Key a down and up, cut text (dropped), the pointer pressed at 10, 20.
        v.s.write_all(&[4, 1, 0, 0, 0, 0, 0, 0x61]).await.unwrap();
        v.s.write_all(&[4, 0, 0, 0, 0, 0, 0, 0x61]).await.unwrap();
        v.s.write_all(&[6, 0, 0, 0, 0, 0, 0, 2, b'h', b'i'])
            .await
            .unwrap();
        // Many cut texts in a row are dropped one after the other, not nested.
        v.s.write_all(&[6, 0, 0, 0, 0, 0, 0, 0].repeat(200_000))
            .await
            .unwrap();
        v.s.write_all(&[5, 1, 0, 10, 0, 20]).await.unwrap();
        v.request(false).await;
        v.update().await;
        assert_eq!(
            *screen.input.lock().unwrap(),
            ["key 0x61 true", "key 0x61 false", "pointer 1 10 20"]
        );
        drop(v);
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn what_it_cant_serve_ends_the_session_with_the_reason() {
        // A viewer that changes the screen's size without DesktopSize.
        let screen = Shared::default();
        *screen.frame.lock().unwrap() = solid(64, 64, 0);
        let (mut v, server) = Viewer::connect(Box::new(screen.clone()), &[ENCODING_RAW]).await;
        v.request(false).await;
        v.update().await;
        *screen.frame.lock().unwrap() = solid(32, 64, 0);
        v.request(true).await;
        let e = server.await.unwrap().unwrap_err();
        assert!(e.to_string().contains("takes no DesktopSize"), "{e}");
        // A pixel format of 16 bpp.
        let screen = Shared::default();
        *screen.frame.lock().unwrap() = solid(64, 64, 0);
        let (mut v, server) = Viewer::connect(Box::new(screen), &[ENCODING_RAW]).await;
        let set = [
            0u8, 0, 0, 0, 16, 16, 0, 1, 0, 31, 0, 63, 0, 31, 11, 5, 0, 0, 0, 0,
        ];
        v.s.write_all(&set).await.unwrap();
        let e = server.await.unwrap().unwrap_err();
        assert!(e.to_string().contains("pixel format"), "{e}");
    }

    #[test]
    fn pixels_are_written_in_the_viewers_format() {
        let rgbx = PixelFormat::parse(&RGBX);
        assert!(rgbx.served());
        assert_eq!(rgbx.pixel(0x123456), [0x12, 0x34, 0x56, 0]);
        assert_eq!(rgbx.cpixel(), Some(0..3));
        // A depth over 24: CPIXELs of four bytes, so no ZRLE.
        assert_eq!(PixelFormat { depth: 32, ..rgbx }.cpixel(), None);
        assert_eq!(PixelFormat::NATIVE.pixel(0x123456), [0x56, 0x34, 0x12, 0]);
        // Big-endian, channels in the top three bytes: no three-byte CPIXEL.
        let high = PixelFormat {
            big_endian: true,
            shift: [24, 16, 8],
            ..PixelFormat::NATIVE
        };
        assert!(high.served());
        assert_eq!(high.pixel(0x123456), [0x12, 0x34, 0x56, 0]);
        assert_eq!(high.cpixel(), None);
        // Fewer bits a channel: scaled.
        let small = PixelFormat {
            max: [7, 7, 3],
            shift: [0, 3, 6],
            ..PixelFormat::NATIVE
        };
        assert_eq!(small.pixel(0xffffff), [0xff, 0, 0, 0]);
        let palette = PixelFormat {
            true_colour: false,
            ..PixelFormat::NATIVE
        };
        assert!(!palette.served());
    }
}
