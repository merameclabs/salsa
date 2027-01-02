//! `GetMany`: a download of several files and folders, each folder with all it holds, as one
//! stream of items.
//!
//! - **The walk** goes folder by folder, each folder's entries by name, and holds the entries of the
//!   folders it is inside of, never the whole tree.
//! - **Symlinks** are followed, but one to a folder the walk is inside of, or to one above that, is
//!   skipped: it would go round for ever.
//! - **What can't be read** (no permission, a device, a socket) is an item with the reason and no
//!   bytes, and the walk goes on.
//! - **Bounds:** [`MAX_DEPTH`] folders deep and [`MAX_ITEMS`] items: what is past them is skipped,
//!   and said.
//! - **Files are opened ahead** of the edge, up to [`FILES_AHEAD`], and read ahead within one window
//!   for them all beside that of the file the edge reads, so that many small files don't cost round trips each.

use salsa_ipc::ManyItem;

use super::*;
use crate::fs::{join, split};
use crate::sftp::Named;

/// The deepest folder walked, counted from the one asked for.
const MAX_DEPTH: usize = 64;
/// The most items of one download.
const MAX_ITEMS: u64 = 1_000_000;
/// The files opened ahead of the edge.
const FILES_AHEAD: usize = 16;

/// A folder the walk is inside of, by its path with no symlink in it, and the one it is in.
struct Inside {
    real: Vec<u8>,
    above: Option<Arc<Inside>>,
}

impl Inside {
    /// Whether `real` is this folder, or one it is somewhere in.
    fn holds(&self, real: &[u8]) -> bool {
        let under = |p: &[u8]| {
            p.strip_prefix(real)
                .is_some_and(|rest| rest.is_empty() || rest[0] == b'/' || real.ends_with(b"/"))
        };
        under(&self.real) || self.above.as_ref().is_some_and(|a| a.holds(real))
    }
}

/// The rest of a folder's entries.
struct Level {
    path: Vec<u8>,
    /// Its name in the download: relative, `/` between the parts.
    name: String,
    inside: Arc<Inside>,
    /// Each with whether it was a symlink.
    entries: std::vec::IntoIter<(Named, bool)>,
    /// There are more entries than were read.
    cut: bool,
}

/// What the walk came to.
struct Found {
    item: ManyItem,
    /// A file's path, to be opened.
    path: Option<Vec<u8>>,
}

fn item(name: String, folder: bool, attrs: &Attrs) -> ManyItem {
    ManyItem {
        name,
        folder,
        size: (!folder).then_some(attrs.size).flatten(),
        modified_at: attrs.mtime().map(i64::from),
        skipped: None,
    }
}

fn skipped(mut item: ManyItem, why: impl Into<String>) -> Found {
    item.size = None;
    item.skipped = Some(why.into());
    Found { item, path: None }
}

/// In words, why the target gave an entry's bytes or names up.
fn why(e: &sftp::Error) -> String {
    match e.code() {
        Some(sftp::FX_PERMISSION_DENIED) => "the account may not read it".into(),
        Some(sftp::FX_NO_SUCH_FILE) => "it is gone".into(),
        _ => format!("the target refused it: {e}"),
    }
}

struct Walk {
    /// What was asked for and isn't walked yet.
    paths: std::vec::IntoIter<String>,
    levels: Vec<Level>,
    items: u64,
}

impl Walk {
    fn new(paths: Vec<String>) -> Self {
        Self {
            paths: paths.into_iter(),
            levels: Vec::new(),
            items: 0,
        }
    }

    /// The next item; `None` after the last. An error is the connection's end, never an entry's.
    async fn next<W: sftp::Wire>(&mut self, s: &mut Sftp<W>) -> sftp::Result<Option<Found>> {
        let found = self.step(s).await?;
        if found.is_some() {
            self.items += 1;
            if self.items >= MAX_ITEMS {
                self.levels.clear();
                self.paths = Vec::new().into_iter();
                let rest = item("the rest".into(), false, &Attrs::default());
                let why = format!("a download takes {MAX_ITEMS} files and folders at most");
                return Ok(Some(skipped(rest, why)));
            }
        }
        Ok(found)
    }

