-- What one node does for the instance (`crate::leases`): a lease, held by one node
-- at a time and renewed until it stops (the SIEM export), or a periodic duty, taken by the first
-- node to find it due until it is due again (the jobs' purge, the login sweep). `until_ms` is the
-- store's clock. And the SIEM's cursor: the last audit entry sent to the SIEM at `address`, which
-- whichever node exports carries on from.
CREATE TABLE IF NOT EXISTS leases (
  name TEXT PRIMARY KEY NOT NULL,
  node TEXT NOT NULL,
  until_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS siem_cursor (
  address TEXT PRIMARY KEY NOT NULL,
  delivered INTEGER NOT NULL
);
