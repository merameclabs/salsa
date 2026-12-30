-- The key a person's client sent with a run's start: run_keys.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS run_keys (
  owner TEXT COLLATE "C" NOT NULL,
  key TEXT COLLATE "C" NOT NULL,
  run TEXT COLLATE "C" NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  body TEXT COLLATE "C" NOT NULL,
  PRIMARY KEY (owner, key)
);
CREATE INDEX IF NOT EXISTS run_keys_run ON run_keys(run);
