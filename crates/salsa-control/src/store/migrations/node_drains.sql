-- The nodes an admin drained: one row each, by the node's name, from `salsa node
-- drain` or the Nodes page until `salsa node undrain`. A draining node takes no new session, run or
-- client link, and is drained once nothing is left on it. `since` is the store's clock (Unix
-- milliseconds) and `drained_by` who drained it. `carried` is how many Salsa client streams the node
-- carries for another node's sessions, as it last wrote it (-1 until its first beat since the drain
-- began): its memory's alone, as its sessions are in `nodes`. A start keeps the row, so a node
-- stopped for an upgrade starts draining, and serves again once undrained.
CREATE TABLE IF NOT EXISTS node_drains (
  name TEXT PRIMARY KEY NOT NULL,
  since INTEGER NOT NULL,
  drained_by TEXT NOT NULL,
  carried INTEGER NOT NULL
);
