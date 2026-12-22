-- Enrolment keys: client_keys.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS client_keys (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  key_sha256 BYTEA NOT NULL UNIQUE,
  folder TEXT COLLATE "C" NOT NULL REFERENCES target_groups(path) ON DELETE CASCADE ON UPDATE CASCADE,
  offers TEXT COLLATE "C" NOT NULL,
  shell_user TEXT COLLATE "C" NOT NULL,
  admit BIGINT NOT NULL,
  cap BIGINT NOT NULL,
  per_minute BIGINT NOT NULL,
  expires_at BIGINT NOT NULL,
  made_by TEXT COLLATE "C" NOT NULL,
  made_at BIGINT NOT NULL,
  revoked_at BIGINT NOT NULL DEFAULT 0,
  enrolled BIGINT NOT NULL DEFAULT 0,
  window_at BIGINT NOT NULL DEFAULT 0,
  window_count BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS client_keys_made ON client_keys(made_at, id);
CREATE TABLE IF NOT EXISTS client_key_enrolments (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES clients(target) ON DELETE CASCADE,
  key TEXT COLLATE "C" NOT NULL,
  folder TEXT COLLATE "C" REFERENCES target_groups(path) ON DELETE SET NULL ON UPDATE CASCADE,
  offers TEXT COLLATE "C" NOT NULL,
  waiting BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS client_key_enrolments_waiting ON client_key_enrolments(waiting, target);
