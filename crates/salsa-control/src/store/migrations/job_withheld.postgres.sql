-- What a person typed into an agent's tty job: job_withheld.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS job_withheld (
  job TEXT COLLATE "C" NOT NULL REFERENCES jobs(job) ON DELETE CASCADE,
  from_byte BIGINT NOT NULL,
  to_byte BIGINT,
  PRIMARY KEY (job, from_byte)
);
