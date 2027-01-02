//! The link way: a short address, `https://SALSA/f/CODE`, that a person opens on a remote
//! computer which has neither SSH nor a Salsa client. Its page there gives the files the person
//! offers and takes files back ([`http`]). It is a way like the others
//! ([`super::session::SessionFiles::attach`]): this module plays the adapter between the session's
//! transfers and the requests that come with the code.
//!
//! - **The code** is 10 characters of 32, 50 random bits, for the remote has no sign-in and
//!   someone may have to type it. Two limits make guessing hopeless ([`Guesses`]): an address gets
//!   20 wrong codes and one more every 3 s, a node takes 20 a second in all. With a thousand codes
//!   live and ten nodes guessed at without pause, one is hit every 178 years on average, and it is
//!   dead within minutes of its last use.
//! - **The store** holds its SHA-256 (`held`, kind [`KIND`]) with the session and who holds it, so
//!   that any node finds the session's node. Nothing logs the code or a path that has it.
//! - **One holder.** What opens the code first holds it: a browser by a cookie, a command by its
//!   address. Anyone else is refused from then on, and the person is told. A browser that asks
//!   twice, or goes on with a download, is the same holder; a look ahead (`HEAD`, a prefetch)
//!   takes nothing.
//! - **Its life:** [`TO_OPEN`] to be opened, then until nothing used it for [`UNUSED`]. It ends
//!   with the session, with a new one, and when the person closes it, and what is going ends with
//!   it. It isn't kept over an edge's restart.
//! - **Memory:** a reader on the remote has at most [`salsa_ipc::FILE_WINDOW`] pieces on their way, and a
//!   sender [`AHEAD`]; [`MAX_READERS`], [`MAX_SENDS`], [`MAX_REQUESTS`] and [`MAX_BODIES`] bound
//!   them, and sends begin at a pace.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use salsa_control::audit::Event;
use salsa_control::shared::Shared;
use salsa_control::store::{now, rfc3339};
use salsa_ipc::{FileWay, FromAdapter, OfferedFile, ToAdapter};
use salsa_proto::files::FilesMessage;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use self::sent::Sent;
use super::session::SessionFiles;
use crate::api::{ApiError, Code};
use crate::session::FileEnds;

mod form;
pub(crate) mod http;
mod page;
mod read;
mod sent;

/// The kind of `held` row a code is.
const KIND: &str = "file-link";
/// The code's characters: no i, l, o or u, which read as others.
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
const CODE_CHARS: usize = 10;
/// The most codes live in the instance.
const MAX_CODES: usize = 10_000;
/// How long a code waits to be opened, and how long an opened one lives unused.
const TO_OPEN: Duration = Duration::from_secs(15 * 60);
const UNUSED: Duration = Duration::from_secs(30 * 60);
/// How often the codes' and the sends' ends are looked at.
const TICK: Duration = Duration::from_secs(5);
/// How often a code in use is written anew.
const RENEW: Duration = Duration::from_secs(60);
/// The most files the remote reads at once, and the most sends it has going.
const MAX_READERS: usize = 8;
const MAX_SENDS: usize = 20;
/// How many sends may start at once, and how often one more may.
const SENDS_AT_ONCE: u32 = 20;
const SEND_EVERY: Duration = Duration::from_secs(1);
/// The most requests of an address's holder at once.
const MAX_REQUESTS: usize = 64;
/// The most of them that bring a body, which the connection holds up to its window of until the
/// person takes it: as many as a browser has going at once.
const MAX_BODIES: usize = 6;
/// How much of a file the remote sends is held before the person's browser takes it.
const AHEAD: usize = 1024 * 1024;
/// How long what the remote sends waits for the person.
const NOT_TAKEN: Duration = Duration::from_secs(5 * 60);
/// How long a page that sends in parts may be silent.
const SILENT: Duration = Duration::from_secs(60);
/// How long a send that ended can still be asked about.
const TOLD_FOR: Duration = Duration::from_secs(10 * 60);

/// A code as typed, without its dash and in either case, as the store's id of it is made.
fn read_code(typed: &str) -> Option<String> {
    if typed.len() > 2 * CODE_CHARS {
        return None;
    }
    let code: String = typed
        .chars()
        .filter(|c| *c != '-')
        .map(|c| match c.to_ascii_lowercase() {
            'o' => '0',
            'i' | 'l' => '1',
            c => c,
        })
        .collect();
    (code.len() == CODE_CHARS && code.bytes().all(|b| ALPHABET.contains(&b))).then_some(code)
}

