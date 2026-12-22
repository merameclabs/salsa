-- Guacamole's JSON `id`, `join` and `singleUse`
-- (`crate::guacamole::json::store`).
-- Each of a sign-in's targets: its connection's `id`, by which another sign-in of the same key
-- joins its session; the session last opened on it (an open session's while `open_sessions`
-- holds it); whether it opens once (`single_use`, 0 or 1), and when it did.
CREATE TABLE IF NOT EXISTS guacamole_json_target_uses (
  target TEXT PRIMARY KEY,
  sign_in TEXT NOT NULL REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  join_id TEXT,
  single_use INTEGER NOT NULL,
  spent_at INTEGER,
  session TEXT
);
CREATE INDEX IF NOT EXISTS guacamole_json_target_uses_join ON guacamole_json_target_uses(join_id);
CREATE INDEX IF NOT EXISTS guacamole_json_target_uses_sign_in ON guacamole_json_target_uses(sign_in);
-- A sign-in's blob: its mark (the SHA-256 of its signature) and its `expires` (Unix seconds),
-- which spend it when a singleUse connection of it opens.
CREATE TABLE IF NOT EXISTS guacamole_json_blobs (
  sign_in TEXT PRIMARY KEY REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  blob_sha256 BLOB NOT NULL,
  expires_at INTEGER
);
-- A sign-in's connections that join another's session: the `id` they join, and whether the JSON
-- asked for read-only (0 or 1; Salsa's join is a watcher's either way).
CREATE TABLE IF NOT EXISTS guacamole_json_joins (
  sign_in TEXT NOT NULL REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  connection TEXT NOT NULL,
  join_id TEXT NOT NULL,
  read_only INTEGER NOT NULL,
  PRIMARY KEY (sign_in, connection)
);
-- Spent blobs: a singleUse blob once it signed in, or a blob once a singleUse connection of it
-- opened. Refused until `expires_at` (Unix seconds, the blob's `expires`), then forgotten.
CREATE TABLE IF NOT EXISTS guacamole_json_spent (
  blob_sha256 BLOB PRIMARY KEY,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS guacamole_json_spent_expires ON guacamole_json_spent(expires_at);
