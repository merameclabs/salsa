-- What a person typed into an agent's tty job, withheld from the agent's reads of it
-- (`crate::jobs`): the job's output bytes
-- [from_byte, to_byte), a range a row, `to_byte` NULL while the person who took the job over
-- still holds it. Kept with the job's record, so that every session of its run reads them, on
-- any node and after a restart, and gone with it.
CREATE TABLE IF NOT EXISTS job_withheld (
  job TEXT NOT NULL REFERENCES jobs(job) ON DELETE CASCADE,
  from_byte INTEGER NOT NULL,
  to_byte INTEGER,
  PRIMARY KEY (job, from_byte)
);