    async fn step<W: sftp::Wire>(&mut self, s: &mut Sftp<W>) -> sftp::Result<Option<Found>> {
        while let Some(level) = self.levels.last_mut() {
            let Some((entry, link)) = level.entries.next() else {
                let done = self.levels.pop();
                if let Some(level) = done.filter(|l| l.cut) {
                    let rest = item(format!("{}/the rest", level.name), false, &Attrs::default());
                    let why = format!("the folder holds more than {} entries", folder::MAX_ENTRIES);
                    return Ok(Some(skipped(rest, why)));
                }
                continue;
            };
            let path = join(&level.path, &entry.name);
            let name = format!("{}/{}", level.name, String::from_utf8_lossy(&entry.name));
            let inside = level.inside.clone();
            return self
                .visit(s, path, name, entry.attrs, link, Some(inside))
                .await
                .map(Some);
        }
        let Some(path) = self.paths.next() else {
            return Ok(None);
        };
        // What was asked for by name is followed, if it is a symlink.
        let name = String::from_utf8_lossy(split(path.as_bytes()).1).into_owned();
        let attrs = match s.stat(path.as_bytes()).await {
            Ok(a) => a,
            Err(e @ sftp::Error::Status { .. }) => {
                let item = item(name, false, &Attrs::default());
                return Ok(Some(skipped(item, why(&e))));
            }
            Err(e) => return Err(e),
        };
        self.visit(s, path.into_bytes(), name, attrs, true, None)
            .await
            .map(Some)
    }

    /// An entry at `path`, in the folder `above`: a folder's entries are walked next.
    async fn visit<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        path: Vec<u8>,
        name: String,
        attrs: Attrs,
        link: bool,
        above: Option<Arc<Inside>>,
    ) -> sftp::Result<Found> {
        if !attrs.is_folder() {
            let item = item(name, false, &attrs);
            return Ok(if attrs.is_regular() {
                Found {
                    item,
                    path: Some(path),
                }
            } else {
                skipped(item, format!("it is {}", kind_of(&attrs)))
            });
        }
        let item = item(name.clone(), true, &attrs);
        if self.levels.len() >= MAX_DEPTH {
            return Ok(skipped(
                item,
                format!("it is over {MAX_DEPTH} folders deep"),
            ));
        }
        let real = match &above {
            // Its parent's own path, and a name that is no symlink.
            Some(above) if !link => join(&above.real, split(&path).1),
            _ => match s.realpath(&path).await {
                Ok(real) => real,
                Err(e @ sftp::Error::Status { .. }) => return Ok(skipped(item, why(&e))),
                Err(e) => return Err(e),
            },
        };
        if above.as_ref().is_some_and(|a| a.holds(&real)) {
            let why = "it is a link to a folder this one is in";
            return Ok(skipped(item, why));
        }
        match folder::read(s, &path).await {
            Ok((mut entries, cut)) => {
                entries.sort_by(|a, b| a.0.name.cmp(&b.0.name));
                self.levels.push(Level {
                    path,
                    name,
                    inside: Arc::new(Inside { real, above }),
                    entries: entries.into_iter(),
                    cut,
                });
                Ok(Found { item, path: None })
            }
            Err(e @ sftp::Error::Status { .. }) => Ok(skipped(item, why(&e))),
            Err(e) => Err(e),
        }
    }
}

/// An item's bytes.
enum Bytes {
    /// Its `OPEN` is on its way.
    Opening(u32),
    Open(Reading),
    /// A folder, a skipped item, or a file already ended.
    None,
}

/// An item found ahead of the edge.
struct Ahead {
    item: ManyItem,
    bytes: Bytes,
}

