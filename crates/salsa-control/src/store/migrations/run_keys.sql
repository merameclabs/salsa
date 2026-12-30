-- The key a person's client sent with a run's start, so that the same start sent again, after an
-- answer that never came, is answered with that run and starts no second one. One per person and
-- key, written with its run and gone with it. `body` is the hash of what the start asked for: the
-- same key with something else is refused.
CREATE TABLE IF NOT EXISTS run_keys (
  owner TEXT NOT NULL,
  key TEXT NOT NULL,
  run TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  body TEXT NOT NULL,
  PRIMARY KEY (owner, key)
);
CREATE INDEX IF NOT EXISTS run_keys_run ON run_keys(run);
