-- The instance's files: each file's id, the instance's id (its instance key's)
-- and the instance's keys sealed under the file's secret, which the store never sees. The first
-- node started from a file on an empty store writes its row with the `instance` row, in one
-- transaction; a node started from it on a new state directory opens the bundle. A file made
-- again on a node (`salsa node file`) replaces the others: their bundles go, and `replaced_at`
-- says when, so that a node given an old one is told. Times are Unix seconds.
CREATE TABLE IF NOT EXISTS instance_files (
  id TEXT PRIMARY KEY NOT NULL,
  instance_key_id TEXT NOT NULL,
  bundle BLOB,
  created_at INTEGER NOT NULL,
  replaced_at INTEGER
);
