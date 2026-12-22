-- A run's head (`crate::runs`): the node that drives it (none
-- for a run kept before the store knew its nodes) and its card, the API's `Run` as that node last
-- wrote it, in one row, where `run_nodes` and `run_cards` held them. A run's write writes its head
-- first, and its driver is checked in that statement, on the row it writes: a node that takes the
-- run on writes the same row, so the write needs no writer lock on Postgres to find it, and writes
-- the run's own row only when it changed. `run_nodes` and `run_cards` are made again empty when a
-- store lowered by hand runs this again, so that its copy finds them.
CREATE TABLE IF NOT EXISTS run_nodes (
  run TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  node TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS run_cards (
  run TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  card TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS run_heads (
  run TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  node TEXT,
  card TEXT
);
INSERT OR IGNORE INTO run_heads (run, node, card)
  SELECT r.id, n.node, c.card FROM runs r
    LEFT JOIN run_nodes n ON n.run = r.id
    LEFT JOIN run_cards c ON c.run = r.id
  WHERE n.node IS NOT NULL OR c.card IS NOT NULL;
DROP TABLE run_nodes;
DROP TABLE run_cards;
