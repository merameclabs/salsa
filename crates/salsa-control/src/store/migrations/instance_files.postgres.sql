-- The instance's files: instance_files.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS instance_files (
  id TEXT COLLATE "C" PRIMARY KEY NOT NULL,
  instance_key_id TEXT COLLATE "C" NOT NULL,
  bundle BYTEA,
  created_at BIGINT NOT NULL,
  replaced_at BIGINT
);