/// A code as it is shown: in two halves.
fn shown(code: &str) -> String {
    let (a, b) = code.split_at(CODE_CHARS / 2);
    format!("{a}-{b}")
}

fn new_code() -> String {
    let mut bytes = [0u8; CODE_CHARS];
    getrandom::fill(&mut bytes).expect("the OS random number generator works");
    (bytes.iter())
        .map(|b| char::from(ALPHABET[usize::from(b % 32)]))
        .collect()
}

fn id_of(code: &str) -> [u8; 32] {
    Sha256::digest(code.as_bytes()).into()
}

/// An address as the limits and a command's hold count it: an IPv6 one by its /64.
fn place(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("{:x}/64", v6.to_bits() >> 64),
    }
}

/// A bucket of wrong codes.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    left: f64,
    at: Instant,
}

impl Bucket {
    fn full(size: f64) -> Self {
        Self {
            left: size,
            at: Instant::now(),
        }
    }

    fn refill(&mut self, size: f64, per_s: f64) {
        let now = Instant::now();
        self.left = size.min(self.left + (now - self.at).as_secs_f64() * per_s);
        self.at = now;
    }
}

/// An address's wrong codes at once, and a second; then the node's.
const OF_ONE: (f64, f64) = (20.0, 1.0 / 3.0);
const OF_ALL: (f64, f64) = (200.0, 20.0);

/// The wrong codes lately, by address and in all. An address `[pre_auth] uncapped` lists is a
/// proxy's, and so many people's: the node's limit alone holds for it.
#[derive(Debug)]
pub(crate) struct Guesses {
    buckets: Mutex<(HashMap<String, Bucket>, Bucket)>,
}

impl Default for Guesses {
    fn default() -> Self {
        Self {
            buckets: Mutex::new((HashMap::new(), Bucket::full(OF_ALL.0))),
        }
    }
}

impl Guesses {
    /// Takes one try of `ip`'s, which [`Self::right`] gives back; false when none is left.
    fn take(&self, ip: IpAddr, capped: bool) -> bool {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let (by_place, all) = &mut *buckets;
        all.refill(OF_ALL.0, OF_ALL.1);
        if all.left < 1.0 {
            return false;
        }
        if capped {
            if by_place.len() >= 1024 {
                by_place.retain(|_, b| {
                    b.refill(OF_ONE.0, OF_ONE.1);
                    b.left < OF_ONE.0
                });
            }
            let one = by_place
                .entry(place(ip))
                .or_insert_with(|| Bucket::full(OF_ONE.0));
            one.refill(OF_ONE.0, OF_ONE.1);
            if one.left < 1.0 {
                return false;
            }
            one.left -= 1.0;
        }
        all.left -= 1.0;
        true
    }

    /// The code was right: its try back.
    fn right(&self, ip: IpAddr, capped: bool) {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets.1.left += 1.0;
        if capped && let Some(one) = buckets.0.get_mut(&place(ip)) {
            one.left += 1.0;
        }
    }
}

/// The SHA-256 of the certificate served, when it is Salsa's own: the remote's browser warns of it.
pub(super) fn self_signed(state: &crate::AppState) -> Option<String> {
    let served = state.serving_cert.get()?;
    (served.kind() == crate::tls::Kind::SelfSigned).then(|| served.info().sha256)
}

/// What the store holds of a code.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Row {
    session: String,
    holder: Option<Holder>,
}

/// Who opened a code first.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Holder {
    /// A browser, by its cookie's SHA-256.
    Browser(String),
    /// A command, by its [`place`].
    Command(String),
}

/// Who comes with a code.
#[derive(Debug, Clone)]
struct Caller {
    ip: IpAddr,
    browser: bool,
    cookie: Option<String>,
}

impl Holder {
    fn is(&self, caller: &Caller) -> bool {
        match self {
            Self::Browser(hash) => (caller.cookie.as_ref())
                .is_some_and(|c| salsa_ipc::hex(&Sha256::digest(c.as_bytes())) == *hash),
            Self::Command(at) => place(caller.ip) == *at,
        }
    }
}

/// The session's address now.
#[derive(Debug)]
struct Address {
    id: [u8; 32],
    opened: Option<Opened>,
    /// The requests going, those of them that keep it alive, and those that bring a body.
    requests: usize,
    active: usize,
    bodies: usize,
    used: Instant,
    renewed: Instant,
    /// Cancelled as it closes, and with it what goes through it.
    closed: CancellationToken,
    told_of_another: bool,
}

#[derive(Debug, Clone)]
struct Opened {
    holder: Holder,
    at: i64,
    address: String,
}

