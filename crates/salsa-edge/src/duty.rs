//! The instance's periodic jobs, done once for the instance whatever the number of nodes:
//! every node looks every so often whether a job is due, and the first to find
//! it due takes it in the store ([`salsa_control::store::Store::duty_due`]) and does it. A node
//! that dies takes nothing with it: the next look of another finds the job due.

use std::future::Future;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::db::Db;

/// Whether the duty `name`, done every `every`, is due, and so this node's to do now: taken in
/// the store. A store that fails says no, logged.
pub(crate) async fn due(db: &Db, name: &'static str, every: Duration) -> bool {
    let every_ms = i64::try_from(every.as_millis()).unwrap_or(i64::MAX);
    match db.run(move |s| s.duty_due(name, every_ms)).await {
        Ok(due) => due,
        Err(e) => {
            tracing::warn!(duty = name, error = %format!("{e:#}"), "looking whether a duty is due failed");
            false
        }
    }
}

/// Until `stop`, looks every `look` whether the duty `name` is due (the first look at once), and
/// does `job` when it is: once every `every` for the whole instance, at most `every + look` apart
/// while any node runs.
pub(crate) async fn every<F, Fut>(
    db: Db,
    name: &'static str,
    every: Duration,
    look: Duration,
    stop: CancellationToken,
    mut job: F,
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tick = tokio::time::interval(look);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = tick.tick() => {}
        }
        if due(&db, name, every).await {
            job().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Three nodes on one store, each looking every 10 ms for a duty due every 200 ms: it is done
    /// once in each period for the instance, not once on each node; with two of them stopped, the
    /// third goes on doing it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_duty_is_done_once_a_period_whatever_the_nodes() {
        let dir = tempfile::tempdir().unwrap();
        let store = salsa_control::store::Location::File(dir.path().join("salsa.db"));
        let every_ms = 200u64;
        let done = Arc::new(AtomicUsize::new(0));
        let by: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let stops: Vec<CancellationToken> = (0..3).map(|_| CancellationToken::new()).collect();
        let started = std::time::Instant::now();
        let mut tasks = Vec::new();
        for (n, stop) in stops.iter().enumerate() {
            let db = Db::open(store.clone(), format!("n{n}"), 2).unwrap();
            let (done, by, node) = (done.clone(), by.clone(), format!("n{n}"));
            tasks.push(tokio::spawn(every(
                db,
                "test.duty",
                Duration::from_millis(every_ms),
                Duration::from_millis(10),
                stop.clone(),
                move || {
                    let (done, by, node) = (done.clone(), by.clone(), node.clone());
                    async move {
                        done.fetch_add(1, Ordering::SeqCst);
                        by.lock().unwrap().push(node);
                    }
                },
            )));
        }
        // Waits for what it needs, with a deadline, never a fixed time: a stopped VM only delays.
        let until = async |what: &str, ready: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while !ready() {
                assert!(std::time::Instant::now() < deadline, "never: {what}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        until("done 4 times", &|| done.load(Ordering::SeqCst) >= 4).await;
        // Two nodes stop: the third does it from then on.
        stops[0].cancel();
        stops[1].cancel();
        let last = tasks.pop().unwrap();
        for t in tasks {
            t.await.unwrap();
        }
        let at_stop = done.load(Ordering::SeqCst);
        until("the node left does it twice more", &|| {
            done.load(Ordering::SeqCst) >= at_stop + 2
        })
        .await;
        stops[2].cancel();
        last.await.unwrap();
        let elapsed = started.elapsed().as_millis() as u64;
        let n = done.load(Ordering::SeqCst) as u64;
        // Never more than once a period (the store's clock against itself), and three nodes
        // didn't do it three times over.
        assert!(n <= elapsed / every_ms + 1, "{n} times in {elapsed} ms");
        let after: Vec<String> = by.lock().unwrap()[at_stop..].to_vec();
        assert!(
            after.iter().all(|node| node == "n2"),
            "only the node left does it: {after:?}"
        );
    }
}
