-- The recordings' search: recording_names.sql's, for Postgres.
CREATE TABLE IF NOT EXISTS recording_names (
  name TEXT COLLATE "C" PRIMARY KEY NOT NULL
);
INSERT INTO recording_names (name)
  SELECT target FROM recordings
  UNION SELECT principal FROM recordings
  UNION SELECT embed_user FROM recordings WHERE embed_user IS NOT NULL
  ON CONFLICT DO NOTHING;
CREATE INDEX IF NOT EXISTS recordings_actor ON recordings(actor, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_embed_user ON recordings(embed_user, started_at, id);
