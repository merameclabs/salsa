-- The Windows session Salsa last saw an rdp target's account in, and the keyboard layout that
-- session was signed in with, as far as Salsa saw it: an agent's shortcuts name letters, and
-- Windows keeps a session's layout whatever a later connection asks for. For the address it was
-- seen at. A table of its own, as rdp_legacy is.
CREATE TABLE IF NOT EXISTS rdp_desks (
  target TEXT PRIMARY KEY NOT NULL
    REFERENCES targets(name) ON DELETE CASCADE ON UPDATE CASCADE,
  host TEXT NOT NULL,
  port INTEGER NOT NULL,
  logon INTEGER NOT NULL,
  keyboard TEXT NOT NULL
);