impl Address {
    fn left(&self) -> Duration {
        let life = if self.opened.is_some() {
            UNUSED
        } else {
            TO_OPEN
        };
        if self.active > 0 {
            return life;
        }
        life.saturating_sub(self.used.elapsed())
    }

    fn ends_at(&self) -> i64 {
        now() + self.left().as_secs() as i64
    }
}

#[derive(Debug, Default)]
struct Inner {
    address: Option<Address>,
    /// What the person offers, by the transfer's number.
    offers: BTreeMap<u64, Arc<Vec<OfferedFile>>>,
    /// Reads of it that wait, by their number.
    asks: HashMap<u64, oneshot::Sender<Piece>>,
    next_ask: u64,
    /// The one reader of each file.
    readers: HashMap<(u64, u32), (u64, CancellationToken)>,
    /// What the remote sends, by its offer's number.
    sends: BTreeMap<u64, Arc<Sent>>,
    next_send: u64,
    /// When the sends so far would have begun, at one each [`SEND_EVERY`].
    paced: Option<Instant>,
    /// The send a download of the person's reads.
    gets: HashMap<u64, Arc<Sent>>,
}

/// What the person's page answered for a piece.
type Piece = Result<Vec<u8>, String>;

/// A session's link way.
#[derive(Debug)]
pub(crate) struct Link {
    files: Weak<SessionFiles>,
    db: crate::db::Db,
    says: mpsc::UnboundedSender<FromAdapter>,
    inner: Mutex<Inner>,
    /// Counts the changes of what is offered.
    offered: watch::Sender<u64>,
}

/// Why a code doesn't serve its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    Gone,
    /// Another opened it.
    Taken,
    /// Too many requests at once.
    Busy,
}

/// A request that goes through an address, which is in use until it is dropped.
#[derive(Debug)]
struct Use {
    link: Arc<Link>,
    id: [u8; 32],
    counts: bool,
    brings: bool,
    closed: CancellationToken,
}

impl Drop for Use {
    fn drop(&mut self) {
        let mut inner = self.link.inner();
        if let Some(a) = inner.address.as_mut().filter(|a| a.id == self.id) {
            a.requests -= 1;
            a.bodies -= usize::from(self.brings);
            if self.counts {
                a.active -= 1;
                a.used = Instant::now();
            }
        }
    }
}

