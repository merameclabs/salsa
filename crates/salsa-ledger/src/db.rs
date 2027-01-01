//! The edge's connections to the store (`salsa.db`, or Postgres).
//! Store calls block, for up to the busy timeout while a CLI holds the
//! write lock, so they run on tokio's blocking pool, each with a connection of its own from a
//! small pool.
//!
//! On Postgres a node's connections are bounded: at most `[store] connections` are open at once,
//! and a call waits for one, with one more for the node's beat alone ([`Db::run_unread`]), so
//! that ten nodes fit a database with its default settings. On
//! SQLite a connection is a file's handle: as many as the calls at once, and up to [`POOL`] kept.
//!
//! **On SQLite the calls' commits share their syncs**:
//! every connection joins the pool's commit group (`salsa_control::db::CommitGroup`), so a commit
//! holds the file's write lock for its write alone, and a call that changed something returns
//! once the group's next sync of the log has ended, with every other call's that waited then. A
//! caller still hears of its change only once it is on disk. Without it each commit synced under
//! the lock: 200 agents opening at once queued 5 s behind one another's syncs and were refused,
//! and one sync that stalled refused every call made meanwhile.
//!
//! **A lost connection isn't kept**: one that failed, or that Postgres closed
//! while it sat idle (a restart), is dropped, and the next call connects anew. So a node whose
//! Postgres went away carries on by itself once it is back; meanwhile each call fails at once
//! (or within the client's read timeout), as `salsa_control::store::is_away`.

use std::any::Any;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use salsa_control::Store;
use salsa_control::db::CommitGroup;
use salsa_control::shared::Shared;
use salsa_control::store::Location;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The most idle connections kept on SQLite.
const POOL: usize = 8;

/// The store, for async callers.
#[derive(Clone)]
pub struct Db(Arc<Inner>);

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Db").field(&self.0.location).finish()
    }
}

struct Inner {
    /// The store: `[store] path` or `url`, or `salsa.db` in the state directory.
    location: Location,
    /// The node whose connections these are.
    node: String,
    idle: Mutex<Vec<Store>>,
    /// On SQLite, the group every connection's commits are synced with.
    group: Option<Arc<CommitGroup>>,
    /// The most kept idle: on Postgres, every connection the node may hold.
    keep: usize,
    /// On Postgres, a permit for each connection the node may hold.
    permits: Option<Arc<Semaphore>>,
    /// On Postgres, the permit of one connection more, the node's beat's ([`Db::run_unread`]).
    beat: Option<Arc<Semaphore>>,
    /// The edge's sealing key, the instance's once the start has it (`salsa_edge::AppState::sealer`):
    /// what a sign-in holds in the store between its requests is sealed with it.
    sealer: Arc<crate::state::Sealer>,
    /// The store calls made, for the tests that count them (an idle link makes
    /// none) and `GET /api/dev/clients`.
    calls: std::sync::atomic::AtomicU64,
    /// Counts the commits the kill lane has seen other connections make ([`Db::moved`]), for
    /// whoever reads the store when it changes ([`Db::looks`]).
    moved: tokio::sync::watch::Sender<u64>,
    /// Whether the kill lane sees every commit as it lands, so that [`Db::looks`] can wait for
    /// one: a SQLite store whose change counter it can ask.
    write_driven: std::sync::atomic::AtomicBool,
    /// The kill lane's watching connection, while the lane runs ([`Db::watch`]): a write no
    /// reader here reads back is taken out of what the lane sees with it ([`Db::run_unread`]).
    watching: Mutex<std::sync::Weak<Watch>>,
}

impl Db {
    /// Opens the store at `location` (creating a file as needed), checking its schema version:
    /// each connection `node`'s, and on Postgres at most `connections` at once.
    pub fn open(location: Location, node: String, connections: usize) -> Result<Self> {
        let mut first = Store::open_at_as(&location, &node)?.on_node(node.clone());
        let group = first.commit_group();
        if let Some(group) = &group {
            first.join(group)?;
        }
        let (keep, permits, beat) = match location {
            Location::File(_) => (POOL, None, None),
            Location::Postgres(_) => {
                let n = connections.max(1);
                let permits = |n| Some(Arc::new(Semaphore::new(n)));
                (n + 1, permits(n), permits(1))
            }
        };
        Ok(Self(Arc::new(Inner {
            location,
            node,
            idle: Mutex::new(vec![first]),
            group,
            keep,
            permits,
            beat,
            sealer: Arc::default(),
            calls: Default::default(),
            moved: tokio::sync::watch::channel(0).0,
            write_driven: Default::default(),
            watching: Mutex::default(),
        })))
    }