impl Ahead {
    fn held(&self) -> u64 {
        match &self.bytes {
            Bytes::Open(r) => r.held(),
            _ => 0,
        }
    }

    fn waits(&self) -> bool {
        match &self.bytes {
            Bytes::Opening(_) => true,
            Bytes::Open(r) => r.waits(),
            Bytes::None => false,
        }
    }

    /// Takes the reply to request `id`; false when it isn't this item's. A file that fails while
    /// it is read is the transfer's failure: the edge may have sent some of it.
    fn heard(&mut self, id: u32, reply: Reply, window: &mut Window) -> sftp::Result<Option<Reply>> {
        match &mut self.bytes {
            Bytes::Opening(asked) if *asked == id => {
                self.bytes = match reply.handle() {
                    Ok(h) => Bytes::Open(Reading::new(h, 0, self.item.size.unwrap_or(u64::MAX))),
                    Err(e @ sftp::Error::Status { .. }) => {
                        self.item.size = None;
                        self.item.skipped = Some(why(&e));
                        Bytes::None
                    }
                    Err(e) => return Err(e),
                };
                Ok(None)
            }
            Bytes::Open(r) if r.is_pending(id) => r.heard(id, reply, window).map(|_| None),
            _ => Ok(Some(reply)),
        }
    }

    /// Closes it, whatever of it is still to come.
    async fn stop<W: sftp::Wire>(self, s: &mut Sftp<W>, window: &mut Window) {
        match self.bytes {
            Bytes::Open(r) => {
                window.gave_up(r.in_flight());
                let (h, pending) = r.stop();
                s.forget(pending);
                let _ = s.let_go(h).await;
            }
            // Its handle is needed to close it.
            Bytes::Opening(id) => s.close_when_open(id).await,
            Bytes::None => {}
        }
    }
}

