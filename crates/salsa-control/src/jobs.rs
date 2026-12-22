//! Jobs' owners (store version 8): when a job starts or is queued, the edge
//! records its id with the session's target, owner and run, and every later call that names the
//! job is checked against that row. The rows outlive sessions and restarts, and are purged
//! [`JOB_RECORD_TTL_S`] after they were made.
//!
//! With a job's record are the ranges of its output withheld from the agent: what a tty job wrote
//! while a person who took it over for a `login` or `2fa` request held it.
//! Every read of the job takes them from here, from
//! whichever session of its run, on whichever node, so that neither another session nor a restart
//! shows the person's typing. They go with the record.

use crate::db::{OptionalExtension, params};
use anyhow::Result;

use crate::store::Store;

/// How long a job's record is kept: 60 days, the longest `[jobs] ttl_s` after a job of up to 30
/// days.
pub const JOB_RECORD_TTL_S: i64 = 5_184_000;

/// A job's owner, as recorded when it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOwner {
    /// `j-` + 24 lowercase hex.
    pub job: String,
    /// The session's target.
    pub target: String,
    /// The session's owner: its principal's id.
    pub owner: String,
    /// The session's run, `""` for the unnamed run.
    pub run: String,
    pub created_at: i64,
}

const COLUMNS: &str = "job, target, owner, run, created_at";

fn owner_of(r: &crate::db::Row<'_>) -> crate::db::Result<JobOwner> {
    Ok(JobOwner {
        job: r.get(0)?,
        target: r.get(1)?,
        owner: r.get(2)?,
        run: r.get(3)?,
        created_at: r.get(4)?,
    })
}

/// Records `owner`'s job on `conn`.
fn insert(conn: &crate::db::Connection, owner: &JobOwner) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO jobs (job, target, owner, run, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![
        owner.job,
        owner.target,
        owner.owner,
        owner.run,
        owner.created_at
    ])?;
    Ok(())
}

/// Deletes the records of `jobs` on `conn`.
fn forget(conn: &crate::db::Connection, jobs: &[String]) -> Result<()> {
    let mut delete = conn.prepare_cached("DELETE FROM jobs WHERE job = ?1")?;
    for job in jobs {
        delete.execute(params![job])?;
    }
    Ok(())
}

impl Store {
    /// Records a job's owner, and deletes the records of `ended`, jobs that ended that no call
    /// will name (a waiting run's checks'), in the same transaction.
    pub fn record_job(&mut self, owner: &JobOwner, ended: &[String]) -> Result<()> {
        if ended.is_empty() {
            return insert(&self.conn, owner);
        }
        let tx = self.conn.transaction()?;
        insert(&tx, owner)?;
        forget(&tx, ended)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes the records of `jobs`, in one transaction: a job the adapter refused or failed to
    /// start, or the checks' jobs that ended.
    pub fn forget_jobs(&mut self, jobs: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        forget(&tx, jobs)?;
        tx.commit()?;
        Ok(())
    }

    /// The owner recorded for `job`, if any.
    pub fn job_owner(&self, job: &str) -> Result<Option<JobOwner>> {
        Ok(self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM jobs WHERE job = ?1"))?
            .query_row(params![job], owner_of)
            .optional()?)
    }

    /// The records whose owner is `owner`, by target then job: the jobs a kill stops.
    pub fn jobs_of(&self, owner: &str) -> Result<Vec<JobOwner>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM jobs WHERE owner = ?1 ORDER BY target, job"
            ))?
            .query_map(params![owner], owner_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The owners of records that are agents of user `user`'s, their hosted clients
    /// (`mc-…/for:USER`) and connector tokens (`ct-…/for:USER`), sorted: whose jobs stop when an
    /// admin turns the user off or removes them, though the clients and tokens may be gone.
    pub fn job_owners_for(&self, user: &str) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT DISTINCT owner FROM jobs WHERE owner LIKE ?1 OR owner LIKE ?2 ORDER BY owner",
            )?
            .query_map(
                params![format!("mc-%/for:{user}"), format!("ct-%/for:{user}")],
                |r| r.get(0),
            )?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Deletes the records made more than [`JOB_RECORD_TTL_S`] before `now`: at the edge's start,
    /// then hourly. How many.
    pub fn purge_jobs(&mut self, now: i64) -> Result<usize> {
        Ok(self
            .conn
            .prepare_cached("DELETE FROM jobs WHERE created_at < ?1")?
            .execute(params![now - JOB_RECORD_TTL_S])?)
    }

    /// Withholds from the agent `job`'s output from byte `from` on, while a person holds it: a
    /// range [`Self::end_withheld`] ends. A range from the same byte is opened again.
    pub fn withhold_job_output(&mut self, job: &str, from: u64) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO job_withheld (job, from_byte, to_byte) VALUES (?1, ?2, NULL)
                 ON CONFLICT (job, from_byte) DO UPDATE SET to_byte = NULL",
            )?
            .execute(params![job, i64::try_from(from)?])?;
        Ok(())
    }

    /// Ends `job`'s open range from byte `from` at byte `to`, as the person leaves it.
    pub fn end_withheld(&mut self, job: &str, from: u64, to: u64) -> Result<()> {
        self.conn
            .prepare_cached(
                "UPDATE job_withheld SET to_byte = ?3
                 WHERE job = ?1 AND from_byte = ?2 AND to_byte IS NULL",
            )?
            .execute(params![job, i64::try_from(from)?, i64::try_from(to)?])?;
        Ok(())
    }

    /// The ranges of `job`'s output withheld from the agent, `[from, to)` by `from`: `to` is
    /// `None` while the person still holds it.
    pub fn job_withheld(&self, job: &str) -> Result<Vec<(u64, Option<u64>)>> {
        let rows: Vec<(i64, Option<i64>)> = self
            .conn
            .prepare_cached(
                "SELECT from_byte, to_byte FROM job_withheld WHERE job = ?1 ORDER BY from_byte",
            )?
            .query_map(params![job], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<crate::db::Result<_>>()?;
        Ok(rows
            .into_iter()
            .map(|(from, to)| (from.unsigned_abs(), to.map(i64::unsigned_abs)))
            .collect())
    }
}
