-- A desktop target's files connection: files_via.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS target_files_via (
  target TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  via TEXT COLLATE "C" NOT NULL REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX IF NOT EXISTS target_files_via_via ON target_files_via (via);
