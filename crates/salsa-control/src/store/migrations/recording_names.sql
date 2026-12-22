-- The recordings' search (`crate::recordings`): every
-- name a recording's row holds that the search reads as it is (its target, its principal's id and
-- its embed session's user), once each, written as the rows are. A search reads these names, a
-- few thousand where the recordings are a million, and then the recordings by the indexes of the
-- names it found, rather than walking every recording. `actor` and `embed_user` gain the indexes
-- that lookup needs.
CREATE TABLE IF NOT EXISTS recording_names (
  name TEXT PRIMARY KEY NOT NULL
);
INSERT OR IGNORE INTO recording_names (name)
  SELECT target FROM recordings
  UNION SELECT principal FROM recordings
  UNION SELECT embed_user FROM recordings WHERE embed_user IS NOT NULL;
CREATE INDEX IF NOT EXISTS recordings_actor ON recordings(actor, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_embed_user ON recordings(embed_user, started_at, id);