impl Transfer<'_> {
    pub(super) async fn get_many<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        id: u64,
        paths: Vec<String>,
    ) -> Outcome {
        let Some(first) = paths.first() else {
            return self.refuse(id, precondition("a download of no files"));
        };
        let real = match s.realpath(first.as_bytes()).await {
            Ok(real) => real,
            Err(e) => return self.refuse(id, sftp_error(e, first)),
        };
        self.path = Some(String::from_utf8_lossy(&real).into_owned());
        answer(
            self.out,
            id,
            Ok(FileAnswer::Opened {
                path: String::new(),
                size: None,
                modified_at: None,
                replaces: false,
            }),
        );
        let mut window = Window::default();
        let mut now: Option<Ahead> = None;
        let mut ahead: VecDeque<Ahead> = VecDeque::new();
        let outcome = self
            .many(s, Walk::new(paths), &mut window, &mut now, &mut ahead)
            .await;
        for a in now.into_iter().chain(ahead) {
            a.stop(s, &mut window).await;
        }
        outcome
    }

    async fn many<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        mut walk: Walk,
        window: &mut Window,
        now: &mut Option<Ahead>,
        ahead: &mut VecDeque<Ahead>,
    ) -> Outcome {
        const WHAT: &str = "the download";
        let mut walked = false;
        loop {
            // The file the edge reads has a whole window; the next ones have what it leaves of it,
            // so they never keep it waiting.
            let mut batch = Vec::new();
            if let Some(Bytes::Open(r)) = now.as_mut().map(|a| &mut a.bytes) {
                batch = r.asks(s, window, 0);
            }
            let mut held: u64 = now.iter().chain(ahead.iter()).map(Ahead::held).sum();
            for a in ahead.iter_mut() {
                if let Bytes::Open(r) = &mut a.bytes {
                    let own = r.held();
                    batch.extend(r.asks(s, window, held - own));
                    held += r.held() - own;
                }
            }
            let room = ahead.len() < FILES_AHEAD && held < window.bytes();
            if !batch.is_empty()
                && let Err(e) = s.send(batch).await
            {
                return self.fail(sftp_error(e, WHAT)).await;
            }
            match self.queue.front() {
                Some((id, FileStep::Read)) => {
                    let data = match now.as_mut().map(|a| &mut a.bytes) {
                        None => {
                            let id = *id;
                            self.queue.pop_front();
                            return self.refuse(id, out_of_order("a read before the first item"));
                        }
                        Some(Bytes::Open(r)) => r.take(piece(window)),
                        Some(_) => Some(Vec::new()),
                    };
                    if let Some(data) = data {
                        self.bytes += data.len() as u64;
                        answer(self.out, *id, Ok(FileAnswer::Data(data)));
                        self.queue.pop_front();
                        continue;
                    }
                }
                Some((id, FileStep::Next)) => {
                    let id = *id;
                    if let Some(a) = now.take() {
                        a.stop(s, window).await;
                    }
                    let ready = match ahead.front() {
                        None => walked,
                        Some(a) => !matches!(a.bytes, Bytes::Opening(_)),
                    };
                    if ready {
                        *now = ahead.pop_front();
                        let item = now.as_ref().map(|a| a.item.clone());
                        answer(self.out, id, Ok(FileAnswer::Item(item)));
                        self.queue.pop_front();
                        continue;
                    }
                }
                Some((id, FileStep::Finish)) => {
                    let done = FileAnswer::Done {
                        path: String::new(),
                        size: self.bytes,
                        sha256: None,
                    };
                    answer(self.out, *id, Ok(done));
                    self.queue.pop_front();
                    return Outcome::Done;
                }
                Some((id, _)) => {
                    let id = *id;
                    self.queue.pop_front();
                    return self.refuse(id, out_of_order("a download's step"));
                }
                None => {}
            }
            if !walked && room {
                match walk.next(s).await {
                    Ok(None) => walked = true,
                    Ok(Some(found)) => {
                        let bytes = match found.path {
                            None => Bytes::None,
                            Some(path) => {
                                let (id, packet) =
                                    s.open_packet(&path, sftp::FXF_READ, &Attrs::default());
                                if let Err(e) = s.send(packet).await {
                                    return self.fail(sftp_error(e, WHAT)).await;
                                }
                                Bytes::Opening(id)
                            }
                        };
                        ahead.push_back(Ahead {
                            item: found.item,
                            bytes,
                        });
                    }
                    Err(e) => return self.fail(sftp_error(e, WHAT)).await,
                }
                // The steps that came meanwhile; a cancel isn't kept waiting by a long walk.
                while let Ok((id, step)) = self.steps.try_recv() {
                    if let Some(outcome) = self.queued(id, step) {
                        return outcome;
                    }
                }
                while let Some((id, reply)) = s.early() {
                    if let Err(e) = heard(now, ahead, id, reply, window) {
                        return self.fail(sftp_error(e, WHAT)).await;
                    }
                }
                continue;
            }
            let waits = now.iter().chain(ahead.iter()).any(Ahead::waits);
            match self.event(s, waits).await {
                Event::Step(id, step) => {
                    if let Some(outcome) = self.queued(id, step) {
                        return outcome;
                    }
                }
                Event::Reply(id, reply) => {
                    if let Err(e) = heard(now, ahead, id, reply, window) {
                        return self.fail(sftp_error(e, WHAT)).await;
                    }
                }
                Event::Broken(e) => return self.fail(sftp_error(e, WHAT)).await,
            }
        }
    }
}

/// Hands a reply to the item that waits for it.
fn heard(
    now: &mut Option<Ahead>,
    ahead: &mut VecDeque<Ahead>,
    id: u32,
    mut reply: Reply,
    window: &mut Window,
) -> sftp::Result<()> {
    for a in now.iter_mut().chain(ahead.iter_mut()) {
        match a.heard(id, reply, window)? {
            None => return Ok(()),
            Some(others) => reply = others,
        }
    }
    Ok(())
}
