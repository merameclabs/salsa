-- The recordings' search names stay few: recording_names_without_runs.sql's, for Postgres.
-- TRUNCATE, not DELETE: it gives the table a new file. After a DELETE the few new rows would sit
-- at the end of the old one, which no vacuum short of FULL shrinks, and every search's scan of the
-- names would still read as many pages as the runs once filled.
TRUNCATE recording_names;
INSERT INTO recording_names (name)
  SELECT target FROM recordings
  UNION SELECT owner FROM recordings
  UNION SELECT actor FROM recordings WHERE actor <> '' AND actor !~ '^ru-[0-9a-f]*$'
  UNION SELECT embed_user FROM recordings WHERE embed_user IS NOT NULL
  ON CONFLICT DO NOTHING;
