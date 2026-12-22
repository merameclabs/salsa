-- The Salsa client's updates: client_updates.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS client_updates (
  id BIGINT PRIMARY KEY NOT NULL CHECK (id = 1),
  mode TEXT COLLATE "C" NOT NULL DEFAULT 'off',
  share BIGINT NOT NULL DEFAULT 100,
  build_key TEXT COLLATE "C",
  halted_build TEXT COLLATE "C",
  halted_target TEXT COLLATE "C",
  halted_message TEXT COLLATE "C",
  halted_at BIGINT,
  changed_by TEXT COLLATE "C" NOT NULL DEFAULT '',
  changed_at BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS client_builds (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES clients(target) ON DELETE CASCADE,
  version TEXT COLLATE "C" NOT NULL,
  build TEXT COLLATE "C" NOT NULL,
  platform TEXT COLLATE "C" NOT NULL,
  seen_at BIGINT NOT NULL
);