    /// The edge's sealing key, which seals what it holds in the store.
    pub fn sealer(&self) -> Arc<crate::state::Sealer> {
        self.0.sealer.clone()
    }

    /// `body`, held as `id` of `kind`, sealed: a flow's state and nonce, a client's `state`, a link
    /// code, are secrets the store never holds in the clear.
    fn seal(&self, kind: &str, id: &[u8; 32], body: &[u8]) -> Vec<u8> {
        self.0.sealer.seal_bytes(&held_aad(kind, id), body)
    }

    /// What [`Self::seal`] sealed: `None` when it doesn't open (another instance's, or changed).
    fn open_held(&self, kind: &str, id: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
        self.0.sealer.open_bytes(&held_aad(kind, id), sealed)
    }

    /// [`Store::held_update`], sealed: `f` is given what `id` of `kind` holds, opened (`None`:
    /// nothing live, or what doesn't open), and what it returns to hold is sealed.
    pub async fn held_update<T, F>(
        &self,
        kind: &'static str,
        id: [u8; 32],
        now: i64,
        f: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Option<Vec<u8>>) -> (Option<(Vec<u8>, i64)>, T) + Send + 'static,
    {
        let db = self.clone();
        self.run(move |s| {
            s.held_update(kind, &id, now, |sealed| {
                let body = sealed.and_then(|sealed| db.open_held(kind, &id, &sealed));
                let (new, out) = f(body);
                let new = new.map(|(body, ends_at)| (db.seal(kind, &id, &body), ends_at));
                (new, out)
            })
        })
        .await
    }

    /// The store in `state_dir`, a node `test`'s: for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_in(state_dir: std::path::PathBuf) -> Result<Self> {
        Self::open(
            Location::File(state_dir.join(salsa_control::store::DB_FILE)),
            "test".into(),
            salsa_config::config::STORE_CONNECTIONS,
        )
    }

    /// The node whose connections these are: this one.
    pub fn node(&self) -> &str {
        &self.0.node
    }

    /// How many store calls were made through this pool.
    pub fn calls(&self) -> u64 {
        self.0.calls.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Runs `f` with a connection now, on this thread: for the store calls of the control
    /// library's sync code ([`Shared`]). On a worker of the multi-threaded runtime the worker is
    /// handed over first, so that a wait for the store doesn't stall the tasks queued behind it.
    pub fn block<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let call = || {
            let _permit = self.0.permits.clone().map(wait_permit).transpose()?;
            self.0.with_connection(f)
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(call)
            }
            _ => call(),
        }
    }

    /// Runs `f` with a connection, off the async workers.
    pub async fn run<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        self.run_on(self.0.permits.clone(), f).await
    }

    /// [`Db::run`], with a connection of those `permits` bound.
    async fn run_on<T, F>(&self, permits: Option<Arc<Semaphore>>, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        let call: Call = Box::new(move |s| Ok(Box::new(f(s)?) as Box<dyn Any + Send>));
        let out = self.run_call(permits, call).await?;
        Ok(*out.downcast().expect("what `f` returned"))
    }

    /// [`Db::run`], for any call. One type, so that a blocking task (some 50 of tokio's functions)
    /// is compiled once, and not again for each of the server's few hundred store calls: that would
    /// be a fifth of the code salsa-edge's compile generates.
    async fn run_call(
        &self,
        permits: Option<Arc<Semaphore>>,
        call: Call,
    ) -> Result<Box<dyn Any + Send>> {
        let inner = self.0.clone();
        // The permit goes with the blocking call, not with this future: a caller dropped while the
        // call runs (a request ended) gives it back only when the connection is idle again.
        let permit = match permits {
            Some(permits) => Some(
                permits
                    .acquire_owned()
                    .await
                    .context("the store's pool closed")?,
            ),
            None => None,
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            inner.with_connection(call)
        })
        .await
        .context("a store call panicked")?
    }
}

