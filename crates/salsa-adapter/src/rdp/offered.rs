//! The files the person's page offers an rdp session, and the reads of them: one set for both
//! ways the host has to them, the clipboard ([`super::clip_files`]) and the drive.
//!
//! - **Nothing is stored.** A read is answered from pieces of [`PIECE`] bytes, which are asked of
//!   the edge ([`FromAdapter::FileWanted`]), and the edge of the page, as the host reads. At most
//!   [`CACHE`] pieces are held and [`ASKS`] asked for, whatever the files' sizes and however many
//!   read at once.
//! - **Any offset, any order, several at once.** The oldest read always goes on: the pieces it
//!   needs are never given up for another's.
//! - **Read-ahead** for a reader that goes on where it was: up to [`AHEAD`] pieces, grown as it
//!   goes on, so that the page's round trip isn't paid for each of the host's requests.
//! - **A read ends.** With none of its offer's bytes for [`TIMEOUT`], it fails, and the host shows
//!   an error and not a copy that hangs.
//! - **Names** are made legal for Windows ([`there`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use salsa_ipc::{FILE_PIECE, FILE_WINDOW, FileBytes, FromAdapter, JobError, OfferedFile};

/// What is asked for, and held, at a time: a file's bytes from a multiple of it.
pub const PIECE: u64 = FILE_PIECE as u64;
/// The most pieces asked for and not answered.
const ASKS: usize = FILE_WINDOW;
/// The most pieces held or asked for: 8 MiB.
const CACHE: usize = 32;
/// The pieces reads may claim at once; the rest of [`CACHE`] is for asks no reader waits for now.
const CLAIMED: usize = CACHE - ASKS;
/// The most read ahead for one reader.
const AHEAD: u64 = ASKS as u64;
/// The most bytes of one read: a longer one is answered short, as both protocols allow.
pub const MAX_READ: u32 = 4 * 1024 * 1024;
/// The most reads that wait: one more fails at once.
const MAX_READS: usize = 1024;
/// How long a read waits with no byte of its offer coming.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// A reader that asked for nothing this long is read ahead for no more.
const IDLE: Duration = Duration::from_secs(5);
/// The longest path a clipboard's file descriptor carries, in UTF-16 units.
const MAX_PATH: usize = 259;

// The longest read, which may begin and end inside a piece, can always claim its pieces.
const _: () = assert!(MAX_READ as u64 / PIECE + 1 < CLAIMED as u64);

/// Whose a read is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// The clipboard's, by its token.
    Clip(u64),
    /// The drive's, by its request.
    Drive(u32),
}

/// One offered file, or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Its path as Windows takes it, `\` between its parts: `None` for one too long to offer.
    pub there: Option<String>,
    pub folder: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified_at: Option<i64>,
}

/// An offer of the page's.
#[derive(Debug, Clone)]
pub struct Offer {
    pub id: u64,
    /// By the index the edge knows each by.
    pub files: Arc<[File]>,
}

/// A piece: the offer, the file, and which of its pieces.
type Key = (u64, u32, u64);

#[derive(Debug)]
struct Held {
    data: Vec<u8>,
    /// When it was last of use, by [`Offers::clock`].
    used: u64,
}

#[derive(Debug)]
struct Waiting<T> {
    token: T,
    offer: u64,
    file: u32,
    offset: u64,
    len: u64,
    since: Instant,
}

impl<T> Waiting<T> {
    fn keys(&self) -> impl Iterator<Item = Key> + use<T> {
        let (offer, file) = (self.offer, self.file);
        let end = self.offset + self.len;
        (self.offset / PIECE..end.div_ceil(PIECE)).map(move |piece| (offer, file, piece))
    }
}

/// A file's reader: where it is, and how far ahead of it is asked.
#[derive(Debug)]
struct Stream {
    next: u64,
    ahead: u64,
    at: Instant,
}

/// The offers, and the reads of them. `T` names a read to who asked for it.
#[derive(Debug)]
pub struct Offers<T> {
    offers: Vec<Offer>,
    /// Moves whenever the offers do.
    generation: u64,
    waiting: VecDeque<Waiting<T>>,
    held: HashMap<Key, Held>,
    asked: HashMap<u64, (Key, Instant)>,
    streams: HashMap<(u64, u32), Stream>,
    /// When bytes of an offer last came.
    came: HashMap<u64, Instant>,
    done: Vec<(T, Result<Vec<u8>, ()>)>,
    out: Vec<FromAdapter>,
    next_ask: u64,
    clock: u64,
}

