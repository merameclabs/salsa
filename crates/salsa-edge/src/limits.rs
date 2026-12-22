//! Agents' limits: `[limits]`' budgets, the same for every agent,
//! counted per agent id in the edge's memory, so a restart refills them.
//!
//! - **Calls:** a bucket of `calls_per_minute` calls per agent, refilled continuously on a
//!   monotonic clock. A call takes one; with less than one left it is refused, and takes nothing.
//!   A full bucket needs no entry: idle agents hold none ([`Limits::tidy`]).
//! - **Sessions:** the agent's open sessions in every run, plus its opens in progress.
//! - **Jobs:** the running and queued jobs of the agent's open sessions, as their adapters report
//!   them (`Running`), plus its `shell_run`s whose answer hasn't come yet.
//! - **Places:** an open or a run over its budget is refused before the policy decision; one
//!   within it holds a [`Place`] until it ends, so concurrent calls never exceed the budget.
//! - **A refusal** is `rate_limited`, with `retry_after` and the `limit`.
//! - **Several nodes**: while another node is up (each beat says,
//!   [`Limits::set_others_up`]), an agent's sessions and calls are counted in the store as well
//!   ([`salsa_control::agent_limits`]), so its limits hold for the instance as a whole: its
//!   sessions exactly (an open claims its place there, counted with the other nodes'), and its
//!   calls out of one bucket, taken in the store's order. A store that fails leaves the node's own
//!   count: it refuses no call the store couldn't count.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::agent::Agents;
use crate::api::{ApiError, Limited};
use crate::config;

/// The `retry_after` of the sessions and jobs budgets, in seconds.
pub(crate) const BUDGET_RETRY_AFTER_S: u64 = 5;
/// How often `agent rate limited` is logged at most, per agent and limit.
const LOG_EVERY: Duration = Duration::from_secs(60);

/// A monotonic clock: the system's, or a test's.
pub(crate) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// An agent's calls bucket.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    left: f64,
    at: Instant,
}

/// Which budget a place is in: its index in [`Held`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Budget {
    Sessions = 0,
    Jobs = 1,
}

/// The places an agent's calls in progress hold: its opens, then its runs.
type Held = [u32; 2];

/// The edge's limits.
pub(crate) struct Limits {
    config: config::Limits,
    clock: Clock,
    buckets: Mutex<HashMap<String, Bucket>>,
    held: Mutex<HashMap<String, Held>>,
    /// When `agent rate limited` was last logged, by agent and limit.
    logged: Mutex<HashMap<(String, &'static str), Instant>>,
    /// The store, where the limits are counted while another node is up.
    db: Option<crate::db::Db>,
    /// How many other nodes were up at the last beat.
    others_up: AtomicUsize,
}

impl std::fmt::Debug for Limits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Limits")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// A place an open or a run holds in its agent's budget until it ends.
#[derive(Debug)]
pub(crate) struct Place {
    limits: Arc<Limits>,
    agent: String,
    budget: Budget,
    /// Its claim in the store, while other nodes are up: it goes with the
    /// place.
    claim: Option<String>,
}

impl Drop for Place {
    fn drop(&mut self) {
        if let (Some(claim), Some(db)) = (self.claim.take(), self.limits.db.clone())
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                if let Err(e) = db.run(move |s| s.unclaim_agent_session(&claim)).await {
                    tracing::warn!("an agent's open's claim in the store: {e:#}");
                }
            });
        }
        let mut held = self.limits.held();
        if let Some(h) = held.get_mut(&self.agent) {
            let n = &mut h[self.budget as usize];
            *n = n.saturating_sub(1);
            if *h == [0, 0] {
                held.remove(&self.agent);
            }
        }
    }
}

impl Limits {
    pub(crate) fn new(config: config::Limits) -> Self {
        Self::with_clock(config, Arc::new(Instant::now))
    }

    pub(crate) fn with_clock(config: config::Limits, clock: Clock) -> Self {
        Self {
            config,
            clock,
            buckets: Mutex::default(),
            held: Mutex::default(),
            logged: Mutex::default(),
            db: None,
            others_up: AtomicUsize::new(0),
        }
    }