/// A store call, whatever it returns ([`Db::run_call`]).
type Call = Box<dyn FnOnce(&mut Store) -> Result<Box<dyn Any + Send>> + Send>;

/// A connection that only watches a store in a file for other connections' commits
/// ([`Db::watch`]), and the counter the kill lane last saw on it.
pub struct Watch {
    store: Mutex<Store>,
    /// What the lane has seen, and the unread writes under way ([`Db::run_unread`]).
    lane: Mutex<Lane>,
}

#[derive(Default)]
struct Lane {
    /// The counter at the lane's last look that could ask it ([`Watch::look`]).
    seen: Option<i64>,
    /// The unread writes that have begun and not ended: a look meanwhile judges nothing.
    writing: u32,
}

impl Watch {
    /// SQLite's change counter as this connection sees it (`PRAGMA data_version`): it differs
    /// from the last one exactly when a connection other than this one, in this process or in
    /// another (the CLI's), has committed since. It reads no table and waits for no lock, so
    /// it is asked where it stands, with no thread of its own. `None` when it can't be asked
    /// (the store is busy being recovered, or gone): then only a read tells.
    pub fn version(&self) -> Option<i64> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.data_version().ok().flatten()
    }

    /// The kill lane's look: the counter now ([`Self::version`]), and whether a commit has
    /// landed since its last look, other than those [`Db::run_unread`] took out. A look while
    /// such a write is under way judges nothing, and says no: the write's commit wakes the
    /// lane (it is a write to the store's files) before the write has said whether anyone
    /// else's came with it, and the write itself says so when it ends ([`Self::end`]).
    pub fn look(&self) -> (Option<i64>, bool) {
        let mut lane = self.lane.lock().unwrap_or_else(|e| e.into_inner());
        let version = self.version();
        if lane.writing > 0 {
            return (version, false);
        }
        let moved = version.is_some() && version != lane.seen;
        lane.seen = version.or(lane.seen);
        (version, moved)
    }

    /// An unread write begins: the counter now, if the lane has seen every commit so far (it is
    /// where the lane's last look left it).
    fn begin(&self) -> Option<i64> {
        let mut lane = self.lane.lock().unwrap_or_else(|e| e.into_inner());
        lane.writing += 1;
        let version = self.version()?;
        (lane.seen == Some(version)).then_some(version)
    }

    /// An unread write ends. `unread` is the counter before it and after it when nothing but
    /// its own commits moved the counter between the two: the lane has then seen the second,
    /// unless another unread write is still under way. Whether it was taken out so.
    fn end(&self, unread: Option<(i64, i64)>) -> bool {
        let mut lane = self.lane.lock().unwrap_or_else(|e| e.into_inner());
        lane.writing -= 1;
        match unread {
            Some((from, to)) if lane.seen == Some(from) && lane.writing == 0 => {
                lane.seen = Some(to);
                true
            }
            _ => false,
        }
    }
}

