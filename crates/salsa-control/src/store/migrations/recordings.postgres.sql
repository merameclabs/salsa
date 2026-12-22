-- The recordings index, version 46: recordings.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS recordings (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  node TEXT COLLATE "C" NOT NULL,
  kind TEXT COLLATE "C" NOT NULL,
  target TEXT COLLATE "C" NOT NULL,
  principal TEXT COLLATE "C" NOT NULL,
  owner TEXT COLLATE "C" NOT NULL,
  actor TEXT COLLATE "C" NOT NULL,
  embed_user TEXT COLLATE "C",
  started_at TEXT COLLATE "C" NOT NULL,
  ended BIGINT NOT NULL,
  complete BIGINT NOT NULL,
  duration_ms BIGINT NOT NULL,
  bytes BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS recordings_started ON recordings(started_at, id);
CREATE INDEX IF NOT EXISTS recordings_owner ON recordings(owner, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_principal ON recordings(principal, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_target ON recordings(target, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_kind ON recordings(kind, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_node ON recordings(node, ended);