    /// These limits, counted in `db` too while another node is up.
    pub(crate) fn on(mut self, db: crate::db::Db) -> Self {
        self.db = Some(db);
        self
    }

    /// How many other nodes are up, as the node's beat read it.
    pub(crate) fn set_others_up(&self, up: usize) {
        self.others_up.store(up, Ordering::Relaxed);
    }

    /// The nodes up, this one among them, as the node's last beat read it.
    pub(crate) fn nodes_up(&self) -> usize {
        1 + self.others_up.load(Ordering::Relaxed)
    }

    /// The store, while another node is up: where an agent's limits are counted for the instance.
    fn cluster(&self) -> Option<&crate::db::Db> {
        self.db
            .as_ref()
            .filter(|_| self.others_up.load(Ordering::Relaxed) > 0)
    }

    /// One call of `agent` ([`Limits::call`]), out of the instance's one bucket while another node
    /// is up: every node's calls are taken from it, in the store's order.
    pub(crate) async fn call_anywhere(&self, agent: &str) -> Result<(), ApiError> {
        let Some(db) = self.cluster() else {
            return self.call(agent);
        };
        let (who, per_minute) = (agent.to_owned(), self.config.calls_per_minute);
        match db.run(move |s| s.take_call(&who, per_minute)).await {
            Ok(salsa_control::agent_limits::Taken::Yes) => Ok(()),
            Ok(salsa_control::agent_limits::Taken::No { left }) => {
                Err(self.calls_refused(agent, left))
            }
            Err(e) => {
                tracing::warn!(agent, "an agent's call in the store's bucket: {e:#}");
                self.call(agent)
            }
        }
    }

