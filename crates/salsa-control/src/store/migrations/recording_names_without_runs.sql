-- The recordings' search names stay few
-- (`crate::recordings`): `recording_names` held every principal's id whole, and an agent run's
-- (`ru-RUN/for:u-USER`) is one a run, so the names grew with the runs and every search read them
-- all. Now a principal that acts for a user is two names, the user's id (its row's `owner`) and
-- what acts for them (its `actor`), unless that is a run's id (`ru-` and lowercase hex digits,
-- `recordings::run_id`), which the search reads from `recordings_actor` only when its text could
-- be in one. The names are written again from the rows.
DELETE FROM recording_names;
INSERT OR IGNORE INTO recording_names (name)
  SELECT target FROM recordings
  UNION SELECT owner FROM recordings
  UNION SELECT actor FROM recordings
    WHERE actor <> '' AND NOT (actor GLOB 'ru-*' AND substr(actor, 4) NOT GLOB '*[^0-9a-f]*')
  UNION SELECT embed_user FROM recordings WHERE embed_user IS NOT NULL;
