-- Sign-ins by Guacamole's encrypted JSON (`crate::guacamole::json::store`).
-- A row is one posted blob: its principal (`id`, `gj-` and 24 hex digits), the JSON's username,
-- the key's id (`gk-…`) and the address it was posted from. Its token's SHA-256 stays, so that a
-- token used again is told from an unknown one; `token_spent_at` is when it was first used, and
-- `session_sha256` the browser session's cookie's SHA-256 it gave. It ends at `expires_at`
-- (Unix seconds), and its targets (rows of `targets` whose owner is its id) with it; the row is
-- kept, ended (`ended_at`), for a while after, so that the audit log and the recordings name it.
CREATE TABLE IF NOT EXISTS guacamole_json_sign_ins (
  id TEXT PRIMARY KEY,
  username TEXT NOT NULL,
  key_id TEXT NOT NULL,
  address TEXT NOT NULL,
  token_sha256 BLOB UNIQUE,
  session_sha256 BLOB UNIQUE,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  token_spent_at INTEGER,
  ended_at INTEGER
);
CREATE INDEX IF NOT EXISTS guacamole_json_sign_ins_expires ON guacamole_json_sign_ins(expires_at);
-- Each of a sign-in's targets, with the name its JSON gave the connection.
CREATE TABLE IF NOT EXISTS guacamole_json_targets (
  target TEXT PRIMARY KEY,
  sign_in TEXT NOT NULL REFERENCES guacamole_json_sign_ins(id) ON DELETE CASCADE,
  connection TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS guacamole_json_targets_sign_in ON guacamole_json_targets(sign_in);