impl Db {
    /// A connection of its own to watch the store's commits with, when the store is a SQLite
    /// file; `None` for a store elsewhere (Postgres), which has no such counter, and for a file
    /// that can't be opened. The kill lane's: [`Db::run_unread`] finds it while the lane holds it.
    pub async fn watch(&self) -> Option<Arc<Watch>> {
        let Location::File(_) = &self.0.location else {
            return None;
        };
        let location = self.0.location.clone();
        let watch = tokio::task::spawn_blocking(move || {
            let watch = Watch {
                store: Mutex::new(Store::open_at(&location).ok()?.watching().ok()?),
                lane: Mutex::default(),
            };
            // Asked once here: the counter counts from a connection's first look.
            watch.version().map(|_| Arc::new(watch))
        })
        .await
        .ok()
        .flatten()?;
        *self.0.watching.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&watch);
        Some(watch)
    }

    /// [`Db::run`] for a write that nothing on this node reads back (the node's own beat, every
    /// two seconds): those who read the store when a commit lands ([`Db::looks`]) aren't woken
    /// for it, each to read what hadn't changed.
    ///
    /// The kill lane's counter moves at any commit but its own connection's, and can't say whose
    /// it was. The connection `f` runs on can: its own counter moves at every commit but `f`'s.
    /// So the lane's is taken past `f`'s commits only when the lane had seen everything before
    /// `f` began (asked after this connection's counter) and this connection's counter stands
    /// where it stood once the lane's has been asked again: a commit by anyone else before,
    /// while or after `f` moves one of the two. The lane's looks while `f` runs judge nothing
    /// ([`Watch::look`]); a write that couldn't be taken out wakes the readers itself as it
    /// ends, and the lane sees its commit at its next look. Without a lane
    /// watching (Postgres, or before the lane has a connection), this is `run`.
    ///
    /// On Postgres it has a connection of its own, beside the node's `[store] connections`: the
    /// beat isn't behind calls that wait for the store's writer lock, which would have the
    /// others give a live node up.
    pub async fn run_unread<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        let watch = (self.0.watching.lock())
            .unwrap_or_else(|e| e.into_inner())
            .upgrade();
        let Some(watch) = watch else {
            return self.run_on(self.0.beat.clone(), f).await;
        };
        let (result, unread) = self
            .run(move |s| {
                let before = s.data_version().ok().flatten();
                let stood = watch.begin();
                let result = f(s);
                let to = watch.version();
                let alone = before.is_some() && s.data_version().ok().flatten() == before;
                let unread = watch.end(stood.zip(to).filter(|_| alone));
                Ok((result, unread))
            })
            .await?;
        if !unread {
            self.0.moved.send_modify(|n| *n = n.wrapping_add(1));
        }
        result
    }
}

impl Db {
    /// A wait on the store's writes, when the store is a SQLite file: every commit, by any
    /// connection of any process, writes to its write-ahead log (the store is in WAL mode, and
    /// the log stays while this node holds a connection). `None` for a store elsewhere, or when
    /// the files can't be watched. In a runtime.
    pub fn writes(&self) -> Option<salsa_ipc::writes::Writes> {
        let Location::File(path) = &self.0.location else {
            return None;
        };
        let [file, wal, _] = salsa_config::store::store_files(path);
        salsa_ipc::writes::Writes::of(&[file, wal]).ok()
    }
}

/// How many of its periods a reader of a write-driven store lets pass without a read.
const LOOKS_FLOOR: u32 = 10;

/// When to read something of the store that only a commit changes ([`Db::looks`]).
pub struct Looks {
    db: Db,
    period: std::time::Duration,
    moved: tokio::sync::watch::Receiver<u64>,
    first: bool,
}

impl Looks {
    /// The next time to read: at once the first time. After that, where the kill lane sees the
    /// store's commits as they land ([`Db::moved`]: a SQLite file), when another connection has
    /// committed since the last look, by this process or any other, and every
    /// [`LOOKS_FLOOR`] periods all the same; anywhere else, every period, as a ticker would.
    /// Cancel-safe.
    pub async fn next(&mut self) {
        use std::sync::atomic::Ordering;
        if std::mem::take(&mut self.first) {
            self.moved.borrow_and_update();
            return;
        }
        if self.db.0.write_driven.load(Ordering::Relaxed) {
            tokio::select! {
                _ = self.moved.changed() => {}
                () = tokio::time::sleep(self.period * LOOKS_FLOOR) => {}
            }
        } else {
            tokio::time::sleep(self.period).await;
            self.moved.borrow_and_update();
        }
    }
}

impl Db {
    /// The looks of a reader that read the store every `period` for what another connection, a
    /// CLI's or another node's, may have committed ([`Looks::next`]).
    pub fn looks(&self, period: std::time::Duration) -> Looks {
        Looks {
            db: self.clone(),
            period,
            moved: self.0.moved.subscribe(),
            first: true,
        }
    }

    /// The kill lane's word after each of its looks: whether it can tell a commit from none
    /// (`driven`: the change counter answered), and whether one landed since its last look.
    /// Losing the counter wakes every reader, which then looks every period again.
    pub fn looked(&self, driven: bool, moved: bool) {
        use std::sync::atomic::Ordering;
        let was = self.0.write_driven.swap(driven, Ordering::Relaxed);
        if moved || (was && !driven) {
            self.0.moved.send_modify(|n| *n = n.wrapping_add(1));
        }
    }
}

