-- Enrolment keys (`crate::client_keys`): one key enrols many computers' Salsa
-- clients into a folder. The key's SHA-256 alone is kept; `id` is what lists and the audit log
-- name it by. `offers` is `desktop`, `shell` or `both`; `shell_user` the shell's user (empty with
-- no shell); `admit` 1 when each computer waits for an admin. `enrolled` counts its enrolments
-- against `cap`; `window_at` and `window_count` are the current minute's, against `per_minute`.
-- A key goes with its folder. Times are Unix seconds; `revoked_at` 0 for a live key.
CREATE TABLE IF NOT EXISTS client_keys (
  id TEXT PRIMARY KEY NOT NULL,
  key_sha256 BLOB NOT NULL UNIQUE,
  folder TEXT NOT NULL REFERENCES target_groups(path) ON DELETE CASCADE ON UPDATE CASCADE,
  offers TEXT NOT NULL,
  shell_user TEXT NOT NULL,
  admit INTEGER NOT NULL,
  cap INTEGER NOT NULL,
  per_minute INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  made_by TEXT NOT NULL,
  made_at INTEGER NOT NULL,
  revoked_at INTEGER NOT NULL DEFAULT 0,
  enrolled INTEGER NOT NULL DEFAULT 0,
  window_at INTEGER NOT NULL DEFAULT 0,
  window_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS client_keys_made ON client_keys(made_at, id);
-- Each computer a key enrolled: its client target, the key, the folder it goes in, what it offers,
-- and whether it still waits for an admin (`waiting` 1: in no folder until admitted).
CREATE TABLE IF NOT EXISTS client_key_enrolments (
  target TEXT PRIMARY KEY NOT NULL REFERENCES clients(target) ON DELETE CASCADE,
  key TEXT NOT NULL,
  folder TEXT REFERENCES target_groups(path) ON DELETE SET NULL ON UPDATE CASCADE,
  offers TEXT NOT NULL,
  waiting INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS client_key_enrolments_waiting ON client_key_enrolments(waiting, target);