impl<T> Default for Offers<T> {
    fn default() -> Self {
        Self {
            offers: Vec::new(),
            generation: 0,
            waiting: VecDeque::new(),
            held: HashMap::new(),
            asked: HashMap::new(),
            streams: HashMap::new(),
            came: HashMap::new(),
            done: Vec::new(),
            out: Vec::new(),
            next_ask: 1,
            clock: 0,
        }
    }
}

impl<T: Copy + PartialEq> Offers<T> {
    /// The page offers `files`, as offer `id`.
    pub fn offer(&mut self, id: u64, files: &[OfferedFile]) -> &Offer {
        self.end(id);
        let names = there(files.iter().map(|f| (f.path.as_str(), f.folder)));
        let files = files.iter().zip(names);
        self.offers.push(Offer {
            id,
            files: files
                .map(|(f, there)| File {
                    there,
                    folder: f.folder,
                    size: if f.folder { 0 } else { f.size },
                    modified_at: f.modified_at,
                })
                .collect(),
        });
        self.generation += 1;
        self.offers.last().expect("pushed above")
    }

    /// Offer `id` is withdrawn: every read of it fails.
    pub fn end(&mut self, id: u64) {
        let before = self.offers.len();
        self.offers.retain(|o| o.id != id);
        if self.offers.len() == before {
            return;
        }
        self.generation += 1;
        self.held.retain(|k, _| k.0 != id);
        self.streams.retain(|k, _| k.0 != id);
        self.came.remove(&id);
        self.unwant(|k| k.0 == id);
        self.fail(|w| w.offer == id);
    }

    /// The offers, oldest first.
    pub fn offers(&self) -> &[Offer] {
        &self.offers
    }

    /// Changes whenever [`Self::offers`] does.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Offer `id`'s file `file`.
    pub fn file(&self, id: u64, file: u32) -> Option<&File> {
        let offer = self.offers.iter().find(|o| o.id == id)?;
        offer.files.get(usize::try_from(file).ok()?)
    }

    /// Reads up to `len` bytes (and [`MAX_READ`]) of a file from `offset`: answered in
    /// [`Self::done`], at once or later, with fewer than that only at the file's end.
    pub fn read(&mut self, token: T, offer: u64, file: u32, offset: u64, len: u32, now: Instant) {
        let size = match self.file(offer, file) {
            Some(f) if !f.folder && self.waiting.len() < MAX_READS => f.size,
            _ => return self.done.push((token, Err(()))),
        };
        let len = u64::from(len.min(MAX_READ)).min(size.saturating_sub(offset));
        if len == 0 {
            return self.done.push((token, Ok(Vec::new())));
        }
        let stream = self.streams.entry((offer, file)).or_insert(Stream {
            next: 0,
            ahead: 0,
            at: now,
        });
        // A reader with several requests out may send them a little out of order.
        if offset.abs_diff(stream.next) <= 2 * PIECE {
            stream.ahead = (stream.ahead * 2).clamp(1, AHEAD);
            stream.next = stream.next.max(offset + len);
        } else {
            stream.ahead = 0;
            stream.next = offset + len;
        }
        stream.at = now;
        self.waiting.push_back(Waiting {
            token,
            offer,
            file,
            offset,
            len,
            since: now,
        });
        self.pump(now);
    }

    /// The reads `of` says are wanted no more: they aren't answered.
    pub fn forget(&mut self, of: impl Fn(T) -> bool, now: Instant) {
        self.waiting.retain(|w| !of(w.token));
        self.done.retain(|(token, _)| !of(*token));
        self.pump(now);
    }

    /// A reader is done with a file: nothing more is read ahead for it.
    pub fn closed(&mut self, offer: u64, file: u32, now: Instant) {
        self.streams.remove(&(offer, file));
        self.pump(now);
    }

    /// The edge's answer to ask `id`. One to an ask that isn't out any more is dropped.
    pub fn bytes(&mut self, id: u64, answer: Result<FileBytes, JobError>, now: Instant) {
        let Some((key, _)) = self.asked.remove(&id) else {
            return;
        };
        let (offer, file, piece) = key;
        let want = self
            .file(offer, file)
            .map_or(0, |f| f.size.saturating_sub(piece * PIECE).min(PIECE));
        match answer {
            Ok(FileBytes(data)) if data.len() as u64 == want => {
                self.came.insert(offer, now);
                let used = self.clock;
                self.held.insert(key, Held { data, used });
            }
            answer => {
                tracing::debug!(
                    offer,
                    file,
                    piece,
                    want,
                    got = ?answer,
                    "a piece of an offered file didn't come"
                );
                // Nothing is asked ahead again until a reader goes on.
                if let Some(stream) = self.streams.get_mut(&(offer, file)) {
                    stream.ahead = 0;
                }
                self.fail(|w| w.keys().any(|k| k == key));
            }
        }
        self.pump(now);
    }