impl Inner {
    /// A new connection, this node's, in the pool's commit group.
    fn connect(&self) -> Result<Store> {
        let mut store = Store::open_at(&self.location)?.on_node(self.node.clone());
        if let Some(group) = &self.group {
            store.join(group)?;
        }
        Ok(store)
    }

    /// Runs `f` with an idle connection or a new one, and keeps it idle after, up to `keep`,
    /// unless it is lost. What `f` committed is on disk when this returns
    /// ([`Store::settle`]). The caller holds a permit first on Postgres.
    fn with_connection<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut store = loop {
            let taken = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
            match taken {
                // One the server closed while it sat idle is dropped before anything is sent.
                Some(store) if store.is_lost() => continue,
                Some(store) => break store,
                None => break self.connect()?,
            }
        };
        let result = f(&mut store);
        // After a failure too: what `f` committed before it failed is as durable as the rest.
        let result = match store.settle() {
            Ok(()) => result,
            Err(e) => result.and(Err(e)),
        };
        if store.is_lost() {
            return result;
        }
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < self.keep {
            idle.push(store);
        }
        result
    }
}

/// Waits on this thread for one of `permits`: for [`Db::block`], whose caller is sync code. The
/// semaphore's future needs no runtime, so the thread parks until a permit is given back.
fn wait_permit(permits: Arc<Semaphore>) -> Result<OwnedSemaphorePermit> {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = std::task::Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut acquire = std::pin::pin!(permits.acquire_owned());
    loop {
        if let std::task::Poll::Ready(permit) = acquire.as_mut().poll(&mut cx) {
            return permit.context("the store's pool closed");
        }
        std::thread::park();
    }
}

/// The associated data a held body is sealed with: its kind and id, so that it opens as no other.
fn held_aad(kind: &str, id: &[u8; 32]) -> Vec<u8> {
    [b"salsa held v1\0".as_slice(), kind.as_bytes(), b"\0", id].concat()
}

