-- A run's head: run_heads.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS run_nodes (
  run TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  node TEXT COLLATE "C" NOT NULL
);
CREATE TABLE IF NOT EXISTS run_cards (
  run TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  card TEXT COLLATE "C" NOT NULL
);
CREATE TABLE IF NOT EXISTS run_heads (
  run TEXT COLLATE "C" PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  node TEXT COLLATE "C",
  card TEXT COLLATE "C"
);
INSERT INTO run_heads (run, node, card)
  SELECT r.id, n.node, c.card FROM runs r
    LEFT JOIN run_nodes n ON n.run = r.id
    LEFT JOIN run_cards c ON c.run = r.id
  WHERE n.node IS NOT NULL OR c.card IS NOT NULL
  ON CONFLICT DO NOTHING;
DROP TABLE run_nodes;
DROP TABLE run_cards;
