-- A person's ended runs, the last to end first: runs_ended.sql's, for Postgres.
CREATE INDEX IF NOT EXISTS runs_ended ON runs(owner, ended_at);