/// What a sign-in, a launch or a token leaves for its next request, in the store, where every
/// node finds it (`salsa_control::shared`). A held body is sealed with the edge's
/// key, the same on every node; one that doesn't open is as none.
impl Shared for Db {
    fn publish_key(&self, purpose: &str, key: &[u8; 32], owner: &str, ends_at: i64) -> Result<()> {
        self.block(|s| s.signing_key_publish(purpose, key, owner, ends_at))
    }
    fn keys(&self, purpose: &str, now: i64) -> Result<Vec<([u8; 32], String)>> {
        self.block(|s| s.signing_keys(purpose, now))
    }
    fn first_use(&self, kind: &str, id: &[u8], ends_at: i64) -> Result<bool> {
        self.block(|s| s.spent_first_use(kind, id, ends_at))
    }
    fn spent(&self, kind: &str) -> Result<usize> {
        self.block(|s| s.spent_count(kind))
    }
    fn hold(
        &self,
        kind: &str,
        id: &[u8; 32],
        body: &[u8],
        now: i64,
        ends_at: i64,
        max: usize,
    ) -> Result<bool> {
        let sealed = self.seal(kind, id, body);
        self.block(|s| s.held_put(kind, id, &sealed, now, ends_at, max))
    }
    fn peek(&self, kind: &str, id: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>> {
        let found = self.block(|s| s.held_get(kind, id))?;
        Ok(found.and_then(|(sealed, ends_at)| Some((self.open_held(kind, id, &sealed)?, ends_at))))
    }
    fn swap(&self, kind: &str, id: &[u8; 32], old: &[u8], new: Option<&[u8]>) -> Result<bool> {
        let new = new.map(|new| self.seal(kind, id, new));
        self.block(|s| {
            // Compared opened, swapped as the store has it: of two swaps at once, one does.
            let Some((sealed, _)) = s.held_get(kind, id)? else {
                return Ok(false);
            };
            if self.open_held(kind, id, &sealed).as_deref() != Some(old) {
                return Ok(false);
            }
            s.held_swap(kind, id, &sealed, new.as_deref())
        })
    }
    fn remove(&self, kind: &str, id: &[u8; 32]) -> Result<()> {
        self.block(|s| s.held_remove(kind, id))
    }
    fn count(&self, kind: &str, now: i64) -> Result<usize> {
        self.block(|s| s.held_count(kind, now))
    }
    fn tidy(&self, now: i64) -> Result<()> {
        self.block(|s| s.shared_tidy(now))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A reader's looks ([`Db::looks`]): where the kill lane sees commits, at a commit and every
    /// ten periods; anywhere else, every period.
    #[tokio::test(start_paused = true)]
    async fn a_reader_looks_at_a_commit_where_commits_are_seen_and_every_period_elsewhere() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_in(dir.path().to_path_buf()).unwrap();
        let second = Duration::from_secs(1);
        let mut looks = db.looks(second);
        let began = tokio::time::Instant::now();
        // The first at once; then, with no word from the kill lane, every period.
        looks.next().await;
        assert_eq!(began.elapsed(), Duration::ZERO);
        looks.next().await;
        looks.next().await;
        assert_eq!(began.elapsed(), second * 2);
        // The lane can tell a commit from none: no look until one, but for the floor.
        db.looked(true, false);
        let waited = tokio::time::Instant::now();
        looks.next().await;
        assert_eq!(waited.elapsed(), second * LOOKS_FLOOR);
        // A commit the lane saw ends the wait at once, whenever it landed.
        db.looked(true, true);
        let waited = tokio::time::Instant::now();
        looks.next().await;
        assert_eq!(waited.elapsed(), Duration::ZERO);
        let waiting = tokio::spawn(async move {
            looks.next().await;
            looks
        });
        tokio::time::sleep(second * 3).await;
        assert!(!waiting.is_finished());
        db.looked(true, true);
        let mut looks = waiting.await.unwrap();
        // The lane loses the counter: the reader is woken, and looks every period again.
        let again = tokio::spawn(async move {
            let waited = tokio::time::Instant::now();
            looks.next().await;
            let woken = waited.elapsed();
            let waited = tokio::time::Instant::now();
            looks.next().await;
            (woken, waited.elapsed())
        });
        tokio::time::sleep(second * 2).await;
        db.looked(false, false);
        let (woken, period) = again.await.unwrap();
        assert_eq!(woken, second * 2);
        assert_eq!(period, second);
    }

    /// [`Db::run_unread`]: the kill lane's look sees every commit but the one it made, whenever
    /// another lands: before it, while it runs, or after.
    #[tokio::test]
    async fn a_write_no_reader_reads_moves_no_look_and_hides_no_other_commit() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_in(dir.path().to_path_buf()).unwrap();
        let write = |s: &mut Store| {
            s.execute_batch("CREATE TABLE IF NOT EXISTS t (n); INSERT INTO t VALUES (1)")
        };
        // With no lane watching, it is a plain call.
        db.run_unread(write).await.unwrap();
        let watch = db.watch().await.unwrap();
        // The lane's first look: nothing was seen before it.
        assert!(watch.look().1);
        assert!(!watch.look().1);
        // A commit of anyone's is seen, once.
        db.run(write).await.unwrap();
        assert!(watch.look().1);
        assert!(!watch.look().1);
        // The unread write's isn't, though the counter moved.
        let before = watch.version();
        db.run_unread(write).await.unwrap();
        assert_ne!(watch.version(), before);
        assert!(!watch.look().1);
        // A commit the lane hasn't looked at yet stays to be seen through an unread write.
        db.run(write).await.unwrap();
        db.run_unread(write).await.unwrap();
        assert!(watch.look().1);
        assert!(!watch.look().1);
        // And so does one that lands while the unread write runs, on another connection: before
        // its own commit, or after it.
        let path = dir.path().join(salsa_control::store::DB_FILE);
        for after in [false, true] {
            let location = Location::File(path.clone());
            db.run_unread(move |s| {
                let other = || Store::open_at(&location)?.execute_batch("INSERT INTO t VALUES (2)");
                if !after {
                    other()?;
                }
                s.execute_batch("INSERT INTO t VALUES (1)")?;
                if after {
                    other()?;
                }
                Ok(())
            })
            .await
            .unwrap();
            assert!(
                watch.look().1,
                "a commit during the write, after its own: {after}"
            );
            assert!(!watch.look().1);
        }
        // One after the write, before the lane looks.
        db.run_unread(write).await.unwrap();
        db.run(write).await.unwrap();
        assert!(watch.look().1);
        // The lane woken by the write's own commit looks before the write has ended: it judges
        // nothing then, and finds nothing to see after.
        let looking = watch.clone();
        let during = db
            .run_unread(move |s| {
                s.execute_batch("INSERT INTO t VALUES (1)")?;
                Ok(looking.look().1)
            })
            .await
            .unwrap();
        assert!(!during);
        assert!(!watch.look().1);
        // The readers aren't woken by a write taken out; one that couldn't be wakes them itself.
        let readers = db.0.moved.subscribe();
        db.run_unread(write).await.unwrap();
        assert!(!readers.has_changed().unwrap());
        db.run(write).await.unwrap();
        db.run_unread(write).await.unwrap();
        assert!(readers.has_changed().unwrap());
        assert!(watch.look().1);
        // The lane gone, it is a plain call again.
        drop(watch);
        db.run_unread(write).await.unwrap();
    }