    /// A place for a new session of `agent` ([`Limits::open`]), claimed in the store too while
    /// another node is up: refused when its sessions and opens on every node
    /// up come to its `[limits] sessions`.
    pub(crate) async fn open_anywhere(
        self: &Arc<Self>,
        agents: &Agents,
        agent: &str,
    ) -> Result<Place, ApiError> {
        let mut place = self.open(agents, agent)?;
        let Some(db) = self.cluster() else {
            return Ok(place);
        };
        // Its sessions and opens here, this one among them.
        let here = self.sessions(agents, agent);
        let claim = crate::random_id::<12>("cl-");
        let (id, who, most) = (claim.clone(), agent.to_owned(), self.config.sessions);
        match db
            .run(move |s| s.claim_agent_session(&id, &who, here, most))
            .await
        {
            Ok(true) => {
                place.claim = Some(claim);
                Ok(place)
            }
            Ok(false) => {
                drop(place);
                Err(self.sessions_refused(agent))
            }
            Err(e) => {
                tracing::warn!(agent, "an agent's open's claim in the store: {e:#}");
                Ok(place)
            }
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, Held>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn buckets(&self) -> std::sync::MutexGuard<'_, HashMap<String, Bucket>> {
        self.buckets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `bucket` refilled to `now`.
    fn refilled(&self, bucket: Bucket, now: Instant) -> Bucket {
        let cap = f64::from(self.config.calls_per_minute);
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        Bucket {
            left: (bucket.left + elapsed * cap / 60.0).min(cap),
            at: now,
        }
    }

    /// One call of `agent`: it takes one from its bucket, or is refused with
    /// `rate_limited` and takes nothing.
    pub(crate) fn call(&self, agent: &str) -> Result<(), ApiError> {
        let now = (self.clock)();
        let cap = f64::from(self.config.calls_per_minute);
        let left = {
            let mut buckets = self.buckets();
            let bucket = buckets
                .get(agent)
                .map_or(Bucket { left: cap, at: now }, |b| self.refilled(*b, now));
            let taken = bucket.left >= 1.0;
            let after = Bucket {
                left: if taken {
                    bucket.left - 1.0
                } else {
                    bucket.left
                },
                ..bucket
            };
            match buckets.get_mut(agent) {
                Some(b) => *b = after,
                None => {
                    buckets.insert(agent.to_owned(), after);
                }
            }
            if taken {
                return Ok(());
            }
            bucket.left
        };
        Err(self.calls_refused(agent, left))
    }

    /// `rate_limited` for a call of `agent` with `left` of a call in its bucket.
    fn calls_refused(&self, agent: &str, left: f64) -> ApiError {
        let cap = f64::from(self.config.calls_per_minute);
        let s = (((1.0 - left) * 60.0 / cap).ceil() as u64).max(1);
        self.refused(
            agent,
            "calls_per_minute",
            s,
            format!(
                "agent {agent} is over its limit of {} calls a minute ([limits] calls_per_minute); \
                 retry after {s} s",
                self.config.calls_per_minute
            ),
        )
    }

    /// Forgets the buckets that have refilled: a full bucket needs no entry.
    pub(crate) fn tidy(&self) {
        let now = (self.clock)();
        let cap = f64::from(self.config.calls_per_minute);
        self.buckets()
            .retain(|_, b| self.refilled(*b, now).left < cap);
    }

    /// `agent`'s sessions now: its open sessions, and its opens in progress.
    pub(crate) fn sessions(&self, agents: &Agents, agent: &str) -> u32 {
        self.in_use(&self.held(), agents, agent, Budget::Sessions)
    }

    /// `agent`'s jobs now: its open sessions' running and queued jobs, and its runs
    /// in progress.
    pub(crate) fn jobs(&self, agents: &Agents, agent: &str) -> u32 {
        self.in_use(&self.held(), agents, agent, Budget::Jobs)
    }

    /// What `agent` has in `budget` now, with the places in `held`.
    fn in_use(
        &self,
        held: &HashMap<String, Held>,
        agents: &Agents,
        agent: &str,
        budget: Budget,
    ) -> u32 {
        let places = held.get(agent).map_or(0, |h| h[budget as usize]);
        places
            + match budget {
                Budget::Sessions => agents.count(agent) as u32,
                Budget::Jobs => agents.running(agent),
            }
    }

    /// A place for a new session of `agent`, held until its open ends; or `rate_limited` when it
    /// has `[limits] sessions`.
    pub(crate) fn open(self: &Arc<Self>, agents: &Agents, agent: &str) -> Result<Place, ApiError> {
        self.place(agents, agent, Budget::Sessions)
    }

    /// A place for a job of `agent`, held until the adapter's count holds the job, or its run is
    /// answered or ends ([`crate::agent::Agent::run`]); or `rate_limited` when it has `[limits]
    /// jobs`.
    pub(crate) fn run(self: &Arc<Self>, agents: &Agents, agent: &str) -> Result<Place, ApiError> {
        self.place(agents, agent, Budget::Jobs)
    }

    fn place(
        self: &Arc<Self>,
        agents: &Agents,
        agent: &str,
        budget: Budget,
    ) -> Result<Place, ApiError> {
        let limit = match budget {
            Budget::Sessions => self.config.sessions,
            Budget::Jobs => self.config.jobs,
        };
        {
            let mut held = self.held();
            if self.in_use(&held, agents, agent, budget) < limit {
                held.entry(agent.to_owned()).or_default()[budget as usize] += 1;
                return Ok(Place {
                    limits: self.clone(),
                    agent: agent.to_owned(),
                    budget,
                    claim: None,
                });
            }
        }
        let s = BUDGET_RETRY_AFTER_S;
        Err(match budget {
            Budget::Sessions => self.sessions_refused(agent),
            Budget::Jobs => self.refused(
                agent,
                "jobs",
                s,
                format!(
                    "agent {agent} has {limit} running or queued jobs, its limit ([limits] \
                     jobs): wait for one to end, or retry after {s} s"
                ),
            ),
        })
    }

    /// `rate_limited` for one more session of `agent`.
    fn sessions_refused(&self, agent: &str) -> ApiError {
        let (s, limit) = (BUDGET_RETRY_AFTER_S, self.config.sessions);
        self.refused(
            agent,
            "sessions",
            s,
            format!(
                "agent {agent} has {limit} open sessions, its limit ([limits] sessions): close one \
                 with session_close, or retry after {s} s"
            ),
        )
    }

    /// `rate_limited` for `limit`, logged at most once a minute per agent and limit.
    fn refused(
        &self,
        agent: &str,
        limit: &'static str,
        retry_after: u64,
        message: String,
    ) -> ApiError {
        let now = (self.clock)();
        let mut logged = self.logged.lock().unwrap_or_else(|e| e.into_inner());
        logged.retain(|_, at| now.saturating_duration_since(*at) < LOG_EVERY);
        if let std::collections::hash_map::Entry::Vacant(e) =
            logged.entry((agent.to_owned(), limit))
        {
            e.insert(now);
            tracing::warn!(agent, limit, retry_after, "agent rate limited");
        }
        ApiError::limited(message, Limited { retry_after, limit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clock tests move by hand.
    fn fake_clock() -> (Clock, Arc<Mutex<Instant>>) {
        let now = Arc::new(Mutex::new(Instant::now()));
        let read = now.clone();
        (Arc::new(move || *read.lock().unwrap()), now)
    }

    fn advance(now: &Mutex<Instant>, ms: u64) {
        *now.lock().unwrap() += Duration::from_millis(ms);
    }

    fn limits(calls_per_minute: u32, clock: Clock) -> Limits {
        Limits::with_clock(
            config::Limits {
                calls_per_minute,
                ..config::Limits::default()
            },
            clock,
        )
    }

    fn retry_after(e: &ApiError) -> u64 {
        assert_eq!(e.code, crate::api::Code::RateLimited);
        let limited = e.limited.expect("a limit's refusal");
        assert_eq!(limited.limit, "calls_per_minute");
        assert!(
            e.message
                .ends_with(&format!("; retry after {} s", limited.retry_after)),
            "{}",
            e.message
        );
        limited.retry_after
    }

    #[test]
    fn calls_are_rate_limited_per_agent() {
        let (clock, now) = fake_clock();
        let l = limits(6, clock);

        // The burst: the full bucket's 6 calls, then a refusal.
        for _ in 0..6 {
            l.call("dev").unwrap();
        }
        let e = l.call("dev").unwrap_err();
        assert_eq!(
            e.message,
            "agent dev is over its limit of 6 calls a minute ([limits] calls_per_minute); retry \
             after 10 s"
        );
        assert_eq!(retry_after(&e), 10, "ceil((1 - 0) × 60 / 6)");
        // A refused call takes nothing: refused again and again, the wait doesn't grow.
        for _ in 0..5 {
            assert_eq!(retry_after(&l.call("dev").unwrap_err()), 10);
        }
        // The refill is continuous: 4 s give 0.4 of a call, so S is 6 s.
        advance(&now, 4000);
        assert_eq!(retry_after(&l.call("dev").unwrap_err()), 6);
        // 5.9 s more: 0.99 of a call, and S is at least 1.
        advance(&now, 5900);
        assert_eq!(retry_after(&l.call("dev").unwrap_err()), 1);
        // 0.1 s more: a whole call, taken.
        advance(&now, 100);
        l.call("dev").unwrap();
        assert_eq!(retry_after(&l.call("dev").unwrap_err()), 10);

        // One bucket per agent: another's is full.
        for _ in 0..6 {
            l.call("sp-000000000000000000000001").unwrap();
        }
        assert!(l.call("sp-000000000000000000000001").is_err());

        // A minute refills a bucket, never past its size; a full one has no entry.
        advance(&now, 60_000);
        for _ in 0..6 {
            l.call("dev").unwrap();
        }
        assert!(l.call("dev").is_err());
        advance(&now, 120_000);
        l.tidy();
        assert!(l.buckets().is_empty(), "full buckets are forgotten");
        for _ in 0..6 {
            l.call("dev").unwrap();
        }
        assert!(l.call("dev").is_err());
        advance(&now, 30_000);
        l.tidy();
        assert_eq!(l.buckets().len(), 1, "a bucket refilling is kept");

        // A large budget: S rounds up to whole seconds.
        let (clock, _now) = fake_clock();
        let l = limits(100_000, clock);
        for _ in 0..100_000 {
            l.call("dev").unwrap();
        }
        assert_eq!(retry_after(&l.call("dev").unwrap_err()), 1);
    }
}
