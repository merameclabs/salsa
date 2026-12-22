-- The nodes an admin drained: node_drains.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS node_drains (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  since BIGINT NOT NULL,
  drained_by TEXT COLLATE "C" NOT NULL,
  carried BIGINT NOT NULL
);