    /// Runs the test `name` of this binary again under `tools/pg-scratch run`, which gives it a
    /// Postgres (`SALSA_TEST_POSTGRES_PLAIN`), and checks that it passed.
    pub fn on_postgres(name: &str) {
        let helper = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/pg-scratch");
        let output = std::process::Command::new(helper)
            .args(["run", "--"])
            .arg(std::env::current_exe().unwrap())
            .args([name, "--exact"])
            .output()
            .unwrap_or_else(|e| panic!("{helper}: {e}"));
        let out = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && out.contains("test result: ok. 1 passed"),
            "{name} on Postgres ({}):\n{out}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A node whose Postgres ended every connection (a restart) carries on
    /// by itself: no call fails for the connections it kept, which are dropped, not reused. A
    /// call while the store refuses is `store_away`'s (`is_away`), and the next after works.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_node_carries_on_when_postgres_ends_its_connections() {
        let Ok(url) = std::env::var("SALSA_TEST_POSTGRES_PLAIN") else {
            on_postgres("db::tests::a_node_carries_on_when_postgres_ends_its_connections");
            return;
        };
        let location = Location::postgres(&url, None, None).unwrap();
        let db = Db::open(location, "n".into(), 3).unwrap();
        // Three connections opened and kept idle.
        let gate = Arc::new(std::sync::Barrier::new(3));
        let calls: Vec<_> = (0..3)
            .map(|_| {
                let (db, gate) = (db.clone(), gate.clone());
                tokio::spawn(async move {
                    db.run(move |s| {
                        gate.wait();
                        s.nodes()
                    })
                    .await
                })
            })
            .collect();
        for call in calls {
            call.await.unwrap().unwrap();
        }
        assert_eq!(db.0.idle.lock().unwrap().len(), 3);
        // Postgres ends them, as a restart does.
        let killer =
            salsa_control::store::Store::open_at(&Location::postgres(&url, None, None).unwrap())
                .unwrap();
        killer
            .execute_batch(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                 WHERE application_name = 'salsa' AND pid <> pg_backend_pid() \
                 AND datname = current_database()",
            )
            .unwrap();
        // Each kept connection is closed now (its backend's FATAL, then the end).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !db.0.idle.lock().unwrap().iter().all(Store::is_lost) {
            assert!(
                std::time::Instant::now() < deadline,
                "the kept connections weren't ended"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        for i in 0..6 {
            db.run(|s| s.nodes())
                .await
                .unwrap_or_else(|e| panic!("call {i} after the restart: {e:#}"));
        }
        // A store that refuses: a URL whose socket isn't there. The call fails as away.
        let gone = Location::postgres(
            "postgres://salsa@%2Fnonexistent-salsa-dir/salsa",
            None,
            None,
        )
        .unwrap();
        let away = Db(Arc::new(Inner {
            location: gone,
            node: "n".into(),
            idle: Mutex::new(Vec::new()),
            group: None,
            keep: 1,
            permits: Some(Arc::new(Semaphore::new(1))),
            beat: Some(Arc::new(Semaphore::new(1))),
            sealer: Arc::default(),
            calls: Default::default(),
            moved: tokio::sync::watch::channel(0).0,
            write_driven: Default::default(),
            watching: Mutex::default(),
        }));
        let e = away.run(|s| s.nodes()).await.unwrap_err();
        assert!(salsa_control::store::is_away(&e), "{e:#}");
    }

    /// On Postgres no more than `connections` calls hold a connection at once, however many
    /// wait and by either path (`run`, `block`), and even when callers that hold one are dropped mid-call (a request ended); and they
    /// all finish.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_node_holds_at_most_its_connections_to_postgres() {
        use std::sync::atomic::Ordering::SeqCst;
        let Ok(url) = std::env::var("SALSA_TEST_POSTGRES_PLAIN") else {
            on_postgres("db::tests::a_node_holds_at_most_its_connections_to_postgres");
            return;
        };
        let location = Location::postgres(&url, None, None).unwrap();
        let db = Db::open(location, "n".into(), 3).unwrap();
        let now = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let most = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let call = |ms: u64| {
            let (db, now, most) = (db.clone(), now.clone(), most.clone());
            tokio::spawn(async move {
                db.run(move |s| {
                    let n = now.fetch_add(1, SeqCst) + 1;
                    most.fetch_max(n, SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    let nodes = s.nodes()?.len();
                    now.fetch_sub(1, SeqCst);
                    Ok(nodes)
                })
                .await
            })
        };
        // Three callers that hold every connection, dropped while their calls still run.
        let dropped: Vec<_> = (0..3).map(|_| call(400)).collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while now.load(SeqCst) < 3 {
            assert!(
                std::time::Instant::now() < deadline,
                "the first three never ran"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        for d in &dropped {
            d.abort();
        }
        // The sync path (`block`, the control library's `Shared`) waits for a permit too.
        let blocking = |ms: u64| {
            let (db, now, most) = (db.clone(), now.clone(), most.clone());
            tokio::spawn(async move {
                db.block(move |s| {
                    let n = now.fetch_add(1, SeqCst) + 1;
                    most.fetch_max(n, SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    let nodes = s.nodes()?.len();
                    now.fetch_sub(1, SeqCst);
                    Ok(nodes)
                })
            })
        };
        let calls = (0..12).map(|i| if i % 2 == 0 { call(50) } else { blocking(50) });
        for call in calls.collect::<Vec<_>>() {
            call.await.unwrap().unwrap();
        }
        let most = most.load(SeqCst);
        assert!((2..=3).contains(&most), "{most} at once");
        assert!(db.0.idle.lock().unwrap().len() <= 3);
    }

    /// On Postgres the node's beat goes on while every one of the node's connections is taken by
    /// a call that waits for the store's writer lock.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_beat_goes_on_while_every_connection_waits_for_the_writer_lock() {
        let Ok(url) = std::env::var("SALSA_TEST_POSTGRES_PLAIN") else {
            on_postgres(
                "db::tests::a_beat_goes_on_while_every_connection_waits_for_the_writer_lock",
            );
            return;
        };
        let location = || Location::postgres(&url, None, None).unwrap();
        let db = Db::open(location(), "n".into(), 2).unwrap();
        let clock = salsa_control::store::now_ms() as i64;
        let start = salsa_control::nodes::Starting {
            name: "n".into(),
            id: "id-n".into(),
            machine: "m".into(),
            address: "127.0.0.1:8001".into(),
            version: "0.1.0".into(),
            key: salsa_control::nodes::PublicKey {
                kid: "nk-n".into(),
                public_key: b"n".to_vec(),
            },
        };
        db.run(move |s| s.node_start(&start, clock)).await.unwrap();
        // Another writer holds the lock, and two calls of this node wait for it.
        let holder = Store::open_at(&location()).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let waiting: Vec<_> = (0..2)
            .map(|_| {
                let db = db.clone();
                tokio::spawn(async move { db.run(|s| s.node_stopped("other", "id")).await })
            })
            .collect();
        let permits = db.0.permits.clone().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while permits.available_permits() > 0 {
            assert!(std::time::Instant::now() < deadline, "the calls never ran");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let beat = db
            .run_unread(move |s| s.node_beat("n", "id-n", clock, Default::default()))
            .await
            .unwrap();
        assert!(beat.written());
        assert!(
            waiting.iter().all(|w| !w.is_finished()),
            "the calls waited all the while"
        );
        holder.execute_batch("COMMIT").unwrap();
        for w in waiting {
            assert!(!w.await.unwrap().unwrap(), "no such node");
        }
    }
}