    /// The reads that ended since the last call: their bytes, or that they failed.
    pub fn done(&mut self) -> Vec<(T, Result<Vec<u8>, ()>)> {
        std::mem::take(&mut self.done)
    }

    /// What to tell the edge since the last call.
    pub fn out(&mut self) -> Vec<FromAdapter> {
        std::mem::take(&mut self.out)
    }

    /// When [`Self::tick`] has something to do, if ever.
    pub fn deadline(&self) -> Option<Instant> {
        self.waiting.iter().map(|w| self.due(w)).min()
    }

    /// Fails the reads whose bytes didn't come in time.
    pub fn tick(&mut self, now: Instant) {
        let late: HashSet<(u64, u32)> = self
            .waiting
            .iter()
            .filter(|w| self.due(w) <= now)
            .map(|w| (w.offer, w.file))
            .collect();
        if late.is_empty() {
            return;
        }
        // What was asked for them goes too: nothing that never comes holds a place.
        self.unwant(|k| late.contains(&(k.0, k.1)));
        self.streams.retain(|k, _| !late.contains(k));
        self.fail(|w| late.contains(&(w.offer, w.file)));
        self.pump(now);
    }

    fn due(&self, w: &Waiting<T>) -> Instant {
        let came = self.came.get(&w.offer).copied();
        came.map_or(w.since, |came| came.max(w.since)) + TIMEOUT
    }

    fn fail(&mut self, of: impl Fn(&Waiting<T>) -> bool) {
        let (gone, left) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| of(w));
        self.waiting = left;
        let gone: VecDeque<Waiting<T>> = gone;
        self.done
            .extend(gone.into_iter().map(|w| (w.token, Err(()))));
    }

    fn unwant(&mut self, of: impl Fn(&Key) -> bool) {
        let out = &mut self.out;
        self.asked.retain(|id, (key, _)| {
            let gone = of(key);
            if gone {
                out.push(FromAdapter::FileUnwanted { id: *id });
            }
            !gone
        });
    }

    /// Answers the reads whose pieces are all here, and asks for what the others, and the
    /// read-ahead, need.
    fn pump(&mut self, now: Instant) {
        self.clock += 1;
        for w in std::mem::take(&mut self.waiting) {
            if w.keys().all(|k| self.held.contains_key(&k)) {
                let data = self.gather(&w);
                self.done.push((w.token, Ok(data)));
            } else {
                self.waiting.push_back(w);
            }
        }
        // The oldest reads' pieces first, then what is read ahead, newest reader first.
        let mut claimed = HashSet::new();
        let mut wanted = Vec::new();
        for w in &self.waiting {
            let keys: Vec<Key> = w.keys().filter(|k| !claimed.contains(k)).collect();
            if claimed.len() + keys.len() > CLAIMED {
                break;
            }
            claimed.extend(keys.iter().copied());
            wanted.extend(keys);
        }
        let mut streams: Vec<_> = self
            .streams
            .iter()
            .filter(|(_, s)| now.saturating_duration_since(s.at) < IDLE)
            .collect();
        streams.sort_by_key(|(key, s)| (std::cmp::Reverse(s.at), **key));
        let share = (CLAIMED as u64 / 2 / streams.len().max(1) as u64).max(1);
        for (&(offer, file), stream) in streams {
            let size = self.file(offer, file).map_or(0, |f| f.size);
            let from = stream.next / PIECE;
            let to = (from + stream.ahead.min(share)).min(size.div_ceil(PIECE));
            for key in (from..to).map(|piece| (offer, file, piece)) {
                if claimed.len() < CLAIMED && claimed.insert(key) {
                    wanted.push(key);
                }
            }
        }
        // An ask its reader left behind (a seek, a copy stopped there) is taken back.
        let near: HashMap<(u64, u32), u64> = self
            .streams
            .iter()
            .map(|(key, s)| (*key, s.next / PIECE))
            .collect();
        let asked_for: HashSet<Key> = self.waiting.iter().flat_map(Waiting::keys).collect();
        self.unwant(|key| {
            !asked_for.contains(key)
                && near
                    .get(&(key.0, key.1))
                    .is_none_or(|next| !(*next..=next + AHEAD).contains(&key.2))
        });
        let out: HashSet<Key> = self.asked.values().map(|(key, _)| *key).collect();
        for key in wanted {
            if let Some(held) = self.held.get_mut(&key) {
                held.used = self.clock;
                continue;
            }
            if out.contains(&key) {
                continue;
            }
            if self.asked.len() >= ASKS || !self.room(&claimed) {
                break;
            }
            self.ask(key, now);
        }
    }

    /// Room for one more piece: the one of least use given up for it, never a claimed one.
    fn room(&mut self, claimed: &HashSet<Key>) -> bool {
        if self.held.len() + self.asked.len() < CACHE {
            return true;
        }
        let oldest = self
            .held
            .iter()
            .filter(|(key, _)| !claimed.contains(key))
            .min_by_key(|(_, held)| held.used)
            .map(|(key, _)| *key);
        oldest.is_some_and(|key| self.held.remove(&key).is_some())
    }

    fn ask(&mut self, key: Key, now: Instant) {
        let (offer, file, piece) = key;
        let offset = piece * PIECE;
        let size = self.file(offer, file).map_or(0, |f| f.size);
        let id = self.next_ask;
        self.next_ask += 1;
        self.asked.insert(id, (key, now));
        self.out.push(FromAdapter::FileWanted {
            id,
            offer,
            file,
            offset,
            len: u32::try_from((size - offset).min(PIECE)).unwrap_or(FILE_PIECE as u32),
        });
    }

    fn gather(&mut self, w: &Waiting<T>) -> Vec<u8> {
        let mut data = Vec::with_capacity(usize::try_from(w.len).unwrap_or_default());
        for key in w.keys() {
            let Some(held) = self.held.get_mut(&key) else {
                break;
            };
            held.used = self.clock;
            let start = key.2 * PIECE;
            let from = w.offset.saturating_sub(start) as usize;
            let to = ((w.offset + w.len - start) as usize).min(held.data.len());
            data.extend_from_slice(&held.data[from..to]);
        }
        data
    }
}

