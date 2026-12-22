-- The Salsa client's updates (`crate::client_updates`). `client_updates` is
-- one row, the admin's choice: `mode` off, on or share (`share` percent of each system's fleet at
-- a time), the client build key's public key (`salsa target updates sign` writes it), and the
-- build a client couldn't take, which no client is offered from then on (`halted_*`, until an
-- admin chooses again). `client_builds` is what each computer's client said of itself as its
-- link last opened: its version, its build's SHA-256, its system and architecture.
CREATE TABLE IF NOT EXISTS client_updates (
  id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
  mode TEXT NOT NULL DEFAULT 'off',
  share INTEGER NOT NULL DEFAULT 100,
  build_key TEXT,
  halted_build TEXT,
  halted_target TEXT,
  halted_message TEXT,
  halted_at INTEGER,
  changed_by TEXT NOT NULL DEFAULT '',
  changed_at INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS client_builds (
  target TEXT PRIMARY KEY NOT NULL REFERENCES clients(target) ON DELETE CASCADE,
  version TEXT NOT NULL,
  build TEXT NOT NULL,
  platform TEXT NOT NULL,
  seen_at INTEGER NOT NULL
);