impl Link {
    /// Starts the way in `files`. Its task ends with the session.
    pub(super) fn start(files: &Arc<SessionFiles>, db: crate::db::Db) -> Arc<Self> {
        let (to, asked) = mpsc::channel(64);
        let (says, from) = mpsc::unbounded_channel();
        files.attach(FileWay::Link, FileEnds { to, from });
        let link = Arc::new(Self {
            files: Arc::downgrade(files),
            db,
            says,
            inner: Mutex::new(Inner {
                next_ask: 1,
                next_send: 1,
                ..Inner::default()
            }),
            offered: watch::Sender::new(1),
        });
        files.setup.tracker.spawn(link.clone().run(asked));
        link
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn say(&self, message: FromAdapter) {
        let _ = self.says.send(message);
    }

    /// The page asks again what the session's ways are.
    fn tell_page(&self) {
        if let Some(files) = self.files.upgrade() {
            files.push(FilesMessage::Changed);
        }
    }

    async fn run(self: Arc<Self>, mut asked: mpsc::Receiver<ToAdapter>) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.says.closed() => break,
                message = asked.recv() => match message {
                    Some(message) => self.message(message),
                    None => break,
                },
                _ = tick.tick() => self.tick(),
            }
        }
        self.close("the session ended");
    }

    fn message(self: &Arc<Self>, message: ToAdapter) {
        match message {
            ToAdapter::FileOffer { offer, files, .. } => {
                self.inner().offers.insert(offer, Arc::new(files));
                self.offered.send_modify(|n| *n += 1);
            }
            ToAdapter::FileOfferEnd { offer } => {
                let mut inner = self.inner();
                inner.offers.remove(&offer);
                for ((of, _), (_, stop)) in &inner.readers {
                    if *of == offer {
                        stop.cancel();
                    }
                }
                drop(inner);
                self.offered.send_modify(|n| *n += 1);
            }
            ToAdapter::FileBytes { id, answer } => {
                if let Some(ask) = self.inner().asks.remove(&id) {
                    let _ = ask.send(answer.map(|b| b.0).map_err(|e| e.message));
                }
            }
            ToAdapter::CopiedEnd { offer } => {
                let sent = self.inner().sends.get(&offer).cloned();
                if let Some(sent) = sent {
                    self.end(&sent, Err("the person didn't take it".into()));
                }
            }
            ToAdapter::File { id, transfer, step } => self.step(id, transfer, step),
            _ => {}
        }
    }

    /// Closes what has run out.
    fn tick(&self) {
        let (lapsed, renew) = {
            let mut inner = self.inner();
            match &mut inner.address {
                None => (false, None),
                Some(a) if a.left().is_zero() => (true, None),
                Some(a) => {
                    let due = a.opened.is_some() && a.renewed.elapsed() >= RENEW;
                    if due {
                        a.renewed = Instant::now();
                    }
                    (false, due.then_some(a.id))
                }
            }
        };
        if lapsed {
            self.close("the address ran out");
        }
        if let Some(id) = renew {
            self.write(&id);
        }
        let sends: Vec<_> = self.inner().sends.values().cloned().collect();
        for sent in sends {
            if let Some(why) = sent.ran_out() {
                self.end(&sent, Err(why.into()));
            }
        }
        self.inner()
            .sends
            .retain(|_, s| !s.ended_for().is_some_and(|t| t >= TOLD_FOR));
    }

    /// Writes the address `id` down with who holds it and when it ends, if it is still live.
    fn write(&self, id: &[u8; 32]) -> bool {
        let Some(files) = self.files.upgrade() else {
            return false;
        };
        let (holder, ends_at, max) = match &self.inner().address {
            Some(a) if a.id == *id => (
                a.opened.as_ref().map(|o| o.holder.clone()),
                a.ends_at(),
                if a.opened.is_some() {
                    usize::MAX
                } else {
                    MAX_CODES
                },
            ),
            _ => return false,
        };
        let row = Row {
            session: files.whose.session.clone(),
            holder,
        };
        let body = serde_json::to_vec(&row).expect("JSON serializes");
        match self.db.hold(KIND, id, &body, now(), ends_at, max) {
            Ok(held) => {
                // Closed meanwhile.
                if self.inner().address.as_ref().is_none_or(|a| a.id != *id) {
                    self.forget(id);
                }
                held
            }
            Err(e) => {
                tracing::warn!("a file link isn't written down: {e:#}");
                false
            }
        }
    }

    fn forget(&self, id: &[u8; 32]) {
        if let Err(e) = self.db.remove(KIND, id) {
            tracing::warn!("a file link isn't removed from the store; it runs out there: {e:#}");
        }
    }

    /// A new address in place of the one there was: its code, as it is shown, and when it ends
    /// unopened.
    pub(super) fn make(&self) -> Result<(String, i64), ApiError> {
        self.close("the person made a new address");
        let code = new_code();
        let id = id_of(&code);
        let ends_at = {
            let now = Instant::now();
            let address = Address {
                id,
                opened: None,
                requests: 0,
                active: 0,
                bodies: 0,
                used: now,
                renewed: now,
                closed: CancellationToken::new(),
                told_of_another: false,
            };
            let ends_at = address.ends_at();
            self.inner().address = Some(address);
            ends_at
        };
        if !self.write(&id) {
            self.inner().address = None;
            return Err(ApiError::new(
                Code::Busy,
                "no address can be made now: try again shortly",
            ));
        }
        self.audit(Event::FileLinkMade {
            expires_at: rfc3339(ends_at),
        });
        self.tell_page();
        Ok((shown(&code), ends_at))
    }

    fn audit(&self, event: Event) {
        if let Some(files) = self.files.upgrade() {
            (files.setup.audit).append(&files.whose.actor, &files.whose.session, event);
        }
    }

    /// Ends the address, if there is one, and what goes through it.
    pub(super) fn close(&self, why: &str) {
        let (address, sends) = {
            let mut inner = self.inner();
            let sends: Vec<_> = inner.sends.values().cloned().collect();
            (inner.address.take(), sends)
        };
        let Some(address) = address else { return };
        address.closed.cancel();
        for sent in sends {
            self.end(&sent, Err(why.to_owned()));
        }
        self.forget(&address.id);
        self.tell_page();
    }

    /// Whether an address is live.
    pub(super) fn is_live(&self) -> bool {
        self.inner().address.is_some()
    }

    /// `session_files`' `link`.
    pub(super) fn json(&self) -> Value {
        let inner = self.inner();
        let Some(a) = &inner.address else {
            return Value::Null;
        };
        json!({
            "expires_at": rfc3339(a.ends_at()),
            "opened": a.opened.as_ref().map(|o| json!({
                "at": rfc3339(o.at),
                "address": o.address,
                "by": match o.holder {
                    Holder::Browser(_) => "browser",
                    Holder::Command(_) => "command",
                },
            })),
        })
    }

    /// Lets `caller` through the address `id`: its first takes it, when `takes`. With the cookie
    /// that makes a browser its holder. A request that `counts` keeps the address alive.
    fn enter(
        self: &Arc<Self>,
        id: &[u8; 32],
        caller: &Caller,
        takes: bool,
        counts: bool,
        brings: bool,
    ) -> Result<(Use, Option<String>), Refused> {
        let (mut cookie, mut first, mut taken_by_another) = (None, false, false);
        let entered = {
            let mut inner = self.inner();
            let a = (inner.address.as_mut())
                .filter(|a| a.id == *id && !a.left().is_zero())
                .ok_or(Refused::Gone)?;
            match &a.opened {
                Some(o) if o.holder.is(caller) => {}
                Some(_) => taken_by_another = true,
                None if takes => {
                    let holder = if caller.browser {
                        let secret = salsa_ipc::random_id::<16>("");
                        let hash = salsa_ipc::hex(&Sha256::digest(secret.as_bytes()));
                        cookie = Some(secret);
                        Holder::Browser(hash)
                    } else {
                        Holder::Command(place(caller.ip))
                    };
                    first = true;
                    a.opened = Some(Opened {
                        holder,
                        at: now(),
                        address: caller.ip.to_canonical().to_string(),
                    });
                }
                None => {}
            }
            if taken_by_another {
                if std::mem::replace(&mut a.told_of_another, true) {
                    return Err(Refused::Taken);
                }
                None
            } else {
                if a.requests >= MAX_REQUESTS || (brings && a.bodies >= MAX_BODIES) {
                    return Err(Refused::Busy);
                }
                a.requests += 1;
                a.bodies += usize::from(brings);
                if counts {
                    a.active += 1;
                    a.used = Instant::now();
                }
                Some(a.closed.clone())
            }
        };
        let Some(closed) = entered else {
            self.say(FromAdapter::FileNotice {
                path: caller.ip.to_canonical().to_string(),
                message: "tried to open the file address, which is open elsewhere already. If \
                          that wasn't you, close the address and make a new one."
                    .into(),
            });
            return Err(Refused::Taken);
        };
        let entry = Use {
            link: self.clone(),
            id: *id,
            counts,
            brings,
            closed,
        };
        if first {
            self.write(id);
            self.audit(Event::FileLinkOpened {
                address: caller.ip.to_canonical().to_string(),
                by: if caller.browser { "browser" } else { "command" },
            });
            self.tell_page();
        }
        Ok((entry, cookie))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_code_is_read_as_people_type_it() {
        let code = new_code();
        assert_eq!(code.len(), CODE_CHARS);
        assert_eq!(read_code(&shown(&code)).as_ref(), Some(&code));
        assert_eq!(
            read_code(&shown(&code).to_uppercase()).as_ref(),
            Some(&code)
        );
        assert_eq!(read_code("OIl23-45678").unwrap(), "0112345678");
        for bad in [
            "",
            "0123456789a",
            "012345678",
            "01234_6789",
            "0123u56789",
            "-----------",
        ] {
            assert_eq!(read_code(bad), None, "{bad}");
        }
        assert_eq!(read_code(&"0".repeat(4000)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn link_codes_are_guessed_at_a_bounded_pace() {
        let guesses = Guesses::default();
        let ip = |n: u32| IpAddr::V4(std::net::Ipv4Addr::from_bits(0x0a00_0000 + n));
        let tries = |ip, capped| (0..1000).filter(|_| guesses.take(ip, capped)).count();
        assert_eq!(tries(ip(1), true), 20);
        // A right one costs nothing.
        for _ in 0..1000 {
            assert!(guesses.take(ip(2), true));
            guesses.right(ip(2), true);
        }
        // Two hosts of one IPv6 network are one.
        let v6 = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(tries(v6("2001:db8::1"), true), 20);
        assert_eq!(tries(v6("2001:db8::2"), true), 0);
        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(tries(ip(1), true), 10);
        // A thousand addresses at once, and a proxy, have the node's together.
        tokio::time::advance(Duration::from_secs(3600)).await;
        let all: usize = (0..1000)
            .map(|n| usize::from(guesses.take(ip(n), true)))
            .sum();
        assert_eq!((all, tries(ip(5000), false)), (200, 0));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(tries(ip(5000), false), 20);
    }
}