/// The paths as Windows takes them, `\` between their parts: each part [`legal`], no two the same
/// whatever their case, a folder's files still in it. `None` for one too long whatever is cut.
///
/// `files` are paths with `/` between their parts, and whether each is a folder.
pub fn there<'a>(files: impl Iterator<Item = (&'a str, bool)>) -> Vec<Option<String>> {
    // The folders met, by the path they came with.
    let mut folders: HashMap<String, String> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut place = |parent: &str, part: &str| {
        let parent = if parent.is_empty() {
            String::new()
        } else {
            format!("{parent}\\")
        };
        let room = MAX_PATH.checked_sub(units(&parent)).filter(|r| *r >= 16)?;
        let name = legal(part);
        let (stem, ext) = match name.rfind('.') {
            Some(dot) if dot > 0 && units(&name[dot..]) <= 12 => name.split_at(dot),
            _ => (&name[..], ""),
        };
        (1u32..).find_map(|n| {
            let tail = match n {
                1 => ext.to_owned(),
                _ => format!(" ({n}){ext}"),
            };
            let stem = cut(stem, room.min(255).saturating_sub(units(&tail)));
            let path = format!("{parent}{stem}{tail}");
            taken.insert(path.to_lowercase()).then_some(path)
        })
    };
    files
        .map(|(path, folder)| {
            let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
            let (name, parents) = parts.split_last()?;
            let (mut from, mut to) = (String::new(), String::new());
            for part in parents {
                from = format!("{from}/{part}");
                to = match folders.get(&from) {
                    Some(there) => there.clone(),
                    None => {
                        let there = place(&to, part)?;
                        folders.insert(from.clone(), there.clone());
                        there
                    }
                };
            }
            if !folder {
                return place(&to, name);
            }
            from = format!("{from}/{name}");
            if let Some(there) = folders.get(&from) {
                return Some(there.clone());
            }
            let there = place(&to, name)?;
            folders.insert(from, there.clone());
            Some(there)
        })
        .collect()
}

/// A file name Windows takes, from one of any system: its reserved characters, and control and
/// direction characters, as `_`; no dot or space at its end; no device's name; never empty.
pub fn legal(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            // What turns the text around it, and so hides a name's real end.
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let clean = clean.trim_start().trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return "_".to_owned();
    }
    let stem = clean.split('.').next().unwrap_or_default().trim_end();
    if ironrdp_cliprdr::is_windows_device_name(stem) {
        return format!("_{clean}");
    }
    clean.to_owned()
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The longest start of `s` of at most `most` UTF-16 units.
fn cut(s: &str, most: usize) -> &str {
    let mut left = most;
    let end = s.char_indices().find_map(|(at, c)| {
        let more = left.checked_sub(c.len_utf16());
        left = more.unwrap_or(0);
        more.is_none().then_some(at)
    });
    &s[..end.unwrap_or(s.len())]
}

#[cfg(test)]
#[path = "offered_tests.rs"]
mod tests;
