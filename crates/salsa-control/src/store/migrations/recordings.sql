-- The recordings index (`crate::recordings`), version 46: the recordings, one
-- row each, so that their list reads a page of rows rather than every spool file's header, and
-- lists every node's. A row is written as its recording starts, by the node whose spool holds the file
-- (`node`), and again, whole, as it ends (`ended`, with its length, size and whether its last
-- segment is whole); a node indexes at its start what its spool holds that has no row of its own,
-- so a state directory from before this version is indexed at its first start. `owner` is the
-- user a hosted client, connector token or run acts for (the principal's `/for:` part), else the
-- principal; `actor` the part before `/for:`, else empty. The list's order is `started_at`
-- (RFC 3339, whole seconds, one width) then `id`, both descending: each index ends with them.
CREATE TABLE IF NOT EXISTS recordings (
  id TEXT PRIMARY KEY NOT NULL,
  node TEXT NOT NULL,
  kind TEXT NOT NULL,
  target TEXT NOT NULL,
  principal TEXT NOT NULL,
  owner TEXT NOT NULL,
  actor TEXT NOT NULL,
  embed_user TEXT,
  started_at TEXT NOT NULL,
  ended INTEGER NOT NULL,
  complete INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  bytes INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS recordings_started ON recordings(started_at, id);
CREATE INDEX IF NOT EXISTS recordings_owner ON recordings(owner, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_principal ON recordings(principal, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_target ON recordings(target, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_kind ON recordings(kind, started_at, id);
CREATE INDEX IF NOT EXISTS recordings_node ON recordings(node, ended);
